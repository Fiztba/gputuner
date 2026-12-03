//! Being told by Windows when a display adapter is stopped and started.
//!
//! A restart of a display adapter's device takes the graphics driver down
//! and loads it again: a driver update does it, the device manager does,
//! and so does this app when it reloads the driver. A process that calls a
//! vendor library while the driver is being taken down can end inside that
//! library (`docs/ARCHITECTURE.md`, "What a process sees across a reload").
//! So the service has to hear about it *before* it happens.
//!
//! Windows tells whoever holds a handle to the adapter's display interface,
//! and waits for the answer. [`AdapterWatch`] opens such a handle for each
//! adapter it is given, with no access rights at all, and registers for its
//! events. It also registers for the display adapter interface class, which
//! says when an interface has gone and when it has arrived, after the fact.
//!
//! Nothing here changes anything: no device is stopped, started or
//! configured, and nothing is written. The watch never refuses a removal.

use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;

use crate::devices::DeviceError;

mod os;
mod shared;
mod state;
mod worker;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_live;

use os::{Registry, Source};
use shared::{Shared, Work, CLASS_TOKEN};
use state::WatchState;

/// What Windows said about one display adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterEvent {
    /// The adapter is about to be stopped, and Windows is waiting: it goes
    /// on when the handler returns. Told only for an adapter whose
    /// interface the watch holds open ([`WatchReport::warned`]).
    Stopping,
    /// The stop Windows announced did not happen. The adapter is still
    /// there, and the watch holds its interface open again.
    StopCancelled,
    /// The adapter's interface has gone. Told after the fact, to every
    /// watch, whether or not [`AdapterEvent::Stopping`] came first.
    Gone,
    /// The adapter's interface is there (again). The vendor's libraries can
    /// be opened from here on. The watch holds the interface open again
    /// where it can.
    Arrived,
}

/// What a watch could arrange for each adapter it was given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchReport {
    /// Instance ids of the adapters whose interface is held open: Windows
    /// asks before it stops one of these.
    pub warned: Vec<String>,
    /// Instance ids of the adapters that are only watched after the fact,
    /// each with the reason its interface could not be opened.
    pub late: Vec<(String, String)>,
}

/// Called for every event, with the device instance id of the adapter when
/// Windows' notice names one this watch knows.
///
/// It runs on a thread of Windows' own. For [`AdapterEvent::Stopping`]
/// Windows waits until it returns, so it must return within seconds. It
/// must not drop the [`AdapterWatch`] it belongs to.
pub type AdapterHandler = Box<dyn Fn(AdapterEvent, Option<&str>) + Send + Sync>;

/// A running watch over display adapters. Dropping it ends the watch and
/// closes every handle it holds.
pub struct AdapterWatch {
    shared: Arc<Shared>,
    /// The worker, until the watch is dropped.
    worker: Option<JoinHandle<()>>,
}

impl AdapterWatch {
    /// Starts watching the display adapters with these device instance ids,
    /// and the display adapter interface class as a whole.
    ///
    /// An adapter whose interface cannot be opened is still watched after
    /// the fact; the report says which and why. An error means that not
    /// even the class could be registered for.
    pub fn start(instance_ids: &[String], handler: AdapterHandler) -> Result<(Self, WatchReport), DeviceError> {
        let (work, jobs) = mpsc::channel();
        let shared = Arc::new(Shared::new(WatchState::new(instance_ids), handler, work, os::close_handle));
        let mut registry = Registry::default();
        let class = os::register(&os::class_filter(), &shared, Source::Class)
            .map_err(|cr| DeviceError::Api { call: "CM_Register_Notification", code: cr.0 })?;
        registry.0.insert(CLASS_TOKEN, class);
        let ids = shared.lock().instance_ids();
        for (adapter, instance_id) in ids.iter().enumerate() {
            let removals = shared.lock().removals(adapter);
            worker::open_adapter(&shared, adapter, instance_id, removals, &mut registry);
        }
        // Jobs queued by callbacks while the interfaces were being opened wait
        // in the channel for the worker.
        let for_worker = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("adapter watch".to_owned())
            .spawn(move || worker::run(for_worker, jobs, registry));
        let worker = match spawned {
            Ok(worker) => worker,
            Err(error) => {
                // The closure, and the registry in it, has been dropped: every
                // registration is released. The handles are closed here.
                let (handles, _) = shared.lock().end();
                for handle in handles {
                    shared.close(handle);
                }
                return Err(DeviceError::Failed(format!(
                    "The adapter watch could not start its thread: {error}."
                )));
            }
        };
        let report = shared.lock().report();
        Ok((Self { shared, worker: Some(worker) }, report))
    }

    /// What the watch holds now: after an adapter has come back, whether its
    /// interface could be opened again.
    pub fn report(&self) -> WatchReport {
        self.shared.lock().report()
    }

    /// The shared part, for the tests to see that nothing is left of it
    /// once the watch is dropped.
    #[cfg(test)]
    fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

/// Whether the display adapter interface of the device instance
/// `instance_id` is present now: the same lookup the watch makes for the
/// interface's path, asking Windows for present interfaces only. Read-only:
/// it opens nothing, registers for nothing and calls no vendor library. An
/// id Windows does not know, or a lookup that fails, is "not present"; so
/// is an empty id, which Windows would take for "any adapter at all".
pub fn interface_present(instance_id: &str) -> bool {
    !instance_id.is_empty() && os::interface_path(instance_id).is_ok()
}

impl Drop for AdapterWatch {
    /// Ends the watch: the handler is not called any more, every handle is
    /// closed now (one the worker is just registering for, as soon as it is
    /// registered), and the worker releases every registration and frees
    /// every context.
    ///
    /// The worker is waited for only when no call of the handler is running.
    /// Then nothing the worker waits for (callbacks in flight, which
    /// `CM_Unregister_Notification` waits for) can be waiting on the thread
    /// that drops the watch. While the handler is running, it may be waiting
    /// on that thread, or be that thread: the worker is then left to finish
    /// by itself, and does so as soon as that call returns.
    fn drop(&mut self) {
        let (handles, in_handler) = self.shared.lock().end();
        for handle in handles {
            self.shared.close(handle);
        }
        self.shared.queue(Work::End);
        if let Some(worker) = self.worker.take() {
            if in_handler == 0 {
                let _ = worker.join();
            }
        }
    }
}

//! What the callbacks, the worker and the [`super::AdapterWatch`] share:
//! the state behind its lock, the handler, and the way to the worker.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard};

use super::state::{ClassNotice, HandleNotice, RawHandle, Step, WatchState};
use super::{AdapterEvent, AdapterHandler};

/// A job for the watch's worker thread: everything that must not be done
/// inside a callback of Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Work {
    /// Release the registration with this token.
    Release(u64),
    /// Hold this adapter's interface open again.
    Reopen { adapter: usize, cancelled: bool },
    /// Release every registration and end the worker.
    End,
}

/// Shared by every registration's context, the worker and the watch.
pub(super) struct Shared {
    state: Mutex<WatchState>,
    handler: AdapterHandler,
    work: Mutex<Sender<Work>>,
    /// Closes a handle to an interface: `CloseHandle` for a real watch, a
    /// recorder in the tests.
    close: fn(RawHandle),
    next_token: AtomicU64,
}

/// Token of the class registration; handle registrations count from 1.
pub(super) const CLASS_TOKEN: u64 = 0;

impl Shared {
    pub(super) fn new(state: WatchState, handler: AdapterHandler, work: Sender<Work>, close: fn(RawHandle)) -> Self {
        Self {
            state: Mutex::new(state),
            handler,
            work: Mutex::new(work),
            close,
            next_token: AtomicU64::new(CLASS_TOKEN + 1),
        }
    }

    /// The state, also after a thread panicked while it held the lock (no
    /// code of this watch panics there; the state stays usable).
    pub(super) fn lock(&self) -> MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A token for a new handle registration.
    pub(super) fn next_token(&self) -> u64 {
        self.next_token.fetch_add(1, Ordering::Relaxed)
    }

    /// Closes a handle to an interface.
    pub(super) fn close(&self, handle: RawHandle) {
        (self.close)(handle);
    }

    /// Windows said something through the registration `token` on the
    /// handle of `adapter`.
    pub(super) fn on_handle(&self, adapter: usize, token: u64, notice: HandleNotice) {
        let steps = self.lock().on_handle(adapter, token, notice);
        self.run(steps);
    }

    /// Windows said something through the class registration.
    pub(super) fn on_class(&self, notice: ClassNotice) {
        let steps = self.lock().on_class(notice);
        self.run(steps);
    }

    /// Takes the steps, in order, with the lock let go.
    pub(super) fn run(&self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Tell(event, id) => self.tell(event, id.as_deref()),
                Step::Close(handle) => self.close(handle),
                Step::Release(token) => self.queue(Work::Release(token)),
                Step::Reopen { adapter, cancelled } => self.queue(Work::Reopen { adapter, cancelled }),
            }
        }
    }

    /// Calls the handler, unless the watch has ended. A panic in the
    /// handler is caught here: it ends that call and nothing else, and the
    /// caller goes on to answer Windows.
    pub(super) fn tell(&self, event: AdapterEvent, instance_id: Option<&str>) {
        if !self.lock().enter_handler() {
            return;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| (self.handler)(event, instance_id)));
        self.lock().leave_handler();
    }

    /// Hands a job to the worker. Once the worker has ended the job is
    /// dropped: there is nothing left for it to do.
    pub(super) fn queue(&self, work: Work) {
        let sender = self.work.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = sender.send(work);
    }
}

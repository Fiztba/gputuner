//! The watch's worker thread: it opens interfaces again, releases stale
//! registrations, and at the end releases every registration. Nothing it
//! does may happen inside a callback of Windows, and no callback ever waits
//! for it, so none of it can deadlock with Windows' notification threads.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use super::os::{self, Registry, Source};
use super::shared::{Shared, Work};
use super::state::Reopen;

/// Opens the display interface of `adapter` and registers for its handle.
/// What cannot be done goes into the state as the reason the adapter is
/// watched only after the fact. `removals` is the state's count of the
/// interface's removals, read before the interface is looked for: a handle
/// opened while the interface went is closed instead of held.
pub(super) fn open_adapter(
    shared: &Arc<Shared>,
    adapter: usize,
    instance_id: &str,
    removals: u64,
    registry: &mut Registry,
) {
    let path = match os::interface_path(instance_id) {
        Ok(path) => path,
        Err(reason) => return shared.lock().not_opened(adapter, reason),
    };
    let handle = match os::open_interface(&path) {
        Ok(handle) => handle,
        Err(reason) => return shared.lock().not_opened(adapter, reason),
    };
    let token = shared.next_token();
    if !shared.lock().begin_open(adapter, token, path, handle, removals) {
        // The watch has ended while the interface was being opened, or the
        // interface went meanwhile: its next arrival opens it again.
        shared.close(handle);
        return;
    }
    match os::register(&os::handle_filter(handle), shared, Source::Handle { adapter, token }) {
        Ok(registration) => {
            registry.0.insert(token, registration);
            let (handle, gone) = {
                let mut state = shared.lock();
                let handle = state.finish_open(adapter, token);
                (handle, state.gone_meanwhile(adapter, token))
            };
            if let Some(handle) = handle {
                // The watch ended, or the interface went, while Windows was
                // being given the handle. After an end the registration goes
                // with the rest at the worker's end.
                shared.close(handle);
            }
            if gone {
                // An interface that went: its registration is released now,
                // as the notice's own steps would have had it released.
                if let Some(registration) = registry.0.remove(&token) {
                    registration.release();
                }
                shared.lock().released(token);
            }
        }
        Err(cr) => {
            let reason = format!(
                "Windows did not take the registration for its display interface (CM_Register_Notification, code {:#x}).",
                cr.0
            );
            if let Some(handle) = shared.lock().open_failed(adapter, token, reason) {
                shared.close(handle);
            }
        }
    }
}

/// The worker's loop, until [`Work::End`]. Dropping the registry at the
/// end releases every registration and frees every context.
pub(super) fn run(shared: Arc<Shared>, jobs: Receiver<Work>, mut registry: Registry) {
    while let Ok(job) = jobs.recv() {
        match job {
            Work::Release(token) => {
                if let Some(registration) = registry.0.remove(&token) {
                    registration.release();
                }
                shared.lock().released(token);
            }
            Work::Reopen { adapter, cancelled } => {
                let prepared = shared.lock().prepare_reopen(adapter);
                match prepared {
                    None => continue,
                    Some(Reopen::Held) => {}
                    Some(Reopen::Open { instance_id, old, removals }) => {
                        if let Some(registration) = old.and_then(|token| registry.0.remove(&token)) {
                            registration.release();
                        }
                        open_adapter(&shared, adapter, &instance_id, removals, &mut registry);
                    }
                }
                if cancelled {
                    let steps = shared.lock().cancelled(adapter);
                    shared.run(steps);
                }
            }
            Work::End => break,
        }
    }
    drop(registry);
}

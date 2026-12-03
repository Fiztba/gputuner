//! Closing the vendor libraries for good, when the graphics adapter is about
//! to be stopped ("The adapter goes away and comes back" in
//! `docs/ARCHITECTURE.md`).
//!
//! [`GpuBackend::close_within`](gt_core::backend::GpuBackend::close_within)
//! takes the lock every call of these libraries takes, waiting at most its
//! limit for a call in flight, and with the lock held closes them in the
//! order the reload probe of 2026-11-20 used and that worked: NVML
//! (`nvmlShutdown`, then the library is freed), the platform controller's
//! client (the inverse of its initialise), and NVAPI (its unload, then the
//! library is freed). What is left in their place says "closed": every
//! later call of every backend that shares them answers at once, without
//! touching a library, in words that say the graphics adapter is restarting.
//!
//! A close that did not get the lock within its limit closes nothing under
//! the call in flight, and stays owed: the adapter is stopping all the
//! same. The next call that has the lock, of any backend that shares the
//! libraries, closes them before it does anything else
//! ([`NvidiaBackend::lock`]), so the only call that can still be inside a
//! library after a close was asked for is the one that was in flight.
//!
//! Nothing outside `Libs` keeps a library, a handle or a pointer of these
//! libraries: NVML device handles and NVAPI GPU handles borrow the library
//! they came from and live for one call; NVAPI's functions are resolved for
//! each call; the platform controller's client lives in `Libs` and keeps
//! its own share of NVAPI, which goes only after the client is closed. The
//! one static of the crate is the gate of the platform controller's calls
//! (`nvapi::platform`), a lock that holds nothing of a library: the client's
//! close and NVAPI's unload both take it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use gt_core::error::GpuError;

use super::{Libs, NvidiaBackend, PlatformUnavailable};
use crate::nvapi::NvapiError;
use crate::nvml::NvmlError;

/// What every read of a closed backend says: the graphics adapter is
/// restarting. A plain sentence for the log and the clients.
pub const ADAPTER_RESTARTING: &str =
    "the graphics adapter is restarting, so the NVIDIA libraries are closed until it is back";

/// What every write of a closed backend says. Nothing at all was done.
pub const WRITE_REFUSED_RESTARTING: &str =
    "the graphics adapter is restarting, so nothing was written: the NVIDIA libraries are \
     closed until it is back";

/// The error of a read of a closed backend.
pub(super) fn restarting() -> GpuError {
    GpuError::other(ADAPTER_RESTARTING)
}

/// The error of a write of a closed backend.
pub(super) fn write_refused() -> GpuError {
    GpuError::other(WRITE_REFUSED_RESTARTING)
}

/// One of the three things `Libs` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// `nvml.dll`.
    Nvml,
    /// The platform controller's client, opened through NVAPI.
    PlatformClient,
    /// `nvapi64.dll`.
    Nvapi,
}

/// The order of closing: the order of the probe of 2026-11-20. The client
/// goes before NVAPI, through which it was opened.
pub(super) const CLOSING_ORDER: [Part; 3] = [Part::Nvml, Part::PlatformClient, Part::Nvapi];

/// How long a waiting close sleeps between two tries of the lock.
const RETRY: Duration = Duration::from_millis(2);

impl Libs {
    /// Libraries that have been closed: what stays in place of them. Every
    /// read answers "the graphics adapter is restarting".
    #[cfg(test)]
    pub(super) fn closed() -> Self {
        Self {
            platform: Err(PlatformUnavailable::AdapterRestarting),
            nvml: Err(NvmlError::AdapterRestarting),
            nvapi: Err(NvapiError::AdapterRestarting),
        }
    }

    /// True once the libraries have been closed. Pure.
    pub(super) fn is_closed(&self) -> bool {
        matches!(self.platform, Err(PlatformUnavailable::AdapterRestarting))
            && matches!(self.nvml, Err(NvmlError::AdapterRestarting))
            && matches!(self.nvapi, Err(NvapiError::AdapterRestarting))
    }

    /// Closes the libraries in [`CLOSING_ORDER`] and leaves them closed.
    /// Closing libraries that are closed already closes nothing.
    pub(super) fn close(&mut self) {
        self.close_observed(|_, _| {});
    }

    /// [`Libs::close`], calling `after` with each part once it is closed
    /// and the libraries as they are at that moment.
    pub(super) fn close_observed(&mut self, mut after: impl FnMut(Part, &Libs)) {
        for part in CLOSING_ORDER {
            // Each value is dropped here, at its turn: NVML's drop shuts it
            // down and frees it, the client's closes it, and NVAPI's unloads
            // and frees the library once the client's share of it is gone.
            match part {
                Part::Nvml => {
                    drop(std::mem::replace(&mut self.nvml, Err(NvmlError::AdapterRestarting)));
                }
                Part::PlatformClient => {
                    let closed = Err(PlatformUnavailable::AdapterRestarting);
                    drop(std::mem::replace(&mut self.platform, closed));
                }
                Part::Nvapi => {
                    drop(std::mem::replace(&mut self.nvapi, Err(NvapiError::AdapterRestarting)));
                }
            }
            after(part, self);
        }
    }
}

impl Drop for Libs {
    /// The last backend is gone: the libraries close in the same order as
    /// for a restart of the adapter.
    fn drop(&mut self) {
        self.close();
    }
}

impl NvidiaBackend {
    /// The lock every call takes, waited for at most `limit`. `None` when
    /// it was not free in time. A lock poisoned by a panic is taken all the
    /// same: what it guards is replaced whole by a close.
    ///
    /// The lock is tried, not queued for, so that the wait can end at the
    /// limit. While it waits, every ordinary call steps back before it
    /// takes the lock ([`NvidiaBackend::lock`]): only the call in flight
    /// and those already queued go before the close.
    pub(super) fn lock_within(&self, limit: Duration) -> Option<MutexGuard<'_, Libs>> {
        /// Counts one waiting close for as long as it lives.
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        // Owed from here on, whether or not this wait gets the lock.
        self.libs.owed.store(true, Ordering::SeqCst);
        self.libs.closing.fetch_add(1, Ordering::SeqCst);
        let _waiting = Waiting(&self.libs.closing);
        // A limit too large for the clock is no limit.
        let deadline = Instant::now().checked_add(limit);
        loop {
            match self.libs.try_lock() {
                Ok(libs) => return Some(libs),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            let pause = match deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    left.min(RETRY)
                }
                None => RETRY,
            };
            std::thread::sleep(pause);
        }
    }

    /// Closes the libraries this backend shares with the others of its
    /// discovery, waiting at most `limit` for a call in flight. False when
    /// that call did not end in time: the close is then made by the next
    /// call that has the lock.
    pub(super) fn close_libraries_within(&self, limit: Duration) -> bool {
        match self.lock_within(limit) {
            Some(mut libs) => {
                libs.close();
                true
            }
            None => false,
        }
    }

    /// True once the libraries this backend shares have been closed.
    pub(super) fn is_closed(&self) -> bool {
        self.lock().is_closed()
    }

    /// Refuses a write of a closed backend, before anything is done.
    pub(super) fn refuse_write_if_closed(&self) -> Result<(), GpuError> {
        if self.is_closed() {
            Err(write_refused())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;

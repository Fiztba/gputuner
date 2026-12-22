//! Closing an engine's hardware: [`Engine::close_hardware`], for the moment
//! Windows is about to stop a display adapter (`docs/ARCHITECTURE.md`, "The
//! adapter goes away and comes back").
//!
//! Every backend is asked to close ([`GpuBackend::close_within`]), each with
//! what is left of the limit, and the engine is marked closed whatever they
//! answer. A closed engine stays closed: discovery brings the next one.
//!
//! **A closed engine does nothing to hardware and decides nothing from
//! it.** Its sampler takes no samples. The watch of applied values, the
//! hold, the override's tick and the safeguard's samples return at once,
//! so that a hold that cannot be written while the adapter restarts counts
//! no failure and a read that fails is not taken for values that dropped.
//! Every call that would write is refused with [`ADAPTER_RESTARTING`]. The
//! power reading ([`Engine::power`]) and the compatibility report
//! ([`Engine::report`]) ask no backend and say [`ADAPTER_RESTARTING_READ`]
//! instead; the other reads answer what the closed backends answer.
//!
//! A close that did not get every backend closed in time is not the end:
//! [`Engine::every_backend_closed`] says so, and closing again asks those
//! that did not close. One close runs at a time, and a close waits for one
//! under way only within its own limit.
//!
//! The closing is reachable without the engine itself ([`EngineCloser`]),
//! so that an engine a discovery has just built, and that nobody has taken
//! into use yet, can be closed as well.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
use std::time::{Duration, Instant};

use gt_core::{GpuBackend, GpuError, GpuId};

use super::Engine;
use crate::discovery::Guarded;

/// What a request that would write is answered while the engine is closed.
pub const ADAPTER_RESTARTING: &str = "the graphics adapter is restarting, so nothing was \
    changed; try again in a moment";

/// What a fresh read of the hardware is answered while the engine is
/// closed: no backend is asked.
pub const ADAPTER_RESTARTING_READ: &str = "the graphics adapter is restarting, so the hardware \
    is not read until it is back; try again in a moment";

/// The error of a fresh read of the hardware on a closed engine.
pub(super) fn restarting_read() -> GpuError {
    GpuError::other(ADAPTER_RESTARTING_READ)
}

/// How long a close that waits for another close of the same engine
/// sleeps between two tries.
const ONE_RETRY: Duration = Duration::from_millis(2);

/// What one call of [`Engine::close_hardware`] came to, for the log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloseReport {
    /// The GPUs whose backend is closed: no call of it reaches a vendor
    /// library or the driver any more. With their backend's short name.
    pub closed: Vec<(GpuId, String)>,
    /// The GPUs whose backend did not close in time: a call of it that was
    /// in flight did not end within the limit. With their backend's short
    /// name.
    pub not_in_time: Vec<(GpuId, String)>,
    /// True when every backend had already closed before this call: the
    /// engine was closed already, and nothing was asked of a backend.
    pub already: bool,
    /// True when another close of the same engine was under way and did
    /// not end within the limit: nothing was asked of a backend, and those
    /// in `not_in_time` are asked by the next close.
    pub behind_another: bool,
    /// How long this call took.
    pub took: Duration,
}

impl CloseReport {
    /// Whether every backend is closed.
    pub fn complete(&self) -> bool {
        self.not_in_time.is_empty()
    }

    /// The report as the end of a sentence for the log: which backends
    /// closed, which did not in time, and how long it took. Pure.
    pub fn summary(&self) -> String {
        let named = |list: &[(GpuId, String)]| {
            let each: Vec<String> =
                list.iter().map(|(gpu, backend)| format!("{gpu} ({backend})")).collect();
            each.join(", ")
        };
        let took = format!("{} ms", self.took.as_millis());
        if self.already {
            return format!("the engine was closed already; nothing was asked of a backend ({took})");
        }
        let mut parts = Vec::new();
        match self.closed.len() {
            0 if self.not_in_time.is_empty() => parts.push("the engine has no GPU".to_owned()),
            0 => {}
            _ => parts.push(format!("closed: {}", named(&self.closed))),
        }
        if !self.not_in_time.is_empty() {
            let why = if self.behind_another {
                "another close of this engine was under way and did not end"
            } else {
                "a call in flight did not end"
            };
            parts.push(format!("did not close in time ({why}): {}", named(&self.not_in_time)));
        }
        format!("{}; it took {took}", parts.join("; "))
    }
}

/// One backend of the engine, as the closing sees it.
struct Closable {
    gpu: GpuId,
    name: String,
    /// Weak, so that a closer kept somewhere does not keep the backend,
    /// and its vendor libraries, alive after the engine has gone. A backend
    /// that is gone has nothing left to close.
    backend: Weak<Guarded>,
    /// Set once this backend has answered that it is closed.
    closed: AtomicBool,
}

/// What the engine and its closers share.
pub(super) struct Closing {
    /// Set at the first close, before any backend is asked, and never
    /// cleared. The sampler reads the same flag.
    flag: Arc<AtomicBool>,
    backends: Vec<Closable>,
    /// One close at a time.
    one: Mutex<()>,
    /// Raised at the first close: the count of adapter restarts the fan
    /// loop shares with every engine of the same tuning state, so that a fan
    /// setting found gone after one may be applied again (brief P61-B).
    restarts: Arc<AtomicU64>,
}

impl Closing {
    /// The closing of these backends, with the sampler's flag and the count
    /// of restarts the first close raises.
    pub(super) fn new(
        flag: Arc<AtomicBool>,
        restarts: Arc<AtomicU64>,
        backends: impl IntoIterator<Item = (GpuId, String, Arc<Guarded>)>,
    ) -> Self {
        let backends = backends
            .into_iter()
            .map(|(gpu, name, backend)| Closable {
                gpu,
                name,
                backend: Arc::downgrade(&backend),
                closed: AtomicBool::new(false),
            })
            .collect();
        Self { flag, backends, one: Mutex::new(()), restarts }
    }

    fn is_closed(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Whether a close was asked for and every backend has answered that it
    /// closed (a backend that is gone has nothing left to close).
    fn every_backend_closed(&self) -> bool {
        self.is_closed()
            && self.backends.iter().all(|one| {
                one.closed.load(Ordering::SeqCst) || one.backend.strong_count() == 0
            })
    }

    /// The lock that lets one close run at a time, waited for at most until
    /// `deadline`. `None` when another close held it all that time.
    fn one_within(&self, deadline: Option<Instant>) -> Option<MutexGuard<'_, ()>> {
        loop {
            match self.one.try_lock() {
                Ok(one) => return Some(one),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            let pause = match deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    left.min(ONE_RETRY)
                }
                None => ONE_RETRY,
            };
            std::thread::sleep(pause);
        }
    }

    /// Marks the engine closed, then asks every backend that has not closed
    /// yet to close, each with what is left of `limit`. Another close that
    /// is under way is waited for within the same limit; when it does not
    /// end in time, every backend that has not closed yet is reported as
    /// not in time, unasked, and is asked again by the next close.
    fn close_within(&self, limit: Duration) -> CloseReport {
        let begun = Instant::now();
        // From here on the sampler and every tick return at once.
        let was_closed = self.flag.swap(true, Ordering::SeqCst);
        if !was_closed {
            self.restarts.fetch_add(1, Ordering::SeqCst);
        }
        let Some(_one) = self.one_within(begun.checked_add(limit)) else {
            let mut report = CloseReport { behind_another: true, ..CloseReport::default() };
            for one in &self.backends {
                let entry = (one.gpu.clone(), one.name.clone());
                match one.closed.load(Ordering::SeqCst) {
                    true => report.closed.push(entry),
                    false => report.not_in_time.push(entry),
                }
            }
            report.took = begun.elapsed();
            return report;
        };
        let mut report = CloseReport::default();
        let mut asked = false;
        for one in &self.backends {
            let entry = (one.gpu.clone(), one.name.clone());
            if one.closed.load(Ordering::SeqCst) {
                report.closed.push(entry);
                continue;
            }
            asked = true;
            let left = limit.saturating_sub(begun.elapsed());
            let closed = one.backend.upgrade().is_none_or(|backend| {
                let backend: &dyn GpuBackend = backend.as_ref();
                backend.close_within(left)
            });
            if closed {
                one.closed.store(true, Ordering::SeqCst);
                report.closed.push(entry);
            } else {
                report.not_in_time.push(entry);
            }
        }
        report.already = was_closed && !asked;
        report.took = begun.elapsed();
        report
    }
}

/// Closes an engine's hardware from anywhere, without holding the engine:
/// [`Engine::closer`]. Cheap to clone.
#[derive(Clone)]
pub struct EngineCloser {
    closing: Arc<Closing>,
}

impl EngineCloser {
    /// As [`Engine::close_hardware`].
    pub fn close_within(&self, limit: Duration) -> CloseReport {
        self.closing.close_within(limit)
    }

    /// As [`Engine::is_closed`].
    pub fn is_closed(&self) -> bool {
        self.closing.is_closed()
    }

    /// As [`Engine::every_backend_closed`].
    pub fn every_backend_closed(&self) -> bool {
        self.closing.every_backend_closed()
    }

    /// Whether this closes `engine`.
    pub fn closes(&self, engine: &Engine) -> bool {
        Arc::ptr_eq(&self.closing, &engine.closing)
    }
}

impl Engine {
    /// Stops using the hardware, for good: Windows is about to stop a
    /// display adapter. The engine is marked closed first, whatever the
    /// backends answer; then every backend is asked to close
    /// ([`GpuBackend::close_within`]), each with what is left of `limit`.
    /// The answer says which closed and which did not in time, for the log.
    ///
    /// Closing again is harmless: a backend that closed is not asked again,
    /// one that did not close in time is asked once more. A close of the
    /// same engine under way on another thread is waited for within
    /// `limit`; when it does not end in time this asks nothing and reports
    /// every backend not closed yet as not in time (`behind_another`).
    ///
    /// From then on the engine does nothing to hardware and decides nothing
    /// from it (see the module documentation), its shutdown writes nothing,
    /// and the journals stay as they are, for the recovery on the next
    /// engine.
    pub fn close_hardware(&self, limit: Duration) -> CloseReport {
        self.closing.close_within(limit)
    }

    /// The GPUs whose backend read them before and has read nothing for ten
    /// seconds, though it may ask them: its vendor library has to be opened
    /// anew, as after a reset of the graphics driver. From memory. None once
    /// the hardware is closed.
    pub fn lost_touch(&self) -> Vec<GpuId> {
        if self.is_closed() {
            return Vec::new();
        }
        self.sampler.lost_touch()
    }

    /// Closes the hardware ([`Engine::close_hardware`]) so that a discovery
    /// can open it anew, though no adapter goes away. `None`, and nothing is
    /// done, while an operation is under way: unlike a restart of the
    /// adapter this can wait.
    pub fn close_to_open_anew(&self, limit: Duration) -> Option<CloseReport> {
        let _op = self.tuning.try_begin()?;
        Some(self.close_hardware(limit))
    }

    /// What a shutdown of Windows settles in the tuning journal while the
    /// engine has closed its hardware: to be called by the service's stop
    /// **at a shutdown of Windows only**, while this engine is closed
    /// (`settle_while_closed` in the service), after the start-up apply's
    /// record is settled and before the end of the stop writes what is
    /// behind. Returns the lines for the log.
    ///
    /// An open engine puts a limit above its control's factory maximum back
    /// at a shutdown and closes its entry; a closed one can write nothing.
    /// But the values do not outlive the shutdown: the adapter's restart and
    /// the end of this run of Windows both leave the driver's default. So
    /// the entry of every such limit this run applied is closed all the
    /// same, with a `dropped` incident that says nothing was put back, and a
    /// profile that was on trial there is untested again, as after a
    /// put-back; a kept one stays kept, with its start mark. Without this
    /// the next start took the entry for a crash and set the profile aside
    /// (until 2026-12-02). Values at or below the factory maximum are left
    /// in the journal, as an open engine leaves them at a shutdown. Writes
    /// files only, never hardware.
    ///
    /// Not at a stop of the service alone: the adapter that restarts may be
    /// another GPU's, and the values may still be in force when the service
    /// is gone; the entry then stays for the next start's recovery, which
    /// reads the hardware. On an open engine it does nothing: the stop puts
    /// back.
    pub fn settle_tuning_at_shutdown_while_closed(&self) -> Vec<String> {
        if !self.is_closed() {
            return Vec::new();
        }
        self.tuning.drop_raised_at_shutdown(&self.tuning_home())
    }

    /// Whether [`Engine::close_hardware`] has been called. Not whether it
    /// closed everything: see [`Engine::every_backend_closed`].
    pub fn is_closed(&self) -> bool {
        self.closing.is_closed()
    }

    /// Whether [`Engine::close_hardware`] has been called and every backend
    /// has answered that it closed. False while one did not close in time,
    /// or while another handler's close of it is still under way: closing
    /// again then has something to do.
    pub fn every_backend_closed(&self) -> bool {
        self.closing.every_backend_closed()
    }

    /// The way to close this engine's hardware from another thread, without
    /// holding the engine.
    pub fn closer(&self) -> EngineCloser {
        EngineCloser { closing: Arc::clone(&self.closing) }
    }
}

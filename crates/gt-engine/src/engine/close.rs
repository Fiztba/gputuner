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
//! Every call that would write is refused with [`ADAPTER_RESTARTING`]; a
//! read answers what the closed backends answer.
//!
//! The closing is reachable without the engine itself ([`EngineCloser`]),
//! so that an engine a discovery has just built, and that nobody has taken
//! into use yet, can be closed as well.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use gt_core::{GpuBackend, GpuId};

use super::Engine;
use crate::discovery::Guarded;

/// What a request that would write is answered while the engine is closed.
pub const ADAPTER_RESTARTING: &str = "the graphics adapter is restarting, so nothing was \
    changed; try again in a moment";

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
            parts.push(format!(
                "did not close in time (a call in flight did not end): {}",
                named(&self.not_in_time)
            ));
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
}

impl Closing {
    /// The closing of these backends, with the sampler's flag.
    pub(super) fn new(
        flag: Arc<AtomicBool>,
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
        Self { flag, backends, one: Mutex::new(()) }
    }

    fn is_closed(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Marks the engine closed, then asks every backend that has not closed
    /// yet to close, each with what is left of `limit`.
    fn close_within(&self, limit: Duration) -> CloseReport {
        let begun = Instant::now();
        // From here on the sampler and every tick return at once.
        let was_closed = self.flag.swap(true, Ordering::SeqCst);
        let _one = self.one.lock().unwrap_or_else(PoisonError::into_inner);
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
    /// one that did not close in time is asked once more.
    ///
    /// From then on the engine does nothing to hardware and decides nothing
    /// from it (see the module documentation), its shutdown writes nothing,
    /// and the journals stay as they are, for the recovery on the next
    /// engine.
    pub fn close_hardware(&self, limit: Duration) -> CloseReport {
        self.closing.close_within(limit)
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

    /// Whether [`Engine::close_hardware`] has been called.
    pub fn is_closed(&self) -> bool {
        self.closing.is_closed()
    }

    /// The way to close this engine's hardware from another thread, without
    /// holding the engine.
    pub fn closer(&self) -> EngineCloser {
        EngineCloser { closing: Arc::clone(&self.closing) }
    }
}

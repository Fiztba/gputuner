//! One hardware discovery, on a helper thread with a time limit: the
//! engine is started, made known to the watch over display adapters, held
//! after an arrival until the platform controller has settled, read for its
//! quality, and, when it is wanted, given the recovery and (on the first
//! engine of a run) the start-up apply. See the module documentation of
//! [`super`].

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::at_start::{Found, FoundEngine};
use super::power::power_lines;
use super::{is_better, quality_of, recover_tuning, start_up_apply, Quality, Running, Supervisor};
use crate::exit::ServiceExit;
use crate::log;
use crate::stop::Stop;

impl Supervisor {
    /// Runs one discovery on a helper thread and waits for it at most the
    /// discovery limit. `current` is what the discovery of the engine in
    /// use came to; `None` makes this the first discovery of the run.
    /// `Ok(Some(_))` is the new engine. `Ok(None)` means a repeated
    /// discovery failed in a way that leaves the engine in use untouched.
    /// `Err(())` means the supervisor must return: the service is stopping,
    /// or was just told to.
    ///
    /// `arrived` is when a display adapter's interface arrived, for a
    /// discovery it woke: once the engine has started, nothing is read from
    /// it for its quality, and nothing decided on it, before
    /// [`Timing::settle_after_arrival`] after that moment.
    pub(super) fn discover(
        &self,
        current: Option<Quality>,
        arrived: Option<Instant>,
    ) -> Result<Option<Found>, ()> {
        let first = current.is_none();
        let what =
            if first { "the first hardware discovery" } else { "a repeated hardware discovery" };
        let (sender, receiver) = mpsc::channel();
        // 0 while the engine starts, 1 while its report is read, 2 while
        // the journal of a previous run is sorted out, 3 while the profile
        // marked "apply at start" is applied.
        let phase = Arc::new(AtomicU8::new(0));
        self.discovering.store(true, Ordering::SeqCst);
        let helper = {
            let running = Running(Arc::clone(&self.discovering));
            let (start, phase) = (Arc::clone(&self.start), Arc::clone(&phase));
            let (slot, stop) = (Arc::clone(&self.slot), Arc::clone(&self.stop));
            let adapters = Arc::clone(&self.adapters);
            let stop_limit = self.timing.engine_stop;
            let settled = arrived.map(|at| at + self.timing.settle_after_arrival);
            let poll = self.timing.poll;
            move || {
                let _running = running;
                // From the moment its libraries are open, the engine is
                // known to the watch's handler, which closes it when an
                // adapter is about to be stopped.
                let starting = adapters.begin_start();
                // The engine knows whether Windows runs in Safe Mode, where
                // the cap on the processor's frequency is not offered.
                let in_safe_mode = slot.in_safe_mode();
                let started = start().map(|mut engine| {
                    engine.set_safe_mode(in_safe_mode);
                    engine
                });
                if let Some(line) = starting.end(started.as_ref().ok()) {
                    log::line(&line);
                }
                let found = started.map(|engine| {
                    if let Some(settled) = settled {
                        wait_until(settled, poll, &stop);
                    }
                    phase.store(1, Ordering::SeqCst);
                    let quality = quality_of(&engine);
                    // Only an engine that is taken into use is worked with:
                    // the first, or one that is better than the one in use.
                    let wanted = current.is_none_or(|current| is_better(&current, &quality));
                    // Once per discovery, here so that the discovery limit
                    // covers it, and before anything is put back or applied:
                    // what discovery found.
                    let power = if wanted { power_lines(&engine) } else { Vec::new() };
                    // Here rather than after the engine is in use: on the
                    // first engine no client can apply anything before the
                    // old journal is sorted out, and a driver call that
                    // hangs is caught by the discovery limit.
                    let recovery = if wanted {
                        phase.store(2, Ordering::SeqCst);
                        // What the watch has seen of a restart this app
                        // asked for goes into its record before this engine
                        // decides about the override (brief P46-F, 1).
                        let mut lines = adapters.record_restarts(&engine);
                        lines.extend(recover_tuning(&engine, &slot, &stop));
                        lines
                    } else {
                        Vec::new()
                    };
                    // Once per run of the service, on its first engine.
                    let (engine, start_up) = if first {
                        phase.store(3, Ordering::SeqCst);
                        start_up_apply(engine, &slot, &stop)
                    } else {
                        (FoundEngine::Fresh(engine), Vec::new())
                    };
                    Found { engine, quality, power, recovery, start_up }
                });
                if let Err(mpsc::SendError(Ok(unwanted))) = sender.send(found) {
                    // Nobody waits for this engine any more.
                    unwanted.let_go(stop_limit);
                }
            }
        };
        if let Err(error) = thread::Builder::new().name("gt-discovery".into()).spawn(helper) {
            // The closure, and with it the flag's guard, was dropped.
            let reason = format!("the thread for {what} could not be started: {error}");
            return self.failed(first, ServiceExit::EngineNotStarted, reason);
        }
        // The limit is counted in waits, not read from a clock: a laptop
        // that goes to sleep in the middle of a discovery wakes up to a
        // clock that has moved on by hours and to a discovery that could
        // not do anything meanwhile.
        let mut waited = Duration::ZERO;
        loop {
            match receiver.recv_timeout(self.timing.poll) {
                Ok(Ok(found)) => return Ok(Some(found)),
                Ok(Err(error)) => {
                    let reason = format!("{what} could not start the engine: {error}");
                    return self.failed(first, ServiceExit::EngineNotStarted, reason);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let reason = format!("{what} ended in a panic, which is logged above");
                    return self.failed(first, ServiceExit::Panic, reason);
                }
                Err(RecvTimeoutError::Timeout) if self.stop.is_set() => {
                    // It may have finished this very moment.
                    if let Ok(Ok(late)) = receiver.try_recv() {
                        late.let_go(self.timing.engine_stop);
                    }
                    return Err(());
                }
                Err(RecvTimeoutError::Timeout) => waited = waited.saturating_add(self.timing.poll),
            }
            if waited >= self.timing.discovery_limit {
                let doing = match phase.load(Ordering::SeqCst) {
                    0 => "finding the GPUs and building their baselines",
                    1 => "reading the capabilities and the power of the GPUs it found",
                    2 => "sorting out what a previous run left applied",
                    _ => "applying the profile that is marked to be applied at start",
                };
                self.stop.fail_and_abandon(
                    ServiceExit::DiscoveryTimedOut,
                    format!(
                        "{what} did not finish within {} s; it was {doing}. A thread stuck in \
                         a driver call cannot be cancelled, so the process ends",
                        self.timing.discovery_limit.as_secs_f64()
                    ),
                );
                return Err(());
            }
        }
    }

    /// A discovery that failed without leaving a thread stuck. Without an
    /// engine in use the service cannot do its job and stops with `exit`;
    /// with one, the failure is logged and the engine in use stays.
    fn failed(&self, first: bool, exit: ServiceExit, reason: String) -> Result<Option<Found>, ()> {
        if first {
            self.stop.fail(exit, reason);
            return Err(());
        }
        log::line(&format!("{reason}; the engine in use stays"));
        Ok(None)
    }
}

/// Waits until `until`, looking at the stop flag every `poll`: the wait of
/// a discovery after a display adapter arrived.
fn wait_until(until: Instant, poll: Duration, stop: &Stop) {
    while !stop.is_set() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        thread::sleep(left.min(poll));
    }
}

//! Hardware discovery in the background.
//!
//! The service reports "running" once it owns its pipe, without touching
//! any hardware. Discovery then runs here, on a helper thread with a time
//! limit, and its result (an engine) is put into the [`EngineSlot`]. While
//! the result is degraded, discovery is repeated on a slowing schedule, and
//! a better result replaces the engine in use. Between discoveries the
//! supervisor lets the engine complete and store baselines it held back.
//!
//! Once per run of the service, on its first engine and before any client
//! can reach it, the journal a previous run left behind is sorted out
//! ([`recover_tuning`]): values that were left applied with nobody watching
//! them are put back, which is the only write to hardware made here.
//!
//! A thread stuck in a vendor call cannot be cancelled. So nothing here
//! waits without a limit, and when a limit passes the service is told to
//! end its process ([`Stop::fail_and_abandon`]).

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_engine::Engine;

use crate::exit::ServiceExit;
use crate::log;
use crate::pipe_server::Sessions;
use crate::slot::EngineSlot;
use crate::stop::Stop;
use crate::watchdog::STALL_FLOOR;

/// How long one hardware discovery may take.
pub const DISCOVERY_LIMIT: Duration = Duration::from_secs(60);
/// How long an engine gets to stop its sampler.
pub const ENGINE_STOP_LIMIT: Duration = Duration::from_secs(5);
/// How often held-back baselines are looked at again while nothing else
/// happens. The engine itself builds one again at most every 30 s.
const REFRESH_EVERY: Duration = Duration::from_secs(30);
/// The waits before the first three repeats of a degraded discovery.
const RETRY_DELAYS: [Duration; 3] =
    [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(60)];
/// The wait before every later repeat.
const RETRY_LATER: Duration = Duration::from_secs(300);
/// The item name under which the engine's report notes that a GPU runs on
/// the generic backend because its vendor backend did not start.
const VENDOR_BACKEND_ITEM: &str = "vendor_backend";

/// How long to wait before discovery is repeated, when `repeats_done`
/// repeats have already been made: 5 s, 15 s, 60 s, then 5 minutes every
/// time. Pure.
pub fn retry_delay(repeats_done: u32) -> Duration {
    RETRY_DELAYS.get(repeats_done as usize).copied().unwrap_or(RETRY_LATER)
}

/// What a discovery came to, as far as comparing two of them needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    /// The engine says discovery should be repeated.
    pub degraded: bool,
    /// How many GPUs were found.
    pub gpus: usize,
    /// How many of them run on the generic backend because their vendor
    /// backend did not start.
    pub fallbacks: usize,
}

impl Quality {
    /// The GPUs that did not have to fall back.
    fn whole(&self) -> usize {
        self.gpus.saturating_sub(self.fallbacks)
    }

    fn summary(&self) -> String {
        let gpus = match self.gpus {
            1 => "1 GPU".to_string(),
            count => format!("{count} GPUs"),
        };
        let fallbacks = match self.fallbacks {
            0 => String::new(),
            count => format!(", {count} on the generic backend as a fallback"),
        };
        let state = if self.degraded { "degraded" } else { "complete" };
        format!("{gpus}{fallbacks}, {state}")
    }
}

/// Whether the result `new` of a repeated discovery should replace the
/// engine in use, whose discovery came to `current`. Pure.
///
/// A result that is not degraded replaces a degraded one. Between two
/// degraded results the new one wins only when it is better in one respect
/// and worse in none: it found at least as many GPUs, at least as many of
/// them without a fallback, and more of one or the other. Equal results
/// never replace, so clients are not disconnected for nothing.
pub fn is_better(current: &Quality, new: &Quality) -> bool {
    if !new.degraded {
        return current.degraded;
    }
    if !current.degraded {
        return false;
    }
    new.gpus >= current.gpus
        && new.whole() >= current.whole()
        && (new.gpus > current.gpus || new.whole() > current.whole())
}

/// Reads what `engine`'s discovery came to. It asks the backends (through
/// the engine's report), so it can take as long as a vendor call: it runs
/// on the discovery thread, inside the discovery limit.
pub fn quality_of(engine: &Engine) -> Quality {
    let report = engine.report(env!("CARGO_PKG_VERSION"));
    let fell_back =
        |gpu: &gt_core::GpuReport| gpu.errors.iter().any(|e| e.item == VENDOR_BACKEND_ITEM);
    Quality {
        degraded: engine.degraded().is_some(),
        gpus: engine.system().gpus.len(),
        fallbacks: report.gpus.iter().filter(|gpu| fell_back(gpu)).count(),
    }
}

/// Starts an engine: discovery, baselines, sampler. The service uses
/// `Engine::start`; tests put their own in its place.
pub type StartEngine = dyn Fn() -> io::Result<Engine> + Send + Sync;

/// The limits and paces of the supervisor and of the watches over the
/// sampler and over what is applied. [`Timing::default`] is the contract;
/// tests shorten them.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long one discovery may take, not counting time the machine was
    /// asleep.
    pub discovery_limit: Duration,
    /// The wait before the next repeat, given how many were made.
    pub retry: fn(u32) -> Duration,
    /// How long an engine gets to stop its sampler and close its backends.
    pub engine_stop: Duration,
    /// How often held-back baselines are looked at again.
    pub refresh_every: Duration,
    /// How often waits wake up to look at the stop flag.
    pub poll: Duration,
    /// The shortest time without a completed sampling pass that counts as
    /// a stalled sampler (see [`crate::watchdog::stall_limit`]).
    pub stall_floor: Duration,
    /// How often what is applied is read back (see [`crate::applied`]).
    pub applied_check_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            discovery_limit: DISCOVERY_LIMIT,
            retry: retry_delay,
            engine_stop: ENGINE_STOP_LIMIT,
            refresh_every: REFRESH_EVERY,
            poll: Duration::from_millis(200),
            stall_floor: STALL_FLOOR,
            applied_check_every: crate::applied::CHECK_EVERY,
        }
    }
}

/// An engine fresh from discovery.
struct Found {
    engine: Engine,
    quality: Quality,
    /// What sorting out the journal of a previous run came to, as lines for
    /// the log. Empty for every engine but the first of this run.
    recovery: Vec<String>,
}

/// What the log says when the journal of a previous run is not looked at
/// because the service is already stopping.
const RECOVERY_LEFT_FOR_LATER: &str = "tuning recovery: the service is stopping, so what a \
    previous run left in the journal is looked at when the service starts next";

/// Sorts out what a previous run of the service left in the tuning journal,
/// on the first engine of this run, and returns the lines for the log.
/// Decided by the engine from what the hardware holds; values that are
/// still applied are put back, **which writes to hardware**.
///
/// It passes through the gate for changes to hardware, like every other
/// write. Once the service is stopping nothing is recovered, so that a
/// Windows shutdown writes nothing; the journal keeps its entries for the
/// next start.
pub fn recover_tuning(engine: &Engine, slot: &EngineSlot, stop: &Stop) -> Vec<String> {
    if stop.is_set() {
        return vec![RECOVERY_LEFT_FOR_LATER.to_owned()];
    }
    slot.tune(|| engine.recover_tuning_at_start())
        .unwrap_or_else(|| vec![RECOVERY_LEFT_FOR_LATER.to_owned()])
}

/// Clears the "a discovery is running" flag when the discovery thread ends,
/// however it ends.
struct Running(Arc<AtomicBool>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// What the supervisor remembers between discoveries.
#[derive(Default)]
struct Notes {
    /// What the discovery of the engine in use came to.
    current: Option<Quality>,
    /// The lines last logged about the engine in use, so that only what
    /// changed is logged again.
    logged: Vec<String>,
    /// The last "nothing better was found" line, logged once per wording.
    unchanged: Option<String>,
}

/// The lines the log gets about an engine: what discovery found, where each
/// baseline stands, what went wrong with the stores and the settings, and
/// whether discovery will be repeated.
fn discovery_report(engine: &Engine) -> Vec<String> {
    let mut lines: Vec<String> =
        engine.discovery_lines().into_iter().map(|line| format!("discovery: {line}")).collect();
    lines.extend(engine.settings_failures().iter().map(|f| format!("machine settings: {f}")));
    if let Some(reason) = engine.degraded() {
        lines.push(format!("discovery will be repeated: {reason}"));
    }
    lines
}

impl Notes {
    /// Logs every line about `engine` that was not logged the last time.
    fn log_changes(&mut self, engine: &Engine) {
        let lines = discovery_report(engine);
        for line in lines.iter().filter(|line| !self.logged.contains(line)) {
            log::line(line);
        }
        self.logged = lines;
    }
}

/// Runs discovery in the background and keeps the engine slot filled.
pub struct Supervisor {
    /// Where the engine in use is put.
    pub slot: Arc<EngineSlot>,
    /// The service's stop state.
    pub stop: Arc<Stop>,
    /// The client sessions, told to leave when the engine is replaced.
    pub sessions: Arc<Sessions>,
    /// Starts an engine.
    pub start: Arc<StartEngine>,
    /// The limits in force.
    pub timing: Timing,
    /// Set while a discovery runs on its helper thread. Still set after the
    /// supervisor has returned means that thread was left behind.
    pub discovering: Arc<AtomicBool>,
}

impl Supervisor {
    /// Starts the supervisor on its own thread. It ends when the service is
    /// told to stop.
    pub fn spawn(self) -> io::Result<JoinHandle<()>> {
        thread::Builder::new().name("gt-supervisor".into()).spawn(move || self.run())
    }

    fn run(self) {
        let mut notes = Notes::default();
        let mut repeats = 0u32;
        loop {
            if self.stop.is_set() {
                return;
            }
            match self.discover(notes.current.is_none()) {
                Ok(Some(found)) => self.adopt(found, &mut notes),
                Ok(None) => {}
                Err(()) => return,
            }
            // While the result is degraded, try again later; otherwise only
            // the baselines are looked after from here on.
            let degraded = notes.current.is_none_or(|quality| quality.degraded);
            let wait = degraded.then(|| (self.timing.retry)(repeats));
            if !self.idle(wait, &mut notes) {
                return;
            }
            repeats = repeats.saturating_add(1);
        }
    }

    /// Runs one discovery on a helper thread and waits for it at most the
    /// discovery limit. `Ok(Some(_))` is the new engine. `Ok(None)` means a
    /// repeated discovery failed in a way that leaves the engine in use
    /// untouched. `Err(())` means the supervisor must return: the service
    /// is stopping, or was just told to.
    fn discover(&self, first: bool) -> Result<Option<Found>, ()> {
        let what =
            if first { "the first hardware discovery" } else { "a repeated hardware discovery" };
        let (sender, receiver) = mpsc::channel();
        // 0 while the engine starts, 1 while its report is read, 2 while
        // the journal of a previous run is sorted out.
        let phase = Arc::new(AtomicU8::new(0));
        self.discovering.store(true, Ordering::SeqCst);
        let helper = {
            let running = Running(Arc::clone(&self.discovering));
            let (start, phase) = (Arc::clone(&self.start), Arc::clone(&phase));
            let (slot, stop) = (Arc::clone(&self.slot), Arc::clone(&self.stop));
            let stop_limit = self.timing.engine_stop;
            move || {
                let _running = running;
                let found = start().map(|engine| {
                    phase.store(1, Ordering::SeqCst);
                    let quality = quality_of(&engine);
                    // Once per run, on the first engine, and here rather
                    // than after the engine is in use: no client can apply
                    // anything before the old journal is sorted out, and a
                    // driver call that hangs is caught by the discovery
                    // limit.
                    let recovery = if first {
                        phase.store(2, Ordering::SeqCst);
                        recover_tuning(&engine, &slot, &stop)
                    } else {
                        Vec::new()
                    };
                    Found { engine, quality, recovery }
                });
                if let Err(mpsc::SendError(Ok(unwanted))) = sender.send(found) {
                    // Nobody waits for this engine any more.
                    let _ = unwanted.engine.shutdown_within(stop_limit);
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
                        let _ = late.engine.shutdown_within(self.timing.engine_stop);
                    }
                    return Err(());
                }
                Err(RecvTimeoutError::Timeout) => waited = waited.saturating_add(self.timing.poll),
            }
            if waited >= self.timing.discovery_limit {
                let doing = match phase.load(Ordering::SeqCst) {
                    0 => "finding the GPUs and building their baselines",
                    1 => "reading the capabilities of the GPUs it found",
                    _ => "sorting out what a previous run left applied",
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

    /// Takes the engine of a finished discovery into use, or drops it when
    /// it is no better than the one in use.
    fn adopt(&self, found: Found, notes: &mut Notes) {
        let Found { engine, quality, recovery } = found;
        match notes.current {
            None => {
                let (engine, _) = self.slot.install(engine);
                log::line(&format!("hardware discovery finished: {}", quality.summary()));
                notes.log_changes(&engine);
                // What the journal of a previous run came to.
                for line in &recovery {
                    log::line(line);
                }
                notes.current = Some(quality);
            }
            Some(current) if is_better(&current, &quality) => {
                let (engine, old) = self.slot.install(engine);
                // Clients reconnect and read the system again.
                self.sessions.disconnect_all();
                log::line(&format!(
                    "a repeated hardware discovery found more than the one before ({}; before: \
                     {}): the engine was replaced and the connected clients were disconnected, \
                     so that they read the system again",
                    quality.summary(),
                    current.summary()
                ));
                notes.logged.clear();
                notes.unchanged = None;
                notes.log_changes(&engine);
                notes.current = Some(quality);
                if let Some(old) = old {
                    self.retire(&old, "the engine that was replaced");
                }
            }
            Some(_) => {
                let line = format!(
                    "a repeated hardware discovery found nothing better ({}: {}); the engine in \
                     use stays",
                    quality.summary(),
                    engine.degraded().unwrap_or_default()
                );
                if notes.unchanged.as_deref() != Some(line.as_str()) {
                    log::line(&line);
                    notes.unchanged = Some(line);
                }
                self.retire(&engine, "the engine of the repeated discovery");
            }
        }
    }

    /// Stops the sampler of an engine that is no longer wanted, within the
    /// limit. A sampler that does not stop is stuck in a driver call: the
    /// process then has to end.
    fn retire(&self, engine: &Engine, what: &str) {
        if !engine.shutdown_within(self.timing.engine_stop) {
            self.stop.fail_and_abandon(
                ServiceExit::SamplerStalled,
                format!(
                    "{what} did not stop its sampler within {} s",
                    self.timing.engine_stop.as_secs_f64()
                ),
            );
        }
    }

    /// Waits `wait` (without end when `None`) for the next discovery, and
    /// meanwhile lets the engine complete and store baselines that were held
    /// back, logging what changed. Returns false when the service stops.
    ///
    /// Refreshing asks the backends and can block as long as a driver call:
    /// that is why it happens here and not on the thread that watches the
    /// sampler.
    fn idle(&self, wait: Option<Duration>, notes: &mut Notes) -> bool {
        let until = wait.map(|wait| Instant::now() + wait);
        let mut refresh_at = Instant::now() + self.timing.refresh_every;
        loop {
            if self.stop.is_set() {
                return false;
            }
            let now = Instant::now();
            if until.is_some_and(|until| now >= until) {
                return true;
            }
            if now >= refresh_at {
                if let Some(engine) = self.slot.get() {
                    engine.refresh_baselines();
                    notes.log_changes(&engine);
                }
                refresh_at = Instant::now() + self.timing.refresh_every;
            }
            thread::sleep(self.timing.poll);
        }
    }
}

#[cfg(test)]
mod tests;

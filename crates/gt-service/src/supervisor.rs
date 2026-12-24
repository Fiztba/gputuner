//! Hardware discovery in the background.
//!
//! The service reports "running" once it owns its pipe, without touching
//! any hardware. Discovery then runs here, on a helper thread with a time
//! limit, and its result (an engine) is put into the [`EngineSlot`]. While
//! the result is degraded, discovery is repeated on a slowing schedule, and
//! a better result replaces the engine in use. Between discoveries the
//! supervisor lets the engine complete and store baselines it held back.
//!
//! On the first engine of a run, before any client can reach it, the
//! journal a previous run left behind is sorted out ([`recover_tuning`]):
//! values that were left applied with nobody watching them are put back.
//! The same is done again on every engine that replaces another, so that an
//! entry which a degraded discovery could not look at is settled by the
//! engine that can. Then, once per run and on the first engine only, the
//! profile marked "apply at start" is applied ([`start_up_apply`]). These
//! two are the only writes to hardware made here. Beside the recovery, on
//! every engine taken into use, the power-ceiling override's journals are
//! decided on, which may delete the app's own override values from the
//! registry. In Safe Mode none of these is made: the gate for changes to
//! hardware refuses them, and the engine is taken into use for reading only.
//!
//! While an engine is in use, a watch over its display adapters runs
//! ([`crate::adapters`]): it is started here when an engine is taken into
//! use, and replaced here when the next one is. When an adapter is about to
//! be stopped, the watch's handler closes the engine; when the adapter is
//! back (or was not stopped after all) it wakes the supervisor, which runs
//! discovery at once, and the engine that discovery brings replaces the
//! closed one. After an arrival, the new engine is held on the discovery's
//! thread until three seconds after it, before anything is read for the
//! quality report or decided on it (recovery, the override's decisions and
//! the hold): the platform controller needs that moment.
//!
//! A GPU can also stop being read without its adapter going away: after
//! Windows has reset the graphics driver, the vendor's library may answer
//! nothing any more to a process that had it open. When the engine has read
//! nothing of a GPU for ten seconds that it read before
//! ([`Engine::lost_touch`]), it is closed here and discovery runs at once,
//! as when an adapter came back; not again within [`OPEN_ANEW_PACE`].
//! The auto-tuner's search expects such resets: it asks for the same at once
//! and every time ([`Engine::search_wants_driver_anew`]), and while it runs a
//! step it is not done for any other reason.
//!
//! A thread stuck in a vendor call cannot be cancelled. So nothing here
//! waits without a limit, and when a limit passes the service is told to
//! end its process ([`Stop::fail_and_abandon`]).

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_engine::Engine;

use crate::adapters::{Adapters, RunningWatch, Woken};
use crate::exit::ServiceExit;
use crate::log;
use crate::pipe_server::Sessions;
use crate::slot::EngineSlot;
use crate::stop::Stop;
use crate::watchdog::STALL_FLOOR;

mod at_start;
mod discover;
mod power;
mod quality;
mod reload;

pub use at_start::recover_tuning;
use at_start::{start_up_apply, Found, FoundEngine};
pub use quality::{is_better, quality_of, Quality};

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
/// How many times discovery is repeated for a display adapter that is none
/// of the GPUs found, after a result that is not degraded: an adapter this
/// app cannot read is not looked for without end. An arrival begins anew.
const UNKNOWN_REPEATS: u32 = RETRY_DELAYS.len() as u32;
/// The wait before every later repeat.
const RETRY_LATER: Duration = Duration::from_secs(300);
/// How long to wait before discovery is repeated, when `repeats_done`
/// repeats have already been made: 5 s, 15 s, 60 s, then 5 minutes every
/// time. Pure.
pub fn retry_delay(repeats_done: u32) -> Duration {
    RETRY_DELAYS.get(repeats_done as usize).copied().unwrap_or(RETRY_LATER)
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
    /// How long after a start-up apply the engine is asked to record that
    /// the apply survived (see [`crate::applied::Survival`]).
    pub start_up_settle_after: Duration,
    /// How long into the first run of Windows under the power-ceiling
    /// override the check is made (see [`gt_engine::Engine::override_tick`]).
    pub override_check_after: Duration,
    /// How long discovery has from the start of the service before a
    /// decision about an override whose GPU is missing or degraded is made
    /// (see [`gt_engine::Engine::override_at_start`]).
    pub discovery_minute: Duration,
    /// How long the engine's backends get to close when Windows is about
    /// to stop a display adapter (see [`crate::adapters::CLOSE_LIMIT`]).
    pub adapter_close: Duration,
    /// How long after a display adapter arrived the engine of the
    /// discovery it brought waits before anything is read from it for its
    /// quality or decided on it (see
    /// [`crate::adapters::SETTLE_AFTER_ARRIVAL`]).
    pub settle_after_arrival: Duration,
    /// How long after the engine was closed for an adapter, with no
    /// wake-up since, the supervisor begins to look by itself whether the
    /// adapter's interface is back (see [`NOTICE_WAIT`]).
    pub notice_wait: Duration,
    /// How often it looks then (see [`PRESENCE_EVERY`]).
    pub presence_every: Duration,
    /// How long after Windows answered a restart of a display adapter that
    /// this app asked for an engine with the GPU must have been taken into
    /// use (see [`RELOAD_WAIT`]).
    pub reload_wait: Duration,
    /// How often a service that runs without its pipe tries to claim the
    /// name again (see [`PIPE_CLAIM_EVERY`]).
    pub pipe_claim_every: Duration,
    /// How often, at most, it says again that the name is still held (see
    /// [`PIPE_HELD_NOTE_EVERY`]).
    pub pipe_held_note_every: Duration,
    /// How long after the vendor's libraries were opened anew for a GPU that
    /// was no longer read they are not again (see [`OPEN_ANEW_PACE`]).
    pub open_anew_pace: Duration,
}

/// How long the service waits, at least, between two openings of the
/// vendor's libraries for a GPU that is no longer read: five minutes. Every
/// one disconnects the clients.
pub const OPEN_ANEW_PACE: Duration = Duration::from_secs(300);

/// How often a service that could not claim its pipe name at start tries
/// again, for as long as it runs without it: every five seconds.
pub const PIPE_CLAIM_EVERY: Duration = Duration::from_secs(5);
/// How often, at most, it logs that the name is still not its own: once a
/// minute.
pub const PIPE_HELD_NOTE_EVERY: Duration = Duration::from_secs(60);

/// How long after Windows answered a restart of a display adapter that this
/// app asked for (the reload of the power-ceiling override) an engine with
/// the GPU must have been taken into use: thirty seconds. Otherwise this
/// app's values are deleted through the registry alone and the adapter is
/// restarted once more; after a second restart, nothing more is done by
/// itself.
pub const RELOAD_WAIT: Duration = Duration::from_secs(30);

/// How long the supervisor waits for the notice that an adapter it closed
/// the engine for is back, before it looks by itself.
pub const NOTICE_WAIT: Duration = Duration::from_secs(10);
/// How often it looks then.
pub const PRESENCE_EVERY: Duration = Duration::from_secs(5);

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
            start_up_settle_after: crate::applied::START_UP_SURVIVAL,
            override_check_after: gt_engine::OVERRIDE_CHECK_AFTER,
            discovery_minute: crate::applied::DISCOVERY_MINUTE,
            adapter_close: crate::adapters::CLOSE_LIMIT,
            settle_after_arrival: crate::adapters::SETTLE_AFTER_ARRIVAL,
            notice_wait: NOTICE_WAIT,
            presence_every: PRESENCE_EVERY,
            reload_wait: RELOAD_WAIT,
            pipe_claim_every: PIPE_CLAIM_EVERY,
            pipe_held_note_every: PIPE_HELD_NOTE_EVERY,
            open_anew_pace: OPEN_ANEW_PACE,
        }
    }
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
    /// The last line about display adapters that are none of the GPUs in
    /// use, logged once per wording.
    unknown: Option<String>,
    /// The lines about each GPU's power of the engine in use, read once
    /// when its discovery finished (see `power`).
    power: Vec<String>,
    /// When the libraries were last opened anew for a GPU that was no longer
    /// read.
    opened_anew: Option<Instant>,
}

/// The lines the log gets about an engine: what discovery found, where each
/// baseline stands, then `power` (one line per GPU about its power, read at
/// discovery), whether the CPU package's draw can be read (as it stood when
/// the engine started, so that it is said once), what went wrong with the stores and the settings, and
/// whether discovery will be repeated.
fn discovery_report(engine: &Engine, power: &[String]) -> Vec<String> {
    let mut lines: Vec<String> =
        engine.discovery_lines().into_iter().map(|line| format!("discovery: {line}")).collect();
    lines.extend(power.iter().map(|line| format!("discovery: {line}")));
    lines.push(format!("discovery: {}", power::cpu_power_line(&engine.cpu_power_at_start())));
    lines.extend(engine.settings_failures().iter().map(|f| format!("machine settings: {f}")));
    if let Some(reason) = engine.degraded() {
        lines.push(format!("discovery will be repeated: {reason}"));
    }
    lines
}

impl Notes {
    /// Logs every line about `engine` that was not logged the last time.
    fn log_changes(&mut self, engine: &Engine) {
        let lines = discovery_report(engine, &self.power);
        for line in lines.iter().filter(|line| !self.logged.contains(line)) {
            log::line(line);
        }
        self.logged = lines;
    }

    /// Logs that the display adapters `ids` are none of the GPUs in use, and
    /// whether discovery is repeated for them, unless the last line said so.
    fn log_unknown(&mut self, ids: &[String], look_again: bool) {
        let line = (!ids.is_empty()).then(|| {
            let there = format!("no GPU was found for the display adapter {}", ids.join(", "));
            if look_again {
                format!("discovery will be repeated: {there}, which is there with its driver")
            } else {
                format!("{there}; discovery runs again when a display adapter arrives")
            }
        });
        if let Some(line) = line.as_deref().filter(|line| self.unknown.as_deref() != Some(line)) {
            log::line(line);
        }
        self.unknown = line;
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
    /// The watch over the display adapters: what its handler and the
    /// supervisor share.
    pub adapters: Arc<Adapters>,
}

/// How a wait between discoveries ended.
enum Idle {
    /// The service stops.
    Stop,
    /// The wait for the next repeat is over.
    Due,
    /// A display adapter came back, or was not stopped: discovery runs now.
    Woken(Woken),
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
        let mut arrived = None;
        let mut woken = false;
        // How many adapters had been closed for when the watch last woke
        // discovery.
        let mut closes_at_wake = None;
        // The watch over the adapters of the engine in use. It lives on this
        // thread and is dropped here, also when the supervisor returns.
        let mut watch: Option<Box<dyn RunningWatch>> = None;
        loop {
            if self.stop.is_set() {
                return;
            }
            match self.discover(self.current(&notes), arrived.take()) {
                Ok(Some(found)) => match self.adopt(found, &mut notes) {
                    Some((engine, closes)) => {
                        if engine.degraded().is_none() {
                            repeats = 0;
                        }
                        self.adapters.watch_engine(&self.slot, &engine, &mut watch, closes);
                        // The reloads it answers, and the restarts it wants.
                        self.reloads_taken(&engine);
                    }
                    // The watch in force stays: after an adapter came back,
                    // what it holds now.
                    None if woken => watch.iter().for_each(|watch| {
                        for line in crate::adapters::report_lines(&watch.report()) {
                            log::line(&line);
                        }
                    }),
                    None => {}
                },
                Ok(None) => {}
                Err(()) => return,
            }
            woken = false;
            // While the result is degraded, or the engine in use is closed,
            // try again later, and a few times for an adapter that is none
            // of the GPUs found; otherwise only the baselines are looked
            // after from here on. An engine closed for an adapter that has
            // not come back since is replaced only when the watch says it is
            // back: a discovery that opened the vendor's libraries while the
            // driver goes could end the process.
            let current = self.current(&notes);
            let closed = current.is_some_and(|quality| quality.closed);
            let degraded = current.is_none_or(|quality| quality.degraded || closed);
            let timed = !closed || closes_at_wake == Some(self.adapters.closes());
            // Looked for now that the watch is in force: whatever comes up
            // from here on is told.
            let in_use = if degraded { None } else { self.slot.get() };
            let unknown = in_use.map(|engine| self.adapters.unknown_to(&engine)).unwrap_or_default();
            let look_again = !unknown.is_empty() && repeats < UNKNOWN_REPEATS;
            notes.log_unknown(&unknown, look_again);
            let wait = ((degraded && timed) || look_again).then(|| (self.timing.retry)(repeats));
            match self.idle(wait, &mut notes, closes_at_wake) {
                Idle::Stop => return,
                Idle::Due => repeats = repeats.saturating_add(1),
                // The schedule of repeats starts again from this discovery.
                Idle::Woken(asked) => {
                    repeats = 0;
                    arrived = asked.arrived;
                    woken = true;
                    closes_at_wake = Some(self.adapters.closes());
                }
            }
        }
    }

    /// What the discovery of the engine in use came to, with whether that
    /// engine has closed its hardware since. `None` before the first.
    fn current(&self, notes: &Notes) -> Option<Quality> {
        let closed = self.slot.get().is_some_and(|engine| engine.is_closed());
        notes.current.map(|quality| Quality { closed: quality.closed || closed, ..quality })
    }

    /// Takes the engine of a finished discovery into use, or drops it when
    /// it is no better than the one in use. Returns the engine when it was
    /// taken into use, with how many closes for an adapter there had been
    /// before it was ([`Adapters::watch_engine`]).
    ///
    /// The quality of a fresh engine was read on the discovery's thread, and
    /// the engine may have been closed since (a `Stopping` notice, or a
    /// reload's close of the fresh engines): it is looked at again here, and
    /// a closed fresh engine is let go of, never compared with its stale
    /// quality and taken into use (brief P46-F, finding 4). Once the service
    /// is stopping no repeated discovery's engine is taken into use either:
    /// the stop and a reload still inside the gate work on the engine in
    /// the slot.
    fn adopt(&self, found: Found, notes: &mut Notes) -> Option<(Arc<Engine>, u64)> {
        let Found { engine, quality, power, recovery, start_up } = found;
        let closes = self.adapters.closes();
        let engine = match (notes.current, engine) {
            (None, found) => {
                let engine = match found {
                    // Its discovery put it into the slot for the start-up
                    // apply.
                    FoundEngine::InUse(engine) => engine,
                    // The service was already stopping: nothing was applied
                    // at start. The stop finds the engine in the slot and
                    // stops it.
                    FoundEngine::Fresh(engine) => self.slot.install(engine).0,
                };
                log::line(&format!("hardware discovery finished: {}", quality.summary()));
                notes.power = power;
                notes.log_changes(&engine);
                // What the journal of a previous run came to, and then every
                // decision of the start-up apply.
                for line in recovery.iter().chain(&start_up) {
                    log::line(line);
                }
                notes.current = Some(quality);
                self.adapters.forget(&engine);
                return Some((engine, closes));
            }
            // Only the first discovery of a run puts its engine into use by
            // itself; there is nothing to do with what is in use already.
            (Some(_), FoundEngine::InUse(_)) => return None,
            (Some(_), FoundEngine::Fresh(engine)) => engine,
        };
        let current = self.current(notes)?;
        let why_not = if self.stop.is_set() {
            Some("the service is stopping".to_owned())
        } else if engine.is_closed() {
            Some(
                "it was closed after its discovery read it, because a display adapter is \
                 restarting; the adapter's return brings the next discovery"
                    .to_owned(),
            )
        } else {
            None
        };
        if let Some(why) = why_not {
            log::line(&format!(
                "a repeated hardware discovery's engine ({}) is not taken into use: {why}",
                quality.summary()
            ));
            self.adapters.forget(&engine);
            self.retire(&engine, "the engine of the repeated discovery");
            return None;
        }
        if is_better(&current, &quality) {
            // Every session from before the swap is told to leave before the
            // new engine can be read, so that no client reads it through a
            // connection from before: a session looks at that before it
            // handles a request, and again once it has found the engine.
            // Clients reconnect and read the system again.
            self.sessions.disconnect_all();
            let (engine, old) = self.slot.install(engine);
            self.adapters.forget(&engine);
            log::line(&format!(
                "a repeated hardware discovery found more than the one before ({}; before: {}): \
                 the engine was replaced and the connected clients were disconnected, so that \
                 they read the system again",
                quality.summary(),
                current.summary()
            ));
            notes.logged.clear();
            notes.unchanged = None;
            notes.power = power;
            notes.log_changes(&engine);
            // What the journal of a previous run came to on this engine: an
            // entry the engine before it could not look at is settled now.
            // The start-up apply is not made again.
            for line in &recovery {
                log::line(line);
            }
            notes.current = Some(quality);
            if let Some(old) = old {
                self.retire(&old, "the engine that was replaced");
            }
            Some((engine, closes))
        } else {
            let line = format!(
                "a repeated hardware discovery found nothing better ({}{}); the engine in use \
                 stays",
                quality.summary(),
                engine.degraded().map(|why| format!(": {why}")).unwrap_or_default()
            );
            if notes.unchanged.as_deref() != Some(line.as_str()) {
                log::line(&line);
                notes.unchanged = Some(line);
            }
            self.adapters.forget(&engine);
            self.retire(&engine, "the engine of the repeated discovery");
            None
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
    /// back, logging what changed. Ends early when the service stops, and
    /// when the watch over the display adapters asks for a discovery now.
    ///
    /// Refreshing asks the backends and can block as long as a driver call:
    /// that is why it happens here and not on the thread that watches the
    /// sampler.
    ///
    /// While the engine in use is closed for an adapter and no wake-up has
    /// come since (`closes_at_wake` is how many closes there had been at
    /// the last one), a repeat that falls due is not made: the adapter may
    /// be gone. Instead, once [`Timing::notice_wait`] has
    /// passed since the close it looks every [`Timing::presence_every`]
    /// whether the interface of every adapter it was closed for is present
    /// again, and wakes itself as if the adapter had arrived when it is: a
    /// notice that never came must not leave the engine closed for good.
    /// That asks Windows only, never a vendor library, and never while a
    /// discovery runs (none runs while this waits).
    ///
    /// A repeat that is due, and a discovery the watch asks for, wait while
    /// a client's work would be cut off by it ([`Supervisor::in_the_way`]).
    fn idle(&self, wait: Option<Duration>, notes: &mut Notes, closes_at_wake: Option<u64>) -> Idle {
        let until = wait.map(|wait| Instant::now() + wait);
        let mut refresh_at = Instant::now() + self.timing.refresh_every;
        let mut look_at = None;
        // Whether the log has said that the repeat due waits.
        let mut said_waits = false;
        // A wake-up that waits for the end of a client's work.
        let mut held: Option<Woken> = None;
        loop {
            if self.stop.is_set() {
                return Idle::Stop;
            }
            let now = Instant::now();
            let closed = self.slot.get().is_some_and(|engine| engine.is_closed());
            let waiting_for_return = closed && closes_at_wake != Some(self.adapters.closes());
            let due = until.is_some_and(|until| now >= until) && !waiting_for_return;
            if due && self.in_the_way().is_none() {
                // A repeat asks every GPU's vendor libraries: it waits while
                // a GPU of the engine in use is left alone ("The idle GPU").
                let left_alone = self.slot.get().map(|engine| engine.gpus_left_alone());
                match crate::idle::repeat_waits_line(&left_alone.unwrap_or_default()) {
                    None => return held.map_or(Idle::Due, Idle::Woken),
                    Some(line) if !said_waits => {
                        log::line(&line);
                        said_waits = true;
                    }
                    Some(_) => {}
                }
            }
            if now >= refresh_at {
                if let Some(engine) = self.slot.get() {
                    engine.refresh_baselines();
                    notes.log_changes(&engine);
                }
                refresh_at = Instant::now() + self.timing.refresh_every;
            }
            if waiting_for_return {
                if let Some(woken) = self.look_for_return(now, &mut look_at) {
                    return Idle::Woken(woken);
                }
            }
            if self.open_anew(notes) {
                return Idle::Woken(Woken { arrived: held.and_then(|held| held.arrived) });
            }
            // The one more restart a check on the watch decided: at once.
            self.restart_wanted_now();
            // A restart of an adapter this app asked for, with no engine
            // with the GPU back within the wait.
            for due in self.adapters.reloads_due(self.timing.reload_wait) {
                self.not_back(&due);
            }
            let came = self.adapters.take_wake(self.timing.poll);
            // One that was held back is let go of when the engine has been
            // closed for an adapter since: the driver may be going, and the
            // adapter's return brings the next discovery.
            let closed = self.slot.get().is_some_and(|engine| engine.is_closed());
            let before = held.take().filter(|_| !closed);
            let first = before.is_none();
            held = came.map(|woken| Woken {
                arrived: woken.arrived.or(before.and_then(|before| before.arrived)),
            });
            held = held.or(before);
            if let Some(woken) = held {
                match self.in_the_way() {
                    None => return Idle::Woken(woken),
                    Some(what) if first => log::line(&format!(
                        "hardware discovery waits until {what} has ended, because an engine that \
                         is replaced disconnects the clients"
                    )),
                    Some(_) => {}
                }
            }
        }
    }

    /// What a client runs on the engine in use that a discovery would cut
    /// off if it found more than before: a stability test, a search that
    /// waits for no driver, or a calibration. Only on an engine that is
    /// whole: one that is closed or degraded is replaced as soon as it can
    /// be. From memory.
    fn in_the_way(&self) -> Option<&'static str> {
        let engine = self.slot.get().filter(|engine| engine.degraded().is_none())?;
        if engine.search_needs_driver_as_it_is() {
            Some("the search")
        } else if engine.test_under_way() {
            Some("the stability test")
        } else {
            engine.calibration_under_way().then_some("the calibration")
        }
    }

    /// Closes the engine in use when it no longer reads a GPU it read before,
    /// or when a search saw a reset of the graphics driver, so that the
    /// discovery made next opens the vendor's libraries anew. Whether it did.
    /// Not while an operation is under way: this looks again a moment later.
    fn open_anew(&self, notes: &mut Notes) -> bool {
        let Some(engine) = self.slot.get() else { return false };
        if self.stop.is_set() {
            return false;
        }
        let searching = engine.search_wants_driver_anew();
        let lost = if searching { Vec::new() } else { engine.lost_touch() };
        let recent = || notes.opened_anew.is_some_and(|at| at.elapsed() < self.timing.open_anew_pace);
        if !searching && (lost.is_empty() || recent() || engine.search_needs_driver_as_it_is()) {
            return false;
        }
        let Some(report) = engine.close_to_open_anew(self.timing.adapter_close) else {
            return false;
        };
        let why = if searching {
            // Not counted against the pace: a search has few of them.
            "search: the graphics driver was reset".to_owned()
        } else {
            notes.opened_anew = Some(Instant::now());
            let gpus: Vec<&str> = lost.iter().map(|gpu| gpu.as_str()).collect();
            let gpus = gpus.join(", ");
            format!("nothing was read of {gpus} for ten seconds, as after a reset of the graphics driver")
        };
        log::line(&format!(
            "{why}: the engine in use was closed ({}) and hardware discovery runs now, which opens \
             the vendor's libraries anew",
            report.summary()
        ));
        true
    }

    /// One step of the look for adapters that came back without a notice
    /// (see [`Supervisor::idle`]); `look_at` is when the next look is due.
    fn look_for_return(&self, now: Instant, look_at: &mut Option<Instant>) -> Option<Woken> {
        let closed_at = self.adapters.last_close()?;
        let first = closed_at + self.timing.notice_wait;
        let due = look_at.get_or_insert(first.max(now));
        if now < *due || now < first {
            return None;
        }
        *due = now + self.timing.presence_every;
        let back = self.adapters.back_without_notice()?;
        log::line(&format!(
            "adapter watch: no notice came that {} {} back, but {} interface is there, so \
             hardware discovery is run as if it had arrived",
            back.join(", "),
            if back.len() == 1 { "is" } else { "are" },
            if back.len() == 1 { "its" } else { "every" }
        ));
        Some(Woken { arrived: Some(now) })
    }
}

#[cfg(test)]
mod adapter_return_tests;
#[cfg(test)]
mod adopt_tests;
#[cfg(test)]
mod adapter_settle_tests;
#[cfg(test)]
pub(crate) mod adapter_tests;
#[cfg(test)]
mod late_driver_tests;
#[cfg(test)]
mod open_anew_tests;
#[cfg(test)]
mod reload_tests;
#[cfg(test)]
mod start_tests;
#[cfg(test)]
mod tests;

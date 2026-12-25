//! What the service applied to the hardware: the watch over it while the
//! service runs, and what happens to it when the service stops ("Milestone
//! 2" in `docs/ARCHITECTURE.md`).
//!
//! - **Watching.** While something is applied, the service reads it back
//!   every five seconds ([`Watch`]). Values that are gone (the driver was
//!   reset, or another program changed them) are marked dropped by the
//!   engine. The service logs each such incident once and applies nothing
//!   again by itself, but for a power limit the driver lets go of when the
//!   machine is unplugged or plugged in, or runs on battery.
//! - **The start-up apply.** Two minutes after the service applied a
//!   profile at start, the same thread asks the engine to record that the
//!   apply survived, which the engine does only when the values are still
//!   in place ([`Survival`]; "Start-up and the boot guard" in the contract).
//! - **The power-ceiling override.** On every wait the same thread gives
//!   the engine the override's tick ([`override_tick`]): two minutes into
//!   the first run of Windows under the values it makes the check that the
//!   driver took them, and once discovery has had a minute it makes a
//!   decision at start that waited for a GPU that was missing or degraded.
//!   Either may delete the values from the registry, through the gate for
//!   changes, and every line is logged.
//! - **The hold.** At the pace of the watch the same thread asks the engine
//!   to hold the power limit at the factory maximum while a power ceiling
//!   of this app's is in force ([`hold`]), which **writes the power limit**
//!   when it reads above that maximum, through the gate for changes. Every
//!   write and every failure is logged; a look with nothing to do logs
//!   nothing.
//! - **The safeguard.** On every wait the same thread hands the engine the
//!   limiter reasons of every sample the engine's sampler took
//!   ([`feed_brakes`]): while a limit above the factory maximum is applied,
//!   five samples in a row that report a hardware power brake or a hardware
//!   thermal slowdown have the engine set it aside, which **puts it back**,
//!   through the gate for changes. The watch's look sets such a limit aside
//!   too when it finds it changed (a driver reset). Every line is logged.
//! - **Stopping.** When the service is asked to stop, it first puts back
//!   what it applied ([`settle_at_stop`]), so that the GPU is never left
//!   tuned with nobody watching. At a Windows shutdown it writes nothing to
//!   hardware: the values go with the driver; but a limit above the factory
//!   maximum is put back there as well. A stop request or a shutdown
//!   that arrives inside the two minutes of a start-up apply first settles
//!   its record as "stopped", so that an ordinary shutdown soon after start
//!   is not mistaken for a crash; that writes the service's own file only.
//!   The record of a first run under an override that is still before its
//!   check is settled in the override journal **at a shutdown of Windows
//!   only**, so that the next start begins that first run again. A stop of
//!   the service alone leaves it: the values stay with the driver, the run
//!   of Windows goes on, and the service's next start in it carries on.
//!
//! - **A calibration of the adapter power budget.** On every wait the same
//!   thread hands the engine every sample its sampler took
//!   ([`feed_calibration`]), which moves a calibration under way on: it may
//!   set the cap on the processor's frequency to its floor (**which writes
//!   the power plan**), start or stop the load, or end the run, through the
//!   gate for changes. A stop and a Windows shutdown end it, load stopped
//!   and cap taken away, before anything else ([`calibration`]).
//!
//! - **The cap on the processor's frequency.** At the pace of the watch
//!   the engine looks at an applied cap ([`cap_look`]), which may **write
//!   the power plan** when the active plan changed; a stop and a Windows
//!   shutdown put it back, first of all ([`cpu_cap`]).
//!
//! - **A test of a tune.** On every wait the same thread hands the engine
//!   the samples and has it look at a test under way ([`feed_test`]), which
//!   may end it; one that failed **puts back what is applied**, through the
//!   gate for changes. A stop and a shutdown end it ([`validation`]).
//!
//! - **The profile for each power source.** On every wait the same thread
//!   hands the engine the samples, and once the supply has changed for good
//!   has the profiles follow it, which **writes to hardware**, through the
//!   gate for changes ([`feed_supply`]).
//!
//! All of them ask the driver, and a driver call can hang. So they run on
//! threads of their own, where they hold up neither the accept loop nor the
//! stop beyond its limit.

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_core::{ControlId, ControlValue, IncidentKind, TuningState, TuningValues};
use gt_engine::{Engine, OverrideTick, Settle};

use crate::log;
use crate::slot::EngineSlot;
use crate::stop::Stop;

mod brakes;
mod calibration;
mod closed;
mod cpu_cap;
mod supply;
mod validation;

pub use brakes::{feed_brakes, Samples};
pub use calibration::feed_calibration;
pub use cpu_cap::cap_look;
use closed::settle_while_closed;
pub use supply::feed_supply;
pub use validation::feed_test;

/// How often what is applied is read back while the service runs.
pub const CHECK_EVERY: Duration = Duration::from_secs(5);
/// How long after a start-up apply the service asks the engine to record
/// that the apply survived: the contract's two minutes.
pub const START_UP_SURVIVAL: Duration = Duration::from_secs(120);
/// How long discovery has from the start of the service before a decision
/// about an override whose GPU is missing or degraded is made: a minute.
pub const DISCOVERY_MINUTE: Duration = Duration::from_secs(60);

/// One value of a control as text for the log, in the unit people use:
/// `80.0 C`, `150.0 W`.
fn value_text(id: ControlId, value: i64) -> String {
    id.unit().format(value)
}

/// A set of values as text for the log, every control by its wire name
/// with its value in its unit, like `gpu_temp_limit 80.0 C` or `power_limit
/// 150.0 W, platform_envelope 250.0 W`, the fans with their setting in
/// words (`fans fixed 60 %`), and the V/F curve by its shape where it has
/// one (`vf_curve offset +45 MHz, voltage limit 900 mV`), else its offsets
/// in words (`vf_curve offset +45 MHz`); "no values" for a set that names
/// no control. Pure.
pub fn values_text(values: &TuningValues) -> String {
    let named = values.settings().into_iter().map(|(id, value)| match value {
        ControlValue::Number(number) => format!("{id} {}", value_text(id, number)),
        ControlValue::Fans(_) | ControlValue::Curve(_) => format!("{id} {}", value.show(id)),
    });
    let text = named.collect::<Vec<_>>().join(", ");
    if text.is_empty() {
        "no values".to_owned()
    } else {
        text
    }
}

/// The values a state says are applied, as text for the log.
fn applied_text(state: &TuningState) -> String {
    state.applied.as_ref().map_or_else(|| "no values".to_owned(), values_text)
}

/// The log line for a GPU whose applied values were found gone. Pure.
pub fn dropped_line(state: &TuningState) -> String {
    let found = state.last_incident.as_ref().map(|incident| incident.detail.as_str());
    format!(
        "tuning: what was applied to GPU {} is gone: {}; nothing was written, and it is not \
         applied again by itself",
        state.gpu,
        found.unwrap_or("the engine recorded no detail")
    )
}

/// Reads back what is applied through `engine`, and logs every GPU whose
/// values were found gone. Each incident is logged once: the engine reports
/// a drop in the one look that finds it and takes what is gone out of its
/// journal, so no later look reports it again. A value that is gone is not
/// written. What was applied with it and is still in place may be put back
/// (`Engine::check_applied_logged`), and values that held a limit above the
/// factory maximum are set aside by the engine's safeguard; the engine's own
/// lines then stand in the log. Returns how many GPUs lost all of what was
/// applied in this look.
///
/// A look that panics is this look's loss only; the panic is in the log.
pub fn look(engine: &Engine) -> usize {
    let looked = catch_unwind(AssertUnwindSafe(|| engine.check_applied_logged()));
    let (dropped, lines) = looked.unwrap_or_default();
    for line in &lines {
        log::line(line);
    }
    // A state file that could not be written when its change was made (a
    // put-back's journal, a profile set aside, a start-up apply taken
    // away) is written now. Files only.
    write_what_is_behind(engine, false);
    let set_aside = |state: &TuningState| {
        state.last_incident.as_ref().is_some_and(|incident| incident.kind == IncidentKind::SetAside)
    };
    for state in dropped.iter().filter(|state| !set_aside(state)) {
        log::line(&dropped_line(state));
    }
    dropped.len()
}

/// Has `engine` write the state files that are behind what it holds in
/// memory ([`Engine::write_what_is_behind`]) and logs what it answers: a
/// failure once for each cause, and the success that follows it. Writes
/// files only. `wait`: wait for an operation in progress, as the stop
/// does.
///
/// A panic in it is this attempt's loss only; the panic is in the log.
pub fn write_what_is_behind(engine: &Engine, wait: bool) {
    let written = catch_unwind(AssertUnwindSafe(|| engine.write_what_is_behind(wait)));
    for line in written.unwrap_or_default() {
        log::line(&line);
    }
}

/// Counts the two minutes of a start-up apply, and says when the engine is
/// to be asked to record that the apply survived.
///
/// The time is counted in the waits of the thread that asks, not read from
/// a clock: a laptop that goes to sleep a minute after it started wakes up
/// to a clock that has moved on by hours, and has still run for one minute
/// only under the values. It is counted from the first wait in which a
/// start-up apply is seen to be unsettled, so never less than the limit
/// passes between the apply and the question.
#[derive(Debug, Clone, Copy)]
pub struct Survival {
    /// How long a start-up apply has to last; the service uses
    /// [`START_UP_SURVIVAL`].
    after: Duration,
    /// How long start-up applies have been seen unsettled, in waits.
    waited: Duration,
    /// How many applies the service had made by itself when it last looked:
    /// a new one has two minutes of its own.
    made: u64,
}

impl Survival {
    /// A count that has seen nothing yet, for a start-up apply that has to
    /// last `after`.
    pub fn new(after: Duration) -> Self {
        Self { after, waited: Duration::ZERO, made: 0 }
    }

    /// Notes one wait of `wait`, at the end of which `pending` start-up
    /// applies were unsettled, of the `made` this run made so far (at its
    /// start, and when the supply changed). True when the engine is to be asked now; the
    /// count then starts anew. With nothing unsettled (none was made, or it
    /// was settled, put back or replaced meanwhile) there is nothing to
    /// count. Pure.
    pub fn due(&mut self, pending: usize, made: u64, wait: Duration) -> bool {
        if made != self.made {
            (self.made, self.waited) = (made, Duration::ZERO);
        }
        if pending == 0 {
            self.waited = Duration::ZERO;
            return false;
        }
        self.waited = self.waited.saturating_add(wait);
        if self.waited < self.after {
            return false;
        }
        self.waited = Duration::ZERO;
        true
    }
}

/// Asks `engine` to record that the start-up applies of this run survived,
/// and logs what it answers: for each, that it is recorded as survived, or
/// why it is not (the values are gone), in which case its record stays "in
/// progress" and the boot guard trips at the next start of Windows. The
/// engine reads the controls back to see, and writes only its own record:
/// nothing is written to hardware.
///
/// A panic in it is this attempt's loss only; the panic is in the log, and
/// the record then stays "in progress".
pub fn settle_survived(engine: &Engine) {
    let settled = catch_unwind(AssertUnwindSafe(|| engine.settle_start_up_apply(Settle::Survived)));
    for line in settled.unwrap_or_default() {
        log::line(&line);
    }
}

/// Gives the engine in use the power-ceiling override's tick for one wait
/// of `waited` ([`gt_engine::Engine::override_tick`]), and logs every line
/// it answers: every decision, every value deleted (name and bytes), and
/// every check with its sentences. It may **delete values from the
/// registry**, so it passes through the gate for changes to hardware: once
/// the service is stopping, and in Safe Mode, it does nothing. With nothing
/// to watch it costs one look at memory.
///
/// A panic in it is this tick's loss only; the panic is in the log.
pub fn override_tick(
    engine: &Engine,
    slot: &EngineSlot,
    waited: Duration,
    check_after: Duration,
    discovery_had_a_minute: bool,
) {
    let tick = OverrideTick { waited, check_after, discovery_had_a_minute };
    let run = || slot.change_hardware(|| engine.override_tick(tick)).ok();
    let lines = catch_unwind(AssertUnwindSafe(run));
    for line in lines.ok().flatten().unwrap_or_default() {
        log::line(&line);
    }
}

/// Gives the engine in use the hold ([`gt_engine::Engine::hold_ceilings`])
/// and logs every line it answers: every write of the power limit with both
/// numbers, every failure, and the removal of an override that could not
/// be held three times in a row. It may **write the power limit**, and
/// delete values from the registry, so it passes through the gate for
/// changes to hardware: once the service is stopping, and in Safe Mode, it
/// does nothing.
///
/// A panic in it is this look's loss only; the panic is in the log.
pub fn hold(engine: &Engine, slot: &EngineSlot) {
    let hold = || slot.change_hardware(|| engine.hold_ceilings()).ok();
    let lines = catch_unwind(AssertUnwindSafe(hold));
    for line in lines.ok().flatten().unwrap_or_default() {
        log::line(&line);
    }
}

/// The watch over what is applied: a thread that looks at the engine in use
/// at a fixed pace until the service stops, holding the power limit at the
/// factory maximum while a ceiling is in force ([`hold`]) at the same pace,
/// settles a start-up apply that has lasted its two minutes, and gives the
/// power-ceiling override its tick on every wait ([`override_tick`]).
pub struct Watch {
    /// Where the engine in use is found.
    pub slot: Arc<EngineSlot>,
    /// The service's stop state.
    pub stop: Arc<Stop>,
    /// How often it looks; the service uses [`CHECK_EVERY`].
    pub every: Duration,
    /// How often it wakes up to look at the stop flag.
    pub poll: Duration,
    /// How long after a start-up apply it asks the engine to record that
    /// the apply survived; the service uses [`START_UP_SURVIVAL`].
    pub settle_after: Duration,
    /// How long into the first run of Windows under an override the check
    /// is made; the service uses [`gt_engine::OVERRIDE_CHECK_AFTER`].
    pub check_after: Duration,
    /// How long from the start of the watch (which starts with the service)
    /// discovery has before a decision about an override whose GPU is
    /// missing or degraded is made; the service uses [`DISCOVERY_MINUTE`].
    pub discovery_minute: Duration,
}

impl Watch {
    /// Starts the watch on its own thread. It ends when the service is told
    /// to stop: from then on the stop decides what the hardware holds, and
    /// what becomes of the record of a start-up apply.
    pub fn spawn(self) -> io::Result<JoinHandle<()>> {
        thread::Builder::new().name("gt-applied-watch".into()).spawn(move || self.run())
    }

    /// The watch's loop. Each half of a turn runs inside `catch_unwind`
    /// (brief P46-F, finding 6): a panic anywhere in it (the samples' feed,
    /// the lines about the idle GPU, the look's lines, the survival's count)
    /// is that half's loss only, the panic is in the log, and the watch goes
    /// on. What could still end the thread is the service's to notice: its
    /// tick fails the service when this thread has ended with no stop asked
    /// for.
    fn run(self) {
        let wait = self.poll.min(self.every);
        let mut turn = Turn {
            next: Instant::now() + self.every,
            survival: Survival::new(self.settle_after),
            since_start: Duration::ZERO,
            samples: Samples::default(),
            calibrating: Samples::default(),
            testing: Samples::default(),
            supply: Samples::default(),
            panicked: false,
        };
        while !self.stop.is_set() {
            let first = catch_unwind(AssertUnwindSafe(|| self.before_wait(&mut turn)));
            thread::sleep(wait);
            let second = catch_unwind(AssertUnwindSafe(|| self.after_wait(&mut turn, wait)));
            let panicked = first.is_err() || second.is_err();
            // Said once for each stretch of turns that panic, not at every
            // wait.
            if panicked && !turn.panicked {
                log::line(
                    "applied watch: a turn of the watch over what is applied panicked, which is \
                     logged above; the watch goes on",
                );
            }
            turn.panicked = panicked;
        }
    }

    /// The half of a turn before the wait: the samples, the lines about the
    /// idle GPU, and at the watch's pace the look, the hold and the cap.
    fn before_wait(&self, turn: &mut Turn) {
        // Every sample the engine took since the last wait, for the
        // safeguard's count of hardware brakes, and for a calibration under
        // way.
        if let Some(engine) = self.slot.get() {
            feed_brakes(&engine, &self.slot, turn.samples.of(&engine));
            feed_calibration(&engine, &self.slot, turn.calibrating.of(&engine));
            feed_test(&engine, &self.slot, turn.testing.of(&engine));
            // After the test: one that ran on mains has ended by now.
            feed_supply(&engine, &self.slot, turn.supply.of(&engine));
            // Every change of a GPU's state, one line each.
            crate::idle::log_idle_lines(&engine);
            // What is on a GPU that was left alone is looked at now.
            if engine.take_woke() {
                turn.next = Instant::now();
            }
        }
        if Instant::now() >= turn.next {
            // Counted from now should the look below panic, so that a look
            // that panics is not made again at every wait.
            turn.next = Instant::now() + self.every;
            // With nothing applied this is one look at memory. A look may
            // put back a limit above the factory maximum, so it passes
            // through the gate for changes, like the hold.
            if let Some(engine) = self.slot.get() {
                let _ = self.slot.change_hardware(|| look(&engine));
                // After the look: a power limit that was found dropped is
                // no longer applied, and the hold may be needed.
                if !self.stop.is_set() {
                    hold(&engine, &self.slot);
                }
                // The cap has nothing to do with the GPU: it is looked at
                // whatever the engine's hardware does.
                if !self.stop.is_set() {
                    cap_look(&engine, &self.slot);
                }
            }
            // As before: the pace counts from the end of the look.
            turn.next = Instant::now() + self.every;
        }
    }

    /// The half of a turn after a wait of `wait`: the start-up apply's two
    /// minutes and the override's tick.
    fn after_wait(&self, turn: &mut Turn, wait: Duration) {
        turn.since_start = turn.since_start.saturating_add(wait);
        // One look at memory. The engines of a run share what they know of
        // the start-up applies, so the one in use answers for all.
        let Some(engine) = self.slot.get() else { return };
        let (pending, made) = (engine.start_up_applies_pending(), engine.automatic_applies_made());
        if turn.survival.due(pending, made, wait) && !self.stop.is_set() {
            settle_survived(&engine);
        }
        // The same holds for the first runs under an override.
        if !self.stop.is_set() {
            let minute = turn.since_start >= self.discovery_minute;
            override_tick(&engine, &self.slot, wait, self.check_after, minute);
        }
    }
}

/// What the watch carries from one turn to the next.
struct Turn {
    /// When the next look is due.
    next: Instant,
    survival: Survival,
    /// Counted in waits, like the two minutes.
    since_start: Duration,
    samples: Samples,
    calibrating: Samples,
    testing: Samples,
    supply: Samples,
    /// Whether the last turn panicked.
    panicked: bool,
}

/// The tuning state of every GPU of `engine` that has something applied.
/// From memory: no hardware and no file is read.
fn applied_states(engine: &Engine) -> Vec<TuningState> {
    let states = engine.system().gpus.iter().map(|gpu| engine.tuning_state(&gpu.id));
    states.filter(TuningState::is_applied).collect()
}

/// Puts back what is applied to the GPU of `state` and returns the log line
/// about it. **Writes to hardware**, through the engine's revert.
fn put_back(engine: &Engine, state: &TuningState) -> String {
    let (gpu, was) = (&state.gpu, applied_text(state));
    match engine.revert(gpu) {
        Ok(reverted) if reverted.restored.is_empty() => format!(
            "stopping: nothing was applied to GPU {gpu} any more, so nothing was put back"
        ),
        Ok(reverted) => format!(
            "stopping: what was applied to GPU {gpu} ({was}) was put back: {}",
            values_text(&reverted.restored)
        ),
        Err(error) => format!(
            "stopping: what was applied to GPU {gpu} ({was}) could not be put back: {error}; \
             it is looked at again when the service starts next"
        ),
    }
}

/// Why the service stops, as far as what it applied is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopping {
    /// It was asked to stop (the service control manager, Ctrl+C): what is
    /// applied is put back.
    Requested,
    /// Windows is shutting down: nothing is written to hardware, and what
    /// is applied goes with the driver.
    Shutdown,
    /// Nobody asked: something inside the service failed and it winds down
    /// by itself. What is applied is put back, like at a stop that was
    /// asked for.
    Failed,
}

impl Stopping {
    /// Reads from the stop state why the service stops.
    pub fn of(stop: &Stop) -> Self {
        if stop.is_shutdown() {
            Self::Shutdown
        } else if stop.was_requested() {
            Self::Requested
        } else {
            Self::Failed
        }
    }
}

/// What the log says when start-up applies are still unsettled once a stop
/// that nobody asked for has done what it could.
const START_UP_LEFT_IN_PROGRESS: &str = "start-up apply: the service stops by itself inside the \
    two minutes of a start-up apply, and this stop did not put its values back, so its record \
    stays in progress: the boot guard trips at the next start of Windows, and the profile then \
    has to be applied and kept again";

/// What the log says before a Windows shutdown puts back a limit above the
/// factory maximum; the GPU follows.
pub const SHUTDOWN_PUTS_BACK_RAISED: &str = "stopping: Windows is shutting down, and what is \
    applied holds a limit above the factory maximum, so it is put back all the same, and its \
    journal entry closed, as an orderly stop does: an entry left behind is the safeguard's sign \
    of a run that did not end in an orderly way";

/// The first run under an override, settled when Windows shuts down and at
/// no other stop ([`settle_at_stop`] says why). The journal only.
fn settle_first_runs_at_shutdown(engine: &Engine, stopping: Stopping) {
    if stopping == Stopping::Shutdown {
        for line in engine.settle_override_first_runs_at_stop() {
            log::line(&line);
        }
    }
}

/// The steps of a stop that need neither the gate for changes to hardware
/// nor the driver (brief P46-F, finding 2), on `engine`, in this order: a
/// calibration under way is ended and the cap on the processor's frequency
/// put back, at a stop and at a shutdown alike and also on a closed engine
/// (both **write the power plan**; neither asks a driver, and neither takes
/// the gate: the cap's put-back takes the cap's own lock only); then what
/// needs no hardware is settled: the start-up apply's record (not at a stop
/// after a failure), the first runs under an override at a shutdown of
/// Windows, and the files that are behind memory, without waiting for an
/// operation in progress. A change still inside the gate may do something
/// meanwhile; [`settle_at_stop`] looks again once it has the gate.
fn settle_before_the_gate(engine: &Engine, stopping: Stopping) -> Settled {
    calibration::calibration_at_stop(engine, stopping);
    validation::test_at_stop(engine, stopping);
    cpu_cap::cap_at_stop(engine, stopping);
    let settled = Settled {
        calibrating: engine.calibration_under_way(),
        cap: engine.cpu_cap_entry(),
    };
    // Before anything is asked of the driver: a put-back that hangs, or a
    // change in flight that holds the gate, must not keep the record from
    // being settled. It waits for an apply or revert of the engine's in
    // progress, which holds the engine's own turn.
    if stopping != Stopping::Failed {
        for line in engine.settle_start_up_apply(Settle::Stopped) {
            log::line(&line);
        }
    }
    settle_first_runs_at_shutdown(engine, stopping);
    write_what_is_behind(engine, false);
    settled
}

/// What the steps before the gate left: whether a calibration is still
/// under way, and the cap's journal entry (one that could not be put back,
/// in Safe Mode for one, stays). From memory.
struct Settled {
    calibrating: bool,
    cap: Option<gt_engine::cpu_cap::journal::CapEntry>,
}

/// Once the stop has the gate, on the engine it settled before the gate:
/// what a change that was in flight then may have done since is looked at
/// again. A calibration it began, or a cap it set, is ended and put back;
/// a start-up apply it made is settled. Only what differs from what the
/// steps before the gate left (`settled`) is done again, so that nothing is
/// said twice when nothing changed.
fn settle_again_after_the_gate(engine: &Engine, stopping: Stopping, settled: &Settled) {
    if engine.calibration_under_way() && !settled.calibrating {
        calibration::calibration_at_stop(engine, stopping);
    }
    if engine.test_under_way() || engine.search_under_way() {
        validation::test_at_stop(engine, stopping);
    }
    let cap = engine.cpu_cap_entry();
    if cap.is_some() && cap != settled.cap {
        cpu_cap::cap_at_stop(engine, stopping);
    }
    if stopping != Stopping::Failed && engine.start_up_applies_pending() > 0 {
        for line in engine.settle_start_up_apply(Settle::Stopped) {
            log::line(&line);
        }
    }
}

/// What a stop does about the applied values, on the calling thread.
///
/// First the stop is marked ([`EngineSlot::begin_stop`]) without waiting
/// for anything: no change to hardware begins from then on, while one
/// already inside the gate (a reload of a display adapter, a hold or a look
/// stuck in a vendor call) goes on. Until 2026-12-02 the stop waited for
/// that change first, and a change that took longer than the stop's limit
/// left a cap in the power plan (brief P46-F, finding 2).
///
/// Then, before the gate, on the engine in use: a calibration under way is
/// ended, at a stop and at a shutdown alike ([`calibration`]): its load is
/// stopped and a cap it set taken away, which **writes the power plan**.
/// The cap on the processor's frequency is put back, at a stop and at a
/// shutdown alike ([`cpu_cap`]), which **writes the power plan** where it
/// still holds this app's cap. Then what needs no hardware: when the
/// service was asked to stop or Windows is shutting down, a start-up apply
/// that is still inside its two minutes is settled as "stopped"
/// (`Engine::settle_start_up_apply`), so that the boot guard does not take
/// an ordinary stop for a crash. That writes the service's own record and
/// never hardware, so it is done at a shutdown too. A service that stops by
/// itself because something failed claims no such thing: its record is
/// settled only by the put-back below, when that succeeds. At a shutdown of
/// Windows, and only then, the record of a first run under an override of
/// this run of Windows whose check is not made yet is settled
/// (`Engine::settle_override_first_runs_at_stop`), which writes the
/// override journal only: the next start begins that first run again
/// instead of deleting the values as `removed_at_start`. So is the record
/// of a reload of this process whose check passed and that is still inside
/// its two minutes: the same guard's record when a reload loaded the
/// values. Not at a stop of the service: unlike what a start-up apply
/// wrote, an override's values stay in force with the driver when the
/// service stops, so the run of Windows they are first tried in is not
/// over, and a crash later in it must still be found at the next start. A
/// service that starts again in the same run of Windows finds its record
/// and carries on with the check. The files behind memory are written when
/// no operation of the engine's is in progress.
///
/// Then the gate is closed ([`EngineSlot::end_tuning`]), which waits for
/// the change in flight. What that change may have done meanwhile is
/// looked at again (a cap it set is put back once more), and an engine it
/// put into the slot gets the steps above now.
///
/// Then, at a stop that was asked for, what is applied is noted for the
/// service an update may put in the place of this one
/// (`Engine::note_applied_at_stop`), which writes a file.
///
/// Then every GPU with something applied is put back to what was there
/// before this app's first change, read back by the engine, and logged.
/// When Windows is shutting down nothing is written to hardware: the values
/// go with the driver, the journal keeps its entries, and the next start of
/// the service closes them from what the hardware then holds. The one
/// exception is an apply that holds a limit above the factory maximum: it
/// is put back at a shutdown too, and its entry closed, because the
/// safeguard takes such an entry found at the next start for the sign of a
/// run that did not end in an orderly way, and sets it aside.
///
/// It can take as long as a driver call, so the stop runs it on a thread of
/// its own ([`spawn_settle`]) and waits for it within a limit.
pub fn settle_at_stop(slot: &EngineSlot, stopping: Stopping) {
    // Nothing new begins from now on, while a change in flight still holds
    // the gate (a reload of the display adapter, a hold stuck in a vendor
    // call).
    slot.begin_stop();
    let before = slot.get();
    let settled = before.as_ref().map(|engine| settle_before_the_gate(engine, stopping));
    // What needs the hardware waits for the change in flight.
    slot.end_tuning();
    let Some(engine) = slot.get() else {
        log::line(
            "stopping: the hardware had not been found yet, so nothing was applied in this run",
        );
        return;
    };
    match (&before, &settled) {
        (Some(before), Some(settled)) if Arc::ptr_eq(before, &engine) => {
            settle_again_after_the_gate(&engine, stopping, settled);
        }
        // The engine a change in flight put into the slot (the first
        // engine, with its start-up apply): nothing of it was settled yet.
        _ => {
            settle_before_the_gate(&engine, stopping);
        }
    }
    if engine.is_closed() {
        settle_while_closed(&engine, stopping);
        write_what_is_behind(&engine, true);
        return;
    }
    // Fans the fan loop let go of and could not give back yet: one more try,
    // unless Windows is shutting down (nothing is written then).
    if stopping != Stopping::Shutdown {
        let handed = catch_unwind(AssertUnwindSafe(|| engine.hand_back_owed_fans()));
        for line in handed.unwrap_or_default() {
            log::line(&format!("stopping: {line}"));
        }
    }
    let applied = applied_states(&engine);
    // For the service of an update; a stop for any other reason leaves a
    // note that nobody reads.
    if stopping == Stopping::Requested {
        if let Some(line) = engine.note_applied_at_stop(std::process::id()) {
            log::line(&format!("stopping: {line}"));
        }
    }
    if applied.is_empty() {
        log::line("stopping: the service has nothing applied, so nothing has to be put back");
    }
    for state in &applied {
        let raised = engine.holds_raised_limit(&state.gpu);
        if stopping == Stopping::Shutdown && !raised {
            log::line(&format!(
                "stopping: Windows is shutting down, so what is applied to GPU {} ({}) is left \
                 as it is and nothing is written: the values go with the driver",
                state.gpu,
                applied_text(state)
            ));
        } else {
            if stopping == Stopping::Shutdown {
                // Its entry, left in the journal, would be taken at the next
                // start for one that a crash left behind, and set aside.
                log::line(&format!("{SHUTDOWN_PUTS_BACK_RAISED} on GPU {}", state.gpu));
            }
            log::line(&put_back(&engine, state));
        }
    }
    // The last chance of this run for a file that is behind memory: the
    // journal of the put-backs just made, a profile's state, the record
    // of a start-up apply whose values were put back.
    write_what_is_behind(&engine, true);
    // A put-back that succeeded has settled the record of the start-up
    // apply it undid, as "stopped".
    if stopping == Stopping::Failed && engine.start_up_applies_pending() > 0 {
        log::line(START_UP_LEFT_IN_PROGRESS);
    }
}

/// Runs [`settle_at_stop`] on a thread of its own, so that a driver call
/// that hangs cannot hold up the stop beyond its limit.
pub fn spawn_settle(slot: Arc<EngineSlot>, stopping: Stopping) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("gt-stop-put-back".into())
        .spawn(move || settle_at_stop(&slot, stopping))
}

/// Logs what stays applied when a run ends without winding down (a thread
/// is stuck or unsafe, and the process is about to be ended), and that the
/// record of a start-up apply which is still inside its two minutes stays
/// "in progress". Nothing is written, to hardware or to a file: settling
/// the record needs the engine's turn, which a stuck thread may hold. The
/// journal keeps its entries, and the next start of the service sorts them
/// out. Reads memory only, so it cannot hang.
pub fn note_left_applied(slot: &EngineSlot) {
    let Some(engine) = slot.get() else { return };
    if let Some(line) = calibration::calibration_left_line(&engine) {
        log::line(&line);
    }
    if let Some(line) = cpu_cap::cap_left_line(&engine) {
        log::line(&line);
    }
    for state in applied_states(&engine) {
        log::line(&format!(
            "stopping: what is applied to GPU {} ({}) is left as it is, because the process is \
             ended without winding down; it is sorted out when the service starts next",
            state.gpu,
            applied_text(&state)
        ));
    }
    let unsettled = engine.start_up_applies_pending();
    if unsettled > 0 {
        log::line(&format!(
            "start-up apply: the record of {unsettled} start-up apply(s) stays in progress, \
             because the process is ended without winding down: the boot guard trips at the \
             next start of Windows, and the profile then has to be applied and kept again"
        ));
    }
}

#[cfg(test)]
mod calibration_tests;
#[cfg(test)]
mod fans_tests;
#[cfg(test)]
mod hold_tests;
#[cfg(test)]
mod mem_clock_tests;
#[cfg(test)]
mod override_tests;
#[cfg(test)]
mod power_tests;
#[cfg(test)]
mod safeguard_tests;
#[cfg(test)]
mod start_up_tests;
#[cfg(test)]
mod stop_gate_tests;
#[cfg(test)]
mod supply_tests;
#[cfg(test)]
mod tests;

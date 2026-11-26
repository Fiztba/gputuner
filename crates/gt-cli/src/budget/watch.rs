//! `budget calibrate <step> --yes`: the start of a calibration and the
//! watch until it ends.
//!
//! The service runs the calibration by itself; a client only watches
//! (`docs/ARCHITECTURE.md`, "The calibration", "While it runs"). So the
//! command sends `start_calibration`, then reads `get_budget` about once a
//! second and says each change of phase with the seconds left, until the
//! state has no calibration under way; then it prints the outcome's sentence
//! and the numbers. The CPU's curve is measured point by point: each point
//! is said as the state shows it, or, where the state does not, the seconds
//! left at each point's end ([`Points`]). The wait is bounded by the run's own end time plus
//! [`GRACE_S`]. Ctrl+C sends `cancel_calibration` before the command ends.

use std::time::Duration;

use gt_core::budget::{
    BudgetState, CalibrationOutcome, CalibrationPhase, CalibrationRun, CalibrationStep, CurvePoint,
    CURVE_FIRST_POINT_SECONDS, CURVE_POINT_SECONDS,
};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::interrupt::CtrlC;
use super::standing_text;
use super::text::{self, phase_words, step_words};
use super::{explain_change, now_unix_s, state_of, step_wire};
use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::when;

/// How often the state is read while a calibration is under way.
pub(crate) const POLL: Duration = Duration::from_secs(1);

/// How long past the run's own end time the command watches at most, in
/// seconds.
pub(crate) const GRACE_S: u64 = 15;

/// How long, in seconds, the command goes on reading once the run is gone
/// from the state without its outcome: the service may clear the run a
/// moment before the outcome can be read.
pub(crate) const OUTCOME_WAIT_S: u64 = 5;

/// What the watch needs from the world: a clock in seconds since 1970 (the
/// run's end time is one), a pause, Ctrl+C, and a place to say what is
/// going on while it waits. Tests give their own.
pub(crate) trait World {
    /// The time on the world's clock, in seconds since 1970.
    fn now_unix_s(&self) -> u64;
    /// Pauses for `pause`, or less once Ctrl+C was pressed.
    fn sleep(&mut self, pause: Duration);
    /// Takes Ctrl+C over for the rest of the command, so that it can cancel
    /// the calibration.
    fn take_ctrl_c(&mut self);
    /// Whether Ctrl+C was pressed since it was taken over.
    fn interrupted(&self) -> bool;
    /// Says `line` at once, on standard error, while the command waits.
    fn note(&mut self, line: &str);
}

/// The real world: this machine's clock, the console's Ctrl+C and standard
/// error.
pub(crate) struct Console {
    /// Ctrl+C, once taken over.
    ctrl_c: Option<CtrlC>,
}

impl Console {
    /// A world in which Ctrl+C is not yet taken over.
    pub(crate) fn new() -> Self {
        Self { ctrl_c: None }
    }
}

impl World for Console {
    fn now_unix_s(&self) -> u64 {
        now_unix_s()
    }

    fn sleep(&mut self, pause: Duration) {
        #[cfg(test)]
        panic!("a test waited on the real clock ({pause:?})");
        #[cfg(not(test))]
        {
            // In short pieces, so that Ctrl+C is acted on at once.
            let piece = Duration::from_millis(50);
            let mut slept = Duration::ZERO;
            while slept < pause && !self.interrupted() {
                std::thread::sleep(piece.min(pause - slept));
                slept += piece;
            }
        }
    }

    fn take_ctrl_c(&mut self) {
        // No test may take over the console's Ctrl+C.
        #[cfg(test)]
        panic!("a test took over the real console's Ctrl+C");
        #[cfg(not(test))]
        if self.ctrl_c.is_none() {
            self.ctrl_c = Some(CtrlC::take(|line| eprintln!("gputuner: {line}")));
        }
    }

    fn interrupted(&self) -> bool {
        self.ctrl_c.as_ref().is_some_and(CtrlC::pressed)
    }

    fn note(&mut self, line: &str) {
        eprintln!("gputuner: {line}");
    }
}

/// How the watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The state has no calibration under way any more.
    Ended,
    /// Ctrl+C was pressed and `cancel_calibration` answered.
    Cancelled,
    /// The run's end time plus [`GRACE_S`] passed with it still under way.
    TimedOut,
}

impl Ending {
    /// The name `--json` gives it.
    fn wire(self) -> &'static str {
        match self {
            Self::Ended => "ended",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }
}

/// The state as the service sent it, and as the shared type.
struct Seen {
    raw: Value,
    state: BudgetState,
}

/// The outcome in `state` when it is this calibration's: the same step,
/// ended no earlier than `since_unix_s`.
fn outcome_of(
    state: &BudgetState,
    step: CalibrationStep,
    since_unix_s: u64,
) -> Option<&CalibrationOutcome> {
    state
        .last_calibration
        .as_ref()
        .filter(|outcome| outcome.step == step && outcome.at_unix_s >= since_unix_s)
}

/// Starts the calibration `step` through `source` and watches it in
/// `world` until it ends; returns the report. A calibration that did not
/// store a number (refused at its end, cancelled, or still under way at the
/// bound) is a [`CliError::CalibrationUnfinished`] carrying the report.
pub(crate) fn calibrate(
    source: &mut dyn Source,
    step: CalibrationStep,
    json: bool,
    world: &mut dyn World,
) -> Result<String, CliError> {
    world.take_ctrl_c();
    let sent_at = world.now_unix_s();
    let reply = source
        .call(Method::StartCalibration, json!({ "step": step_wire(step) }))
        .map_err(|error| explain_change(error, "starting a calibration"))?;
    let (raw, state) = state_of(&reply)?;
    let begun = state.calibration;
    // The outcome to look for is one from this run: of its step and not
    // from before its start, or, when the start's answer showed none under
    // way, not from before the moment the request was sent.
    let since = begun.map_or(sent_at, |run| run.started_at_unix_s);
    let bound = begun.map(|run| run.ends_at_unix_s.saturating_add(GRACE_S));
    if let Some(run) = &begun {
        world.note(&format!(
            "the calibration of {} began; it ends at {}. Ctrl+C cancels it",
            step_words(step),
            when::utc(run.ends_at_unix_s)
        ));
    }
    let mut points = Points::new(step, &state);
    let mut seen = Seen { raw, state };
    let mut shown: Option<CalibrationPhase> = None;
    let ending = loop {
        let Some(run) = seen.state.calibration else { break Ending::Ended };
        let now = world.now_unix_s();
        let phase_changed = shown != Some(run.phase);
        if phase_changed {
            world.note(&format!(
                "calibration of {}: {}, {}",
                step_words(run.step),
                phase_words(run.phase),
                text::left(&run, now)
            ));
            shown = Some(run.phase);
        }
        for line in points.notes(&seen.state, &run, now, phase_changed) {
            world.note(&line);
        }
        if world.interrupted() {
            seen = cancel(source, world, &seen, step)?;
            break Ending::Cancelled;
        }
        if bound.is_some_and(|bound| world.now_unix_s() >= bound) {
            break Ending::TimedOut;
        }
        world.sleep(POLL);
        if world.interrupted() {
            seen = cancel(source, world, &seen, step)?;
            break Ending::Cancelled;
        }
        match source.call(Method::GetBudget, json!({})).map_err(super::explain_read) {
            Ok(reply) => {
                let (raw, state) = state_of(&reply)?;
                seen = Seen { raw, state };
            }
            Err(error) => {
                let why = format!(
                    "the watch lost the service ({error}). The calibration of {} may still be \
                     under way; it ends by itself. 'gputuner budget' shows it, and 'gputuner \
                     budget cancel' cancels it",
                    step_words(step)
                );
                let now = world.now_unix_s();
                let report = report(source.name(), step, None, &seen, None, json, now);
                return Err(CliError::CalibrationUnfinished { report, why });
            }
        }
    };
    if ending == Ending::Ended && outcome_of(&seen.state, step, since).is_none() {
        if let Some(later) = await_outcome(source, world, step, since, bound) {
            seen = later;
        }
    }
    finish(source.name(), step, ending, &seen, since, json, world.now_unix_s())
}

/// The points of the CPU's curve as a watch says them. The state's phase
/// does not name a point: where the state's curve grows while the run is
/// under way, each new point is said with its cap and draw; where it does
/// not, the seconds left are said at each point's end on the run's clock
/// (the first point after [`CURVE_FIRST_POINT_SECONDS`], each later one
/// after [`CURVE_POINT_SECONDS`]). The reserve's calibration has no points.
struct Points {
    /// Whether the step measures the curve.
    curve: bool,
    /// The curve as last seen, in rising order of cap.
    seen: Vec<CurvePoint>,
    /// Whether the state has named a point during this run.
    named: bool,
    /// The newest point the run itself has named.
    last: Option<CurvePoint>,
    /// The run's clock: the end of the point under way, in seconds since
    /// 1970; `None` before the run has been seen.
    next_end: Option<u64>,
}

impl Points {
    /// The points before the first look: the curve in the start's answer
    /// (the one stored before this run, if any) is not this run's.
    fn new(step: CalibrationStep, state: &BudgetState) -> Self {
        Self {
            curve: step == CalibrationStep::CpuMinimum,
            seen: standing_text::rising(&state.cpu_curve),
            named: false,
            last: None,
            next_end: None,
        }
    }

    /// What to say of the points at `now`, with `state` and its `run` under
    /// way. `phase_said` tells that a line was said at this look already.
    fn notes(
        &mut self,
        state: &BudgetState,
        run: &CalibrationRun,
        now: u64,
        phase_said: bool,
    ) -> Vec<String> {
        if !self.curve {
            return Vec::new();
        }
        let what = step_words(run.step);
        if let Some(point) = run.last_point {
            // The run names its own points: each is said once, with the cap
            // the next is measured at.
            self.named = true;
            if self.last == Some(point) {
                return Vec::new();
            }
            self.last = Some(point);
            let next = run
                .cap_mhz
                .filter(|cap| *cap != point.cap_mhz)
                .map_or_else(String::new, |cap| format!("; now at {cap} MHz"));
            return vec![format!(
                "calibration of {what}: {} with every core busy{next}, at most {}",
                standing_text::point_text(&point),
                text::left(run, now)
            )];
        }
        let curve = standing_text::rising(&state.cpu_curve);
        if curve != self.seen {
            // The points this look adds: those past the part both share.
            let same = curve.iter().zip(&self.seen).take_while(|(a, b)| a == b).count();
            let lines: Vec<String> = curve[same..]
                .iter()
                .map(|point| {
                    format!(
                        "calibration of {what}: {} with every core busy, {}",
                        standing_text::point_text(point),
                        text::left(run, now)
                    )
                })
                .collect();
            self.seen = curve;
            // A curve that was only cleared names no point.
            if !lines.is_empty() {
                self.named = true;
                return lines;
            }
        }
        if self.named {
            return Vec::new();
        }
        let first_end =
            run.started_at_unix_s.saturating_add(u64::from(CURVE_FIRST_POINT_SECONDS));
        let mut end = self.next_end.unwrap_or(first_end);
        if now < end {
            self.next_end = Some(end);
            return Vec::new();
        }
        while end <= now {
            end = end.saturating_add(u64::from(CURVE_POINT_SECONDS.max(1)));
        }
        self.next_end = Some(end);
        if phase_said {
            return Vec::new();
        }
        vec![format!("calibration of {what}: {}, {}", phase_words(run.phase), text::left(run, now))]
    }
}

/// Once the run is gone from the state without this run's outcome: reads
/// `get_budget` again, once a [`POLL`], for at most [`OUTCOME_WAIT_S`] on
/// `world`'s clock and never past `bound`, and returns the first state that
/// carries the outcome. `None` when none came, when a read failed, when a
/// calibration is under way again, or when Ctrl+C was pressed (nothing is
/// under way to cancel).
fn await_outcome(
    source: &mut dyn Source,
    world: &mut dyn World,
    step: CalibrationStep,
    since: u64,
    bound: Option<u64>,
) -> Option<Seen> {
    let until = world.now_unix_s().saturating_add(OUTCOME_WAIT_S);
    let until = bound.map_or(until, |bound| until.min(bound));
    while world.now_unix_s() < until && !world.interrupted() {
        world.sleep(POLL);
        if world.interrupted() {
            return None;
        }
        let reply = source.call(Method::GetBudget, json!({})).ok()?;
        let (raw, state) = state_of(&reply).ok()?;
        if state.calibration.is_some() {
            return None;
        }
        if outcome_of(&state, step, since).is_some() {
            return Some(Seen { raw, state });
        }
    }
    None
}

/// Sends `cancel_calibration` after Ctrl+C and returns the state it
/// answered.
fn cancel(
    source: &mut dyn Source,
    world: &mut dyn World,
    seen: &Seen,
    step: CalibrationStep,
) -> Result<Seen, CliError> {
    world.note("Ctrl+C: cancelling the calibration...");
    match source.call(Method::CancelCalibration, json!({})) {
        Ok(reply) => {
            let (raw, state) = state_of(&reply)?;
            Ok(Seen { raw, state })
        }
        Err(error) => {
            let error = explain_change(error, "cancelling a calibration");
            let ends = seen
                .state
                .calibration
                .map_or_else(String::new, |run| format!(" at {}", when::utc(run.ends_at_unix_s)));
            let why = format!(
                "the calibration of {} could not be cancelled: {error}. It ends by itself{ends}; \
                 'gputuner budget cancel' cancels it",
                step_words(step)
            );
            let report = report(source.name(), step, None, seen, None, false, world.now_unix_s());
            Err(CliError::CalibrationUnfinished { report, why })
        }
    }
}

/// The report of a watch that ended as `ending`, and whether the command
/// did what it set out to do: only a calibration that stored a number did.
fn finish(
    name: &str,
    step: CalibrationStep,
    ending: Ending,
    seen: &Seen,
    since: u64,
    json: bool,
    now_unix_s: u64,
) -> Result<String, CliError> {
    let outcome = outcome_of(&seen.state, step, since);
    let report = report(name, step, Some(ending), seen, outcome, json, now_unix_s);
    let what = step_words(step);
    let why = match (ending, outcome) {
        (Ending::Ended, Some(outcome)) if outcome.stored => return Ok(report),
        (Ending::Ended, Some(_)) => format!("the calibration of {what} ended and stored nothing"),
        (Ending::Ended, None) => format!(
            "the calibration of {what} ended, but the service said nothing of what came of it; \
             'gputuner budget' shows the numbers"
        ),
        (Ending::Cancelled, _) => {
            format!("the calibration of {what} was cancelled; nothing was stored")
        }
        (Ending::TimedOut, _) => {
            let due = seen
                .state
                .calibration
                .map_or_else(String::new, |run| format!(" ({})", when::utc(run.ends_at_unix_s)));
            format!(
                "the calibration of {what} was still under way {GRACE_S} s after the time it was \
                 due to end{due}, and the command stopped watching. 'gputuner budget' shows it, \
                 and 'gputuner budget cancel' cancels it"
            )
        }
    };
    Err(CliError::CalibrationUnfinished { report, why })
}

/// The report: as `--json`, the service's state with the step, the ending
/// and the outcome; as text, a line on how it ended, the outcome's
/// sentence, and the numbers. `ending` is `None` when the watch stopped
/// before the calibration had ended.
fn report(
    name: &str,
    step: CalibrationStep,
    ending: Option<Ending>,
    seen: &Seen,
    outcome: Option<&CalibrationOutcome>,
    json: bool,
    now_unix_s: u64,
) -> String {
    if json {
        return pretty(&json!({
            "source": name,
            "action": "calibrate",
            "step": step_wire(step),
            "ended": ending.map(Ending::wire),
            "state": seen.raw,
            "outcome": outcome.map(|_| seen.raw["last_calibration"].clone()),
        }));
    }
    let what = step_words(step);
    let head = match (ending, outcome) {
        (Some(Ending::Ended), Some(outcome)) if outcome.stored => "ended; a number was stored",
        (Some(Ending::Ended), Some(_)) => "ended; nothing was stored",
        (Some(Ending::Ended), None) => "ended, but the service gave no outcome for it",
        (Some(Ending::Cancelled), _) => "cancelled with Ctrl+C",
        (Some(Ending::TimedOut), _) => {
            "still under way past its end time; the command stopped watching"
        }
        (None, _) => "the command stopped watching",
    };
    let mut out = format!("Calibration of {what} (source: {name}): {head}\n");
    if let Some(outcome) = outcome {
        out.push_str(&format!("  {}\n", outcome.text));
    }
    if step == CalibrationStep::Reserve {
        out.push_str("Plug the power adapter in again.\n");
    }
    out.push('\n');
    out.push_str(&text::show(name, &seen.state, now_unix_s));
    out
}

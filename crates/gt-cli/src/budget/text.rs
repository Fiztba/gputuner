//! What the `budget` commands print for people, rendered from the state the
//! service or the engine answered (`BudgetState` on the wire).

use std::fmt::Write as _;

use gt_core::budget::{
    watts_text, BudgetState, CalibrationOutcome, CalibrationPhase, CalibrationRun, CalibrationStep,
    curve_headroom_mw, Reserve, ReserveOrigin, CALIBRATION_BATTERY_MIN_PERCENT, CLAMP_BAND_PER_10000,
    CURVE_STEP_MHZ, RESERVE_PHASE_SECONDS,
};

use crate::source::DIRECT;
use crate::tune::when;

use super::{
    clamp_text, guard_text, standing_text, CALIBRATE_CPU, CALIBRATE_CURVE, CALIBRATE_RESERVE,
};

/// What the numbers are for, said once under the heading while the budget
/// is off: only then is nothing limited by them.
pub(crate) const WHAT_THEY_ARE_FOR: &str = "These numbers are for keeping the whole machine \
                                            within what the power adapter gives, so that the \
                                            battery does not drain while it is plugged in; \
                                            nothing is limited by them yet.";

/// What the numbers are for, said once under the heading while the budget
/// is on.
pub(crate) const WHAT_THEY_DO: &str = "These numbers keep the whole machine within what the \
                                       power adapter gives, so that the battery does not drain \
                                       while it is plugged in: the budget is on.";

/// Said under the heading when the in-process engine answers.
pub(crate) const DIRECT_NOTE: &str = "The in-process engine stores nothing, switches nothing \
                                      and runs no calibration: measuring, entering, switching or \
                                      cancelling needs the installed GPUTuner service (to install it: gputuner \
                                      service install, from an administrator terminal).";

/// How to store the adapter rating.
const SET_RATING: &str = "gputuner adapter set <watts>";
/// How to enter a reserve.
const ENTER_RESERVE: &str = "gputuner budget reserve <watts>";

/// Milliwatts as `31.0 W`.
pub(crate) fn watts(mw: u32) -> String {
    format!("{} W", watts_text(i64::from(mw)))
}

/// The step in a sentence's words.
pub(crate) fn step_words(step: CalibrationStep) -> &'static str {
    match step {
        CalibrationStep::CpuMinimum => "the CPU's curve",
        CalibrationStep::Reserve => "the system reserve",
    }
}

/// The phase in a sentence's words.
pub(crate) fn phase_words(phase: CalibrationPhase) -> &'static str {
    match phase {
        CalibrationPhase::Idle => "with the machine idle",
        CalibrationPhase::Loaded => "with every core busy",
    }
}

/// How long is left of a run at `now_unix_s`: `70 s left`, or that its end
/// time has passed.
pub(crate) fn left(run: &CalibrationRun, now_unix_s: u64) -> String {
    match run.ends_at_unix_s.checked_sub(now_unix_s) {
        Some(seconds) if seconds > 0 => format!("{seconds} s left"),
        _ => "its end time has passed".to_owned(),
    }
}

/// The line of a calibration under way.
pub(crate) fn run_line(run: &CalibrationRun, now_unix_s: u64) -> String {
    format!(
        "{}, {}, {} (began {}, ends {})",
        step_words(run.step),
        phase_words(run.phase),
        left(run, now_unix_s),
        when::utc(run.started_at_unix_s),
        when::utc(run.ends_at_unix_s)
    )
}

/// A moment with how long ago it was.
pub(crate) fn moment(at_unix_s: u64, now_unix_s: u64) -> String {
    when::moment(&serde_json::json!(at_unix_s), now_unix_s)
}

/// The lines of the system reserve.
fn reserve_lines(out: &mut String, reserve: Option<&Reserve>, now_unix_s: u64) {
    let Some(reserve) = reserve else {
        let _ = writeln!(out, "  system reserve: not stored");
        return;
    };
    let at = moment(reserve.at_unix_s, now_unix_s);
    let figures = match (reserve.idle_mw, reserve.loaded_mw) {
        (Some(idle), Some(loaded)) => Some(format!(
            "{} with the machine idle and {} with every core busy",
            watts(idle),
            watts(loaded)
        )),
        _ => None,
    };
    match reserve.origin {
        ReserveOrigin::Measured => {
            let _ = writeln!(out, "  system reserve: {}, measured {at}", watts(reserve.mw));
            if let Some(figures) = figures {
                let _ = writeln!(out, "    {figures}; the higher of the two is used");
            }
        }
        ReserveOrigin::Entered => {
            let _ = writeln!(out, "  system reserve: {}, entered by hand {at}", watts(reserve.mw));
            if let Some(figures) = figures {
                let _ = writeln!(out, "    the calibration before it measured {figures}");
            }
        }
    }
    if reserve.gpu_uncounted {
        let _ = writeln!(
            out,
            "    a GPU's draw could not be read during the calibration, so it is counted into \
             the reserve, which is therefore higher than it is"
        );
    }
}

/// The line of the CPU minimum.
fn cpu_minimum_lines(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    let Some(minimum) = &state.cpu_minimum else {
        let _ = writeln!(out, "  CPU minimum: not measured");
        return;
    };
    let _ = writeln!(
        out,
        "  CPU minimum: {} with every core busy and the cap at {} MHz, measured {}",
        watts(minimum.mw),
        minimum.cap_mhz,
        moment(minimum.at_unix_s, now_unix_s)
    );
    let _ = writeln!(out, "    without the cap: {}", watts(minimum.uncapped_mw));
}

/// The lines of what is still missing, each with the command that gives it.
fn missing_lines(out: &mut String, state: &BudgetState) {
    let mut missing = Vec::new();
    if state.adapter_rating_mw.is_none() {
        missing.push(format!(
            "the adapter rating: store the watts on the adapter's label with '{SET_RATING}'"
        ));
    }
    if state.reserve.is_none() {
        missing.push(format!(
            "the system reserve: measure it on battery with 'gputuner {CALIBRATE_RESERVE}', or \
             enter it with '{ENTER_RESERVE}'"
        ));
    }
    if state.cpu_curve.is_empty() {
        missing.push(format!(
            "the CPU's curve: measure it on mains with 'gputuner {CALIBRATE_CPU}' (its first \
             point is the CPU minimum)"
        ));
    }
    if missing.is_empty() {
        let _ = writeln!(out, "  still missing: nothing");
        return;
    }
    let _ = writeln!(out, "  still missing:");
    for line in missing {
        let _ = writeln!(out, "    {line}");
    }
}

/// The line of how a calibration ended, and its sentence.
pub(crate) fn outcome_lines(out: &mut String, outcome: &CalibrationOutcome, now_unix_s: u64) {
    let stored = if outcome.stored { "a number was stored" } else { "nothing was stored" };
    let _ = writeln!(
        out,
        "  newest calibration: {}, ended {}; {stored}",
        step_words(outcome.step),
        moment(outcome.at_unix_s, now_unix_s)
    );
    let _ = writeln!(out, "    {}", outcome.text);
}

/// The lines of a state, under whatever heading the command gave.
pub(crate) fn state_lines(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    if let Some(why) = &state.file_unread {
        unread_lines(out, state, why);
        return;
    }
    clamp_text::switch_line(out, state);
    match state.adapter_rating_mw {
        Some(mw) => {
            let _ = writeln!(out, "  adapter rating: {}", watts(mw));
        }
        None => {
            let _ = writeln!(out, "  adapter rating: not stored (store it with: {SET_RATING})");
        }
    }
    clamp_text::limit_line(out, state);
    guard_text::limit_in_use_lines(out, state, now_unix_s);
    reserve_lines(out, state.reserve.as_ref(), now_unix_s);
    cpu_minimum_lines(out, state, now_unix_s);
    standing_text::curve_line(out, state, now_unix_s);
    clamp_text::clamp_lines(out, state);
    guard_text::guard_lines(out, state, now_unix_s);
    missing_lines(out, state);
    match &state.calibration {
        Some(run) => {
            let _ = writeln!(out, "  calibration under way: {}", run_line(run, now_unix_s));
            let _ = writeln!(out, "    to cancel it: gputuner budget cancel");
        }
        None => {
            let _ = writeln!(out, "  calibration under way: none");
        }
    }
    match &state.last_calibration {
        Some(outcome) => outcome_lines(out, outcome, now_unix_s),
        None => {
            let _ = writeln!(out, "  newest calibration: none has run");
        }
    }
}

/// The lines of a state whose numbers' file could not be read: one sentence
/// in place of "off" and of every "not stored", then the adapter rating,
/// which is kept elsewhere. An older service sends no such field and is
/// shown as before.
fn unread_lines(out: &mut String, state: &BudgetState, why: &str) {
    let _ = writeln!(
        out,
        "  budget: not known, because {why}; the numbers stored in the file are not lost, and the \
         file is read again by itself every few seconds; until then nothing can be switched, entered or measured, \
         so do not enter or measure them again"
    );
    match state.adapter_rating_mw {
        Some(mw) => {
            let _ = writeln!(out, "  adapter rating: {}", watts(mw));
        }
        None => {
            let _ = writeln!(out, "  adapter rating: not stored (store it with: {SET_RATING})");
        }
    }
}

/// The heading of every text, with what the numbers are for (that nothing
/// is limited by them only while the budget is off), and the note of the
/// in-process engine when it answered.
pub(crate) fn heading(out: &mut String, source: &str, state: &BudgetState) {
    let _ = writeln!(out, "GPUTuner adapter power budget (source: {source})");
    let what = if state.enabled { WHAT_THEY_DO } else { WHAT_THEY_ARE_FOR };
    let _ = writeln!(out, "{what}");
    if source == DIRECT {
        let _ = writeln!(out, "{DIRECT_NOTE}");
    }
}

/// `budget`: the numbers.
pub fn show(source: &str, state: &BudgetState, now_unix_s: u64) -> String {
    let mut out = String::new();
    heading(&mut out, source, state);
    state_lines(&mut out, state, now_unix_s);
    out
}

/// How near the allowance the curve's calibration goes, in words: the
/// headroom for the total draw limit in use of `state`, with the rule it
/// comes from ("no closer to the allowance than 15.0 W, which is 5 % of
/// the total draw limit in use of 300.0 W"); without a state or a limit
/// in use, the rule alone ("no closer to the allowance than 5 % of the
/// total draw limit").
fn headroom_words(state: Option<&BudgetState>) -> String {
    // The headroom is two of the clamp's bands (`curve_headroom_mw`).
    let per_10000 = 2 * CLAMP_BAND_PER_10000;
    let percent = if per_10000 % 100 == 0 {
        format!("{} %", per_10000 / 100)
    } else {
        format!("{}.{} %", per_10000 / 100, per_10000 % 100 / 10)
    };
    match state.and_then(guard_text::limit_in_use) {
        Some(limit) => format!(
            "no closer to the allowance than {}, which is {percent} of the total draw limit in use of {}",
            watts(curve_headroom_mw(limit)),
            watts(limit)
        ),
        None => format!("no closer to the allowance than {percent} of the total draw limit"),
    }
}

/// `budget calibrate <step>` without `--yes`: what the step does and what
/// the user has to do first. Nothing was sent. `state` is the budget as
/// the service gave it, where it was read; the headroom is said for its
/// limit in use, and without one by its rule.
pub fn before_start(step: CalibrationStep, state: Option<&BudgetState>) -> String {
    let mut out = String::new();
    match step {
        CalibrationStep::CpuMinimum => {
            let _ = writeln!(out, "Calibration of the CPU's curve: nothing was started.");
            let _ = writeln!(
                out,
                "What it does: on mains, the service first sets the cap on the processor's \
                 frequency to its floor. Then it keeps every core busy and raises the cap step by \
                 step, {CURVE_STEP_MHZ} MHz at a time, reading what the CPU package draws at each \
                 cap, until the cap no longer holds the CPU down or the machine comes near what \
                 the adapter gives (the CPU and the GPUs together {}). \
                 That takes up to about three minutes. The machine is slow at first and the fans \
                 rise. Then the load is stopped and the cap taken away again.",
                headroom_words(state)
            );
            let _ = writeln!(
                out,
                "What it is for: the draws at each cap are the CPU's curve, from which the budget \
                 finds the cap that holds the CPU to its share; the first of them, at the floor, \
                 is the CPU minimum."
            );
            let _ = writeln!(
                out,
                "Measure it in the state in which this machine draws the most: its highest \
                 performance mode in the manufacturer's program, and any external cooler or dock \
                 that lets it draw more attached. A curve measured while the machine holds the \
                 CPU down says too little about the days when it does not; the budget never sets \
                 its cap above the point where the curve stopped rising."
            );
            let _ = writeln!(
                out,
                "Before you start: plug the power adapter in and leave it in. Close every game and \
                 every program that uses the GPU: the calibration is refused while the GPU is \
                 busy. A cap set with 'gputuner cpu-cap set' must be cleared first (gputuner \
                 cpu-cap clear)."
            );
            let _ = writeln!(
                out,
                "To start it: gputuner {CALIBRATE_CPU} --yes (or gputuner {CALIBRATE_CURVE} --yes, \
                 the same step; needs the installed GPUTuner service; it waits until the \
                 calibration ends, and Ctrl+C cancels it)"
            );
        }
        CalibrationStep::Reserve => {
            let half = RESERVE_PHASE_SECONDS;
            let _ = writeln!(out, "Calibration of the system reserve: nothing was started.");
            let _ = writeln!(
                out,
                "What it does: on battery, the battery's discharge is the whole machine's draw. \
                 The service reads it and takes away what the CPU package and the GPUs draw, \
                 for about {half} s with the machine idle and then about {half} s with every core \
                 busy: about a minute and a half in all. The higher of the two figures is stored."
            );
            let _ = writeln!(
                out,
                "Before you start: unplug the power adapter; set the screen as you use it; leave \
                 the machine alone until it ends. The battery must hold at least \
                 {CALIBRATION_BATTERY_MIN_PERCENT} %. Plug the adapter in again afterwards."
            );
            let _ = writeln!(
                out,
                "To start it: gputuner {CALIBRATE_RESERVE} --yes (needs the installed GPUTuner \
                 service; it waits until the calibration ends, and Ctrl+C cancels it)"
            );
        }
    }
    out
}

/// `budget cancel`: what was cancelled, or that nothing was under way,
/// then the numbers. `before` is the state read just before the cancel was
/// sent, when it could be read.
pub fn cancelled(
    source: &str,
    before: Option<&BudgetState>,
    state: &BudgetState,
    now_unix_s: u64,
) -> String {
    let mut out = String::new();
    match before.map(|before| before.calibration) {
        Some(Some(run)) if state.calibration.is_none() => {
            let _ = writeln!(
                out,
                "calibration of {} cancelled, source: {source}",
                step_words(run.step)
            );
        }
        Some(None) => {
            let _ = writeln!(out, "no calibration was under way, source: {source}");
            let _ = writeln!(out, "  nothing was changed");
        }
        _ if state.calibration.is_some() => {
            let _ = writeln!(
                out,
                "the service answered, but a calibration is still under way (source: {source})"
            );
        }
        _ => {
            let _ = writeln!(out, "cancel sent, source: {source}; no calibration is under way now");
        }
    }
    let _ = writeln!(out);
    heading(&mut out, source, state);
    state_lines(&mut out, state, now_unix_s);
    out
}

/// `budget reserve <watts>` and `budget reserve clear`: what the service
/// stored, as it answered, then the numbers. `sent` is what was asked for.
pub fn reserve_set(
    source: &str,
    sent: Option<u32>,
    state: &BudgetState,
    now_unix_s: u64,
) -> String {
    let mut out = String::new();
    match (sent, &state.reserve) {
        (Some(_), Some(reserve)) if reserve.origin == ReserveOrigin::Entered => {
            let _ = writeln!(
                out,
                "system reserve stored, source: {source}: {}, entered by hand",
                watts(reserve.mw)
            );
        }
        (None, None) => {
            let _ = writeln!(out, "system reserve forgotten, source: {source}");
        }
        (Some(_), _) => {
            let _ = writeln!(
                out,
                "the service answered, but no reserve entered by hand is stored (source: {source})"
            );
        }
        (None, Some(_)) => {
            let _ = writeln!(
                out,
                "the service answered, but a system reserve is still stored (source: {source})"
            );
        }
    }
    let _ = writeln!(out);
    heading(&mut out, source, state);
    state_lines(&mut out, state, now_unix_s);
    out
}

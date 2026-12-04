//! What the `budget` commands print for people, rendered from the state the
//! service or the engine answered (`BudgetState` on the wire). The owner
//! found the earlier texts "way too verbose": every sentence here is short,
//! and `budget` prints five things, in this order and no more (the brief
//! of P54-R2): on or off with the guard; the measured total against the
//! limit; the rating, the limit and the reserve; the newest drain; what is
//! missing.

use std::fmt::Write as _;

use gt_core::budget::{
    watts_text, BudgetState, CalibrationPhase, CalibrationRun, CalibrationStep, MeasuredTotal,
    Reserve, ReserveOrigin, CALIBRATION_BATTERY_MIN_PERCENT, RESERVE_PHASE_SECONDS,
};
use gt_core::guard::{holds_words, Drain, DrainSign, GuardState, GuardStatus};

use crate::source::DIRECT;
use crate::tune::when;

use super::CALIBRATE_RESERVE;

/// Said under the heading when the in-process engine answers.
pub(crate) const DIRECT_NOTE: &str =
    "The in-process engine changes nothing. Changes need the installed service.";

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
        CalibrationStep::Reserve => "the system reserve",
    }
}

/// The phase in a sentence's words.
pub(crate) fn phase_words(phase: CalibrationPhase) -> &'static str {
    match phase {
        CalibrationPhase::Idle => "idle",
        CalibrationPhase::Loaded => "every core busy",
    }
}

/// How long is left of a run at `now_unix_s`: `70 s left`, or that its end
/// time has passed.
pub(crate) fn left(run: &CalibrationRun, now_unix_s: u64) -> String {
    match run.ends_at_unix_s.checked_sub(now_unix_s) {
        Some(seconds) if seconds > 0 => format!("{seconds} s left"),
        _ => "past its end time".to_owned(),
    }
}

/// A moment with how long ago it was.
pub(crate) fn moment(at_unix_s: u64, now_unix_s: u64) -> String {
    when::moment(&serde_json::json!(at_unix_s), now_unix_s)
}

/// The time of day of a moment, `14:03 UTC`.
fn clock(unix_s: u64) -> String {
    let full = when::utc(unix_s);
    // `2026-11-12 14:03:22 UTC`: the hour and minute.
    full.get(11..16).map_or(full.clone(), |hm| format!("{hm} UTC"))
}

/// Line 1: on or off, and the guard.
pub(crate) fn guard_line(state: &BudgetState) -> String {
    if !state.enabled {
        return "Budget: off.".to_owned();
    }
    format!("Budget: on. Guard: {}", guard_words(&state.guard))
}

/// What the guard is doing, as the end of line 1.
pub(crate) fn guard_words(guard: &GuardState) -> String {
    let holds = guard.hold.as_ref().map(|hold| holds_words(&hold.classes)).unwrap_or_default();
    match guard.status {
        GuardStatus::Off => "off.".to_owned(),
        GuardStatus::Watching => "watching.".to_owned(),
        GuardStatus::Settling => match guard.settling_until_unix_s {
            Some(until) => format!("settling until {}.", clock(until)),
            None => "settling.".to_owned(),
        },
        GuardStatus::SteppingDown => format!("stepping down: {holds}."),
        GuardStatus::Holding => {
            let hold = guard.hold.as_ref();
            let wait = hold.map_or(String::new(), |hold| format!(" Wait {} s", hold.stay_s));
            let rises = hold
                .and_then(|hold| hold.rises_at_unix_s)
                .map_or(String::new(), |at| format!(", rises at {}", clock(at)));
            format!("holding: {holds}.{wait}{rises}.")
        }
        GuardStatus::Rising => format!("rising: {holds}."),
        GuardStatus::CannotWatch => match &guard.reason {
            Some(why) => format!("cannot watch. {why}"),
            None => "cannot watch.".to_owned(),
        },
    }
}

/// Line 2: the measured total against the limit, with its three parts.
pub(crate) fn total_line(measured: Option<&MeasuredTotal>) -> String {
    let Some(m) = measured else {
        return "Total: needs a rating and a reserve.".to_owned();
    };
    let known = |mw: Option<u32>| mw.map_or_else(|| "not read".to_owned(), watts);
    let total = m.total_mw.map_or_else(|| "not known".to_owned(), watts);
    let mut gpus = known(m.gpus_mw);
    if !m.gpus_at_limit.is_empty() {
        let names: Vec<String> = m.gpus_at_limit.iter().map(ToString::to_string).collect();
        let _ = write!(gpus, " ({} at limit)", names.join(", "));
    }
    format!(
        "Total: {total} of {}. CPU {}, GPUs {gpus}, reserve {}.",
        watts(m.limit_mw),
        known(m.cpu_mw),
        watts(m.reserve_mw)
    )
}

/// The rating's line.
fn rating_line(state: &BudgetState) -> String {
    match state.adapter_rating_mw {
        Some(mw) => format!("Rating: {}.", watts(mw)),
        None => format!("Rating: none. Set it: {SET_RATING}"),
    }
}

/// The limit's line.
fn limit_line(state: &BudgetState) -> String {
    match (state.total_draw_limit_mw, state.limit_in_use_mw) {
        (Some(own), _) => format!("Limit: {}, your own.", watts(own)),
        (None, Some(rating)) => format!("Limit: {}, the rating.", watts(rating)),
        (None, None) => "Limit: the rating, once stored.".to_owned(),
    }
}

/// The reserve's line.
fn reserve_line(reserve: Option<&Reserve>) -> String {
    match reserve {
        Some(reserve) => {
            let how = match reserve.origin {
                ReserveOrigin::Measured => "measured",
                ReserveOrigin::Entered => "entered",
            };
            let high = if reserve.gpu_uncounted { " Too high: a GPU's draw is counted in." } else { "" };
            format!("Reserve: {}, {how}.{high}", watts(reserve.mw))
        }
        None => format!("Reserve: none. Measure it: gputuner {CALIBRATE_RESERVE}, or {ENTER_RESERVE}"),
    }
}

/// The newest drain, and on a line of its own how low its hold went.
pub(crate) fn drain_line(drain: Option<&Drain>, now_unix_s: u64) -> String {
    let Some(drain) = drain else { return "Newest drain: none.".to_owned() };
    let sign = match drain.sign {
        DrainSign::Sag => "a sag",
        DrainSign::Discharging => "discharge on mains",
    };
    let total = drain.total_mw.map_or(String::new(), |mw| format!(" at {}", watts(mw)));
    let lowest = if drain.lowest.is_empty() {
        String::new()
    } else {
        format!("\nLowest hold: {}.", holds_words(&drain.lowest))
    };
    format!("Newest drain: {sign}{total}, {}.{lowest}", moment(drain.at_unix_s, now_unix_s))
}

/// The lines of a state, under whatever heading the command gave.
pub(crate) fn state_lines(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    if let Some(why) = &state.file_unread {
        let _ = writeln!(out, "Budget: not known. {why}");
        let _ = writeln!(out, "It is read again every few seconds. Nothing is lost.");
        let _ = writeln!(out, "{}", rating_line(state));
        return;
    }
    let _ = writeln!(out, "{}", guard_line(state));
    let _ = writeln!(out, "{}", total_line(state.measured.as_ref()));
    let _ = writeln!(out, "{}", rating_line(state));
    let _ = writeln!(out, "{}", limit_line(state));
    let _ = writeln!(out, "{}", reserve_line(state.reserve.as_ref()));
    if let Some(run) = &state.calibration {
        let _ = writeln!(out, "Calibration: {}, {}.", phase_words(run.phase), left(run, now_unix_s));
    }
    let _ = writeln!(out, "{}", drain_line(state.guard.last_drain.as_ref(), now_unix_s));
    if !state.missing.is_empty() {
        let _ = writeln!(out, "Missing: {}", state.missing.join(" "));
    }
}

/// The heading of every text, and the note of the in-process engine when
/// it answered.
pub(crate) fn heading(out: &mut String, source: &str) {
    let _ = writeln!(out, "Adapter budget (source: {source})");
    if source == DIRECT {
        let _ = writeln!(out, "{DIRECT_NOTE}");
    }
}

/// `budget`: the numbers.
pub fn show(source: &str, state: &BudgetState, now_unix_s: u64) -> String {
    let mut out = String::new();
    heading(&mut out, source);
    state_lines(&mut out, state, now_unix_s);
    out
}

/// A change's first line, a blank line, then the numbers.
fn after(first: String, source: &str, state: &BudgetState, now_unix_s: u64) -> String {
    let mut out = first;
    out.push_str("\n\n");
    out.push_str(&show(source, state, now_unix_s));
    out
}

/// `budget calibrate reserve` without `--yes`: what it does and what to do
/// first. Nothing was sent.
pub fn before_start(step: CalibrationStep, _state: Option<&BudgetState>) -> String {
    let mut out = String::new();
    match step {
        CalibrationStep::Reserve => {
            let half = RESERVE_PHASE_SECONDS;
            let _ = writeln!(out, "Calibration of the system reserve. Nothing was started.");
            let _ = writeln!(out, "On battery, it reads the machine's draw beside the CPU and the GPUs.");
            let _ = writeln!(out, "{half} s idle, then {half} s with every core busy. The higher figure is kept.");
            let _ = writeln!(
                out,
                "First: unplug the adapter. The battery needs {CALIBRATION_BATTERY_MIN_PERCENT} % or more."
            );
            let _ = writeln!(out, "Start: gputuner {CALIBRATE_RESERVE} --yes (Ctrl+C cancels)");
        }
    }
    out
}

/// `budget cancel`: what was cancelled, or that nothing was under way,
/// then the numbers. `before` is the state read just before the cancel was
/// sent, when it could be read.
pub fn cancelled(source: &str, before: Option<&BudgetState>, state: &BudgetState, now_unix_s: u64) -> String {
    let first = match before.map(|before| before.calibration) {
        Some(Some(_)) if state.calibration.is_none() => "Calibration cancelled.".to_owned(),
        Some(None) => "No calibration was under way.".to_owned(),
        _ if state.calibration.is_some() => "A calibration is still under way.".to_owned(),
        _ => "Cancel sent. No calibration is under way.".to_owned(),
    };
    after(first, source, state, now_unix_s)
}

/// `budget reserve <watts>` and `budget reserve clear`: what the service
/// stored, as it answered, then the numbers. `sent` is what was asked for.
pub fn reserve_set(source: &str, sent: Option<u32>, state: &BudgetState, now_unix_s: u64) -> String {
    let first = match (sent, &state.reserve) {
        (Some(_), Some(reserve)) if reserve.origin == ReserveOrigin::Entered => {
            format!("Reserve stored: {}.", watts(reserve.mw))
        }
        (None, None) => "Reserve cleared.".to_owned(),
        (Some(_), _) => "The service answered, but stored no entered reserve.".to_owned(),
        (None, Some(_)) => "The service answered, but a reserve is still stored.".to_owned(),
    };
    after(first, source, state, now_unix_s)
}

/// `budget on` and `budget off`: what the service answered, then the
/// numbers. `sent` is what was asked for.
pub fn enabled_set(source: &str, sent: bool, state: &BudgetState, now_unix_s: u64) -> String {
    let first = match (sent, state.enabled) {
        (true, true) => "Budget switched on.",
        (false, false) => "Budget switched off.",
        (true, false) => "The service answered, but the budget is off.",
        (false, true) => "The service answered, but the budget is still on.",
    };
    after(first.to_owned(), source, state, now_unix_s)
}

/// `budget limit <watts>` and `budget limit clear`: what the service
/// stored, as it answered, then the numbers. `sent` is what was asked for.
pub fn limit_set(source: &str, sent: Option<u32>, state: &BudgetState, now_unix_s: u64) -> String {
    let first = match (sent, state.total_draw_limit_mw) {
        (Some(_), Some(stored)) => format!("Limit stored: {}.", watts(stored)),
        (None, None) => "Limit cleared. The rating is used.".to_owned(),
        (Some(_), None) => "The service answered, but stored no limit.".to_owned(),
        (None, Some(_)) => "The service answered, but a limit is still stored.".to_owned(),
    };
    after(first, source, state, now_unix_s)
}

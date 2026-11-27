//! What the `budget` commands print of the clamp (`docs/ARCHITECTURE.md`,
//! "The clamp"): whether the budget is on, the total draw limit in use, the
//! allowance with its arithmetic, the CPU's share and the standing cap
//! ([`standing_text`]), what the clamp is doing, the draws it steers by, the
//! cap it holds, the highest draw seen at the floor and the sustained limit
//! that would fit. Rendered from the state the service or the engine
//! answered; nothing here judges a number.

use std::fmt::Write as _;

use gt_core::budget::{
    allowance_mw, BudgetState, ClampState, ClampStatus, FittingNone, CLAMP_AVERAGE_READINGS,
};

use super::{guard_text, standing_text};
use super::text::{heading, state_lines, watts};

/// How to switch the budget on.
const SWITCH_ON: &str = "gputuner budget on";
/// How to switch the budget off.
const SWITCH_OFF: &str = "gputuner budget off";
/// How to set a total draw limit below the rating.
const SET_LIMIT: &str = "gputuner budget limit <watts>";
/// How to go by the adapter's rating again.
const CLEAR_LIMIT: &str = "gputuner budget limit clear";

/// Said under the fitting sustained limit: who sets it.
pub(crate) const NOT_SET_HERE: &str = "GPUTuner does not set that limit: the manufacturer's \
                                       program does, where the machine has one";

/// The line that says whether the budget is on, and how to change that.
pub(crate) fn switch_line(out: &mut String, state: &BudgetState) {
    if state.enabled {
        let _ = writeln!(out, "  budget: on (to switch it off: {SWITCH_OFF})");
    } else {
        let _ = writeln!(
            out,
            "  budget: off (to switch it on: {SWITCH_ON}; it needs the adapter rating, a system \
             reserve, the CPU's curve and an energy meter)"
        );
    }
}

/// The line of the total draw limit in use: the user's own, or the
/// adapter's rating.
pub(crate) fn limit_line(out: &mut String, state: &BudgetState) {
    match (state.total_draw_limit_mw, state.adapter_rating_mw) {
        (Some(own), Some(rating)) => {
            let _ = writeln!(
                out,
                "  total draw limit: {}, set by hand (the adapter's rating: {}; to go by the \
                 rating: {CLEAR_LIMIT})",
                watts(own),
                watts(rating)
            );
        }
        (Some(own), None) => {
            let _ = writeln!(
                out,
                "  total draw limit: {}, set by hand (no adapter rating is stored)",
                watts(own)
            );
        }
        (None, Some(rating)) => {
            let _ = writeln!(
                out,
                "  total draw limit: {}, the adapter's rating (a lower one: {SET_LIMIT})",
                watts(rating)
            );
        }
        (None, None) => {
            let _ =
                writeln!(out, "  total draw limit: not known until the adapter rating is stored");
        }
    }
}

/// The line of the allowance, with its arithmetic: the total draw limit in
/// use less the system reserve. The service's figure where it gave one;
/// the same rule otherwise, so that it is said also while the budget is off.
fn allowance_line(out: &mut String, state: &BudgetState) {
    let limit = guard_text::limit_in_use(state);
    let reserve = state.reserve.as_ref().map(|reserve| reserve.mw);
    // The arithmetic names the limit in use; when the drain guard's is the
    // one, it says so.
    let learned = if guard_text::learned_in_use(state).is_some() {
        ", the limit the drain guard learned,"
    } else {
        ""
    };
    let (Some(limit), Some(reserve)) = (limit, reserve) else {
        let _ = writeln!(
            out,
            "  allowance for the CPU and the GPUs: not known until the adapter rating and the \
             system reserve are stored"
        );
        return;
    };
    match state.clamp.allowance_mw.or_else(|| allowance_mw(limit, reserve)) {
        Some(allowance) => {
            let _ = writeln!(
                out,
                "  allowance for the CPU and the GPUs: {} ({}{learned} less the reserve of {})",
                watts(allowance),
                watts(limit),
                watts(reserve)
            );
        }
        None => {
            let _ = writeln!(
                out,
                "  allowance for the CPU and the GPUs: none: the total draw limit of {}{learned} is \
                 not above the reserve of {}",
                watts(limit),
                watts(reserve)
            );
        }
    }
}

/// What the clamp is doing, in one sentence per status.
pub(crate) fn status_sentence(clamp: &ClampState) -> String {
    let reason = || clamp.reason.clone().unwrap_or_else(|| "the service gave no reason".to_owned());
    match clamp.status {
        ClampStatus::Off => "off: the budget is switched off and holds nothing down".to_owned(),
        ClampStatus::Unavailable => {
            format!("on, but it cannot act on this machine: {}", reason())
        }
        ClampStatus::OnBattery => "on, and doing nothing: the machine runs on battery, and the cap \
                                   on the processor's frequency is a mains value"
            .to_owned(),
        ClampStatus::Idle => {
            "on, and holding nothing down: the draw is within the allowance with no cap".to_owned()
        }
        ClampStatus::Holding => "on, and holding the CPU down with a cap on the processor's \
                                 frequency; the CPU's share is kept approximately"
            .to_owned(),
        ClampStatus::AtFloor => {
            let by = clamp
                .over_by_mw
                .map_or_else(|| "an amount the service did not give".to_owned(), watts);
            format!(
                "on, with the cap at its floor and the draw still over the allowance by {by}: the \
                 budget cannot be met by the CPU alone"
            )
        }
        ClampStatus::LetGo => format!(
            "on, but it has let go: the cap stays where it stands, and nothing is steered until the \
             reading is back: {}",
            reason()
        ),
    }
}

/// The line of the draws the clamp steers by, with their sum where both are
/// known. Nothing when neither is.
fn draws_line(out: &mut String, clamp: &ClampState) {
    if clamp.cpu_mw.is_none() && clamp.gpus_mw.is_none() {
        return;
    }
    let cpu = clamp.cpu_mw.map_or_else(|| "not read".to_owned(), watts);
    let gpus = clamp.gpus_mw.map_or_else(|| "not read".to_owned(), watts);
    let together = match (clamp.cpu_mw, clamp.gpus_mw) {
        (Some(cpu), Some(gpus)) => format!(", together {}", watts(cpu.saturating_add(gpus))),
        _ => String::new(),
    };
    let _ = writeln!(
        out,
        "  draws it steers by (each the average of the last {CLAMP_AVERAGE_READINGS} readings): \
         CPU package {cpu}, GPUs {gpus}{together}"
    );
}

/// The lines of the sustained limit that would fit beside the GPUs' limits
/// in force, and who sets it. While the budget is off the service works
/// none out, and nothing is said.
fn fitting_lines(out: &mut String, state: &BudgetState) {
    match state.clamp.fitting_sustained_mw {
        Some(0) => {
            let _ = writeln!(
                out,
                "  sustained limit that would fit beside the GPUs' limits in force: none: those \
                 limits take the whole allowance"
            );
        }
        Some(mw) => {
            let _ = writeln!(
                out,
                "  sustained limit that would fit beside the GPUs' limits in force: {} (the \
                 allowance less those limits)",
                watts(mw)
            );
            let _ = writeln!(out, "    {NOT_SET_HERE}");
        }
        None if state.enabled => {
            // Which of the cases it is, where the service says; an older
            // one does not, and all of them are named.
            let why = match state.clamp.fitting_none {
                Some(FittingNone::NothingLeft) => {
                    "none fits: nothing is left of the allowance beside those limits"
                }
                Some(FittingNone::LimitNotKnown) => {
                    "not known: a GPU's power limit in force could not be read"
                }
                Some(FittingNone::AllowanceNotKnown) => "not known: the allowance is not known",
                None => {
                    "none can be given: nothing is left of the allowance beside those limits, or \
                     one of them or the allowance is not known"
                }
            };
            let _ = writeln!(
                out,
                "  sustained limit that would fit beside the GPUs' limits in force: {why}"
            );
        }
        None => {}
    }
}

/// The lines of the allowance and of the clamp, after the numbers.
pub(crate) fn clamp_lines(out: &mut String, state: &BudgetState) {
    let clamp = &state.clamp;
    allowance_line(out, state);
    standing_text::share_and_standing_lines(out, state);
    let _ = writeln!(out, "  clamp: {}", status_sentence(clamp));
    draws_line(out, clamp);
    standing_text::held_cap_line(out, state);
    if let Some(seen) = state.floor_draw_seen_mw {
        let _ = writeln!(
            out,
            "  highest CPU package draw seen with the cap at its floor: {}",
            watts(seen)
        );
    }
    fitting_lines(out, state);
}

/// `budget on` and `budget off`: what the service answered, then the
/// numbers. `sent` is what was asked for.
pub fn enabled_set(source: &str, sent: bool, state: &BudgetState, now_unix_s: u64) -> String {
    let mut out = String::new();
    match (sent, state.enabled) {
        (true, true) => {
            let _ = writeln!(out, "budget switched on, source: {source}");
        }
        (false, false) => {
            let _ = writeln!(out, "budget switched off, source: {source}");
        }
        (true, false) => {
            let _ = writeln!(out, "the service answered, but the budget is off (source: {source})");
        }
        (false, true) => {
            let _ = writeln!(
                out,
                "the service answered, but the budget is still on (source: {source})"
            );
        }
    }
    let _ = writeln!(out);
    heading(&mut out, source, state);
    state_lines(&mut out, state, now_unix_s);
    out
}

/// `budget limit <watts>` and `budget limit clear`: what the service
/// stored, as it answered, then the numbers. `sent` is what was asked for.
pub fn limit_set(source: &str, sent: Option<u32>, state: &BudgetState, now_unix_s: u64) -> String {
    let mut out = String::new();
    match (sent, state.total_draw_limit_mw) {
        (Some(_), Some(stored)) => {
            let _ = writeln!(out, "total draw limit stored, source: {source}: {}", watts(stored));
        }
        (None, None) => {
            let _ = writeln!(
                out,
                "total draw limit forgotten, source: {source}: the adapter's rating is used"
            );
        }
        (Some(_), None) => {
            let _ = writeln!(
                out,
                "the service answered, but no total draw limit of its own is stored (source: \
                 {source})"
            );
        }
        (None, Some(_)) => {
            let _ = writeln!(
                out,
                "the service answered, but a total draw limit of its own is still stored (source: \
                 {source})"
            );
        }
    }
    guard_text::still_holds_line(&mut out, state);
    let _ = writeln!(out);
    heading(&mut out, source, state);
    state_lines(&mut out, state, now_unix_s);
    out
}

//! The guard's sentences: why it cannot watch (for the client), and every
//! line for the log, with its figures in watts and volts, so that the log
//! says afterwards why a limit was learned.

use gt_core::budget::watts_text;
use gt_core::guard::{
    GuardProof, Sag, CHARGE_AFTER_SAG_SECONDS, DRAW_SAMPLES, FLAG_SAMPLES, HOLD_AFTER_SAG_SECONDS,
    learn_step_mw, sag_end_mv, SAG_END_SAMPLES, SAG_SAMPLES, SAG_UNREAD_SECONDS, SECOND_SAG_SECONDS,
    SETTLE_SECONDS,
};

use super::{Break, EndHow, GuardReading, GAP_SECONDS};

/// Why the guard cannot watch on battery.
pub const ON_BATTERY: &str =
    "the machine runs on battery, where the battery is meant to give power, so there is nothing to watch";
/// Why the guard cannot watch a sample without a power state.
pub const POWER_UNKNOWN: &str =
    "the newest sample does not say whether the machine runs on mains, so nothing is judged";
/// Why the guard cannot watch a sample without a battery.
pub const NO_BATTERY: &str = "the newest sample reports no battery, so there is nothing to watch";
/// Why the guard does not watch during a calibration.
pub const CALIBRATION: &str =
    "a calibration is under way, and the drain guard judges nothing until it has ended";
/// Why the guard cannot watch a battery that gives neither of its signs.
pub const NEITHER: &str = "the battery reports neither whether it discharges nor its voltage, so the \
    guard cannot tell whether it helps on mains";

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// Millivolts as volts with three decimals: "16.185 V".
pub fn volts_text(mv: u32) -> String {
    format!("{}.{:03} V", mv / 1_000, mv % 1_000)
}

fn proof_name(proof: GuardProof) -> &'static str {
    match proof {
        GuardProof::Discharging => "the discharging flag",
        GuardProof::ChargeFell => "the charge falling after a sag",
        GuardProof::SecondSag => "a second sag",
    }
}

fn limit_words(r: &GuardReading) -> String {
    match (r.reserve_mw, r.limit_mw) {
        (Some(reserve), Some(limit)) => {
            format!("beside a reserve of {} W, against the total draw limit in use of {} W", w(reserve), w(limit))
        }
        _ => "with no reserve or no total draw limit known".to_owned(),
    }
}

pub(super) fn came_onto_mains() -> String {
    format!(
        "the machine is on mains: the drain guard judges nothing for {SETTLE_SECONDS} s and gathers \
         the battery's resting voltage anew."
    )
}

pub(super) fn sag_recognised(sag: &Sag, r: &GuardReading) -> String {
    format!(
        "the battery's voltage fell by {} under its resting value of {} for {SAG_SAMPLES} s while the \
         CPU and the GPUs drew {} W on mains, {}: that is a sag, and the drain guard trims the cap \
         while it lasts and for {HOLD_AFTER_SAG_SECONDS} s after.",
        volts_text(sag.fall_mv),
        volts_text(sag.resting_mv),
        w(sag.draw_mw),
        limit_words(r)
    )
}

pub(super) fn sag_ended(sag: &Sag, how: EndHow) -> String {
    let what = match how {
        EndHow::Back => format!(
            "the battery's voltage is back within {} of {} for {SAG_END_SAMPLES} s",
            volts_text(sag_end_mv(sag.resting_mv)),
            volts_text(sag.resting_mv)
        ),
        EndHow::Unread => format!("the battery's voltage has not been read on mains for {SAG_UNREAD_SECONDS} s"),
        EndHow::Battery => "the machine went onto battery".to_owned(),
    };
    format!(
        "{what}, so the sag has ended; its deepest fall was {} under {}, at a draw of {} W, and the \
         trim is held for {HOLD_AFTER_SAG_SECONDS} s more.",
        volts_text(sag.fall_mv),
        volts_text(sag.resting_mv),
        w(sag.draw_mw)
    )
}

/// A length in milliseconds for the log: tenths of a second under two
/// minutes ("20.5 s"), whole hours, minutes and seconds above ("3 h 5 s").
pub(super) fn length_text(ms: u64) -> String {
    let seconds = ms / 1_000;
    if seconds < 120 {
        return format!("{seconds}.{} s", ms % 1_000 / 100);
    }
    let parts = [(seconds / 3_600, "h"), (seconds % 3_600 / 60, "min"), (seconds % 60, "s")];
    let said: Vec<String> = parts.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| format!("{n} {unit}")).collect();
    said.join(" ")
}

/// The readings broke: why, and what ends with it.
pub(super) fn broke(how: Break, sag: Option<&Sag>, trimmed: bool) -> String {
    let what = match how {
        Break::Gap(ms) => format!(
            "no readings came for {} (more than {GAP_SECONDS} s: the machine slept, the service was \
             held up, or a calibration ran), so what the drain guard watched before is not counted",
            length_text(ms)
        ),
        Break::Back(ms) => format!(
            "a reading came {} earlier, by the clock that never goes back, than the reading before \
             it, which should not happen, so what the drain guard watched before is not counted",
            length_text(ms)
        ),
    };
    let trim = match sag {
        Some(sag) => format!(
            "the sag under way (a fall of {} under {} at a draw of {} W) ends unjudged and its trim \
             ends; ",
            volts_text(sag.fall_mv),
            volts_text(sag.resting_mv),
            w(sag.draw_mw)
        ),
        None if trimmed => "the trim after the sag before ends; ".to_owned(),
        None => String::new(),
    };
    format!(
        "{what}: {trim}the sag before, the watch on the charge after a sag, the readings flagged as \
         discharging and the battery's resting voltage are forgotten, and nothing is learned from \
         them."
    )
}

pub(super) fn second_sag(since_s: u64, before_mw: u32, now_mw: u32) -> String {
    format!(
        "a second sag {since_s} s after the end of the one before, within {SECOND_SAG_SECONDS} s; the \
         lower of their draws, {} W and {} W, is taken",
        w(before_mw),
        w(now_mw)
    )
}

pub(super) fn charge_fell(from: u32, now: u32) -> String {
    format!(
        "the battery's charge fell from {from} % to {now} % during a sag or within \
         {CHARGE_AFTER_SAG_SECONDS} s of its end, on mains throughout; the sag's draw is taken"
    )
}

pub(super) fn flagged(known: usize) -> String {
    format!(
        "Windows reports the battery as discharging on mains in {FLAG_SAMPLES} readings running; the \
         draw is the average of the {known} of the last {DRAW_SAMPLES} readings in which it was read"
    )
}

pub(super) fn flag_without_draw() -> String {
    format!(
        "Windows reports the battery as discharging on mains in {FLAG_SAMPLES} readings running, but \
         the draw of the CPU and the GPUs was read in none of the last {DRAW_SAMPLES}, so nothing is \
         learned from it."
    )
}

pub(super) fn nothing_to_judge_by(why: &str) -> String {
    format!(
        "{why}; but no system reserve or no total draw limit is known to judge it against, so nothing \
         is learned."
    )
}

/// The step is the one [`gt_core::guard::learned_limit_mw`] took: one band
/// of the limit in use of the reading the limit was learned from.
pub(super) fn learned(why: &str, mw: u32, draw_mw: u32, reserve_mw: u32, limit_mw: u32) -> String {
    format!(
        "the battery helps on mains: {why}. The drain guard learns a total draw limit of {} W: the CPU \
         and the GPUs drew {} W, with the reserve of {} W that is {} W, less one band of {} W, in \
         whole watts, under the limit in use of {} W; it is kept until it is forgotten.",
        w(mw),
        w(draw_mw),
        w(reserve_mw),
        w(draw_mw.saturating_add(reserve_mw)),
        w(learn_step_mw(limit_mw)),
        w(limit_mw)
    )
}

/// A proof near the limit whose limit to learn (`mw`) is not above the
/// reserve: it would leave no allowance, so it is not learned.
pub(super) fn no_allowance_left(why: &str, mw: u32, draw_mw: u32, reserve_mw: u32, limit_mw: u32) -> String {
    format!(
        "the battery helps on mains: {why}. The CPU and the GPUs drew only {} W, with the reserve of {} \
         W that is {} W, less one band of {} W, in whole watts {} W: a total draw limit that low would \
         leave nothing beside the system reserve, so that the budget could not act at all, and it is \
         not learned. The limit in use stays {} W.",
        w(draw_mw),
        w(reserve_mw),
        w(draw_mw.saturating_add(reserve_mw)),
        w(learn_step_mw(limit_mw)),
        w(mw),
        w(limit_mw)
    )
}

pub(super) fn not_learned(proof: GuardProof, why: &str, draw_mw: u32, reserve_mw: u32, limit_mw: u32) -> String {
    let machine = w(draw_mw.saturating_add(reserve_mw));
    match proof {
        GuardProof::Discharging => format!(
            "{why}: the battery is discharging on mains while the CPU and the GPUs draw only {} W, {} W \
             with the reserve of {} W, under two thirds of the limit in use of {} W. At a draw that \
             low it is a weak charger or the firmware's own doing, not the limit, so nothing is \
             learned.",
            w(draw_mw),
            machine,
            w(reserve_mw),
            w(limit_mw)
        ),
        _ => format!(
            "{why}: proof by {} that the battery helps, at a draw of {} W, {} W with the reserve of {} W, \
             under two thirds of the limit in use of {} W, so the limit is not the cause and nothing \
             is learned.",
            proof_name(proof),
            w(draw_mw),
            machine,
            w(reserve_mw),
            w(limit_mw)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volts_have_three_decimals() {
        assert_eq!(volts_text(16_185), "16.185 V");
        assert_eq!(volts_text(207), "0.207 V");
        assert_eq!(volts_text(75), "0.075 V");
        assert_eq!(volts_text(16_005), "16.005 V");
    }

    #[test]
    fn lengths_are_tenths_under_two_minutes_and_whole_units_above() {
        assert_eq!(length_text(0), "0.0 s");
        assert_eq!(length_text(20_001), "20.0 s");
        assert_eq!(length_text(20_500), "20.5 s");
        assert_eq!(length_text(119_999), "119.9 s");
        assert_eq!(length_text(120_000), "2 min");
        assert_eq!(length_text(3 * 3_600_000 + 5_000), "3 h 5 s");
        assert_eq!(length_text(8 * 3_600_000 + 61_000), "8 h 1 min 1 s");
        assert!(!length_text(u64::MAX).is_empty());
    }
}

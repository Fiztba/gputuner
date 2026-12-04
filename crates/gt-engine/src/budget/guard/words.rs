//! The guard's sentences: why it cannot watch (for the client), and every
//! line for the log, with its figures in watts and volts.

use gt_core::budget::watts_text;
use gt_core::guard::{
    GuardProof, Sag, CHARGE_AFTER_SAG_SECONDS, FLAG_END_SAMPLES, FLAG_SAMPLES, GAP_SECONDS,
    sag_end_mv, SAG_END_SAMPLES, SAG_SAMPLES, SAG_UNREAD_SECONDS, SECOND_SAG_SECONDS, SETTLE_SECONDS,
};

use super::{Break, EndHow, GuardReading};

/// Why the guard cannot watch on battery.
pub const ON_BATTERY: &str = "The machine runs on battery.";
/// Why the guard cannot watch a sample without a power state.
pub const POWER_UNKNOWN: &str = "The power state is not known.";
/// Why the guard cannot watch a sample without a battery.
pub const NO_BATTERY: &str = "No battery found.";
/// Why the guard does not watch during a calibration.
pub const CALIBRATION: &str = "A calibration is under way.";
/// Why the guard cannot watch a battery that gives neither of its signs.
pub const NEITHER: &str = "The battery reports neither its discharge nor its voltage.";

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// Millivolts as volts with three decimals: "16.185 V".
pub fn volts_text(mv: u32) -> String {
    format!("{}.{:03} V", mv / 1_000, mv % 1_000)
}

/// The name of a proof, for the log.
pub fn proof_name(proof: GuardProof) -> &'static str {
    match proof {
        GuardProof::Discharging => "the discharging flag",
        GuardProof::ChargeFell => "the charge falling after a sag",
        GuardProof::SecondSag => "a second sag",
    }
}

fn limit_words(r: &GuardReading) -> String {
    match (r.reserve_mw, r.limit_mw) {
        (Some(reserve), Some(limit)) => format!("reserve {} W, limit {} W", w(reserve), w(limit)),
        _ => "no reserve or limit known".to_owned(),
    }
}

pub(super) fn came_onto_mains() -> String {
    format!("on mains: the drain guard settles for {SETTLE_SECONDS} s.")
}

pub(super) fn sag_recognised(sag: &Sag, r: &GuardReading) -> String {
    format!(
        "sag: the battery fell {} under {} for {SAG_SAMPLES} s at {} W ({}).",
        volts_text(sag.fall_mv),
        volts_text(sag.resting_mv),
        w(sag.draw_mw),
        limit_words(r)
    )
}

pub(super) fn sag_ended(sag: &Sag, how: EndHow) -> String {
    let what = match how {
        EndHow::Back => format!(
            "back within {} of {} for {SAG_END_SAMPLES} s",
            volts_text(sag_end_mv(sag.resting_mv)),
            volts_text(sag.resting_mv)
        ),
        EndHow::Unread => format!("no voltage for {SAG_UNREAD_SECONDS} s"),
        EndHow::Battery => "on battery".to_owned(),
    };
    format!("the sag ended ({what}); deepest fall {}.", volts_text(sag.fall_mv))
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
pub(super) fn broke(how: Break, sag: Option<&Sag>) -> String {
    let what = match how {
        Break::Gap(ms) => format!("no readings for {} (more than {GAP_SECONDS} s)", length_text(ms)),
        Break::Back(ms) => format!("a reading came {} early by the steady clock", length_text(ms)),
    };
    let sag = if sag.is_some() { " The sag under way ends unjudged." } else { "" };
    format!("{what}: the drain guard starts over.{sag}")
}

pub(super) fn second_sag(since_s: u64, before_mw: u32, now_mw: u32) -> String {
    format!(
        "a second sag {since_s} s after the one before (within {SECOND_SAG_SECONDS} s), at {} W and {} W",
        w(before_mw),
        w(now_mw)
    )
}

pub(super) fn charge_fell(from: u32, now: u32) -> String {
    format!("the charge fell from {from} % to {now} % during a sag or within {CHARGE_AFTER_SAG_SECONDS} s of it")
}

pub(super) fn flagged() -> String {
    format!("Windows reports the battery discharging on mains in {FLAG_SAMPLES} readings")
}

pub(super) fn flag_without_draw() -> String {
    format!("Windows reports the battery discharging on mains in {FLAG_SAMPLES} readings, but the draw is not known.")
}

pub(super) fn flag_ended() -> String {
    format!("the discharging flag is clear in {FLAG_END_SAMPLES} readings: the sign has ended.")
}

pub(super) fn nothing_to_judge_by(why: &str) -> String {
    format!("{why}; no reserve or limit is known, so nothing is done.")
}

pub(super) fn low_draw(why: &str, draw_mw: u32, reserve_mw: u32, limit_mw: u32) -> String {
    format!(
        "{why}, at only {} W with the reserve of {} W, under two thirds of {} W: not the limit, so nothing is done.",
        w(draw_mw),
        w(reserve_mw),
        w(limit_mw)
    )
}

pub(super) fn proved(why: &str, draw_mw: u32, reserve_mw: u32) -> String {
    format!("proof that the battery helps: {why}, at {} W with the reserve of {} W.", w(draw_mw), w(reserve_mw))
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

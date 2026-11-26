//! The drain guard of the adapter power budget: what it reports, and the
//! numbers of its rule (`docs/ARCHITECTURE.md`, "The guard's rule, in
//! numbers").
//!
//! The guard watches the battery while the budget is on and the machine
//! runs on mains. A battery that helps on mains means the adapter gives
//! less than the total draw limit assumes; on proof of it the guard lowers
//! a **learned limit** of its own and keeps it. It never raises anything.
//!
//! This module is data and arithmetic. The rule that is fed a sample a
//! second lives in the engine.

use serde::{Deserialize, Serialize};

use crate::budget::CLAMP_BAND_MW;

/// How far the battery's voltage must be under its resting value to count
/// as low, in millivolts. Between what was seen at rest on the development
/// laptop (up to 71 mV for seconds) and its one trace of a battery that
/// helped (200 mV).
pub const SAG_MV: u32 = 150;
/// How many samples in a row must be low to make a sag.
pub const SAG_SAMPLES: u32 = 5;
/// Within how many millivolts of the resting value the voltage must be back
/// for a sag to end.
pub const SAG_END_MV: u32 = 75;
/// How many samples in a row must be back to end a sag.
pub const SAG_END_SAMPLES: u32 = 5;
/// For how long a sag whose voltage cannot be read is carried before it is
/// ended, in seconds.
pub const SAG_UNREAD_SECONDS: u32 = 10;
/// Over how many samples before a sag the resting value (their median) is
/// taken.
pub const RESTING_SAMPLES: u32 = 60;
/// The fewest samples from which a resting value is taken.
pub const RESTING_MIN_SAMPLES: u32 = 30;
/// How many samples in a row must be on mains and discharging by Windows'
/// flag to be proof.
pub const FLAG_SAMPLES: u32 = 3;
/// For how long after a sag's end a fall of the charge still counts as
/// proof, in seconds.
pub const CHARGE_AFTER_SAG_SECONDS: u32 = 120;
/// By how many points the charge must fall to be proof.
pub const CHARGE_FALL_PERCENT: u32 = 1;
/// Within how long of a sag's end a second sag is proof, in seconds.
pub const SECOND_SAG_SECONDS: u32 = 600;
/// For how long after a sag's end the lowered cap is still held, in
/// seconds.
pub const HOLD_AFTER_SAG_SECONDS: u32 = 60;
/// For how long nothing is judged after the machine comes onto mains and
/// after a limit was learned, in seconds.
pub const SETTLE_SECONDS: u32 = 60;
/// Over how many samples up to the first sign the pair's draw is averaged.
pub const DRAW_SAMPLES: u32 = 5;
/// The draw (with the reserve) must be this share of the limit in use for a
/// sag to count and for a limit to be learned: numerator.
pub const NEAR_LIMIT_NUMERATOR: u32 = 2;
/// The same share's denominator.
pub const NEAR_LIMIT_DENOMINATOR: u32 = 3;
/// What a learned limit lies under the draw it was learned from, and the
/// least by which it lowers the limit in use, in milliwatts: one band.
pub const LEARN_STEP_MW: u32 = CLAMP_BAND_MW;

/// What the guard is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardStatus {
    /// The budget is switched off; the guard does nothing.
    #[default]
    Off,
    /// The budget is on and the guard cannot watch now; the state's
    /// `reason` says why (on battery, no battery, a calibration, a machine
    /// that reports neither a discharge nor a voltage).
    NotWatching,
    /// Watching the battery; nothing is held down by the guard.
    Watching,
    /// A sag: the guard holds the cap under the standing cap for as long as
    /// it lasts and a minute more.
    Trimming,
}

/// What proved that the battery helps on mains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardProof {
    /// On mains and discharging by Windows' flag, in [`FLAG_SAMPLES`]
    /// samples running.
    Discharging,
    /// A sag during or shortly after which the charge fell.
    ChargeFell,
    /// A second sag within [`SECOND_SAG_SECONDS`] of the first one's end.
    SecondSag,
}

/// The limit the guard learned and keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LearnedLimit {
    /// The learned total draw limit, in milliwatts.
    pub mw: u32,
    /// When it was learned, in seconds since 1970.
    pub at_unix_s: u64,
    /// What the CPU and the GPUs drew together then, in milliwatts.
    pub draw_mw: u32,
    /// What proved it.
    pub proof: GuardProof,
}

/// One sag of the battery's voltage under load on mains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sag {
    /// When it was recognised, in seconds since 1970.
    pub at_unix_s: u64,
    /// The voltage's resting value before it, in millivolts.
    pub resting_mv: u32,
    /// The deepest fall under that value so far, in millivolts.
    pub fall_mv: u32,
    /// What the CPU and the GPUs drew together as it was recognised, in
    /// milliwatts.
    pub draw_mw: u32,
    /// The cap the guard lowered to for it, in megahertz; `None` when it
    /// lowered nothing (no cap could be set, or the cap was at its floor).
    pub trimmed_to_mhz: Option<u32>,
    /// When it ended, in seconds since 1970; `None` while it lasts.
    pub ended_at_unix_s: Option<u64>,
}

/// A proof the guard did not learn from, because the machine drew too
/// little for the limit to be the cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotLearned {
    /// When, in seconds since 1970.
    pub at_unix_s: u64,
    /// What the CPU and the GPUs drew together then, in milliwatts.
    pub draw_mw: u32,
    /// What the proof was.
    pub proof: GuardProof,
}

/// The guard as the service sees it now.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GuardState {
    /// What the guard is doing.
    pub status: GuardStatus,
    /// Why it cannot watch, for `not_watching`; `None` otherwise.
    #[serde(default)]
    pub reason: Option<String>,
    /// The limit it learned, if it ever did and it was not forgotten. It is
    /// kept while the budget is off, too.
    #[serde(default)]
    pub learned: Option<LearnedLimit>,
    /// The newest sag since the service started.
    #[serde(default)]
    pub last_sag: Option<Sag>,
    /// The newest proof that was not learned from, since the service
    /// started.
    #[serde(default)]
    pub not_learned: Option<NotLearned>,
}

/// The total draw limit in use: the lower of the user's own limit (or,
/// without one, the adapter's rating) and the learned limit. `None` when
/// neither a limit of the user's nor a rating is there: a learned limit
/// alone is no limit to go by.
pub fn limit_in_use_mw(own_or_rating_mw: Option<u32>, learned_mw: Option<u32>) -> Option<u32> {
    let base = own_or_rating_mw?;
    Some(learned_mw.map_or(base, |learned| learned.min(base)))
}

/// Whether a draw is near enough to the limit in use for the limit to be
/// what the battery is helping with: the pair's draw with the reserve is
/// two thirds of the limit or more.
pub fn near_limit(draw_mw: u32, reserve_mw: u32, limit_in_use_mw: u32) -> bool {
    let machine = u64::from(draw_mw) + u64::from(reserve_mw);
    machine * u64::from(NEAR_LIMIT_DENOMINATOR) >= u64::from(limit_in_use_mw) * u64::from(NEAR_LIMIT_NUMERATOR)
}

/// The limit to learn from a proof: the pair's draw with the reserve, less
/// one step, in whole watts; never above the limit in use less one step.
/// `None` when the draw was not near the limit ([`near_limit`]), so that
/// nothing is learned, and when nothing would be left.
pub fn learned_limit_mw(draw_mw: u32, reserve_mw: u32, limit_in_use_mw: u32) -> Option<u32> {
    if !near_limit(draw_mw, reserve_mw, limit_in_use_mw) {
        return None;
    }
    let from_draw = draw_mw.saturating_add(reserve_mw).saturating_sub(LEARN_STEP_MW);
    let from_limit = limit_in_use_mw.saturating_sub(LEARN_STEP_MW);
    let whole_watts = from_draw.min(from_limit) / 1_000 * 1_000;
    (whole_watts > 0).then_some(whole_watts)
}

/// Whether a voltage is low against a resting value: [`SAG_MV`] or more
/// under it.
pub fn is_low(voltage_mv: u32, resting_mv: u32) -> bool {
    voltage_mv.saturating_add(SAG_MV) <= resting_mv
}

/// Whether a voltage is back against a resting value: within
/// [`SAG_END_MV`] of it, or above it.
pub fn is_back(voltage_mv: u32, resting_mv: u32) -> bool {
    voltage_mv.saturating_add(SAG_END_MV) >= resting_mv
}

/// The resting value of a run of voltages: their median (of an even count,
/// the lower of the middle two). `None` with fewer than
/// [`RESTING_MIN_SAMPLES`].
pub fn resting_mv(voltages_mv: &[u32]) -> Option<u32> {
    if voltages_mv.len() < RESTING_MIN_SAMPLES as usize {
        return None;
    }
    let mut sorted = voltages_mv.to_vec();
    sorted.sort_unstable();
    Some(sorted[(sorted.len() - 1) / 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_in_use_is_the_lower_of_the_two() {
        assert_eq!(limit_in_use_mw(Some(300_000), None), Some(300_000));
        assert_eq!(limit_in_use_mw(Some(300_000), Some(280_000)), Some(280_000));
        assert_eq!(limit_in_use_mw(Some(270_000), Some(280_000)), Some(270_000));
        assert_eq!(limit_in_use_mw(None, Some(280_000)), None);
        assert_eq!(limit_in_use_mw(None, None), None);
    }

    #[test]
    fn near_the_limit_is_two_thirds_of_it_with_the_reserve() {
        // 172.2 W for the pair and 27.8 W of reserve are exactly two thirds
        // of 300 W.
        assert!(near_limit(172_200, 27_800, 300_000));
        assert!(!near_limit(172_199, 27_800, 300_000));
        assert!(near_limit(258_000, 27_800, 300_000));
        assert!(!near_limit(60_000, 27_800, 300_000));
        assert!(near_limit(0, 0, 0));
    }

    #[test]
    fn a_limit_is_learned_from_the_draw_less_a_step_in_whole_watts() {
        // 258.0 W and 27.8 W are 285.8 W; less 8 W, 277.8 W; in whole watts 277 W.
        assert_eq!(learned_limit_mw(258_000, 27_800, 300_000), Some(277_000));
        // A draw at or over the limit lowers it by one step all the same.
        assert_eq!(learned_limit_mw(280_000, 27_800, 300_000), Some(292_000));
        assert_eq!(learned_limit_mw(400_000, 27_800, 300_000), Some(292_000));
        // Not near the limit: nothing is learned.
        assert_eq!(learned_limit_mw(60_000, 27_800, 300_000), None);
        // Nothing left to learn.
        assert_eq!(learned_limit_mw(5_000, 1_000, 8_000), None);
    }

    #[test]
    fn a_learned_limit_always_lies_under_the_limit_it_was_learned_at() {
        for limit in [100_000u32, 277_000, 300_000, 330_000] {
            for draw in (0..=400_000u32).step_by(7_919) {
                if let Some(learned) = learned_limit_mw(draw, 27_800, limit) {
                    assert!(learned + LEARN_STEP_MW <= limit, "{draw} at {limit}: {learned}");
                    assert_eq!(learned % 1_000, 0);
                }
            }
        }
    }

    #[test]
    fn low_and_back_leave_a_gap_between_them() {
        assert!(is_low(16_035, 16_185));
        assert!(!is_low(16_036, 16_185));
        // What the development laptop showed at rest is not low.
        assert!(!is_low(16_185 - 71, 16_185));
        assert!(is_back(16_110, 16_185));
        assert!(!is_back(16_109, 16_185));
        assert!(is_back(16_300, 16_185));
        // A voltage can be neither: under the way back and above low.
        assert!(!is_low(16_100, 16_185) && !is_back(16_100, 16_185));
    }

    #[test]
    fn the_resting_value_is_the_median_and_needs_half_a_minute() {
        assert_eq!(resting_mv(&[16_185; 29]), None);
        assert_eq!(resting_mv(&[16_185; 30]), Some(16_185));
        let mut mixed = vec![16_185; 40];
        mixed.extend([16_114, 16_114, 16_114, 16_208, 16_208]);
        assert_eq!(resting_mv(&mixed), Some(16_185));
        let even: Vec<u32> = (0..30).map(|i| 16_000 + i * 10).collect();
        assert_eq!(resting_mv(&even), Some(16_140));
    }

    #[test]
    fn the_state_round_trips_and_an_empty_one_is_off() {
        let empty: GuardState = serde_json::from_str(r#"{"status":"off"}"#).unwrap();
        assert_eq!(empty, GuardState::default());
        let state = GuardState {
            status: GuardStatus::Trimming,
            reason: None,
            learned: Some(LearnedLimit {
                mw: 277_000,
                at_unix_s: 1_795_700_000,
                draw_mw: 258_000,
                proof: GuardProof::SecondSag,
            }),
            last_sag: Some(Sag {
                at_unix_s: 1_795_700_300,
                resting_mv: 16_185,
                fall_mv: 207,
                draw_mw: 251_000,
                trimmed_to_mhz: Some(2_700),
                ended_at_unix_s: None,
            }),
            not_learned: Some(NotLearned {
                at_unix_s: 1_795_600_000,
                draw_mw: 61_000,
                proof: GuardProof::Discharging,
            }),
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""status":"trimming""#) && json.contains(r#""proof":"second_sag""#));
        assert_eq!(serde_json::from_str::<GuardState>(&json).unwrap(), state);
    }
}

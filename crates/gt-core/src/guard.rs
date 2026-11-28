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

use crate::budget::clamp_band_mw;

/// How far the battery's voltage must be under its resting value to count
/// as low, in ten-thousandths of that resting value: 0.9 %. A fraction,
/// not a number of millivolts, because batteries rest at different
/// voltages (three cells in series near 12 V, four near 16 V) and the same
/// strain moves each by its own share ([`sag_mv`]). The fraction itself
/// rests on one machine: between what the development laptop showed at
/// rest (up to 71 mV of 16.185 V for seconds, 0.44 %) and its one trace of
/// a battery that helped (200 mV, 1.2 %).
pub const SAG_PER_10000: u32 = 90;
/// How many samples in a row must be low to make a sag.
pub const SAG_SAMPLES: u32 = 5;
/// Within what share of the resting value the voltage must be back for a
/// sag to end, in ten-thousandths of it: 0.45 %, half of
/// [`SAG_PER_10000`] ([`sag_end_mv`]).
pub const SAG_END_PER_10000: u32 = 45;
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
/// least by which it lowers the limit in use, in milliwatts: one band of
/// the limit in use ([`clamp_band_mw`]).
pub fn learn_step_mw(limit_in_use_mw: u32) -> u32 {
    clamp_band_mw(limit_in_use_mw)
}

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
    /// While the guard settles (for [`SETTLE_SECONDS`] after the machine
    /// comes onto mains, and after a limit was learned or forgotten), when
    /// the settling ends, in seconds since 1970: until then it gathers the
    /// battery's resting voltage and judges nothing. `None` once it judges,
    /// whenever the status is not `watching` or `trimming`, and from an
    /// older service.
    ///
    /// A field beside the status rather than a status of its own, so that
    /// an older client, whose list of statuses has no fourth one, still
    /// reads the state (as `watching`, which it is: on mains, gathering)
    /// instead of failing on it.
    #[serde(default)]
    pub settling_until_unix_s: Option<u64>,
    /// The newest time, since the service started, that a proof of the
    /// guard's came with the CPU's cap at its floor already and the
    /// safeguard set a GPU's limit above its factory maximum aside for it.
    /// `None` when it never did, and from an older service.
    #[serde(default)]
    pub battery_aside: Option<BatteryAside>,
}

/// A setting aside the safeguard made for a proof of the guard's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryAside {
    /// When it was set aside, in seconds since 1970.
    pub at_unix_s: u64,
    /// The GPUs whose limit above the factory maximum was set aside.
    pub gpus: Vec<crate::GpuId>,
    /// Whether the limit is put back. `false` while its put-back fails and
    /// is tried again at every pass of the sampler: the limit may still be
    /// in place.
    pub put_back: bool,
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
/// nothing is learned, and when the limit would leave no allowance (it is
/// not above the reserve, [`leaves_allowance`]): such a limit would leave
/// the CPU and the GPUs nothing, so that the budget could not act at all.
pub fn learned_limit_mw(draw_mw: u32, reserve_mw: u32, limit_in_use_mw: u32) -> Option<u32> {
    if !near_limit(draw_mw, reserve_mw, limit_in_use_mw) {
        return None;
    }
    let whole_watts = limit_to_learn_mw(draw_mw, reserve_mw, limit_in_use_mw);
    leaves_allowance(whole_watts, reserve_mw).then_some(whole_watts)
}

/// The limit a proof at `draw_mw` points to, before it is judged: the
/// pair's draw with the reserve, less one step, never above the limit in
/// use less one step, in whole watts. Pure.
pub fn limit_to_learn_mw(draw_mw: u32, reserve_mw: u32, limit_in_use_mw: u32) -> u32 {
    let step = learn_step_mw(limit_in_use_mw);
    let from_draw = draw_mw.saturating_add(reserve_mw).saturating_sub(step);
    let from_limit = limit_in_use_mw.saturating_sub(step);
    from_draw.min(from_limit) / 1_000 * 1_000
}

/// Whether a total draw limit of `limit_mw` leaves an allowance beside the
/// reserve: it is above it ([`crate::budget::allowance_mw`]).
pub fn leaves_allowance(limit_mw: u32, reserve_mw: u32) -> bool {
    crate::budget::allowance_mw(limit_mw, reserve_mw).is_some()
}

/// `per_10000` ten-thousandths of `resting_mv`, to the nearest millivolt.
fn share_mv(resting_mv: u32, per_10000: u32) -> u32 {
    let share = (u64::from(resting_mv) * u64::from(per_10000) + 5_000) / 10_000;
    u32::try_from(share).unwrap_or(u32::MAX)
}

/// The fall under `resting_mv` that makes a voltage low, in millivolts:
/// [`SAG_PER_10000`] of the resting value, to the nearest millivolt (146 mV
/// for 16.185 V, 112 mV for 12.4 V).
pub fn sag_mv(resting_mv: u32) -> u32 {
    share_mv(resting_mv, SAG_PER_10000)
}

/// How near `resting_mv` a voltage must be to count as back, in
/// millivolts: [`SAG_END_PER_10000`] of the resting value, to the nearest
/// millivolt (73 mV for 16.185 V).
pub fn sag_end_mv(resting_mv: u32) -> u32 {
    share_mv(resting_mv, SAG_END_PER_10000)
}

/// Whether a voltage is low against a resting value: [`sag_mv`] or more
/// under it. Against a resting value of nothing, no voltage is low.
pub fn is_low(voltage_mv: u32, resting_mv: u32) -> bool {
    resting_mv > 0 && voltage_mv.saturating_add(sag_mv(resting_mv)) <= resting_mv
}

/// Whether a voltage is back against a resting value: within
/// [`sag_end_mv`] of it, or above it.
pub fn is_back(voltage_mv: u32, resting_mv: u32) -> bool {
    voltage_mv.saturating_add(sag_end_mv(resting_mv)) >= resting_mv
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
        // At a limit of 300 W a step is 7.5 W. 258.0 W and 27.8 W are 285.8 W;
        // less 7.5 W, 278.3 W; in whole watts 278 W.
        assert_eq!(learn_step_mw(300_000), 7_500);
        assert_eq!(learned_limit_mw(258_000, 27_800, 300_000), Some(278_000));
        // On a 65 W adapter a step is 1.6 W: 50.0 W and 6.0 W are 56.0 W;
        // less 1.6 W, 54.4 W; in whole watts 54 W.
        assert_eq!(learned_limit_mw(50_000, 6_000, 65_000), Some(54_000));
        // A draw at or over the limit lowers it by one step all the same.
        assert_eq!(learned_limit_mw(280_000, 27_800, 300_000), Some(292_000));
        assert_eq!(learned_limit_mw(400_000, 27_800, 300_000), Some(292_000));
        // Not near the limit: nothing is learned.
        assert_eq!(learned_limit_mw(60_000, 27_800, 300_000), None);
        // Nothing left to learn: a step is never under 1 W.
        assert_eq!(learned_limit_mw(500, 300, 1_000), None);
    }

    #[test]
    fn a_limit_that_would_leave_no_allowance_is_not_learned() {
        // A 65 W adapter and a reserve of 44 W: an allowance of 21 W. The
        // pair draws 1.5 W, and with the reserve 45.5 W is two thirds of the
        // limit or more: near it. One step (1.6 W) under 45.5 W is 43 W in
        // whole watts, under the reserve: it would leave no allowance, and
        // the budget could not act at all, so it is not learned.
        assert!(near_limit(1_500, 44_000, 65_000));
        assert_eq!(limit_to_learn_mw(1_500, 44_000, 65_000), 43_000);
        assert!(!leaves_allowance(43_000, 44_000));
        assert_eq!(learned_limit_mw(1_500, 44_000, 65_000), None);
        // Exactly the reserve leaves nothing either; a watt above it does.
        assert_eq!(limit_to_learn_mw(2_000, 44_000, 65_000), 44_000);
        assert_eq!(learned_limit_mw(2_000, 44_000, 65_000), None);
        assert_eq!(learned_limit_mw(2_600, 44_000, 65_000), Some(45_000));
        // Whatever the figures, a limit learned leaves an allowance.
        for reserve in [2_000u32, 31_000, 44_000, 60_000, 100_000, 150_000] {
            for limit in [45_000u32, 65_000, 100_000, 160_000, 330_000] {
                for draw in (0..=200_000u32).step_by(997) {
                    if let Some(learned) = learned_limit_mw(draw, reserve, limit) {
                        assert!(learned > reserve, "{draw} + {reserve} at {limit}: {learned}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_learned_limit_always_lies_under_the_limit_it_was_learned_at() {
        for limit in [100_000u32, 277_000, 300_000, 330_000] {
            for draw in (0..=400_000u32).step_by(7_919) {
                if let Some(learned) = learned_limit_mw(draw, 27_800, limit) {
                    assert!(learned + learn_step_mw(limit) <= limit, "{draw} at {limit}: {learned}");
                    assert_eq!(learned % 1_000, 0);
                }
            }
        }
    }

    #[test]
    fn low_and_back_leave_a_gap_between_them() {
        // Four cells in series, as the development laptop's: 0.9 % of
        // 16.185 V is 146 mV, and 0.45 % is 73 mV.
        assert_eq!((sag_mv(16_185), sag_end_mv(16_185)), (146, 73));
        assert!(is_low(16_039, 16_185));
        assert!(!is_low(16_040, 16_185));
        // What the development laptop showed at rest is not low, and its
        // one trace of a battery that helped is.
        assert!(!is_low(16_185 - 71, 16_185));
        assert!(is_low(16_185 - 200, 16_185));
        assert!(is_back(16_112, 16_185));
        assert!(!is_back(16_111, 16_185));
        assert!(is_back(16_300, 16_185));
        // A voltage can be neither: under the way back and above low.
        assert!(!is_low(16_100, 16_185) && !is_back(16_100, 16_185));
    }

    #[test]
    fn the_sag_is_a_share_of_the_resting_voltage_whatever_the_battery() {
        // Three cells in series: 112 mV and 56 mV of 12.4 V. The 146 mV of
        // a four-cell battery would be too deaf here.
        assert_eq!((sag_mv(12_400), sag_end_mv(12_400)), (112, 56));
        assert!(is_low(12_288, 12_400) && !is_low(12_289, 12_400));
        assert!(is_back(12_344, 12_400) && !is_back(12_343, 12_400));
        // Two cells, and six: the same share.
        assert_eq!((sag_mv(8_300), sag_mv(24_900)), (75, 224));
        // The way back is always the nearer of the two, so there is a gap.
        for resting in [7_000u32, 8_400, 11_100, 12_600, 14_800, 16_800, 25_200] {
            assert!(sag_end_mv(resting) < sag_mv(resting), "{resting}");
            let between = resting - (sag_mv(resting) + sag_end_mv(resting)) / 2;
            assert!(!is_low(between, resting) && !is_back(between, resting), "{resting}");
        }
        // A resting value of nothing makes no voltage low.
        assert!(!is_low(0, 0));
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
            settling_until_unix_s: Some(1_795_700_360),
            battery_aside: Some(BatteryAside {
                at_unix_s: 1_795_700_400,
                gpus: vec![crate::GpuId::new("g0")],
                put_back: false,
            }),
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""status":"trimming""#) && json.contains(r#""proof":"second_sag""#));
        assert!(json.contains(r#""settling_until_unix_s":1795700360"#), "{json}");
        assert!(json.contains(r#""battery_aside":{"at_unix_s":1795700400,"gpus":["g0"],"put_back":false}"#), "{json}");
        assert_eq!(serde_json::from_str::<GuardState>(&json).unwrap(), state);
        // An older service sends neither: nothing settles, nothing was set aside.
        let older: GuardState = serde_json::from_str(r#"{"status":"watching"}"#).unwrap();
        assert_eq!((older.settling_until_unix_s, older.battery_aside), (None, None));
    }
}

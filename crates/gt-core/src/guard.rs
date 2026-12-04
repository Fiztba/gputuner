//! The drain guard of the adapter power budget: what it reports, and the
//! numbers of its rule (`docs/ARCHITECTURE.md`, "The guard's rule, in
//! numbers", and "The guard steps down by itself").
//!
//! The guard watches the battery while the budget is on and the machine
//! runs on mains. A battery that starts to drain on mains means the machine
//! draws more than the adapter gives; at the first sign of it the guard
//! begins a **hold**: it steps every group of cores down, a step a sample
//! while the sign lasts, and lets them back up afterwards. Nothing is
//! learned and nothing is kept but the newest drain.
//!
//! This module is data and arithmetic. The rule that is fed a sample a
//! second lives in the engine.

use serde::{Deserialize, Serialize};

use crate::cpu_cap::CoreGroupKind;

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
/// How many samples in a row without the flag end the flag's sign.
pub const FLAG_END_SAMPLES: u32 = 5;
/// For how long after a sag's end a fall of the charge still counts as
/// proof, in seconds.
pub const CHARGE_AFTER_SAG_SECONDS: u32 = 120;
/// By how many points the charge must fall to be proof.
pub const CHARGE_FALL_PERCENT: u32 = 1;
/// Within how long of a sag's end a second sag is proof, in seconds.
pub const SECOND_SAG_SECONDS: u32 = 600;
/// For how long after a sag's end no new sag is looked for, in seconds:
/// the voltage is coming back, and those samples are kept out of the
/// resting value.
pub const HOLD_AFTER_SAG_SECONDS: u32 = 60;
/// For how long nothing is judged after the machine comes onto mains, in
/// seconds.
pub const SETTLE_SECONDS: u32 = 60;
/// Over how many samples up to the first sign the draw is averaged.
pub const DRAW_SAMPLES: u32 = 5;
/// The draw (with the reserve) must be this share of the total draw limit
/// for a sag to count and for a proof to be acted on: numerator.
pub const NEAR_LIMIT_NUMERATOR: u32 = 2;
/// The same share's denominator.
pub const NEAR_LIMIT_DENOMINATOR: u32 = 3;
/// The longest time between two readings, by the steady clock, that the
/// guard still takes as one series, in seconds; a longer one is a gap.
/// Twice [`SAG_UNREAD_SECONDS`]: a pass a few seconds late is no gap, a
/// sleep of a minute is one.
pub const GAP_SECONDS: u32 = 2 * SAG_UNREAD_SECONDS;

/// How far below the group's speed (or the user's limit) a hold begins,
/// and how far it goes down with each further sample that shows the sign,
/// in megahertz.
pub const HOLD_STEP_MHZ: u32 = 200;
/// The lowest a hold goes, in megahertz: the CPU limits' own floor.
pub const HOLD_FLOOR_MHZ: u32 = crate::cpu_cap::CPU_CAP_FLOOR_MHZ;
/// For how long a hold stays where it is once the sign has ended, the first
/// time, in seconds.
pub const HOLD_STAY_SECONDS: u32 = 60;
/// The longest a hold stays once the sign has ended, in seconds: the wait
/// doubles each time a sign returns, up to this.
pub const HOLD_STAY_MOST_SECONDS: u32 = 960;
/// By how much a hold rises at a time, in megahertz.
pub const HOLD_RISE_MHZ: u32 = 100;
/// How often a hold rises, in seconds.
pub const HOLD_RISE_SECONDS: u32 = 5;
/// After how long without a hold the doubled wait is forgotten, in
/// seconds.
pub const HOLD_FORGET_SECONDS: u32 = 600;
/// Over how many samples a group's speed is taken: the highest of them.
pub const SPEED_SAMPLES: u32 = 3;
/// What a group's speed is rounded down to, in megahertz.
pub const SPEED_ROUND_MHZ: u32 = 100;

/// What the guard is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardStatus {
    /// The budget is switched off; the guard does nothing.
    #[default]
    Off,
    /// On mains again: for [`SETTLE_SECONDS`] it gathers the battery's
    /// resting voltage and judges nothing.
    Settling,
    /// Watching the battery; nothing is held.
    Watching,
    /// A sign lasts: the CPU is stepped down with each sample that shows it.
    SteppingDown,
    /// The sign has ended: the hold stays where it is for a while.
    Holding,
    /// The hold rises back to the user's limits.
    Rising,
    /// The budget is on and the guard cannot watch now; the state's
    /// `reason` says why.
    CannotWatch,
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

/// The first sign of a drain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrainSign {
    /// The battery's voltage sagged under load.
    Sag,
    /// Windows reported the battery discharging on mains.
    Discharging,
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
    /// When it ended, in seconds since 1970; `None` while it lasts.
    pub ended_at_unix_s: Option<u64>,
}

/// The guard's hold on one group of cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassHold {
    /// The efficiency class of the group.
    pub class: usize,
    /// The hold, in megahertz.
    pub mhz: u32,
    /// What the group is called; `None` in a drain stored before
    /// 2026-12-04, which had the class alone.
    #[serde(default)]
    pub kind: Option<CoreGroupKind>,
}

impl ClassHold {
    /// The hold as a phrase: `performance cores at 2400 MHz`, or
    /// `class 1 at 2400 MHz` where the kind is not known.
    pub fn words(&self) -> String {
        match self.kind {
            Some(kind) => format!("{} at {} MHz", kind.name().to_lowercase(), self.mhz),
            None => format!("class {} at {} MHz", self.class, self.mhz),
        }
    }
}

/// Holds as a phrase: `performance cores at 2400 MHz, efficiency cores at
/// 1800 MHz`.
pub fn holds_words(holds: &[ClassHold]) -> String {
    let parts: Vec<String> = holds.iter().map(ClassHold::words).collect();
    parts.join(", ")
}

/// The hold in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldState {
    /// The hold of each group that is held.
    pub classes: Vec<ClassHold>,
    /// How long the hold stays once the sign has ended, in seconds: 60,
    /// doubled each time a sign returns, at most 960.
    pub stay_s: u32,
    /// While it stays: when it begins to rise, in seconds since 1970.
    #[serde(default)]
    pub rises_at_unix_s: Option<u64>,
}

/// The newest drain: the first sign, and how low the hold went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drain {
    /// When the first sign came, in seconds since 1970.
    pub at_unix_s: u64,
    /// What the first sign was.
    pub sign: DrainSign,
    /// The measured total (the package, the GPUs and the reserve) averaged
    /// over the five samples before it, in milliwatts; `None` when it was
    /// not known.
    #[serde(default)]
    pub total_mw: Option<u32>,
    /// The lowest hold of each group.
    #[serde(default)]
    pub lowest: Vec<ClassHold>,
}

/// The guard as the service sees it now.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GuardState {
    /// What the guard is doing.
    pub status: GuardStatus,
    /// Why it cannot watch, for `cannot_watch`; `None` otherwise.
    #[serde(default)]
    pub reason: Option<String>,
    /// The hold in force; `None` without one.
    #[serde(default)]
    pub hold: Option<HoldState>,
    /// The newest drain, kept across restarts.
    #[serde(default)]
    pub last_drain: Option<Drain>,
    /// The newest sag since the service started.
    #[serde(default)]
    pub last_sag: Option<Sag>,
    /// While the guard settles: when the settling ends, in seconds since
    /// 1970. `None` otherwise.
    #[serde(default)]
    pub settling_until_unix_s: Option<u64>,
    /// The newest time, since the service started, that a proof came with
    /// every group's hold at its floor and the safeguard set a GPU's limit
    /// above its factory maximum aside for it.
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

/// Whether a draw is near enough to the total draw limit for the limit to
/// be what the battery is helping with: the CPU's and the GPUs' draw with
/// the reserve is two thirds of the limit or more.
pub fn near_limit(draw_mw: u32, reserve_mw: u32, limit_mw: u32) -> bool {
    let machine = u64::from(draw_mw) + u64::from(reserve_mw);
    machine * u64::from(NEAR_LIMIT_DENOMINATOR) >= u64::from(limit_mw) * u64::from(NEAR_LIMIT_NUMERATOR)
}

/// A group's speed from its newest readings: the highest, rounded down to
/// [`SPEED_ROUND_MHZ`]. `None` with no reading.
pub fn speed_mhz(readings: impl IntoIterator<Item = u32>) -> Option<u32> {
    readings.into_iter().max().map(|mhz| mhz / SPEED_ROUND_MHZ * SPEED_ROUND_MHZ)
}

/// Where a group's hold begins: the lower of the user's limit and the
/// group's speed (its top where there is no reading), less
/// [`HOLD_STEP_MHZ`], never under [`HOLD_FLOOR_MHZ`].
pub fn hold_start_mhz(limit_mhz: Option<u32>, speed_mhz: Option<u32>, top_mhz: u32) -> u32 {
    let speed = speed_mhz.unwrap_or(top_mhz);
    let from = limit_mhz.map_or(speed, |limit| limit.min(speed));
    from.saturating_sub(HOLD_STEP_MHZ).max(HOLD_FLOOR_MHZ)
}

/// The wait after a sign returned: twice the one before, at most
/// [`HOLD_STAY_MOST_SECONDS`].
pub fn doubled_stay_s(stay_s: u32) -> u32 {
    stay_s.saturating_mul(2).min(HOLD_STAY_MOST_SECONDS)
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
    fn a_hold_begins_two_hundred_under_the_lower_of_the_limit_and_the_speed() {
        // The speed is the highest of the readings, rounded down.
        assert_eq!(speed_mhz([4_380, 4_455, 4_120]), Some(4_400));
        assert_eq!(speed_mhz([]), None);
        // A limit below, at and above the speed.
        assert_eq!(hold_start_mhz(Some(3_000), Some(4_400), 6_000), 2_800);
        assert_eq!(hold_start_mhz(Some(4_400), Some(4_400), 6_000), 4_200);
        assert_eq!(hold_start_mhz(Some(5_000), Some(4_400), 6_000), 4_200);
        assert_eq!(hold_start_mhz(None, Some(4_400), 6_000), 4_200);
        // No reading: the group's top.
        assert_eq!(hold_start_mhz(None, None, 6_000), 5_800);
        assert_eq!(hold_start_mhz(Some(3_500), None, 6_000), 3_300);
        // Never under the floor.
        assert_eq!(hold_start_mhz(Some(1_000), Some(4_400), 6_000), 1_000);
        assert_eq!(hold_start_mhz(None, Some(1_100), 6_000), 1_000);
    }

    #[test]
    fn the_wait_doubles_to_at_most_sixteen_minutes() {
        let mut stay = HOLD_STAY_SECONDS;
        let mut seen = vec![stay];
        for _ in 0..6 {
            stay = doubled_stay_s(stay);
            seen.push(stay);
        }
        assert_eq!(seen, [60, 120, 240, 480, 960, 960, 960]);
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
            status: GuardStatus::Holding,
            reason: None,
            hold: Some(HoldState {
                classes: vec![
                    ClassHold { class: 1, mhz: 3_400, kind: Some(CoreGroupKind::Performance) },
                    ClassHold { class: 0, mhz: 2_600, kind: Some(CoreGroupKind::Efficiency) },
                ],
                stay_s: 120,
                rises_at_unix_s: Some(1_795_700_420),
            }),
            last_drain: Some(Drain {
                at_unix_s: 1_795_700_300,
                sign: DrainSign::Sag,
                total_mw: Some(291_000),
                lowest: vec![
                    ClassHold { class: 1, mhz: 3_400, kind: Some(CoreGroupKind::Performance) },
                    ClassHold { class: 0, mhz: 2_600, kind: None },
                ],
            }),
            last_sag: Some(Sag {
                at_unix_s: 1_795_700_300,
                resting_mv: 16_185,
                fall_mv: 207,
                draw_mw: 251_000,
                ended_at_unix_s: Some(1_795_700_360),
            }),
            settling_until_unix_s: None,
            battery_aside: Some(BatteryAside {
                at_unix_s: 1_795_700_400,
                gpus: vec![crate::GpuId::new("g0")],
                put_back: false,
            }),
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""status":"holding""#) && json.contains(r#""sign":"sag""#), "{json}");
        assert!(json.contains(r#""stay_s":120"#), "{json}");
        assert!(json.contains(r#"{"class":1,"mhz":3400,"kind":"performance"}"#), "{json}");
        assert_eq!(serde_json::from_str::<GuardState>(&json).unwrap(), state);

        // A hold from before the kind was sent is read, and is named by its class.
        let old: ClassHold = serde_json::from_str(r#"{"class":1,"mhz":2400}"#).unwrap();
        assert_eq!(old, ClassHold { class: 1, mhz: 2_400, kind: None });
        assert_eq!(old.words(), "class 1 at 2400 MHz");
        let hold = state.hold.as_ref().unwrap();
        assert_eq!(holds_words(&hold.classes), "performance cores at 3400 MHz, efficiency cores at 2600 MHz");
        let all = ClassHold { class: 0, mhz: 1_000, kind: Some(CoreGroupKind::All) };
        assert_eq!(all.words(), "all cores at 1000 MHz");
        let names = [
            (GuardStatus::Settling, "settling"),
            (GuardStatus::SteppingDown, "stepping_down"),
            (GuardStatus::Rising, "rising"),
            (GuardStatus::CannotWatch, "cannot_watch"),
        ];
        for (status, name) in names {
            assert_eq!(serde_json::to_value(status).unwrap(), name);
        }
        // A state with only a status, as the fields after it are optional.
        let older: GuardState = serde_json::from_str(r#"{"status":"watching"}"#).unwrap();
        assert_eq!((older.hold, older.last_drain, older.battery_aside), (None, None, None));
    }
}

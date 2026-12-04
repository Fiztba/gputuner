//! The adapter power budget's numbers and the calibration of the system
//! reserve (`docs/ARCHITECTURE.md`, "Adapter power budget", "The budget
//! without its rule").
//!
//! The budget keeps three numbers: the adapter's rating, the total draw
//! limit (the user's own, else the rating), and the *system reserve*, what
//! everything draws that is neither the CPU package nor a GPU, measured on
//! battery, where the battery's discharge is the whole machine's draw. From
//! the newest sample it shows the **measured total**: the package's draw,
//! the GPUs' draws and the reserve, against the limit. This module holds
//! what every crate agrees on: the state on the wire, how long a
//! calibration takes, and the pure rules for a reading and for a result. It
//! reads and writes nothing.

use serde::{Deserialize, Serialize};

use crate::GpuId;

/// How long each of the reserve's two phases lasts, in seconds.
pub const RESERVE_PHASE_SECONDS: u32 = 45;
/// How many seconds at the start of each of the reserve's phases are left
/// out: a battery reports its rate with a delay.
pub const RESERVE_SETTLE_SECONDS: u32 = 15;
/// The least charge the battery must hold for the reserve to be measured, in
/// percent. This app's choice.
pub const CALIBRATION_BATTERY_MIN_PERCENT: u32 = 30;
/// The smallest reserve taken for a result, in milliwatts: below it the
/// readings do not add up. A sanity bound, not a hardware value.
pub const RESERVE_MIN_MW: u32 = 2_000;
/// The largest reserve taken for a result or from the user, in milliwatts.
/// A sanity bound, not a hardware value.
pub const RESERVE_MAX_MW: u32 = 150_000;

/// What a calibration measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationStep {
    /// The system reserve; on battery.
    Reserve,
}

/// What a calibration is doing at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationPhase {
    /// The machine is left idle and read.
    Idle,
    /// The service keeps every core busy and reads.
    Loaded,
}

/// Where the stored reserve came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReserveOrigin {
    /// A calibration measured it.
    Measured,
    /// The user typed it in, or adjusted a measured one.
    Entered,
}

/// The system reserve as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reserve {
    /// The reserve the budget uses, in milliwatts.
    pub mw: u32,
    /// Measured or entered.
    pub origin: ReserveOrigin,
    /// When it was stored, in seconds since 1970.
    pub at_unix_s: u64,
    /// What the calibration measured with the machine idle; `None` for a
    /// reserve that was only ever entered.
    pub idle_mw: Option<u32>,
    /// What the calibration measured with every core busy.
    pub loaded_mw: Option<u32>,
    /// True when a GPU's draw could not be read during the calibration, so
    /// that it is counted into the reserve, which is then too high.
    pub gpu_uncounted: bool,
}

/// A calibration that is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalibrationRun {
    /// What is measured.
    pub step: CalibrationStep,
    /// What it is doing now.
    pub phase: CalibrationPhase,
    /// When it began, in seconds since 1970.
    pub started_at_unix_s: u64,
    /// When it will have ended, in seconds since 1970.
    pub ends_at_unix_s: u64,
}

/// How the newest calibration ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalibrationOutcome {
    /// What was measured.
    pub step: CalibrationStep,
    /// When it ended, in seconds since 1970.
    pub at_unix_s: u64,
    /// Whether a number was stored.
    pub stored: bool,
    /// What came of it, as a plain sentence with its numbers.
    pub text: String,
}

/// The total draw limit in force: the user's own limit where one is set,
/// else the adapter's rating; never above the rating. `None` without a
/// rating.
pub fn total_draw_limit_in_use(adapter_rating_mw: Option<u32>, limit_mw: Option<u32>) -> Option<u32> {
    let rating = adapter_rating_mw?;
    Some(limit_mw.map_or(rating, |own| own.min(rating)))
}

/// Why a total draw limit is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LimitRefusal {
    /// No adapter rating is stored to hold it against.
    #[error("no adapter rating is stored, so a total draw limit has nothing to stay within")]
    NoRating,
    /// Above the adapter's rating.
    #[error("a total draw limit of {asked} W is above the adapter's rating of {rating} W")]
    AboveRating {
        /// The limit asked for, in watts with one decimal.
        asked: String,
        /// The rating, in watts with one decimal.
        rating: String,
    },
    /// Not above the reserve.
    #[error("a total draw limit of {asked} W leaves nothing beside the system reserve of {reserve} W")]
    NothingLeft {
        /// The limit asked for.
        asked: String,
        /// The reserve.
        reserve: String,
    },
}

/// Checks a total draw limit the user enters: at most the adapter's rating,
/// and above the reserve where one is stored.
pub fn check_total_draw_limit(
    asked_mw: u32,
    adapter_rating_mw: Option<u32>,
    reserve_mw: Option<u32>,
) -> Result<(), LimitRefusal> {
    let rating = adapter_rating_mw.ok_or(LimitRefusal::NoRating)?;
    if asked_mw > rating {
        return Err(LimitRefusal::AboveRating {
            asked: watts_text(i64::from(asked_mw)),
            rating: watts_text(i64::from(rating)),
        });
    }
    match reserve_mw {
        Some(reserve) if asked_mw <= reserve => Err(LimitRefusal::NothingLeft {
            asked: watts_text(i64::from(asked_mw)),
            reserve: watts_text(i64::from(reserve)),
        }),
        _ => Ok(()),
    }
}

/// The measured total from the newest sample: the CPU package's draw, the
/// GPUs' draws together, the reserve, their sum, and the total draw limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasuredTotal {
    /// The CPU package's draw, in milliwatts; `None` while it cannot be
    /// read.
    pub cpu_mw: Option<u32>,
    /// The GPUs' draws together, in milliwatts; `None` while one of them
    /// is not known (neither read nor its limit in force).
    pub gpus_mw: Option<u32>,
    /// The GPUs whose draw could not be read and that count at their power
    /// limit in force.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpus_at_limit: Vec<GpuId>,
    /// The GPUs whose draw could not be read and whose limit in force is
    /// not known either.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpus_unknown: Vec<GpuId>,
    /// The system reserve, in milliwatts.
    pub reserve_mw: u32,
    /// The three together, in milliwatts; `None` while a part is not known.
    pub total_mw: Option<u32>,
    /// The total draw limit in force, in milliwatts.
    pub limit_mw: u32,
}

/// One GPU as the measured total counts it: its draw where it was read,
/// else its power limit in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuCount {
    /// The GPU.
    pub gpu: GpuId,
    /// Its draw in the newest pass, in milliwatts.
    pub draw_mw: Option<u32>,
    /// Its power limit in force as last seen, in milliwatts.
    pub limit_mw: Option<u32>,
}

/// The measured total from the package's draw, each GPU and the reserve,
/// against `limit_mw`. A GPU that was not read counts at its limit in force
/// and is named; one whose limit is not known either leaves the GPUs' part
/// and the total unknown. Pure.
pub fn measured_total(cpu_mw: Option<u32>, gpus: &[GpuCount], reserve_mw: u32, limit_mw: u32) -> MeasuredTotal {
    let mut at_limit = Vec::new();
    let mut unknown = Vec::new();
    let mut sum = 0u32;
    for gpu in gpus {
        match (gpu.draw_mw, gpu.limit_mw) {
            (Some(draw), _) => sum = sum.saturating_add(draw),
            (None, Some(limit)) => {
                sum = sum.saturating_add(limit);
                at_limit.push(gpu.gpu.clone());
            }
            (None, None) => unknown.push(gpu.gpu.clone()),
        }
    }
    let gpus_mw = unknown.is_empty().then_some(sum);
    let total_mw = match (cpu_mw, gpus_mw) {
        (Some(cpu), Some(gpus)) => Some(cpu.saturating_add(gpus).saturating_add(reserve_mw)),
        _ => None,
    };
    MeasuredTotal { cpu_mw, gpus_mw, gpus_at_limit: at_limit, gpus_unknown: unknown, reserve_mw, total_mw, limit_mw }
}

/// The adapter power budget's numbers, as the service holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetState {
    /// Whether the budget is switched on: then the guard watches.
    pub enabled: bool,
    /// The adapter rating the user entered, in milliwatts.
    pub adapter_rating_mw: Option<u32>,
    /// The user's own total draw limit, in milliwatts; `None`: the rating.
    pub total_draw_limit_mw: Option<u32>,
    /// The total draw limit in force: the user's own, else the rating
    /// ([`total_draw_limit_in_use`]). None without a rating.
    #[serde(default)]
    pub limit_in_use_mw: Option<u32>,
    /// The system reserve, once one is stored.
    pub reserve: Option<Reserve>,
    /// The measured total from the newest sample, whenever the rating and a
    /// reserve are stored, on or off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<MeasuredTotal>,
    /// What is missing before the budget can be switched on, each as a
    /// short sentence; empty when nothing is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// The calibration under way, if one is.
    pub calibration: Option<CalibrationRun>,
    /// How the newest calibration ended, if one ever ran.
    pub last_calibration: Option<CalibrationOutcome>,
    /// The drain guard: what it is doing, its hold, the newest drain.
    #[serde(default)]
    pub guard: crate::guard::GuardState,
    /// Why the numbers' file (`budget.json`) could not be read, as a plain
    /// sentence, while it cannot: whether the budget is on, the user's own
    /// limit, the reserve, the newest drain and the newest calibration are
    /// then not known, and every field above that comes from it reads as if
    /// nothing were stored. The service reads the file again by itself, and
    /// nothing is written over it meanwhile. Absent when the file was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_unread: Option<String>,
}

/// One second's figure for the reserve, in milliwatts: the battery's
/// discharge, less the CPU package's draw, less the GPUs' draw. `None` when
/// the battery is not discharging or a reading is missing. The figure can be
/// negative when the readings of one second do not belong together; the
/// median over a phase is what is judged.
pub fn reserve_figure_mw(battery_rate_mw: Option<i32>, cpu_mw: Option<u32>, gpus_mw: u32) -> Option<i64> {
    let rate = battery_rate_mw?;
    if rate >= 0 {
        return None;
    }
    Some(-i64::from(rate) - i64::from(cpu_mw?) - i64::from(gpus_mw))
}

/// The median of `values`: the middle one, or the mean of the middle two.
/// `None` for none.
pub fn median(values: &[i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 { sorted[mid] } else { (sorted[mid - 1] + sorted[mid]).div_euclid(2) })
}

/// Why a calibration's result is not stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResultRefusal {
    /// The reserve is outside what can be one.
    #[error(
        "the readings do not add up: they give a system reserve of {watts} W, and one below \
         {min} W or above {max} W is not taken for a result"
    )]
    ReserveOutOfRange {
        /// The reserve the readings give, in watts with one decimal.
        watts: String,
        /// The lower bound in whole watts.
        min: u32,
        /// The upper bound in whole watts.
        max: u32,
    },
}

/// Milliwatts as watts with one decimal, for a sentence.
pub fn watts_text(mw: i64) -> String {
    let sign = if mw < 0 { "-" } else { "" };
    let tenths = (mw.abs() + 50) / 100;
    format!("{sign}{}.{}", tenths / 10, tenths % 10)
}

/// The reserve to store from the two phases' medians: the higher of the two,
/// when it is one a machine can have.
pub fn reserve_result(idle_mw: i64, loaded_mw: i64) -> Result<u32, ResultRefusal> {
    let higher = idle_mw.max(loaded_mw);
    check_reserve_mw(higher)
}

/// A reserve in milliwatts that is within the bounds, as a `u32`.
pub fn check_reserve_mw(mw: i64) -> Result<u32, ResultRefusal> {
    if (i64::from(RESERVE_MIN_MW)..=i64::from(RESERVE_MAX_MW)).contains(&mw) {
        // In range, so it fits.
        Ok(mw as u32)
    } else {
        Err(ResultRefusal::ReserveOutOfRange {
            watts: watts_text(mw),
            min: RESERVE_MIN_MW / 1000,
            max: RESERVE_MAX_MW / 1000,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserve_figure_needs_a_discharge_and_a_cpu_reading() {
        assert_eq!(reserve_figure_mw(Some(-60_000), Some(20_000), 12_000), Some(28_000));
        assert_eq!(reserve_figure_mw(Some(-60_000), Some(20_000), 0), Some(40_000));
        // Charging or idle is no discharge; a missing reading is no figure.
        assert_eq!(reserve_figure_mw(Some(0), Some(20_000), 0), None);
        assert_eq!(reserve_figure_mw(Some(5_000), Some(20_000), 0), None);
        assert_eq!(reserve_figure_mw(None, Some(20_000), 0), None);
        assert_eq!(reserve_figure_mw(Some(-60_000), None, 0), None);
        // Readings that do not belong together can go below zero.
        assert_eq!(reserve_figure_mw(Some(-10_000), Some(20_000), 0), Some(-10_000));
    }

    #[test]
    fn the_median_is_the_middle_or_the_mean_of_the_middle_two() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[7]), Some(7));
        assert_eq!(median(&[9, 1, 5]), Some(5));
        assert_eq!(median(&[4, 1, 3, 2]), Some(2));
        assert_eq!(median(&[-3, 10, 1_000_000, 4]), Some(7));
    }

    #[test]
    fn the_stored_reserve_is_the_higher_figure_within_the_bounds() {
        assert_eq!(reserve_result(24_000, 31_000), Ok(31_000));
        assert_eq!(reserve_result(31_000, 24_000), Ok(31_000));
        assert_eq!(reserve_result(2_000, 1_000), Ok(2_000));
        let low = reserve_result(1_500, -4_000).unwrap_err().to_string();
        assert!(low.contains("1.5 W") && low.contains("2 W") && low.contains("150 W"), "{low}");
        assert!(reserve_result(150_001, 0).is_err());
        assert_eq!(check_reserve_mw(150_000), Ok(150_000));
    }

    #[test]
    fn the_limit_in_force_is_the_users_own_within_the_rating() {
        assert_eq!(total_draw_limit_in_use(Some(330_000), None), Some(330_000));
        assert_eq!(total_draw_limit_in_use(Some(330_000), Some(300_000)), Some(300_000));
        // A limit stored before the rating was lowered never goes above it.
        assert_eq!(total_draw_limit_in_use(Some(280_000), Some(300_000)), Some(280_000));
        assert_eq!(total_draw_limit_in_use(None, Some(300_000)), None);
        assert_eq!(total_draw_limit_in_use(None, None), None);
    }

    #[test]
    fn a_total_draw_limit_stays_within_the_rating_and_above_the_reserve() {
        assert_eq!(check_total_draw_limit(300_000, Some(330_000), Some(27_800)), Ok(()));
        assert_eq!(check_total_draw_limit(330_000, Some(330_000), None), Ok(()));
        assert_eq!(check_total_draw_limit(300_000, None, None), Err(LimitRefusal::NoRating));
        let above = check_total_draw_limit(331_000, Some(330_000), None).unwrap_err().to_string();
        assert!(above.contains("331.0 W") && above.contains("330.0 W"), "{above}");
        let nothing = check_total_draw_limit(27_800, Some(330_000), Some(27_800)).unwrap_err().to_string();
        assert!(nothing.contains("27.8 W") && nothing.contains("leaves nothing"), "{nothing}");
    }

    #[test]
    fn the_measured_total_counts_an_unread_gpu_at_its_limit_and_says_so() {
        let gpu = |id: &str, draw_mw: Option<u32>, limit_mw: Option<u32>| GpuCount { gpu: GpuId::new(id), draw_mw, limit_mw };
        let read = measured_total(Some(74_900), &[gpu("g0", Some(195_000), Some(250_000))], 27_800, 300_000);
        assert_eq!((read.gpus_mw, read.total_mw), (Some(195_000), Some(297_700)));
        assert!(read.gpus_at_limit.is_empty() && read.gpus_unknown.is_empty());
        // Not read: counted at its limit in force, and named.
        let unread = measured_total(Some(74_900), &[gpu("g0", None, Some(175_000))], 27_800, 300_000);
        assert_eq!((unread.gpus_mw, unread.total_mw), (Some(175_000), Some(277_700)));
        assert_eq!(unread.gpus_at_limit, vec![GpuId::new("g0")]);
        // Neither read nor its limit known: the GPUs' part and the total
        // are not known.
        let unknown = measured_total(Some(74_900), &[gpu("g0", None, None), gpu("g1", Some(10_000), None)], 27_800, 300_000);
        assert_eq!((unknown.gpus_mw, unknown.total_mw), (None, None));
        assert_eq!(unknown.gpus_unknown, vec![GpuId::new("g0")]);
        // No package reading: no total. No GPU at all: the GPUs draw 0 W.
        assert_eq!(measured_total(None, &[], 27_800, 300_000).total_mw, None);
        assert_eq!(measured_total(Some(20_000), &[], 27_800, 300_000).total_mw, Some(47_800));
        // On the wire the lists are left out when empty.
        let json = serde_json::to_value(&read).unwrap();
        assert!(json.get("gpus_at_limit").is_none() && json.get("gpus_unknown").is_none(), "{json}");
        assert_eq!(serde_json::to_value(&unread).unwrap()["gpus_at_limit"][0], "g0");
    }

    #[test]
    fn watts_are_written_with_one_decimal() {
        assert_eq!(watts_text(26_040), "26.0");
        assert_eq!(watts_text(26_050), "26.1");
        assert_eq!(watts_text(-1_500), "-1.5");
        assert_eq!(watts_text(0), "0.0");
    }

    #[test]
    fn the_state_round_trips() {
        let state = BudgetState {
            enabled: true,
            adapter_rating_mw: Some(330_000),
            total_draw_limit_mw: Some(300_000),
            limit_in_use_mw: Some(300_000),
            reserve: Some(Reserve {
                mw: 31_000,
                origin: ReserveOrigin::Measured,
                at_unix_s: 1_764_050_000,
                idle_mw: Some(24_000),
                loaded_mw: Some(31_000),
                gpu_uncounted: false,
            }),
            measured: Some(measured_total(Some(74_900), &[], 31_000, 300_000)),
            missing: Vec::new(),
            calibration: Some(CalibrationRun {
                step: CalibrationStep::Reserve,
                phase: CalibrationPhase::Loaded,
                started_at_unix_s: 1_764_050_100,
                ends_at_unix_s: 1_764_050_190,
            }),
            last_calibration: None,
            guard: crate::guard::GuardState { status: crate::guard::GuardStatus::Watching, ..Default::default() },
            file_unread: None,
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["guard"]["status"], "watching");
        assert_eq!(json["limit_in_use_mw"], 300_000);
        assert_eq!(json["measured"]["total_mw"], 105_900);
        assert_eq!(json["reserve"]["origin"], "measured");
        assert_eq!(json["calibration"]["step"], "reserve");
        // Nothing missing, and a file that was read: no such fields at all.
        assert!(json.get("missing").is_none() && json.get("file_unread").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<BudgetState>(json).unwrap(), state);
        let unread = BudgetState {
            file_unread: Some("it is held by another program".to_owned()),
            missing: vec!["No battery found.".to_owned()],
            measured: None,
            ..state
        };
        let json = serde_json::to_value(&unread).unwrap();
        assert_eq!(json["file_unread"], "it is held by another program");
        assert_eq!(json["missing"][0], "No battery found.");
        assert!(json.get("measured").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<BudgetState>(json).unwrap(), unread);
    }
}

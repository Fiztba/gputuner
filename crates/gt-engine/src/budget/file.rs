//! The budget's numbers' file: `budget.json` in the data folder, beside the
//! machine's settings. It holds the system reserve, the CPU minimum and how
//! the newest calibration ended, each with when and how it came about; and
//! the clamp's settings: whether the budget is on, the user's own total draw
//! limit, the highest package draw seen with the cap at its floor, the CPU's
//! curve and the highest draw seen at each cap; and the limit the drain
//! guard learned. A file written before the clamp existed reads with the
//! budget off, one before the curve without one, one before the guard with
//! nothing learned.
//!
//! It is read and written like the other files of the data folder
//! ([`crate::tuning::store`]): only through [`gt_platform::secure_dir`],
//! with the folder checked each time, the size capped before a byte is
//! read, and a change written whole to a new protected file that is flushed
//! and moved over the old one. A file that cannot be read is never
//! rewritten, and nothing is stored while it cannot be read.

use std::path::Path;

use gt_core::budget::{
    curve_flaw, CalibrationOutcome, CalibrationStep, CpuMinimum, CurvePoint, Reserve, RESERVE_MAX_MW, RESERVE_MIN_MW,
};
use gt_core::guard::LearnedLimit;
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use crate::tuning::store::{self, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the budget's numbers are kept in.
pub const BUDGET_FILE: &str = "budget.json";

/// The contents of the numbers' file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetFile {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// The system reserve, measured or entered.
    pub reserve: Option<Reserve>,
    /// The CPU minimum, once measured.
    pub cpu_minimum: Option<CpuMinimum>,
    /// How the newest calibration ended.
    pub last_calibration: Option<CalibrationOutcome>,
    /// Whether the budget is switched on.
    #[serde(default)]
    pub enabled: bool,
    /// The user's own total draw limit, in milliwatts; `None`: the
    /// adapter's rating.
    #[serde(default)]
    pub total_draw_limit_mw: Option<u32>,
    /// The highest CPU package draw seen with the cap at its floor, in
    /// milliwatts.
    #[serde(default)]
    pub floor_draw_seen_mw: Option<u32>,
    /// The CPU's curve: the package's draw with every core busy at a row of
    /// caps, in rising order of cap; empty until it has been measured.
    #[serde(default)]
    pub cpu_curve: Vec<CurvePoint>,
    /// The highest package draw the clamp has seen at each cap, in buckets
    /// of one step of the cap, in rising order of cap.
    #[serde(default)]
    pub curve_draw_seen_mw: Vec<CurvePoint>,
    /// The total draw limit the drain guard learned, until it is forgotten
    /// or a new adapter rating is stored; kept while the budget is off.
    #[serde(default)]
    pub learned: Option<LearnedLimit>,
    /// The calibration under way, stamped before it starts (the file
    /// first) and cleared when it ends: a start of the service that finds
    /// it records that the run ended because the service stopped without
    /// ending it. None in a file of an older build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_way: Option<RunStamp>,
}

/// A calibration under way, as the numbers' file stamps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStamp {
    /// What it measures.
    pub step: CalibrationStep,
    /// When it began, in seconds since 1970.
    pub started_at_unix_s: u64,
}

impl Default for BudgetFile {
    fn default() -> Self {
        Self {
            version: TUNING_FILE_VERSION,
            reserve: None,
            cpu_minimum: None,
            last_calibration: None,
            enabled: false,
            total_draw_limit_mw: None,
            floor_draw_seen_mw: None,
            cpu_curve: Vec::new(),
            curve_draw_seen_mw: Vec::new(),
            learned: None,
            under_way: None,
        }
    }
}

impl Versioned for BudgetFile {
    fn version(&self) -> u32 {
        self.version
    }

    /// A reserve outside the bounds, a CPU minimum that is not below the
    /// draw without the cap, or a curve or a draw seen at a cap whose cap or
    /// draw is outside its sanity bounds or out of order
    /// ([`curve_flaw`]), is refused: none could have been stored.
    fn flaw(&self) -> Option<String> {
        if let Some(reserve) = &self.reserve {
            if !(RESERVE_MIN_MW..=RESERVE_MAX_MW).contains(&reserve.mw) {
                return Some(format!("its reserve of {} mW is out of bounds", reserve.mw));
            }
        }
        if let Some(minimum) = &self.cpu_minimum {
            if minimum.mw == 0 || minimum.mw >= minimum.uncapped_mw {
                return Some(format!(
                    "its CPU minimum of {} mW is not below the draw without the cap, {} mW",
                    minimum.mw, minimum.uncapped_mw
                ));
            }
        }
        if let Some(flaw) = curve_flaw(&self.cpu_curve, "its CPU curve") {
            return Some(flaw);
        }
        if let Some(flaw) = curve_flaw(&self.curve_draw_seen_mw, "its draws seen at each cap") {
            return Some(flaw);
        }
        if self.learned.is_some_and(|learned| learned.mw == 0) {
            return Some("its learned total draw limit is 0 mW".to_owned());
        }
        None
    }
}

/// Reads the numbers' file in `dir`; empty when the folder or the file is
/// not there. Read-only.
pub fn load(dir: &Path, trust: &Trust) -> Result<BudgetFile, TuningStoreError> {
    store::load(dir, BUDGET_FILE, trust)
}

/// Writes the numbers' file into `dir`, whole, and flushes it. The folder is
/// created protected when it is missing and must pass the trust check either
/// way; never the old app's folders.
pub fn save(dir: &Path, trust: &Trust, file: &BudgetFile) -> Result<(), TuningStoreError> {
    store::ensure_dir(dir, trust)?;
    store::save(dir, BUDGET_FILE, trust, file)
}

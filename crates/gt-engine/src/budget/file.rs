//! The budget's numbers' file: `budget.json` in the data folder, beside the
//! machine's settings. It holds the system reserve and how the newest
//! calibration ended, each with when and how it came about; whether the
//! budget is on; the user's own total draw limit; and the newest drain.
//!
//! A file written by an older service also holds the CPU's curve, the CPU
//! minimum, the draws seen at each cap and at the floor, and a learned
//! limit: they are ignored when it is read and never written again. An
//! outcome or a stamp of the CPU minimum's calibration, which no longer
//! exists, is ignored the same way. A file written before the clamp existed
//! reads with the budget off.
//!
//! It is read and written like the other files of the data folder
//! ([`crate::tuning::store`]): only through [`gt_platform::secure_dir`],
//! with the folder checked each time, the size capped before a byte is
//! read, and a change written whole to a new protected file that is flushed
//! and moved over the old one. A file that cannot be read is never
//! rewritten, and nothing is stored while it cannot be read.

use std::path::Path;

use gt_core::budget::{CalibrationOutcome, CalibrationStep, Reserve, RESERVE_MAX_MW, RESERVE_MIN_MW};
use gt_core::guard::Drain;
use gt_platform::secure_dir::Trust;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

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
    /// How the newest calibration ended; one of a step that no longer
    /// exists reads as none.
    #[serde(default, deserialize_with = "known_or_none")]
    pub last_calibration: Option<CalibrationOutcome>,
    /// Whether the budget is switched on.
    #[serde(default)]
    pub enabled: bool,
    /// The user's own total draw limit, in milliwatts; `None`: the
    /// adapter's rating.
    #[serde(default)]
    pub total_draw_limit_mw: Option<u32>,
    /// The newest drain the guard saw; none in a file of an older build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_drain: Option<Drain>,
    /// The calibration under way, stamped before it starts (the file
    /// first) and cleared when it ends: a start of the service that finds
    /// it records that the run ended because the service stopped without
    /// ending it. None in a file of an older build, and for a step that no
    /// longer exists.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "known_or_none")]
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

/// A field that reads as `None` when it holds something this build does
/// not know (a step of a calibration that no longer exists), instead of
/// making the whole file unreadable.
fn known_or_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

impl Default for BudgetFile {
    fn default() -> Self {
        Self {
            version: TUNING_FILE_VERSION,
            reserve: None,
            last_calibration: None,
            enabled: false,
            total_draw_limit_mw: None,
            last_drain: None,
            under_way: None,
        }
    }
}

impl Versioned for BudgetFile {
    fn version(&self) -> u32 {
        self.version
    }

    /// A reserve outside the bounds is refused: none could have been
    /// stored.
    fn flaw(&self) -> Option<String> {
        if let Some(reserve) = &self.reserve {
            if !(RESERVE_MIN_MW..=RESERVE_MAX_MW).contains(&reserve.mw) {
                return Some(format!("its reserve of {} mW is out of bounds", reserve.mw));
            }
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

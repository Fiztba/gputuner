//! The budget's numbers' file: `budget.json` in the data folder, beside the
//! machine's settings. It holds the system reserve, the CPU minimum and how
//! the newest calibration ended, each with when and how it came about.
//!
//! It is read and written like the other files of the data folder
//! ([`crate::tuning::store`]): only through [`gt_platform::secure_dir`],
//! with the folder checked each time, the size capped before a byte is
//! read, and a change written whole to a new protected file that is flushed
//! and moved over the old one. A file that cannot be read is never
//! rewritten, and nothing is stored while it cannot be read.

use std::path::Path;

use gt_core::budget::{CalibrationOutcome, CpuMinimum, Reserve, RESERVE_MAX_MW, RESERVE_MIN_MW};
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
}

impl Default for BudgetFile {
    fn default() -> Self {
        Self {
            version: TUNING_FILE_VERSION,
            reserve: None,
            cpu_minimum: None,
            last_calibration: None,
        }
    }
}

impl Versioned for BudgetFile {
    fn version(&self) -> u32 {
        self.version
    }

    /// A reserve outside the bounds, or a CPU minimum that is not below the
    /// draw without the cap, is refused: neither could have been stored.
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

//! `validation.json` in the data folder: the test under way, stamped before
//! it begins, and the newest results of each GPU. The results of a profile
//! are kept with the profile.
//!
//! It is read and written like the other files of the data folder
//! ([`crate::tuning::store`]). A file that cannot be read is never
//! rewritten, and no test begins while it cannot be read.

use std::path::Path;

use gt_core::validation::{StoredTest, TestKind, TestOutcome};
use gt_core::{GpuId, TuningValues};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use super::run::{Subject, Tested};
use crate::tuning::store::{self, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the tests are kept in.
pub const VALIDATION_FILE: &str = "validation.json";

/// The most results that are kept: far more than two for each GPU of any
/// machine.
const MOST_RESULTS: usize = 64;

/// The test under way, as it is stamped. A start of the service that finds
/// it knows that the test did not end in an orderly way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// The GPU.
    pub gpu: GpuId,
    /// Which test.
    pub kind: TestKind,
    /// The values under test; `None` for the GPU's own settings.
    pub values: Option<TuningValues>,
    /// The id of the profile under test.
    pub profile: Option<String>,
    /// The values that profile held.
    pub profile_values: Option<TuningValues>,
    /// The run of Windows it began in; `None` when that could not be told.
    pub boot_session: Option<u64>,
    /// The graphics driver's version.
    pub driver_version: Option<String>,
    /// The GPU's firmware version.
    pub vbios_version: Option<String>,
    /// The version of the load.
    pub load_version: String,
    /// Whether the values were switched off for a piece of a comparison, so
    /// that what happened then says nothing against them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub laid_aside: bool,
}

impl Stamp {
    pub(crate) fn of(subject: &Subject, boot_session: Option<u64>) -> Self {
        let profile = subject.profile.as_ref();
        Self {
            gpu: subject.gpu.clone(),
            kind: subject.kind,
            values: subject.values,
            profile: profile.map(|profile| profile.id.clone()),
            profile_values: profile.map(|profile| profile.values),
            boot_session,
            driver_version: subject.driver_version.clone(),
            vbios_version: subject.vbios_version.clone(),
            load_version: subject.load_version.clone(),
            laid_aside: false,
        }
    }

    pub(crate) fn subject(&self) -> Subject {
        let profile = self.profile.clone().zip(self.profile_values);
        Subject {
            gpu: self.gpu.clone(),
            kind: self.kind,
            values: self.values,
            applied_at_unix_s: None,
            profile: profile.map(|(id, values)| Tested { id, values }),
            raised_power_limit_mw: None,
            driver_version: self.driver_version.clone(),
            vbios_version: self.vbios_version.clone(),
            load_version: self.load_version.clone(),
        }
    }
}

/// The contents of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationFile {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// The test under way.
    pub under_way: Option<Stamp>,
    /// The newest results: see [`gt_core::validation::TestState::results`].
    pub results: Vec<StoredTest>,
}

impl Default for ValidationFile {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, under_way: None, results: Vec::new() }
    }
}

impl ValidationFile {
    /// Puts `test` in the place of the last result of the same test of the
    /// same GPU and the same kind of subject: its own settings, or values of
    /// this app's. One
    /// that was not finished takes the place only of another such: it says
    /// nothing against what was found before.
    pub(crate) fn keep(&mut self, test: StoredTest) {
        let says = |test: &StoredTest| test.result.outcome != TestOutcome::NotFinished;
        let new_says = says(&test);
        self.results.retain(|old| {
            old.gpu != test.gpu
                || old.result.kind != test.result.kind
                || old.values.is_some() != test.values.is_some()
                || (says(old) && !new_says)
        });
        self.results.push(test);
    }
}

impl Versioned for ValidationFile {
    fn version(&self) -> u32 {
        self.version
    }

    fn flaw(&self) -> Option<String> {
        let count = self.results.len();
        (count > MOST_RESULTS).then(|| format!("it holds {count} results"))
    }
}

/// Reads the file in `dir`; empty when the folder or the file is not there.
/// Read-only.
pub fn load(dir: &Path, trust: &Trust) -> Result<ValidationFile, TuningStoreError> {
    store::load(dir, VALIDATION_FILE, trust)
}

/// Writes the file into `dir`, whole, and flushes it.
pub fn save(dir: &Path, trust: &Trust, file: &ValidationFile) -> Result<(), TuningStoreError> {
    store::ensure_dir(dir, trust)?;
    store::save(dir, VALIDATION_FILE, trust, file)
}

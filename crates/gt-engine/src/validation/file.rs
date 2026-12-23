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
            search_step: None,
        }
    }
}

/// The most failed values that are kept.
const MOST_FAILED: usize = 64;

/// Values that failed a test, whichever and whoever ran it. One pass
/// afterwards does not take that back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedValues {
    /// The GPU.
    pub gpu: GpuId,
    /// The graphics driver's version.
    pub driver_version: String,
    /// The values, as they were asked for.
    pub values: TuningValues,
    /// After how many seconds of the test; 0 when that is not known.
    pub after_s: u32,
    /// When, in seconds since the Unix epoch.
    pub at_unix_s: u64,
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
    /// The values that failed with each GPU's present driver.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<FailedValues>,
}

impl Default for ValidationFile {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, under_way: None, results: Vec::new(), failed: Vec::new() }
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

    /// Notes values that failed. Those of the GPU's earlier drivers go: they
    /// say nothing of this one.
    pub(crate) fn note_failed(&mut self, new: FailedValues) {
        self.failed.retain(|old| {
            old.gpu != new.gpu
                || (old.driver_version == new.driver_version && old.values != new.values)
        });
        self.failed.push(new);
        let over = self.failed.len().saturating_sub(MOST_FAILED);
        self.failed.drain(..over);
    }
}

impl Versioned for ValidationFile {
    fn version(&self) -> u32 {
        self.version
    }

    fn flaw(&self) -> Option<String> {
        let (count, failed) = (self.results.len(), self.failed.len());
        if count > MOST_RESULTS {
            return Some(format!("it holds {count} results"));
        }
        (failed > MOST_FAILED).then(|| format!("it holds {failed} failed values"))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(gpu: &str, driver: &str, offset_mhz: i32, at_unix_s: u64) -> FailedValues {
        FailedValues {
            gpu: GpuId::new(gpu),
            driver_version: driver.to_owned(),
            values: crate::tuning::searching::tuned(crate::search::Tune::raised(offset_mhz * 1000)),
            after_s: 30,
            at_unix_s,
        }
    }

    #[test]
    fn failed_values_are_kept_once_and_only_for_the_present_driver() {
        let mut file = ValidationFile::default();
        for one in [("a", "1", 30, 1), ("b", "1", 30, 2), ("a", "1", 60, 3), ("a", "1", 30, 4)] {
            file.note_failed(failed(one.0, one.1, one.2, one.3));
        }
        let times = |file: &ValidationFile| file.failed.iter().map(|one| one.at_unix_s).collect::<Vec<_>>();
        assert_eq!(times(&file), [2, 3, 4]);
        // Another driver on the one GPU.
        file.note_failed(failed("a", "2", 90, 5));
        assert_eq!(times(&file), [2, 5]);
        // The oldest go first.
        for at in 0..MOST_FAILED {
            file.note_failed(failed("a", "2", 100 + i32::try_from(at).unwrap(), 10));
        }
        assert_eq!((file.failed.len(), file.failed[0].at_unix_s, file.flaw()), (MOST_FAILED, 10, None));
    }

    #[test]
    fn a_file_from_before_the_list_is_read() {
        let file: ValidationFile =
            serde_json::from_str(r#"{"version":1,"under_way":null,"results":[]}"#).unwrap();
        assert!(file.failed.is_empty());
        assert!(!serde_json::to_string(&file).unwrap().contains("failed"));
    }
}

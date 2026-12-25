//! The three files profiles keep in the data folder, and nothing else.
//!
//! - `profiles.json`: every stored profile, with its state.
//! - `start-apply.json`: the record of start-up applies, one per GPU: which
//!   profile was applied at start, in which run of Windows, and how that
//!   ended. It is what the boot guard reads.
//! - `applied-at-stop.json`: what was applied when the service was stopped,
//!   for the one an update puts in its place (`super::after_update`).
//!
//! All are read and written exactly like the tuning journal
//! ([`crate::tuning::store`]): only through [`gt_platform::secure_dir`],
//! with the folder checked each time, the size capped at 1 MiB, and a change
//! written to a new protected file that is flushed and moved over the old
//! one. A file that cannot be read is never rewritten.

use std::path::Path;

use gt_core::identity::PciIds;
use gt_core::{is_profile_id, GpuId, Profile, TuningSource, TuningValues, MAX_PROFILES};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use crate::tuning::store::{self, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the profiles are kept in.
pub const PROFILES_FILE: &str = "profiles.json";
/// The file the record of start-up applies is kept in.
pub const START_APPLY_FILE: &str = "start-apply.json";
/// The file the note of what was applied at a stop is kept in.
pub const APPLIED_AT_STOP_FILE: &str = "applied-at-stop.json";

/// The contents of the profiles file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProfiles {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// Every profile, oldest first.
    pub profiles: Vec<Profile>,
    /// The profiles whose "apply at start" mark was made by a client with
    /// the `override` level, for a limit above the factory maximum: they
    /// are applied at start with that level. Every other mark was made with
    /// `tune`. An id counts only while its profile is marked. Left out of
    /// the file when there is none, so that a file without one reads the
    /// same to a build that knows no such marks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub override_marks: Vec<String>,
}

impl Default for StoredProfiles {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, profiles: Vec::new(), override_marks: Vec::new() }
    }
}

/// `marks` without the ids of profiles in `profiles` that are not marked
/// "apply at start", or not there at all. Pure.
pub(crate) fn standing_marks(profiles: &[Profile], marks: &[String]) -> Vec<String> {
    let marked = |id: &&String| profiles.iter().any(|p| &p.id == *id && p.automatic.any());
    let mut standing: Vec<String> = Vec::new();
    for id in marks.iter().filter(marked) {
        if !standing.contains(id) {
            standing.push(id.clone());
        }
    }
    standing
}

impl Versioned for StoredProfiles {
    fn version(&self) -> u32 {
        self.version
    }

    /// What the engine relies on when it looks a profile up: every id has
    /// the form of an id and is there once, and the list is within its
    /// limit.
    fn flaw(&self) -> Option<String> {
        if self.profiles.len() > MAX_PROFILES {
            let count = self.profiles.len();
            return Some(format!("it holds {count} profiles, more than the {MAX_PROFILES} kept"));
        }
        for (index, profile) in self.profiles.iter().enumerate() {
            if !is_profile_id(&profile.id) {
                return Some(format!("profile {} has no usable id", index + 1));
            }
            if self.profiles[..index].iter().any(|earlier| earlier.id == profile.id) {
                return Some(format!("the id {} is there twice", profile.id));
            }
        }
        None
    }
}

/// How a start-up apply ended, as far as the service got to write it down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartPhase {
    /// Written and flushed before the apply. Still there at the next start
    /// of Windows, it means that this apply may have brought the machine
    /// down.
    InProgress,
    /// Two minutes after the apply the values were still in place.
    Survived,
    /// The apply ended in an orderly way before the two minutes were up:
    /// the service was asked to stop, Windows shut down, or the values were
    /// put back or replaced on purpose.
    Stopped,
}

/// The newest start-up apply of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRecord {
    /// The GPU the profile was applied to.
    pub gpu: GpuId,
    /// The id of the profile.
    pub profile: String,
    /// The run of Windows it was applied in: the creation time of the
    /// Windows System process (`gt_platform::process::boot_session_marker`).
    pub boot_session: u64,
    /// How it ended.
    pub phase: StartPhase,
    /// When the record was last written, in seconds since the Unix epoch.
    /// For people who read the file; nothing is decided from it.
    pub at_unix_s: u64,
    /// Whether the apply brought a limit above its control's factory
    /// maximum: the boot guard then sets it aside as the safeguard does.
    /// Left out of the file when false, so that such a record reads the
    /// same to a build that knows no raised limits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raised: bool,
}

/// The contents of the start-apply file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRecords {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// At most one record per GPU: its newest start-up apply.
    pub records: Vec<StartRecord>,
}

impl Default for StartRecords {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, records: Vec::new() }
    }
}

impl Versioned for StartRecords {
    fn version(&self) -> u32 {
        self.version
    }
}

impl StartRecords {
    /// The record of a GPU, if it has one.
    pub fn record(&self, gpu: &GpuId) -> Option<&StartRecord> {
        self.records.iter().find(|record| &record.gpu == gpu)
    }

    /// Stores `record`, replacing the one its GPU had.
    pub fn set(&mut self, record: StartRecord) {
        self.clear(&record.gpu);
        self.records.push(record);
    }

    /// Removes the record of a GPU; true when there was one.
    pub fn clear(&mut self, gpu: &GpuId) -> bool {
        let before = self.records.len();
        self.records.retain(|record| &record.gpu != gpu);
        self.records.len() != before
    }
}

/// What was applied to one GPU when the service was stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftApplied {
    /// The GPU.
    pub gpu: GpuId,
    /// Its PCI ids, so that nothing is applied to another model.
    pub pci: Option<PciIds>,
    /// Who had asked for it.
    pub source: TuningSource,
    /// The id of the profile it was; `None` for values set by hand.
    pub profile: Option<String>,
    /// The values.
    pub values: TuningValues,
}

/// The contents of the note of what was applied at a stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedAtStop {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// The process the service ran in: only the service that is told it
    /// replaces this one goes by the note.
    pub process: u32,
    /// The run of Windows, as in [`StartRecord::boot_session`].
    pub boot_session: u64,
    /// Whether the profiles followed the mains (else the battery); `None`
    /// when that was not known yet.
    pub on_mains: Option<bool>,
    /// The GPUs with something applied; none once the note has been used.
    pub gpus: Vec<LeftApplied>,
}

impl Default for AppliedAtStop {
    fn default() -> Self {
        let (version, gpus) = (TUNING_FILE_VERSION, Vec::new());
        Self { version, process: 0, boot_session: 0, on_mains: None, gpus }
    }
}

impl Versioned for AppliedAtStop {
    fn version(&self) -> u32 {
        self.version
    }
}

/// Reads the profiles in `dir`; none when the folder or the file is not
/// there. Read-only. What a profile says about being applicable at start is
/// worked out from its values, never taken from the file.
pub fn load_profiles(dir: &Path, trust: &Trust) -> Result<Vec<Profile>, TuningStoreError> {
    load_stored(dir, trust).map(|stored| stored.profiles)
}

/// Reads the profiles in `dir` with the marks made with the `override`
/// level; none when the folder or the file is not there. Read-only. A mark
/// of a profile that is not marked, or not there, is left out.
pub fn load_stored(dir: &Path, trust: &Trust) -> Result<StoredProfiles, TuningStoreError> {
    let mut stored: StoredProfiles = store::load(dir, PROFILES_FILE, trust)?;
    stored.profiles.iter_mut().for_each(Profile::refresh_computed);
    stored.override_marks = standing_marks(&stored.profiles, &stored.override_marks);
    Ok(stored)
}

/// Writes `profiles` into `dir` and flushes them, with no mark made with
/// the `override` level.
pub fn save_profiles(
    dir: &Path,
    trust: &Trust,
    profiles: &[Profile],
) -> Result<(), TuningStoreError> {
    save_stored(dir, trust, profiles, &[])
}

/// Writes `profiles` into `dir` with `override_marks`, the profiles whose
/// mark was made with the `override` level, and flushes them. A mark of a
/// profile that is not marked is left out.
pub fn save_stored(
    dir: &Path,
    trust: &Trust,
    profiles: &[Profile],
    override_marks: &[String],
) -> Result<(), TuningStoreError> {
    let stored = StoredProfiles {
        version: TUNING_FILE_VERSION,
        profiles: profiles.to_vec(),
        override_marks: standing_marks(profiles, override_marks),
    };
    store::save(dir, PROFILES_FILE, trust, &stored)
}

/// Reads the record of start-up applies in `dir`; empty when the folder or
/// the file is not there. Read-only.
pub fn load_start_records(dir: &Path, trust: &Trust) -> Result<StartRecords, TuningStoreError> {
    store::load(dir, START_APPLY_FILE, trust)
}

/// Writes the record of start-up applies into `dir` and flushes it.
pub fn save_start_records(
    dir: &Path,
    trust: &Trust,
    records: &StartRecords,
) -> Result<(), TuningStoreError> {
    store::save(dir, START_APPLY_FILE, trust, records)
}

/// Reads the note of what was applied at the last stop in `dir`; empty when
/// the folder or the file is not there. Read-only.
pub fn load_applied_at_stop(dir: &Path, trust: &Trust) -> Result<AppliedAtStop, TuningStoreError> {
    store::load(dir, APPLIED_AT_STOP_FILE, trust)
}

/// Writes the note of what is applied at a stop into `dir` and flushes it.
pub fn save_applied_at_stop(
    dir: &Path,
    trust: &Trust,
    note: &AppliedAtStop,
) -> Result<(), TuningStoreError> {
    store::save(dir, APPLIED_AT_STOP_FILE, trust, note)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

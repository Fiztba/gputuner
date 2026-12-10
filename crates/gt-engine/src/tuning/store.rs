//! The two files tuning keeps in the data folder, and nothing else.
//!
//! - `tuning-journal.json`: what is applied to each GPU and what was there
//!   before, written and flushed before any hardware write, plus the newest
//!   incident of each GPU. It is what lets a revert go back, and what the
//!   service looks at after a crash.
//! - `confirmed-writes.json`: the controls whose write has once read back
//!   correctly, per GPU model and driver branch.
//!
//! Every read and write goes through [`gt_platform::secure_dir`], as for the
//! baselines and the settings: the folder must pass the trust check each
//! time, a file is opened through the file check with its size capped, and a
//! change is written to a new protected file that is flushed and moved over
//! the old one. A file that cannot be read (untrusted, not valid, of a
//! version this build does not know) is never rewritten: tuning then stays
//! off, because the journal could not be trusted to say what is applied.

use std::path::{Path, PathBuf};

use gt_core::identity::PciIds;
use gt_core::{ControlId, GpuId, TuningIncident, TuningSource, TuningValues, VfShapeSetting};
use gt_platform::secure_dir::{self, Kind, SecureDirError, Trust};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::boot::BootSession;
use crate::trusted::{self, EnsureFailure, Failure};

/// The file the journal is kept in.
pub const JOURNAL_FILE: &str = "tuning-journal.json";
/// The file the confirmed writes are kept in.
pub const CONFIRMED_FILE: &str = "confirmed-writes.json";
/// Neither file is read when it is larger than this, and neither is written
/// when it would grow past it. Both are a few hundred bytes.
pub const MAX_TUNING_FILE_BYTES: u64 = 1024 * 1024;
/// The version both files are written with. A file of another version is
/// not read.
pub const TUNING_FILE_VERSION: u32 = 1;

/// How far an apply got when its journal entry was last written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Written before the hardware write: the values may or may not be in
    /// place.
    Pending,
    /// The values were written and read back.
    Applied,
}

/// What is, or is about to be, applied to one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// The GPU.
    pub gpu: GpuId,
    /// Its PCI ids when the entry was written, so that the values are never
    /// put back on a different GPU model.
    pub pci: Option<PciIds>,
    /// How far the apply got.
    pub phase: Phase,
    /// The values this app applied.
    pub applied: TuningValues,
    /// What was there before this app's first change.
    pub before: TuningValues,
    /// When the values were applied, in seconds since the Unix epoch.
    pub applied_at_unix_s: u64,
    /// Who asked for them.
    pub source: TuningSource,
    /// The id of the profile the applied values came from, when they came
    /// from one. Left out of the file when there is none, so that an entry
    /// applied by hand reads the same to a build that knows no profiles;
    /// an entry such a build wrote has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The run of Windows the entry was written in, when it could be told.
    pub boot_session: Option<BootSession>,
    /// The platform controller's GPU target, in milliwatts, as it read
    /// before this app first raised it for a power limit above the factory
    /// maximum: what every put-back of the entry writes the target back to,
    /// before the policy's limit. Like `before`, the first one recorded
    /// stays. Left out of the file when there is none, so that an entry
    /// without one reads the same to a build that knows no such value; an
    /// entry such a build wrote has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_target_before_mw: Option<u32>,
    /// Where the V/F curve in `applied` was made from a shape: that shape
    /// exactly as it was asked (`applied` holds it with its limit at the
    /// voltage of the point it was taken at). What a profile that holds a
    /// shape is compared with to tell that it is what is applied. Left out
    /// of the file when there is none, so that an entry without one reads
    /// the same to the build before; an entry that build wrote has none, and
    /// is then compared by the shape `applied` holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vf_shape_asked: Option<VfShapeSetting>,
}

/// The newest incident of one GPU, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredIncident {
    /// The GPU.
    pub gpu: GpuId,
    /// What happened.
    pub incident: TuningIncident,
}

/// A value of a journal entry that lay above its control's factory maximum
/// when it was applied: what makes the entry a raised one, which the
/// safeguard watches ([`crate::tuning::safeguard`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaisedValue {
    /// The GPU.
    pub gpu: GpuId,
    /// The control.
    pub control: ControlId,
    /// The value applied.
    pub value: i64,
    /// The control's factory maximum at the time of the apply.
    pub factory_max: i64,
}

/// The contents of the journal file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// At most one entry per GPU: what is applied to it.
    pub entries: Vec<JournalEntry>,
    /// At most one incident per GPU: the newest.
    pub incidents: Vec<StoredIncident>,
    /// The values of the entries that lay above their control's factory
    /// maximum when they were applied, written in the same write as the
    /// entry. A value counts only while the entry of its GPU still holds it
    /// ([`Journal::raised_of`]). Left out of the file when there is none, so
    /// that a journal without one reads the same to a build that knows no
    /// such values; a journal such a build wrote has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raised: Vec<RaisedValue>,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            version: TUNING_FILE_VERSION,
            entries: Vec::new(),
            incidents: Vec::new(),
            raised: Vec::new(),
        }
    }
}

impl Journal {
    /// The entry of a GPU, if it has one.
    pub fn entry(&self, gpu: &GpuId) -> Option<&JournalEntry> {
        self.entries.iter().find(|entry| &entry.gpu == gpu)
    }

    /// Stores `entry`, replacing the one its GPU had. What the journal
    /// records about values above the factory maximum stays as it is: it
    /// counts for as long as the entry holds those values.
    pub fn set_entry(&mut self, entry: JournalEntry) {
        self.entries.retain(|held| held.gpu != entry.gpu);
        self.entries.push(entry);
    }

    /// Removes the entry of a GPU, and what the journal records about its
    /// values above the factory maximum; true when there was an entry.
    pub fn close_entry(&mut self, gpu: &GpuId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| &entry.gpu != gpu);
        self.raised.retain(|value| &value.gpu != gpu);
        self.entries.len() != before
    }

    /// The values above their control's factory maximum that the entry of
    /// `gpu` holds: those recorded for it whose control the entry still
    /// names with that value. Empty when it has no entry, or holds none.
    pub fn raised_of(&self, gpu: &GpuId) -> Vec<RaisedValue> {
        let Some(entry) = self.entry(gpu) else { return Vec::new() };
        let holds = |value: &&RaisedValue| {
            &value.gpu == gpu && entry.applied.value(value.control) == Some(value.value)
        };
        self.raised.iter().filter(holds).cloned().collect()
    }

    /// Records, for the entry of `gpu` that an apply of the controls
    /// `named` has just written, which of them lie above their factory
    /// maximum (`raised`): what was recorded for those controls goes, and
    /// what was recorded for the others stays, for as long as the entry
    /// holds them.
    pub fn set_raised(&mut self, gpu: &GpuId, named: &[ControlId], raised: Vec<RaisedValue>) {
        self.raised.retain(|value| &value.gpu != gpu || !named.contains(&value.control));
        self.raised.extend(raised);
    }

    /// The newest incident of a GPU, if it has one.
    pub fn incident(&self, gpu: &GpuId) -> Option<&TuningIncident> {
        self.incidents.iter().find(|stored| &stored.gpu == gpu).map(|stored| &stored.incident)
    }

    /// Records `incident` as the newest of `gpu`.
    pub fn set_incident(&mut self, gpu: &GpuId, incident: TuningIncident) {
        self.incidents.retain(|stored| &stored.gpu != gpu);
        self.incidents.push(StoredIncident { gpu: gpu.clone(), incident });
    }
}

/// One control whose write has read back correctly on one GPU model and
/// driver branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedWrite {
    /// The GPU model.
    pub pci: PciIds,
    /// The driver branch.
    pub driver_branch: String,
    /// The control.
    pub control: ControlId,
    /// When the write was confirmed, in seconds since the Unix epoch.
    pub confirmed_at_unix_s: u64,
}

/// The contents of the confirmed-writes file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmed {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// Every confirmed write, oldest first.
    pub writes: Vec<ConfirmedWrite>,
}

impl Default for Confirmed {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, writes: Vec::new() }
    }
}

impl Confirmed {
    /// Whether a write of `control` has been confirmed on this GPU model and
    /// driver branch. A model or branch that is not known is never
    /// confirmed: there is nothing to match it with.
    pub fn holds(&self, pci: Option<&PciIds>, branch: Option<&str>, control: ControlId) -> bool {
        let (Some(pci), Some(branch)) = (pci, branch) else { return false };
        self.writes
            .iter()
            .any(|w| &w.pci == pci && w.driver_branch == branch && w.control == control)
    }

    /// Records a confirmed write; false when the model or the branch is not
    /// known, and nothing can then be recorded.
    pub fn add(
        &mut self,
        pci: Option<&PciIds>,
        branch: Option<&str>,
        control: ControlId,
        now_unix_s: u64,
    ) -> bool {
        let (Some(pci), Some(branch)) = (pci, branch) else { return false };
        if !self.holds(Some(pci), Some(branch), control) {
            self.writes.push(ConfirmedWrite {
                pci: *pci,
                driver_branch: branch.to_owned(),
                control,
                confirmed_at_unix_s: now_unix_s,
            });
        }
        true
    }
}

/// Why a tuning file could not be read or written. Nothing was written
/// anywhere else.
#[derive(Debug, thiserror::Error)]
pub enum TuningStoreError {
    /// The folder is there and fails the trust check. Nothing in it was
    /// read or written. Administrator rights do not cure this.
    #[error(
        "{path} is not trusted and is not used: it {source}. An administrator has to remove it, \
         or run `gputuner service install`, which sets it aside"
    )]
    Untrusted {
        /// The folder.
        path: PathBuf,
        /// What the trust check found.
        source: SecureDirError,
    },
    /// The folder passes the trust check and the file in it does not. The
    /// file was not read and is not replaced.
    #[error("{path} is not trusted and is not used: it {source}. An administrator has to remove it")]
    UntrustedFile {
        /// The file.
        path: PathBuf,
        /// What the file check found.
        source: SecureDirError,
    },
    /// The folder is missing and could not be created protected (typically
    /// because this process lacks administrator rights).
    #[error("{path} could not be created as a protected directory: {source}")]
    NotCreated {
        /// The folder.
        path: PathBuf,
        /// What `secure_dir` reported.
        source: SecureDirError,
    },
    /// The folder or file could not be opened, read or written, or the file
    /// is over the size cap. With `source` an access-denied failure, the
    /// process lacks administrator rights.
    #[error("{path}: {source}")]
    Io {
        /// The folder or file the failure is about.
        path: PathBuf,
        /// What `secure_dir` reported.
        source: SecureDirError,
    },
    /// A trusted file that does not hold what it should, or is of a version
    /// this build does not know. It is never rewritten.
    #[error(
        "{path} cannot be used ({reason}) and was left untouched; an administrator has to remove it"
    )]
    Unusable {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The contents could not be turned into JSON.
    #[error("{path} could not be written as JSON: {source}")]
    Encode {
        /// The file.
        path: PathBuf,
        /// What the encoder reported.
        source: serde_json::Error,
    },
    /// The folder is one of the old app's, which this app never writes.
    #[error("{path} belongs to the previous app and is never written")]
    LegacyDirectory {
        /// The folder.
        path: PathBuf,
    },
}

impl TuningStoreError {
    /// Whether the failure is one that administrator rights cure: Windows
    /// refused to create the protected folder, or denied access to the
    /// folder or the file. False for everything else, in particular for a
    /// folder or file that is not trusted.
    pub fn needs_administrator_rights(&self) -> bool {
        match self {
            Self::NotCreated { source, .. } | Self::Io { source, .. } => {
                trusted::needs_rights(source)
            }
            _ => false,
        }
    }
}

/// A file with a version field, so that one written by a build this one
/// does not understand is refused instead of half-read. The profiles and
/// the record of start-up applies ([`crate::profiles`]) are kept the same
/// way, in the same folder.
pub(crate) trait Versioned: DeserializeOwned + Serialize + Default {
    /// The version the file says it has.
    fn version(&self) -> u32;

    /// The versions this build reads: [`TUNING_FILE_VERSION`] alone, unless
    /// the file says otherwise (the cap's journal reads its older form).
    fn readable_versions(&self) -> &'static [u32] {
        &[TUNING_FILE_VERSION]
    }

    /// What is wrong with the contents beyond their form, if anything. A
    /// file that parses and breaks a rule its reader relies on is refused
    /// like one that does not parse.
    fn flaw(&self) -> Option<String> {
        None
    }
}

impl Versioned for Journal {
    fn version(&self) -> u32 {
        self.version
    }
}

impl Versioned for Confirmed {
    fn version(&self) -> u32 {
        self.version
    }
}

/// Turns a failed read or write of `dir\name` into this store's error,
/// naming the folder or the file as the case may be. The firmware image
/// ([`crate::ceiling`]) is kept through the same gate and fails the same
/// ways.
pub(crate) fn failed(
    dir: &Path,
    name: &str,
    trust: &Trust,
    error: SecureDirError,
) -> TuningStoreError {
    let file = trusted::file_in(dir, name);
    match trusted::classify(dir, trust, error) {
        Failure::UntrustedDir(source) => {
            TuningStoreError::Untrusted { path: dir.to_path_buf(), source }
        }
        Failure::UntrustedFile(source) => TuningStoreError::UntrustedFile { path: file, source },
        Failure::Other(source) => TuningStoreError::Io { path: file, source },
    }
}

/// Reads `dir\name`. A missing folder or file is the empty default.
/// Read-only: nothing is created, moved or changed.
pub(crate) fn load<T: Versioned>(
    dir: &Path,
    name: &str,
    trust: &Trust,
) -> Result<T, TuningStoreError> {
    let unusable = |reason: String| TuningStoreError::Unusable {
        path: trusted::file_in(dir, name),
        reason,
    };
    match secure_dir::read_file(dir, name, trust, MAX_TUNING_FILE_BYTES) {
        Ok(Some(bytes)) => {
            let value: T = serde_json::from_slice(&bytes)
                .map_err(|error| unusable(format!("it is not valid: {error}")))?;
            if !value.readable_versions().contains(&value.version()) {
                let found = value.version();
                let reads = value
                    .readable_versions()
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(" and ");
                let word = if value.readable_versions().len() == 1 { "version" } else { "versions" };
                return Err(unusable(format!(
                    "it has version {found} and this build reads {word} {reads}"
                )));
            }
            match value.flaw() {
                Some(flaw) => Err(unusable(format!("it is not valid: {flaw}"))),
                None => Ok(value),
            }
        }
        Ok(None) => Ok(T::default()),
        Err(error) => Err(failed(dir, name, trust, error)),
    }
}

/// Replaces `dir\name` with `value`, through a new protected file that is
/// flushed and moved over the old one. The folder must be there and pass
/// the trust check ([`ensure_dir`] makes it).
pub(crate) fn save<T: Versioned>(
    dir: &Path,
    name: &str,
    trust: &Trust,
    value: &T,
) -> Result<(), TuningStoreError> {
    if trusted::is_legacy_dir(dir) {
        return Err(TuningStoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    let path = trusted::file_in(dir, name);
    let json = serde_json::to_vec_pretty(value)
        .map_err(|source| TuningStoreError::Encode { path: path.clone(), source })?;
    let size = json.len() as u64;
    if size > MAX_TUNING_FILE_BYTES {
        // A file this size would be refused when it is read back.
        let source = SecureDirError::TooLarge { size, max: MAX_TUNING_FILE_BYTES };
        return Err(TuningStoreError::Io { path, source });
    }
    secure_dir::write_file(dir, name, trust, Kind::Data, &json)
        .map_err(|error| failed(dir, name, trust, error))
}

/// Creates the data folder protected when it is missing, and checks it
/// either way. Never the old app's folders.
pub fn ensure_dir(dir: &Path, trust: &Trust) -> Result<(), TuningStoreError> {
    if trusted::is_legacy_dir(dir) {
        return Err(TuningStoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    trusted::ensure_data_dir(dir, trust).map_err(|failure| match failure {
        EnsureFailure::Untrusted(source) => {
            TuningStoreError::Untrusted { path: dir.to_path_buf(), source }
        }
        EnsureFailure::NotCreated(source) => {
            TuningStoreError::NotCreated { path: dir.to_path_buf(), source }
        }
    })
}

/// Reads the journal in `dir`; empty when the folder or the file is not
/// there. Read-only.
pub fn load_journal(dir: &Path, trust: &Trust) -> Result<Journal, TuningStoreError> {
    load(dir, JOURNAL_FILE, trust)
}

/// Writes the journal into `dir` and flushes it.
pub fn save_journal(dir: &Path, trust: &Trust, journal: &Journal) -> Result<(), TuningStoreError> {
    save(dir, JOURNAL_FILE, trust, journal)
}

/// Reads the confirmed writes in `dir`; empty when the folder or the file
/// is not there. Read-only.
pub fn load_confirmed(dir: &Path, trust: &Trust) -> Result<Confirmed, TuningStoreError> {
    load(dir, CONFIRMED_FILE, trust)
}

/// Writes the confirmed writes into `dir`.
pub fn save_confirmed(
    dir: &Path,
    trust: &Trust,
    confirmed: &Confirmed,
) -> Result<(), TuningStoreError> {
    save(dir, CONFIRMED_FILE, trust, confirmed)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

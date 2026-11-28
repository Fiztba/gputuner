//! The override journal: one file per GPU in the data folder, which says
//! what this app wrote to that GPU's driver key, and what has become of it.
//!
//! The file is `override-<gpu>.json`, where `<gpu>` is the GPU's id with
//! every character other than an ASCII letter, a digit or a hyphen written
//! as `_` and two lowercase hexadecimal digits per byte (`nvidia:2860:0`
//! is `override-nvidia_3a2860_3a0.json`). It is read and written exactly
//! like the tuning journal ([`crate::tuning::store`]): only through
//! [`gt_platform::secure_dir`], with the folder checked each time, the size
//! capped before a byte is read, and a change written to a new protected
//! file that is flushed and moved over the old one. A file that cannot be
//! read is never rewritten.
//!
//! A journal that is open says `written`; a passed check after the driver
//! loaded makes the override on trial, and keeping it adds who kept it and
//! when ([`KeptBy`]): neither is a status of its own in the file.
//!
//! An apply writes the journal, with the status [`JournalStatus::Written`],
//! and flushes it **before** the registry is touched (hard rule 3). A
//! journal that is closed stays in the file, with how it was closed, until
//! the next apply on the GPU takes its place.
//!
//! One apply or removal of an override at a time in this process
//! ([`lock`]), whichever GPU and engine it is for.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::{
    GpuId, OverrideRequest, OverrideValue, PciIds, PlannedValue, PlatformPowerReading,
    PowerPolicyEntry, TouchedField,
};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use crate::trusted;
use crate::tuning::store::{self as tuning_store, TuningStoreError, Versioned, TUNING_FILE_VERSION};

mod reload;

pub use reload::{process_token, ReloadPurpose, ReloadRecord};

/// What the name of every override journal starts with.
pub const OVERRIDE_FILE_PREFIX: &str = "override-";

/// One apply or removal of an override at a time in this process.
static OPERATION: Mutex<()> = Mutex::new(());

/// Waits for the apply or removal of an override in progress, if any, and
/// holds the next.
pub(crate) fn lock() -> MutexGuard<'static, ()> {
    OPERATION.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The name of the file the override journal of `gpu` is kept in. Pure.
pub fn journal_file_name(gpu: &GpuId) -> String {
    let mut name = OVERRIDE_FILE_PREFIX.to_owned();
    for byte in gpu.as_str().bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("_{byte:02x}"));
        }
    }
    name.push_str(".json");
    name
}

/// Who the GPU was when its override was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalIdentity {
    /// Its PCI ids, when they are known.
    pub pci: Option<PciIds>,
    /// The firmware version the values were computed for: the map's.
    pub firmware_version: String,
    /// The VBIOS version the driver reported.
    pub vbios_version: Option<String>,
    /// The driver version.
    pub driver_version: Option<String>,
}

/// How a journal was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Closing {
    /// The write failed or did not read back; what was written was deleted
    /// again.
    NotWritten,
    /// This app deleted its values in the run of Windows it wrote them in:
    /// the driver never loaded them.
    Removed,
    /// The values were gone from the key, or somebody else had changed
    /// them. This app never writes them again by itself.
    RemovedExternally,
    /// The check after the driver loaded found a touched maximum still at
    /// its factory value: the override does not work on this machine. This
    /// app deleted its values.
    Ineffective,
    /// The check after the driver loaded found something else than the
    /// planned change. This app deleted its values.
    Unexpected,
    /// The first run of Windows under the values did not end in an orderly
    /// way, the GPU was missing, its backend degraded or its device
    /// reporting a problem to Windows before the override was kept, or the
    /// run could not be told. This app deleted its values at start.
    RemovedAtStart,
    /// The firmware version or the GPU is not the one the values were
    /// written for. This app deleted its values.
    IdentityChanged,
    /// Windows was started in Safe Mode, where the graphics driver is not
    /// loaded, and the service deleted this app's values there without
    /// being asked ([`crate::ceiling::offline`]).
    RemovedInSafeMode,
    /// This app restarted the display adapter, and no engine with the GPU
    /// came back within the wait: the values were deleted through the
    /// registry alone ([`crate::ceiling::offline`]).
    ReloadFailed,
    /// Not an override of this app's: the entry of a removal of override
    /// values this app did not write (`remove_foreign_override`), made
    /// while the driver may have loaded them. It names nothing written
    /// (`written` is empty); `key_before` holds the values deleted, and
    /// `deleted_after_load` says that the driver may hold what it loaded
    /// from them, so that the state is `removal_pending` and a reload of
    /// the driver lets go of it ([`OverrideJournal::is_foreign_removal`]).
    ForeignRemoved,
}

impl Closing {
    /// The override's status while a journal closed this way is the one
    /// there; `None` for the closings that leave the status `none`.
    pub fn shown_status(self) -> Option<gt_core::OverrideStatus> {
        use gt_core::OverrideStatus as S;
        match self {
            Self::NotWritten | Self::Removed | Self::RemovedExternally | Self::ForeignRemoved => {
                None
            }
            Self::Ineffective => Some(S::Ineffective),
            Self::Unexpected => Some(S::Unexpected),
            Self::RemovedAtStart => Some(S::RemovedAtStart),
            Self::IdentityChanged => Some(S::IdentityChanged),
            Self::RemovedInSafeMode => Some(S::RemovedInSafeMode),
            Self::ReloadFailed => Some(S::ReloadFailed),
        }
    }

    /// The closing in the words of a log line.
    pub fn words(self) -> &'static str {
        match self {
            Self::NotWritten => "not written",
            Self::Removed => "removed",
            Self::RemovedExternally => "removed externally",
            Self::Ineffective => "ineffective",
            Self::Unexpected => "unexpected",
            Self::RemovedAtStart => "removed at start",
            Self::IdentityChanged => "identity changed",
            Self::RemovedInSafeMode => "removed in Safe Mode",
            Self::ReloadFailed => "reload failed",
            Self::ForeignRemoved => "values GPUTuner did not write removed",
        }
    }
}

/// The first run of Windows in which the driver may have loaded the values:
/// recorded at the start of the service in that run, before the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstRun {
    /// The run of Windows.
    pub boot_session: u64,
    /// When the service recorded it, in seconds since the Unix epoch.
    pub began_at_unix_s: u64,
}

/// A deletion that is owed: the values are to go, and could not be
/// deleted when that was decided (the GPU was not there, or its key could
/// not be changed). They are deleted when that can be done, and the
/// journal is then closed as `how`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owed {
    /// How the journal is closed once they are gone.
    pub how: Closing,
    /// Why they are to go, in a sentence.
    pub reason: String,
}

/// Set on a journal whose values were deleted in a run of Windows in which
/// the driver may have loaded them: it holds them until it next loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedAfterLoad {
    /// The run of Windows they were deleted in, when it could be told.
    pub in_session: Option<u64>,
}

/// What has become of what a journal says was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JournalStatus {
    /// The values are meant to be in the key. Set before they are written.
    Written,
    /// This app deleted its values in a later run of Windows than the one
    /// it wrote them in: the driver may still hold them until it next
    /// loads.
    RemovalPending {
        /// When they were deleted, in seconds since the Unix epoch.
        removed_at_unix_s: u64,
        /// The run of Windows they were deleted in, when it could be told.
        removed_in_session: Option<u64>,
        /// The account of the client that asked.
        removed_by: String,
    },
    /// Nothing of it is in the key any more, as far as this app is
    /// concerned.
    Closed {
        /// When it was closed, in seconds since the Unix epoch.
        closed_at_unix_s: u64,
        /// How.
        how: Closing,
        /// What happened, in a sentence.
        detail: String,
    },
}

/// What this app wrote, or is about to write, to one GPU's driver key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideJournal {
    /// The GPU.
    pub gpu: GpuId,
    /// Who the GPU was.
    pub identity: JournalIdentity,
    /// True when what was written is the proof.
    pub proof: bool,
    /// The request, as the client made it.
    pub request: OverrideRequest,
    /// The exact names and bytes written, each with the field it replaces.
    pub written: Vec<PlannedValue>,
    /// Every override value the key held before, exactly as stored.
    pub key_before: Vec<OverrideValue>,
    /// The factory value of every field touched, from the map.
    pub factory: Vec<TouchedField>,
    /// Every power policy as the driver reported it just before the write:
    /// its minimum, default and maximum among the rest.
    pub policies: Vec<PowerPolicyEntry>,
    /// The platform controller's values then, when the machine has one.
    pub platform: Option<PlatformPowerReading>,
    /// The run of Windows the values were written in, when it could be
    /// told.
    pub boot_session: Option<u64>,
    /// When they were written, in seconds since the Unix epoch.
    pub written_at_unix_s: u64,
    /// The account of the client that asked.
    pub who: String,
    /// What has become of it.
    #[serde(flatten)]
    pub status: JournalStatus,
    /// The first run of Windows under the values, once the service has
    /// recorded it; it is "in progress" until a check has been made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_run: Option<FirstRun>,
    /// The check made after the driver loaded with the values, once it was
    /// made: passed (the override is on trial), or failed (the journal was
    /// closed as `ineffective` or `unexpected`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<gt_core::OverrideCheck>,
    /// A deletion that was decided and could not be made yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owed: Option<Owed>,
    /// Set when the values were deleted in a run of Windows in which the
    /// driver may have loaded them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_after_load: Option<DeletedAfterLoad>,
    /// Set when the user said to keep the override while it was on trial
    /// ([`crate::Engine::keep_override`]). Never set for the proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<KeptBy>,
    /// The reload of the graphics driver this app began for these values,
    /// while it is open ([`ReloadRecord`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reload: Option<ReloadRecord>,
    /// The SHA-256 of the firmware image the values were planned from, as
    /// lowercase hexadecimal text; `None` in a journal of an earlier build.
    /// The proof's outcome is recorded for this image alone
    /// ([`crate::ceiling::proofs`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_sha256: Option<String>,
}

/// When an override on trial was kept, and who said so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptBy {
    /// When, in seconds since the Unix epoch.
    pub at_unix_s: u64,
    /// The account of the client that asked.
    pub by: String,
}

impl OverrideJournal {
    /// True while the journal says the values are meant to be in the key
    /// (`written`, `on_trial` once a check has passed, and `kept`).
    pub fn is_written(&self) -> bool {
        self.status == JournalStatus::Written
    }

    /// True while the values are meant to be in the key and a check after
    /// the driver loaded them has passed: the override is on trial, or kept.
    pub fn on_trial(&self) -> bool {
        self.is_written() && self.check.as_ref().is_some_and(|check| check.passed)
    }

    /// True while the override is on trial and the user has said to keep
    /// it: the override is `kept`.
    pub fn is_kept(&self) -> bool {
        self.on_trial() && self.kept.is_some()
    }

    /// True while the first run of Windows under the values is recorded
    /// and no check has been made yet.
    pub fn first_run_in_progress(&self) -> bool {
        self.is_written() && self.first_run.is_some() && self.check.is_none()
    }

    /// The reload this app began for these values, while it is under way
    /// (begun, and the driver's load not yet looked at).
    pub fn reload_under_way(&self) -> Option<&ReloadRecord> {
        self.reload.as_ref().filter(|record| record.under_way())
    }

    /// The board power maximum this journal says was written, in
    /// milliwatts; `None` when it wrote none.
    pub fn board_max_written(&self) -> Option<u32> {
        self.written
            .iter()
            .find(|value| {
                value.touches.role == gt_core::PowerPolicyRole::TotalBoardPower
                    && value.touches.field == gt_core::MapFieldKind::Maximum
            })
            .map(|value| value.value)
    }

    /// Whether `key` holds every value this journal says was written, byte
    /// for byte. Pure.
    pub fn all_in(&self, key: &[OverrideValue]) -> bool {
        let held = |name: &str, data: &str| {
            key.iter().any(|value| value.name == name && same_bytes(&value.data_hex, data))
        };
        self.written.iter().all(|value| held(&value.name, &value.data_hex))
    }

    /// Whether `name` with the bytes `data_hex` is, byte for byte, a value
    /// this journal says was written. Pure.
    pub fn wrote(&self, name: &str, data_hex: &str) -> bool {
        self.written.iter().any(|value| value.name == name && same_bytes(&value.data_hex, data_hex))
    }

    /// True for a journal closed as `removed_externally`: somebody else
    /// removed or changed some of what this app wrote.
    pub fn closed_removed_externally(&self) -> bool {
        matches!(self.status, JournalStatus::Closed { how: Closing::RemovedExternally, .. })
    }

    /// Whether this journal still has values of its own in `key`: it is
    /// open, or closed as `removed_externally`, and `key` holds at least one
    /// value it names byte for byte. Such a value is still this app's own:
    /// `remove_override` deletes it. Pure.
    pub fn own_left_in(&self, key: &[OverrideValue]) -> bool {
        (self.is_written() || self.closed_removed_externally())
            && key.iter().any(|value| self.wrote(&value.name, &value.data_hex))
    }

    /// True for the entry of a removal of values this app did not write
    /// ([`Closing::ForeignRemoved`]).
    pub fn is_foreign_removal(&self) -> bool {
        matches!(self.status, JournalStatus::Closed { how: Closing::ForeignRemoved, .. })
    }

    /// This journal without the values it names that somebody else holds
    /// under their names in `key` now (the name there, with other bytes):
    /// what the driver reports of those fields is not about this app's
    /// values. Pure.
    pub fn without_theirs(&self, key: &[OverrideValue]) -> OverrideJournal {
        let theirs = |name: &str| {
            key.iter().any(|held| held.name == name && !self.wrote(&held.name, &held.data_hex))
        };
        let mut ours = self.clone();
        ours.written.retain(|value| !theirs(&value.name));
        ours
    }
}

/// Whether two values' bytes, as hexadecimal text, are the same bytes.
pub(crate) fn same_bytes(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The contents of an override journal file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideFile {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// The journal; `None` in a file that holds none.
    pub journal: Option<OverrideJournal>,
}

impl Default for OverrideFile {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, journal: None }
    }
}

impl Versioned for OverrideFile {
    fn version(&self) -> u32 {
        self.version
    }
}

/// Reads the override journal of `gpu` from `dir`; `None` when the folder
/// or the file is not there, or the file holds none. A journal that names
/// another GPU is not used. Read-only.
pub fn load(
    dir: &Path,
    trust: &Trust,
    gpu: &GpuId,
) -> Result<Option<OverrideJournal>, TuningStoreError> {
    let name = journal_file_name(gpu);
    let file: OverrideFile = tuning_store::load(dir, &name, trust)?;
    match file.journal {
        Some(journal) if &journal.gpu != gpu => Err(TuningStoreError::Unusable {
            path: trusted::file_in(dir, &name),
            reason: format!("it is the journal of the GPU `{}`", journal.gpu),
        }),
        journal => Ok(journal),
    }
}

/// The override journals in `dir` of the GPUs that are not in `known`,
/// each by the name of its file: the journal, `None` for a file that holds
/// none, or why it cannot be used. The folder is checked first; only names
/// are listed outside the gate, and every file is read through it. A
/// missing folder holds none. Read-only.
pub fn load_others(
    dir: &Path,
    trust: &Trust,
    known: &[GpuId],
) -> Result<Vec<(String, Result<Option<OverrideJournal>, TuningStoreError>)>, TuningStoreError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            let source = gt_platform::secure_dir::SecureDirError::Open(error);
            return Err(TuningStoreError::Io { path: dir.to_path_buf(), source });
        }
    };
    gt_platform::secure_dir::check_dir(dir, trust)
        .map_err(|error| tuning_store::failed(dir, ".", trust, error))?;
    let known: Vec<String> = known.iter().map(journal_file_name).collect();
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(OVERRIDE_FILE_PREFIX) && name.ends_with(".json"))
        .filter(|name| !known.contains(name))
        .collect();
    names.sort();
    let found = names
        .into_iter()
        .map(|name| {
            let read = tuning_store::load::<OverrideFile>(dir, &name, trust).and_then(|file| {
                match file.journal {
                    Some(journal) if journal_file_name(&journal.gpu) != name => {
                        Err(TuningStoreError::Unusable {
                            path: trusted::file_in(dir, &name),
                            reason: format!("it is the journal of the GPU `{}`", journal.gpu),
                        })
                    }
                    journal => Ok(journal),
                }
            });
            (name, read)
        })
        .collect();
    Ok(found)
}

/// Writes `journal` to its GPU's file in `dir` and flushes it, in place of
/// what the file held. The folder is created protected when it is missing
/// and must pass the trust check either way; never the old app's folders.
pub fn save(dir: &Path, trust: &Trust, journal: &OverrideJournal) -> Result<(), TuningStoreError> {
    tuning_store::ensure_dir(dir, trust)?;
    let file = OverrideFile { version: TUNING_FILE_VERSION, journal: Some(journal.clone()) };
    tuning_store::save(dir, &journal_file_name(&journal.gpu), trust, &file)
}

#[cfg(test)]
#[path = "journal_tests.rs"]
pub(crate) mod tests;

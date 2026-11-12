//! Builds a baseline per GPU and keeps the baselines on disk.
//!
//! Read-only toward hardware. The only file written is the app's own
//! `baselines.json` in the data folder, and every read and write of it goes
//! through [`gt_platform::secure_dir`]: the folder must pass the trust check
//! each time, the file is opened through the file check with its size
//! capped, and a change is written to a new protected file that is moved
//! over the old one. When the folder cannot be located, created or trusted,
//! nothing is read or written there: the baselines stay in memory and the
//! reason is kept for the log. There is no other place they may go.
//!
//! The old app's journal is looked up by [`journal`]; it is reported as an
//! unverified hint, never as a source of factory values.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gt_core::baseline::{BaselineValue, BaselineValueId, ModificationKind, Provenance};
use gt_core::{
    Baseline, BaselineKey, ExternalModification, GpuBackend, GpuError, GpuIdentity, GpuLimits,
    ItemError,
};
use gt_platform::dirs::DirsError;
use gt_platform::secure_dir::{self, Kind, SecureDirError, Trust};

use crate::trusted::{self, EnsureFailure, Failure};

mod book;
pub mod journal;

pub(crate) use book::{Book, Kept};
pub use journal::{
    find_legacy_journal, legacy_journal_hint, summarise_legacy_journal, JournalFinding,
    LEGACY_JOURNAL_FILE, LEGACY_JOURNAL_MAX_BYTES, LEGACY_JOURNAL_TIMEOUT,
};

/// The file this app keeps its baselines in.
pub const BASELINE_FILE: &str = "baselines.json";
/// A baseline file larger than this is not read at all, and one that would
/// grow past it is not written. A baseline is a few kilobytes.
pub const MAX_BASELINE_BYTES: u64 = 1024 * 1024;

fn put<T: Into<i64>>(
    values: &mut BTreeMap<BaselineValueId, BaselineValue>,
    id: String,
    value: Option<T>,
    provenance: Provenance,
) {
    if let Some(value) = value {
        let value = BaselineValue { value: Some(value.into()), provenance };
        values.insert(BaselineValueId::new(id), value);
    }
}

/// Flattens the limits the hardware reported into baseline values. Defaults
/// and ranges are `hardware_default`; live values are `observed_current`.
pub fn values_from_limits(limits: &GpuLimits) -> BTreeMap<BaselineValueId, BaselineValue> {
    use Provenance::{HardwareDefault as Hw, ObservedCurrent as Cur};
    let mut m = BTreeMap::new();
    if let Some(p) = &limits.power {
        put(&mut m, "power_limit_min_mw".into(), p.min_power_mw, Hw);
        put(&mut m, "power_limit_default_mw".into(), p.default_power_mw, Hw);
        put(&mut m, "power_limit_max_mw".into(), p.max_power_mw, Hw);
        put(&mut m, "power_limit_current_mw".into(), p.current_power_mw, Cur);
    }
    if let Some(t) = &limits.thermal {
        put(&mut m, "temp_limit_min_mc".into(), t.min_temp_mc, Hw);
        put(&mut m, "temp_limit_default_mc".into(), t.default_temp_mc, Hw);
        put(&mut m, "temp_limit_max_mc".into(), t.max_temp_mc, Hw);
        put(&mut m, "temp_limit_current_mc".into(), t.current_temp_mc, Cur);
    }
    for c in &limits.clock_offsets {
        let domain = format!("{:?}", c.domain).to_lowercase();
        put(&mut m, format!("clock_{domain}_offset_min_khz"), c.min_offset_khz, Hw);
        put(&mut m, format!("clock_{domain}_offset_max_khz"), c.max_offset_khz, Hw);
        put(&mut m, format!("clock_{domain}_offset_current_khz"), c.current_offset_khz, Cur);
    }
    for f in &limits.fans {
        let i = f.index;
        put(&mut m, format!("fan_{i}_min_percent"), f.min_percent, Hw);
        put(&mut m, format!("fan_{i}_max_percent"), f.max_percent, Hw);
        put(&mut m, format!("fan_{i}_min_rpm"), f.min_rpm, Hw);
        put(&mut m, format!("fan_{i}_max_rpm"), f.max_rpm, Hw);
    }
    for r in &limits.voltage_rails {
        let i = r.index;
        put(&mut m, format!("rail_{i}_min_voltage_uv"), r.min_voltage_uv, Hw);
        put(&mut m, format!("rail_{i}_max_voltage_uv"), r.max_voltage_uv, Hw);
        put(&mut m, format!("rail_{i}_current_voltage_uv"), r.current_voltage_uv, Cur);
        put(&mut m, format!("rail_{i}_min_offset_uv"), r.min_offset_uv, Hw);
        put(&mut m, format!("rail_{i}_max_offset_uv"), r.max_offset_uv, Hw);
        put(&mut m, format!("rail_{i}_current_offset_uv"), r.current_offset_uv, Cur);
    }
    m
}

/// A baseline as built, with what went wrong on the way.
#[derive(Debug, Clone)]
pub struct Built {
    /// The baseline, holding whatever could be read.
    pub baseline: Baseline,
    /// One entry per piece that could not be read.
    pub errors: Vec<ItemError>,
    /// Why this baseline may not be stored yet, in plain words: something
    /// it is built from could not be read, so it stays in memory and is
    /// built again later. `None` when it may be stored.
    pub held_back: Option<String>,
}

impl Built {
    /// True when the baseline may be stored.
    pub fn is_complete(&self) -> bool {
        self.held_back.is_none()
    }
}

/// Whether a read that ended in `error` leaves the baseline unfinished. A
/// read the hardware or driver answers with "this does not exist here"
/// ([`GpuError::NotSupported`]) is an answer: asking again gives the same
/// result, and the value is rightly absent from the baseline. Every other
/// failure (library not loaded, device not found, access denied, a vendor
/// error code, a panic) may be gone on the next try, so the baseline is
/// held back. Pure.
pub fn blocks_storing(error: &GpuError) -> bool {
    !matches!(error, GpuError::NotSupported { .. })
}

/// Builds the baseline for one GPU from what its backend reports now.
///
/// `fallback_reason` is why the GPU runs on the generic backend instead of
/// its vendor backend, if it does: the check for changes made by other
/// tools then did not run, so the baseline is untrusted and is not stored.
/// `legacy_hint` is the old-journal finding, if any. When the modification
/// check itself fails the baseline is marked untrusted (fail closed).
pub fn build_baseline(
    backend: &dyn GpuBackend,
    identity: &GpuIdentity,
    fallback_reason: Option<&GpuError>,
    legacy_hint: Option<&ExternalModification>,
    now_unix_s: u64,
) -> Built {
    let limits = backend.read_limits(&identity.id);
    let found = backend.detect_modifications(&identity.id);
    let mut modifications = found.value;
    if !found.errors.is_empty() {
        let evidence: Vec<String> = found.errors.iter().map(ItemError::to_string).collect();
        modifications.push(ExternalModification {
            kind: ModificationKind::Other,
            description: "The check for changes made by other tools did not complete, so \
                          factory state cannot be confirmed."
                .into(),
            evidence: evidence.join("; "),
        });
    }
    if let Some(reason) = fallback_reason {
        modifications.push(ExternalModification {
            kind: ModificationKind::Other,
            description: "The check for changes made by other tools did not run, because the \
                          vendor backend was not available and this GPU is read through \
                          Windows alone. Factory state cannot be confirmed."
                .into(),
            evidence: format!("vendor backend: {reason}"),
        });
    }
    modifications.extend(legacy_hint.cloned());
    let key = BaselineKey::from_identity(identity);
    let baseline = Baseline::new(key, values_from_limits(&limits.value), modifications, now_unix_s);
    let mut errors = limits.errors;
    errors.extend(found.errors);
    let held_back = match fallback_reason {
        Some(reason) => Some(format!("the vendor backend was not available ({reason})")),
        None => errors
            .iter()
            .find(|e| blocks_storing(&e.error))
            .map(|e| format!("{} could not be read ({})", e.item, e.error)),
    };
    Built { baseline, errors, held_back }
}

/// Why baselines could not be loaded or stored. Whatever the reason, they
/// are then kept in memory and nothing is written anywhere else.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The data folder's path could not be worked out.
    #[error("the data folder cannot be located, so baselines are kept in memory: {0}")]
    Unresolved(#[from] DirsError),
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
    /// The folder passes the trust check and the baseline file in it does
    /// not. The file was not read and is not replaced.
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
    /// A trusted file that does not hold baselines. It is never rewritten.
    #[error("{path} is not a valid baseline file ({source}); it was left untouched")]
    Corrupt {
        /// The baseline file.
        path: PathBuf,
        /// What the parser reported.
        source: serde_json::Error,
    },
    /// The baselines could not be turned into JSON.
    #[error("the baselines could not be written as JSON: {0}")]
    Encode(serde_json::Error),
    /// The folder is one of the old app's, which this app never writes.
    #[error("{path} belongs to the previous app and is never written")]
    LegacyDirectory {
        /// The folder.
        path: PathBuf,
    },
}

impl StoreError {
    /// Whether the failure is one that administrator rights cure: Windows
    /// refused to create the protected folder, or denied access to the
    /// folder or the file (a process without those rights can judge the
    /// data folder and can open nothing inside it). False for everything
    /// else, in particular for a folder or file that is not trusted. Lets a
    /// caller say "needs administrator rights" instead of "not trusted".
    pub fn needs_administrator_rights(&self) -> bool {
        match self {
            Self::NotCreated { source, .. } | Self::Io { source, .. } => {
                trusted::needs_rights(source)
            }
            _ => false,
        }
    }
}

/// Where the engine stores baselines (and the machine settings, which live
/// in the same folder).
#[derive(Debug, Clone)]
pub enum BaselineStore {
    /// The machine's data folder, [`gt_platform::dirs::machine_data_dir`],
    /// under [`Trust::machine`]. What the service uses.
    Machine,
    /// A folder of the caller's choice, judged by `trust`. For tests.
    Dir {
        /// The folder; created protected when something is first stored.
        dir: PathBuf,
        /// Who may own and write it.
        trust: Trust,
    },
    /// Nowhere: everything stays in memory.
    Memory,
}

impl BaselineStore {
    /// The folder and its trust rule; `None` for [`BaselineStore::Memory`].
    /// Fails when the machine's data folder cannot be located. Nothing is
    /// created, and the folder itself is not judged here.
    pub fn location(&self) -> Result<Option<(PathBuf, Trust)>, StoreError> {
        match self {
            Self::Machine => {
                let dir = gt_platform::dirs::machine_data_dir()?;
                Ok(Some((dir, Trust::machine())))
            }
            Self::Dir { dir, trust } => Ok(Some((dir.clone(), trust.clone()))),
            Self::Memory => Ok(None),
        }
    }
}

/// Keeps only the candidates whose key is not stored yet (first one wins).
pub fn merge_new(existing: &[Baseline], candidates: Vec<Baseline>) -> Vec<Baseline> {
    let mut added: Vec<Baseline> = Vec::new();
    for candidate in candidates {
        let known = existing.iter().chain(&added).any(|b| b.key == candidate.key);
        if !known {
            added.push(candidate);
        }
    }
    added
}

/// Turns a failed read or write of the baseline file in `dir` into this
/// store's error, naming the folder or the file as the case may be.
fn failed(dir: &Path, trust: &Trust, error: SecureDirError) -> StoreError {
    let file = trusted::file_in(dir, BASELINE_FILE);
    match trusted::classify(dir, trust, error) {
        Failure::UntrustedDir(source) => StoreError::Untrusted { path: dir.to_path_buf(), source },
        Failure::UntrustedFile(source) => StoreError::UntrustedFile { path: file, source },
        Failure::Other(source) => StoreError::Io { path: file, source },
    }
}

/// Loads the baselines stored in `dir`, for the service and for the command
/// line's direct mode alike. Read-only: nothing is created, moved or
/// changed. A missing folder or file is an empty list. The folder must pass
/// the trust check and the file the file check, and the file is capped at
/// [`MAX_BASELINE_BYTES`] before a byte is read; anything else is an error
/// and nothing is taken from the folder.
pub fn load_stored(dir: &Path, trust: &Trust) -> Result<Vec<Baseline>, StoreError> {
    match secure_dir::read_file(dir, BASELINE_FILE, trust, MAX_BASELINE_BYTES) {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_err(|source| StoreError::Corrupt {
            path: trusted::file_in(dir, BASELINE_FILE),
            source,
        }),
        Ok(None) => Ok(Vec::new()),
        Err(error) => Err(failed(dir, trust, error)),
    }
}

/// The result of [`persist`].
#[derive(Debug)]
pub struct Persisted {
    /// What the baseline file holds now: the baselines that were already
    /// stored, then the ones this call added.
    pub stored: Vec<Baseline>,
    /// The file that was written; `None` when nothing new had to be stored.
    pub written_to: Option<PathBuf>,
}

/// Stores the candidates whose key is not in `dir`'s baseline file yet. A
/// baseline that is already stored is never replaced, and a file that
/// cannot be read (untrusted, corrupt, too large) is never rewritten: the
/// call then fails and changes nothing. The folder is created protected
/// when it is missing and something has to be stored, and must pass the
/// trust check either way; the file is replaced through a new protected
/// temporary file ([`secure_dir::write_file`]).
pub fn persist(
    dir: &Path,
    trust: &Trust,
    candidates: Vec<Baseline>,
) -> Result<Persisted, StoreError> {
    if trusted::is_legacy_dir(dir) {
        return Err(StoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    let mut stored = load_stored(dir, trust)?;
    let added = merge_new(&stored, candidates);
    if added.is_empty() {
        return Ok(Persisted { stored, written_to: None });
    }
    trusted::ensure_data_dir(dir, trust).map_err(|failure| match failure {
        EnsureFailure::Untrusted(source) => {
            StoreError::Untrusted { path: dir.to_path_buf(), source }
        }
        EnsureFailure::NotCreated(source) => {
            StoreError::NotCreated { path: dir.to_path_buf(), source }
        }
    })?;
    stored.extend(added);
    let path = trusted::file_in(dir, BASELINE_FILE);
    let json = serde_json::to_vec_pretty(&stored).map_err(StoreError::Encode)?;
    let size = json.len() as u64;
    if size > MAX_BASELINE_BYTES {
        // A file this size would be refused when it is read back.
        let source = SecureDirError::TooLarge { size, max: MAX_BASELINE_BYTES };
        return Err(StoreError::Io { path, source });
    }
    secure_dir::write_file(dir, BASELINE_FILE, trust, Kind::Data, &json)
        .map_err(|error| failed(dir, trust, error))?;
    Ok(Persisted { stored, written_to: Some(path) })
}

#[cfg(test)]
mod tests;

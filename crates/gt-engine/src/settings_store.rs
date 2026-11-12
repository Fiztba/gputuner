//! Keeps the machine settings (the adapter rating) on disk.
//!
//! `settings.json` is the app's own file and the only thing written here. It
//! lives in the data folder and nowhere else: there is no per-user fallback,
//! because the per-user folder's `settings.json` is the window's own file.
//! Nothing in it is a hardware value and writing it changes nothing on the
//! machine but that file.
//!
//! The file decides a setting only administrators may change, so it is only
//! trusted where only they can write. Every read and every write goes
//! through [`gt_platform::secure_dir`]: the folder must pass the trust check
//! each time (a real directory, not a junction or link, owned by SYSTEM or
//! Administrators, that nobody else can write to), the file is opened
//! through the file check with its size capped, and a change is written to a
//! new protected file that is then moved over the old one. The folder is
//! created protected in a single step. Anything that fails a check is
//! refused and left exactly as it was found; settings are then empty, and a
//! change is refused instead of being kept somewhere it would not survive a
//! restart.
//!
//! A trusted file that cannot be used (not JSON, too large, or holding a
//! rating the service would have refused) is treated as empty settings and
//! renamed to `settings.json.corrupt`, so it is kept for inspection.

use std::path::{Path, PathBuf};

use gt_core::MachineSettings;
use gt_platform::secure_dir::{self, Kind, SecureDirError};

use crate::trusted::{self, EnsureFailure, Failure};

pub use gt_platform::secure_dir::Trust;

/// The file the machine settings are kept in.
pub const SETTINGS_FILE: &str = "settings.json";
/// The name an unusable settings file is moved to.
pub const CORRUPT_FILE: &str = "settings.json.corrupt";
/// The temporary file a save goes through (the name
/// [`secure_dir::write_file`] derives from [`SETTINGS_FILE`]).
pub const TEMP_FILE: &str = "settings.json.tmp";
/// A settings file larger than this is not read at all. The real file is a
/// few dozen bytes.
pub const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// Why settings could not be loaded or saved.
#[derive(Debug, thiserror::Error)]
pub enum SettingsStoreError {
    /// There is no place the settings may be stored: the data folder's path
    /// could not be worked out, or the engine was started to read only.
    #[error("there is no folder the settings may be stored in: {reason}")]
    NoDirectory {
        /// Why there is none, as a plain sentence fragment.
        reason: String,
    },
    /// The folder or file could not be opened, read or written. With
    /// `source` an access-denied failure, the process lacks administrator
    /// rights.
    #[error("{path}: {source}")]
    Io {
        /// The folder or file the failure is about.
        path: PathBuf,
        /// What `secure_dir` reported.
        source: SecureDirError,
    },
    /// A trusted file that does not hold usable settings.
    #[error("{path} is not a usable settings file ({reason}); it is treated as empty")]
    Corrupt {
        /// The settings file.
        path: PathBuf,
        /// What is wrong with its contents.
        reason: String,
    },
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
    /// The folder passes the trust check and the settings file in it does
    /// not. The file was not read and is not replaced.
    #[error("{path} is not trusted and is not used: it {source}. An administrator has to remove it")]
    UntrustedFile {
        /// The file.
        path: PathBuf,
        /// What the file check found.
        source: SecureDirError,
    },
    /// The folder is missing and could not be created protected.
    #[error("{path} could not be created as a protected directory: {source}")]
    NotCreated {
        /// The folder.
        path: PathBuf,
        /// What `secure_dir` reported.
        source: SecureDirError,
    },
    /// The folder is one of the old app's, which this app never writes.
    #[error("{path} belongs to the previous app and is never written")]
    LegacyDirectory {
        /// The folder.
        path: PathBuf,
    },
}

impl SettingsStoreError {
    /// Whether the failure is one that administrator rights cure: Windows
    /// refused to create the protected folder, or denied access to the
    /// folder or the file. False for everything else, in particular for a
    /// folder or file that is not trusted, which no rights cure. The service
    /// answers `service_not_elevated` for such a failure when its own token
    /// has no administrator rights.
    pub fn needs_administrator_rights(&self) -> bool {
        match self {
            Self::NotCreated { source, .. } | Self::Io { source, .. } => {
                trusted::needs_rights(source)
            }
            _ => false,
        }
    }
}

/// The result of [`load`].
#[derive(Debug, Default)]
pub struct Loaded {
    /// The stored settings, or empty settings when none could be used.
    pub settings: MachineSettings,
    /// The file the settings came from; `None` when they are the empty ones.
    pub read_from: Option<PathBuf>,
    /// Where an unusable file was moved to.
    pub set_aside: Option<PathBuf>,
    /// Everything that went wrong on the way, in order.
    pub failures: Vec<SettingsStoreError>,
}

/// Turns a failed read or write of the settings file in `dir` into this
/// store's error, naming the folder or the file as the case may be.
fn failed(dir: &Path, trust: &Trust, error: SecureDirError) -> SettingsStoreError {
    let file = trusted::file_in(dir, SETTINGS_FILE);
    match trusted::classify(dir, trust, error) {
        Failure::UntrustedDir(source) => {
            SettingsStoreError::Untrusted { path: dir.to_path_buf(), source }
        }
        Failure::UntrustedFile(source) => SettingsStoreError::UntrustedFile { path: file, source },
        Failure::Other(source) => SettingsStoreError::Io { path: file, source },
    }
}

/// Reads the settings file in `dir`. A missing directory or file is
/// `Ok(None)`. A directory that fails the trust check is
/// [`SettingsStoreError::Untrusted`], a file that fails the file check
/// [`SettingsStoreError::UntrustedFile`]. A trusted file that is too large,
/// does not parse, or parses to settings that fail validation is
/// [`SettingsStoreError::Corrupt`]. Nothing is changed on disk.
pub fn read(dir: &Path, trust: &Trust) -> Result<Option<MachineSettings>, SettingsStoreError> {
    let path = trusted::file_in(dir, SETTINGS_FILE);
    let corrupt = |reason: String| SettingsStoreError::Corrupt { path: path.clone(), reason };
    // The size is judged before a byte is read, and enforced on the read.
    let bytes = match secure_dir::read_file(dir, SETTINGS_FILE, trust, MAX_SETTINGS_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(None),
        Err(SecureDirError::TooLarge { .. }) => {
            return Err(corrupt(format!("larger than {MAX_SETTINGS_BYTES} bytes")))
        }
        Err(error) => return Err(failed(dir, trust, error)),
    };
    let settings: MachineSettings =
        serde_json::from_slice(&bytes).map_err(|e| corrupt(e.to_string()))?;
    settings.validate().map_err(|e| corrupt(e.to_string()))?;
    Ok(Some(settings))
}

/// Moves the settings file in `dir` to [`CORRUPT_FILE`] and returns where it
/// went. The folder is checked first; the rename acts on the entry itself
/// and never follows a link. An older file of that name is removed (the
/// name only) to make room, so the newest unusable file is the one kept.
fn set_aside(dir: &Path, trust: &Trust) -> Result<PathBuf, SettingsStoreError> {
    if trusted::is_legacy_dir(dir) {
        return Err(SettingsStoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    secure_dir::check_dir(dir, trust).map_err(|error| failed(dir, trust, error))?;
    let from = trusted::file_in(dir, SETTINGS_FILE);
    let to = trusted::file_in(dir, CORRUPT_FILE);
    let io = |path: &Path, source| SettingsStoreError::Io { path: path.to_path_buf(), source };
    match secure_dir::rename_entry_aside(&from, CORRUPT_FILE) {
        Ok(()) => return Ok(to),
        Err(SecureDirError::AlreadyExists) => {}
        Err(error) => return Err(io(&from, error)),
    }
    std::fs::remove_file(&to)
        .map_err(|source| io(&to, SecureDirError::Io { action: "replaced", source }))?;
    secure_dir::rename_entry_aside(&from, CORRUPT_FILE).map_err(|error| io(&from, error))?;
    Ok(to)
}

/// Loads the settings from `dir`. An unusable file in a trusted directory
/// counts as empty settings and is moved aside; if it cannot be moved it is
/// left where it is and still not used. An untrusted directory or file is
/// reported and not touched. With no usable file the settings are empty: the
/// adapter rating is never guessed.
pub fn load(dir: &Path, trust: &Trust) -> Loaded {
    let mut loaded = Loaded::default();
    match read(dir, trust) {
        Ok(Some(settings)) => {
            loaded.settings = settings;
            loaded.read_from = Some(trusted::file_in(dir, SETTINGS_FILE));
        }
        Ok(None) => {}
        Err(error @ SettingsStoreError::Corrupt { .. }) => {
            loaded.failures.push(error);
            match set_aside(dir, trust) {
                Ok(path) => loaded.set_aside = Some(path),
                Err(error) => loaded.failures.push(error),
            }
        }
        Err(error) => loaded.failures.push(error),
    }
    loaded
}

/// Writes `settings` into `dir`. The directory is created protected when
/// missing and must pass the trust check either way. The settings go into a
/// new protected temporary file that is flushed and moved over the real
/// one ([`secure_dir::write_file`]), so a failed or interrupted write cannot
/// damage a file that is already there. An unusable file found in the way is
/// moved aside first, never overwritten; an untrusted one stops the save.
/// Returns the file that now holds the settings.
pub fn save(
    dir: &Path,
    trust: &Trust,
    settings: &MachineSettings,
) -> Result<PathBuf, SettingsStoreError> {
    if trusted::is_legacy_dir(dir) {
        return Err(SettingsStoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    let path = trusted::file_in(dir, SETTINGS_FILE);
    trusted::ensure_data_dir(dir, trust).map_err(|failure| match failure {
        EnsureFailure::Untrusted(source) => {
            SettingsStoreError::Untrusted { path: dir.to_path_buf(), source }
        }
        EnsureFailure::NotCreated(source) => {
            SettingsStoreError::NotCreated { path: dir.to_path_buf(), source }
        }
    })?;
    match read(dir, trust) {
        Ok(_) => {}
        Err(SettingsStoreError::Corrupt { .. }) => {
            set_aside(dir, trust)?;
        }
        Err(error) => return Err(error),
    }
    let json = serde_json::to_vec_pretty(settings)
        .map_err(|e| SettingsStoreError::Corrupt { path: path.clone(), reason: e.to_string() })?;
    secure_dir::write_file(dir, SETTINGS_FILE, trust, Kind::Data, &json)
        .map_err(|error| failed(dir, trust, error))?;
    Ok(path)
}

#[cfg(test)]
mod tests;

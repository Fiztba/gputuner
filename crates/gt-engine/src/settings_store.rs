//! Keeps the machine settings (the adapter rating) on disk.
//!
//! `settings.json` is the app's own file and the only thing written here. It
//! lives in the machine data directory and nowhere else: there is no
//! per-user fallback, because the per-user folder's `settings.json` is the
//! window's own file. Nothing in it is a hardware value and writing it
//! changes nothing on the machine but that file.
//!
//! The file decides a setting only administrators may change, so it is only
//! trusted where only they can write. Before anything is read, moved or
//! written the directory must pass [`gt_platform::secure_dir::check_dir`]: a
//! real directory (not a junction or link), owned by SYSTEM or
//! Administrators, that nobody else can write to. The directory is created
//! that way in a single step. The file itself must be a plain file with such
//! an owner. Anything else is refused and left exactly as it was found;
//! settings are then empty, and a change is refused instead of being kept
//! somewhere it would not survive a restart.
//!
//! A trusted file that cannot be used (not JSON, too large, or holding a
//! rating the service would have refused) is treated as empty settings and
//! renamed to `settings.json.corrupt`, so it is kept for inspection.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use gt_core::MachineSettings;
use gt_platform::secure_dir::{self, SecureDirError};

pub use gt_platform::secure_dir::Trust;

/// The file the machine settings are kept in.
pub const SETTINGS_FILE: &str = "settings.json";
/// The name an unusable settings file is moved to.
pub const CORRUPT_FILE: &str = "settings.json.corrupt";
/// The temporary file a save goes through.
pub const TEMP_FILE: &str = "settings.json.tmp";
/// A settings file larger than this is not read at all. The real file is a
/// few dozen bytes.
pub const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// Why settings could not be loaded or saved.
#[derive(Debug, thiserror::Error)]
pub enum SettingsStoreError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path} is not a usable settings file ({reason}); it is treated as empty")]
    Corrupt { path: PathBuf, reason: String },
    #[error(
        "{path} is not trusted and is not used: it {source}. An administrator has to remove or repair it"
    )]
    Untrusted { path: PathBuf, source: SecureDirError },
    #[error("{path} could not be created as a protected directory: {source}")]
    NotCreated { path: PathBuf, source: SecureDirError },
    #[error("{path} belongs to the previous app and is never written")]
    LegacyDirectory { path: PathBuf },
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

fn io(path: &Path, source: std::io::Error) -> SettingsStoreError {
    SettingsStoreError::Io { path: path.to_path_buf(), source }
}

fn untrusted(path: &Path, source: SecureDirError) -> SettingsStoreError {
    SettingsStoreError::Untrusted { path: path.to_path_buf(), source }
}

/// True for a folder owned by the old app. Compared the way Windows compares
/// file names, without regard to case.
fn is_legacy_dir(dir: &Path) -> bool {
    dir.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        gt_platform::dirs::LEGACY_DIR_NAMES.iter().any(|legacy| legacy.eq_ignore_ascii_case(name))
    })
}

/// Whether something of the name `dir` exists, without following a link.
fn exists(dir: &Path) -> Result<bool, SettingsStoreError> {
    match fs::symlink_metadata(dir) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(dir, e)),
    }
}

/// Reads the settings file of a directory that has already passed the check.
fn read_file(dir: &Path, trust: &Trust) -> Result<Option<MachineSettings>, SettingsStoreError> {
    let path = dir.join(SETTINGS_FILE);
    let (file, len) = match secure_dir::open_trusted_file(&path, trust) {
        Ok(Ok(opened)) => opened,
        Ok(Err(reason)) => return Err(untrusted(&path, reason)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(SettingsStoreError::Io { path, source }),
    };
    let corrupt = |reason: String| SettingsStoreError::Corrupt { path: path.clone(), reason };
    let too_large = || corrupt(format!("larger than {MAX_SETTINGS_BYTES} bytes"));
    // Judged from the size Windows reports, before a byte is read.
    if len > MAX_SETTINGS_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    // The cap is enforced on the read as well, should the file grow.
    file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes).map_err(|e| io(&path, e))?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(too_large());
    }
    let settings: MachineSettings =
        serde_json::from_slice(&bytes).map_err(|e| corrupt(e.to_string()))?;
    settings.validate().map_err(|e| corrupt(e.to_string()))?;
    Ok(Some(settings))
}

/// Reads the settings file in `dir`. A missing directory or file is
/// `Ok(None)`. A directory or file that fails the trust check is
/// [`SettingsStoreError::Untrusted`]. A trusted file that is too large, does
/// not parse, or parses to settings that fail validation is
/// [`SettingsStoreError::Corrupt`]. Nothing is changed on disk.
pub fn read(dir: &Path, trust: &Trust) -> Result<Option<MachineSettings>, SettingsStoreError> {
    if !exists(dir)? {
        return Ok(None);
    }
    secure_dir::check_dir(dir, trust).map_err(|reason| untrusted(dir, reason))?;
    read_file(dir, trust)
}

/// Moves the settings file in `dir` to [`CORRUPT_FILE`], replacing an older
/// one of that name, and returns where it went. Only called for a directory
/// that has passed the trust check.
fn set_aside(dir: &Path) -> Result<PathBuf, SettingsStoreError> {
    if is_legacy_dir(dir) {
        return Err(SettingsStoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    let from = dir.join(SETTINGS_FILE);
    let to = dir.join(CORRUPT_FILE);
    fs::rename(&from, &to).map_err(|e| io(&from, e))?;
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
            loaded.read_from = Some(dir.join(SETTINGS_FILE));
        }
        Ok(None) => {}
        Err(error @ SettingsStoreError::Corrupt { .. }) => {
            loaded.failures.push(error);
            match set_aside(dir) {
                Ok(path) => loaded.set_aside = Some(path),
                Err(error) => loaded.failures.push(error),
            }
        }
        Err(error) => loaded.failures.push(error),
    }
    loaded
}

/// Creates the temporary file, never opening one that is already there. A
/// leftover from an interrupted save is removed (the name only: a link is
/// not followed) and the creation tried once more.
fn create_temp(temp: &Path) -> std::io::Result<fs::File> {
    let create = || fs::OpenOptions::new().write(true).create_new(true).open(temp);
    match create() {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            fs::remove_file(temp)?;
            create()
        }
        other => other,
    }
}

/// Writes `settings` into `dir` through a temporary file that is renamed
/// over the real one, so a failed or interrupted write cannot damage a file
/// that is already there. The directory is created protected when missing
/// and must pass the trust check either way. An unusable file found in the
/// way is moved aside first, never overwritten; an untrusted one stops the
/// save. Returns the file that now holds the settings.
pub fn save(
    dir: &Path,
    trust: &Trust,
    settings: &MachineSettings,
) -> Result<PathBuf, SettingsStoreError> {
    if is_legacy_dir(dir) {
        return Err(SettingsStoreError::LegacyDirectory { path: dir.to_path_buf() });
    }
    let path = dir.join(SETTINGS_FILE);
    let temp = dir.join(TEMP_FILE);
    if !exists(dir)? {
        secure_dir::create_protected_dir(dir, trust).map_err(|source| {
            SettingsStoreError::NotCreated { path: dir.to_path_buf(), source }
        })?;
    }
    secure_dir::check_dir(dir, trust).map_err(|reason| untrusted(dir, reason))?;
    match read_file(dir, trust) {
        Ok(_) => {}
        Err(SettingsStoreError::Corrupt { .. }) => {
            set_aside(dir)?;
        }
        Err(error) => return Err(error),
    }
    let json = serde_json::to_vec_pretty(settings)
        .map_err(|e| SettingsStoreError::Corrupt { path: path.clone(), reason: e.to_string() })?;
    let write = || -> std::io::Result<()> {
        let mut file = create_temp(&temp)?;
        file.write_all(&json)?;
        file.sync_all()
    };
    let moved = write().map_err(|e| io(&temp, e)).and_then(|()| {
        // On Windows `rename` replaces an existing destination file.
        fs::rename(&temp, &path).map_err(|e| io(&path, e))
    });
    if moved.is_err() {
        let _ = fs::remove_file(&temp);
    }
    moved.map(|()| path)
}

#[cfg(test)]
mod tests;

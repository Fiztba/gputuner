//! The user's CPU limits, kept across restarts (`docs/ARCHITECTURE.md`, "CPU
//! limits, one for each group of cores", rule 6): `cpu-limits.json` in the
//! data folder, a file of its own.
//!
//! It is read and written like the other files of the data folder
//! ([`crate::tuning::store`]): only through [`gt_platform::secure_dir`], with
//! the folder checked each time, the size capped before a byte is read, and a
//! change written whole to a new protected file that is flushed and moved
//! over the old one. A trusted file that cannot be used (not JSON, another
//! version, a value no limit could be) is treated as no limits and moved to
//! `cpu-limits.json.corrupt`, as the machine settings are: it is kept for
//! inspection and said in the log. A hold of the guard is never stored here.

use std::path::Path;

use gt_core::cpu_cap::{ClassLimits, CPU_CAP_CLASSES, CPU_CAP_FLOOR_MHZ, CPU_CAP_SANITY_MHZ};
use gt_platform::secure_dir::{self, SecureDirError, Trust};
use serde::{Deserialize, Serialize};

use crate::tuning::store::{self, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the user's limits are kept in.
pub const LIMITS_FILE: &str = "cpu-limits.json";
/// The name an unusable file is moved to.
pub const LIMITS_CORRUPT_FILE: &str = "cpu-limits.json.corrupt";

/// The contents of the limits' file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitsFile {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// The user's limit for each class, in megahertz; `null`: none.
    pub limits_mhz: ClassLimits,
    /// The account of the client that set them last.
    #[serde(default)]
    pub who: String,
    /// When they were set last, in seconds since 1970.
    #[serde(default)]
    pub stored_at_unix_s: u64,
}

impl Default for LimitsFile {
    fn default() -> Self {
        Self {
            version: TUNING_FILE_VERSION,
            limits_mhz: [None; CPU_CAP_CLASSES],
            who: String::new(),
            stored_at_unix_s: 0,
        }
    }
}

impl Versioned for LimitsFile {
    fn version(&self) -> u32 {
        self.version
    }

    /// A limit outside what this app sets is refused: it could not have
    /// been stored.
    fn flaw(&self) -> Option<String> {
        let bad = self.limits_mhz.iter().flatten().find(|mhz| !(CPU_CAP_FLOOR_MHZ..=CPU_CAP_SANITY_MHZ).contains(*mhz));
        bad.map(|mhz| format!("its limit of {mhz} MHz is not one this app sets"))
    }
}

/// What reading the file came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    /// The stored limits; none when there are none or none could be used.
    pub limits: ClassLimits,
    /// Why the file could not be used, as a sentence, when it could not.
    pub failure: Option<String>,
    /// Whether the file is there and unusable, and so to be set aside.
    pub unusable: bool,
}

/// Reads the limits in `dir`. Read-only: nothing is created or moved.
pub fn load(dir: &Path, trust: &Trust) -> Loaded {
    match store::load::<LimitsFile>(dir, LIMITS_FILE, trust) {
        Ok(file) => Loaded { limits: file.limits_mhz, failure: None, unusable: false },
        Err(error @ TuningStoreError::Unusable { .. }) => {
            Loaded { limits: [None; CPU_CAP_CLASSES], failure: Some(error.to_string()), unusable: true }
        }
        Err(error) => Loaded { limits: [None; CPU_CAP_CLASSES], failure: Some(error.to_string()), unusable: false },
    }
}

/// Moves an unusable limits' file in `dir` to [`LIMITS_CORRUPT_FILE`],
/// replacing an older one of that name. The folder is checked first.
pub fn set_aside(dir: &Path, trust: &Trust) -> Result<(), String> {
    set_aside_as(dir, trust, LIMITS_FILE, LIMITS_CORRUPT_FILE)
}

/// Moves the unusable file `name` in `dir` to `aside` in the same folder,
/// replacing an older one of that name: the limits' file, and the cap's
/// journal at `service uninstall`. The folder is checked first; the file
/// itself is renamed as an entry, never opened.
pub(crate) fn set_aside_as(dir: &Path, trust: &Trust, name: &str, aside: &str) -> Result<(), String> {
    if crate::trusted::is_legacy_dir(dir) {
        return Err(format!("{} belongs to the previous app and is never written", dir.display()));
    }
    secure_dir::check_dir(dir, trust).map_err(|error| format!("{}: {error}", dir.display()))?;
    let from = crate::trusted::file_in(dir, name);
    match secure_dir::rename_entry_aside(&from, aside) {
        Ok(()) => return Ok(()),
        Err(SecureDirError::AlreadyExists) => {}
        Err(error) => return Err(format!("{}: {error}", from.display())),
    }
    let to = crate::trusted::file_in(dir, aside);
    std::fs::remove_file(&to).map_err(|error| format!("{}: {error}", to.display()))?;
    secure_dir::rename_entry_aside(&from, aside).map_err(|error| format!("{}: {error}", from.display()))
}

/// Writes `file` into `dir`, whole, and flushes it. An unusable file in the
/// way is set aside first, never overwritten.
pub fn save(dir: &Path, trust: &Trust, file: &LimitsFile) -> Result<(), String> {
    store::ensure_dir(dir, trust).map_err(|error| error.to_string())?;
    if load(dir, trust).unusable {
        set_aside(dir, trust)?;
    }
    store::save(dir, LIMITS_FILE, trust, file).map_err(|error| error.to_string())
}

//! `search.json` in the data folder: the search under way, written before
//! each value it tries, one the machine went down under, and how the last
//! one ended.
//!
//! It is read and written like the other files of the data folder
//! ([`crate::tuning::store`]). A file that cannot be read is never
//! rewritten, and no search begins while it cannot be read.

use std::path::Path;

use gt_core::search::{SearchGoal, SearchResult};
use gt_core::{GpuId, TuningValues};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use super::rules::Course;
use crate::tuning::store::{self, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the search is kept in.
pub const SEARCH_FILE: &str = "search.json";

/// A search, as it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The GPU.
    pub gpu: GpuId,
    /// What it is to find.
    pub goal: SearchGoal,
    /// What was applied when it began, as it was asked for; `None` when
    /// nothing was.
    pub before: Option<TuningValues>,
    /// The id of the profile that was.
    pub before_profile: Option<String>,
    /// When it began, in seconds since the Unix epoch.
    pub started_at_unix_s: u64,
    /// The run of Windows it was last written in; `None` when that could
    /// not be told.
    pub boot_session: Option<u64>,
    /// The graphics driver's version.
    pub driver_version: Option<String>,
    /// How far it has come.
    pub(super) course: Course,
}

/// The contents of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFile {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// The search under way.
    pub under_way: Option<Record>,
    /// One the machine went down under, with that counted against the value
    /// it tried.
    pub left: Option<Record>,
    /// How the last one ended.
    pub last: Option<SearchResult>,
}

impl Default for SearchFile {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, under_way: None, left: None, last: None }
    }
}

impl Versioned for SearchFile {
    fn version(&self) -> u32 {
        self.version
    }

    fn flaw(&self) -> Option<String> {
        None
    }
}

/// Reads the file in `dir`; empty when the folder or the file is not there.
/// Read-only.
pub fn load(dir: &Path, trust: &Trust) -> Result<SearchFile, TuningStoreError> {
    store::load(dir, SEARCH_FILE, trust)
}

/// Writes the file into `dir`, whole, and flushes it.
pub fn save(dir: &Path, trust: &Trust, file: &SearchFile) -> Result<(), TuningStoreError> {
    store::ensure_dir(dir, trust)?;
    store::save(dir, SEARCH_FILE, trust, file)
}

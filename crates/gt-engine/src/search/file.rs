//! `search.json` in the data folder: the search under way, written before
//! each value it tries, one that was cut short, and how the last one ended.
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
/// The version of the file this build writes. Version 1 held a search for the
/// memory clock in the vendor library's scale, twice the clock's.
pub const SEARCH_FILE_VERSION: u32 = 2;
/// The versions this build reads.
const READABLE: [u32; 2] = [TUNING_FILE_VERSION, SEARCH_FILE_VERSION];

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
    /// The file version, [`SEARCH_FILE_VERSION`] once it is read.
    pub version: u32,
    /// The search under way.
    pub under_way: Option<Record>,
    /// One the machine went down under or the user stopped, with that counted
    /// against the value it tried.
    pub left: Option<Record>,
    /// How the last one ended.
    pub last: Option<SearchResult>,
}

impl Default for SearchFile {
    fn default() -> Self {
        Self { version: SEARCH_FILE_VERSION, under_way: None, left: None, last: None }
    }
}

impl Versioned for SearchFile {
    fn version(&self) -> u32 {
        self.version
    }

    fn readable_versions(&self) -> &'static [u32] {
        &READABLE
    }

    fn flaw(&self) -> Option<String> {
        None
    }
}

impl SearchFile {
    /// The contents of a file of version 1 as this build has them: what a search
    /// for the memory clock holds is halved.
    fn brought_up(self) -> Self {
        let record = |record: Record| match record.goal {
            SearchGoal::Memory => Record { course: record.course.halved(), ..record },
            _ => record,
        };
        let last = self.last.map(|mut last| {
            if last.goal == SearchGoal::Memory {
                last.offset_khz = last.offset_khz.map(|khz| khz / 2);
                last.detail = halved_words(&last.detail);
                last.failures.iter_mut().for_each(|failure| failure.offset_khz /= 2);
                last.failed_before.iter_mut().for_each(|failed| failed.offset_khz /= 2);
            }
            last
        });
        Self {
            version: SEARCH_FILE_VERSION,
            under_way: self.under_way.map(record),
            left: self.left.map(record),
            last,
        }
    }
}

/// `detail` with every offset it names ("+1200 MHz") halved, as the values
/// beside it are. Pure.
fn halved_words(detail: &str) -> String {
    let mut pieces: Vec<String> = detail.split(" MHz").map(str::to_owned).collect();
    let last = pieces.len() - 1;
    for piece in &mut pieces[..last] {
        let Some(sign) = piece.rfind(['+', '-']) else { continue };
        if let Ok(mhz) = piece[sign + 1..].parse::<u32>() {
            piece.replace_range(sign + 1.., &(mhz / 2).to_string());
        }
    }
    pieces.join(" MHz")
}

/// Reads the file in `dir`; empty when the folder or the file is not there.
/// Read-only.
pub fn load(dir: &Path, trust: &Trust) -> Result<SearchFile, TuningStoreError> {
    let file: SearchFile = store::load(dir, SEARCH_FILE, trust)?;
    Ok(if file.version < SEARCH_FILE_VERSION { file.brought_up() } else { file })
}

/// Writes the file into `dir`, whole, and flushes it.
pub fn save(dir: &Path, trust: &Trust, file: &SearchFile) -> Result<(), TuningStoreError> {
    store::ensure_dir(dir, trust)?;
    store::save(dir, SEARCH_FILE, trust, file)
}

#[cfg(test)]
mod tests {
    use super::halved_words;

    #[test]
    fn every_offset_in_a_stored_sentence_is_halved_and_nothing_else() {
        for (stored, now) in [
            ("+1200 MHz held for 20 min; its memory is 6.4 % faster", "+600 MHz held for 20 min; its memory is 6.4 % faster"),
            ("nothing held: +200 MHz failed", "nothing held: +100 MHz failed"),
            ("-400 MHz, then +800 MHz", "-200 MHz, then +400 MHz"),
            ("it stopped at 2520 MHz", "it stopped at 2520 MHz"),
            ("stopped by the user", "stopped by the user"),
        ] {
            assert_eq!(halved_words(stored), now);
        }
    }
}

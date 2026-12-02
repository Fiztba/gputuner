//! The cap's journal: one file of its own in the data folder,
//! `cpu-cap-journal.json`, which says what this app wrote to which power
//! plan and what was there before, and the newest incident.
//!
//! It is read and written exactly like the tuning journal
//! ([`crate::tuning::store`]): only through [`gt_platform::secure_dir`],
//! with the folder checked each time, the size capped before a byte is
//! read, and a change written to a new protected file that is flushed and
//! moved over the old one. A file that cannot be read is never rewritten,
//! and nothing is set or put back while it cannot be read.

use std::path::Path;

use gt_core::cpu_cap::{
    ClassCaps, CpuCapIncident, CPU_CAP_FLOOR_MHZ, CPU_CAP_SANITY_MHZ,
};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use crate::tuning::store::{self, Phase, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the cap's journal is kept in.
pub const CPU_CAP_FILE: &str = "cpu-cap-journal.json";

/// What this app wrote, or is about to write, to one power plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapEntry {
    /// The power plan's id, as Windows writes it.
    pub plan: String,
    /// What the plan held on mains for each class before this app's first
    /// change: what a put-back writes. A second cap keeps the first's.
    pub before_mhz: ClassCaps,
    /// The cap written to every class, in megahertz.
    pub applied_mhz: u32,
    /// How far the write got: `pending` is written before the plan is
    /// touched, `applied` once the cap read back as written.
    pub phase: Phase,
    /// When the cap was applied, in seconds since the Unix epoch.
    pub applied_at_unix_s: u64,
    /// The run of Windows it was written in, when it could be told.
    pub boot_session: Option<u64>,
    /// The account of the client that asked.
    pub who: String,
    /// The process of the service that wrote it
    /// ([`crate::ceiling::process_token`]): an entry another process wrote
    /// was left by a run that did not put it back.
    pub process: u64,
    /// The caps of this app's that may still be in the plan beside
    /// `applied_mhz`, in megahertz: those of the caps this one replaces,
    /// while it is not known to have replaced them in every class (a second
    /// cap that is pending, or whose write failed part way and whose
    /// put-back failed too). Every put-back takes a class that holds any of
    /// them, or `applied_mhz`, for this app's. Empty once the cap has read
    /// back whole, and in a journal of an older build ("only the one
    /// value").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_mhz: Vec<u32>,
}

impl CapEntry {
    /// Whether this entry was written by this process of the service.
    pub fn is_this_process(&self) -> bool {
        self.process == crate::ceiling::process_token()
    }

    /// Every value of this app's that may be in the entry's plan: the cap
    /// it applies, and the earlier ones it may not have replaced everywhere.
    pub fn ours(&self) -> Vec<u32> {
        let mut ours = vec![self.applied_mhz];
        for &mhz in &self.earlier_mhz {
            if !ours.contains(&mhz) {
                ours.push(mhz);
            }
        }
        ours
    }
}

/// The contents of the cap's journal file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapFile {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// What is applied, or about to be; `None` when nothing is.
    pub entry: Option<CapEntry>,
    /// The newest incident, if any.
    pub incident: Option<CpuCapIncident>,
}

impl Default for CapFile {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, entry: None, incident: None }
    }
}

impl Versioned for CapFile {
    fn version(&self) -> u32 {
        self.version
    }

    /// An entry whose plan is no GUID, or whose values no cap of this app's
    /// could be, is refused: a put-back writes them.
    fn flaw(&self) -> Option<String> {
        let entry = self.entry.as_ref()?;
        if gt_platform::power_plan::parse_plan(&entry.plan).is_none() {
            return Some(format!("its plan {:?} is not the id of a power plan", entry.plan));
        }
        if entry.before_mhz.iter().any(|&mhz| mhz > CPU_CAP_SANITY_MHZ) {
            let before = entry.before_mhz;
            return Some(format!("the values from before, {before:?}, are no frequencies"));
        }
        if let Some(mhz) = entry.ours().into_iter().find(|mhz| !(CPU_CAP_FLOOR_MHZ..=CPU_CAP_SANITY_MHZ).contains(mhz)) {
            return Some(format!("the cap {mhz} MHz is not one this app sets"));
        }
        None
    }
}

/// Reads the cap's journal in `dir`; empty when the folder or the file is
/// not there. Read-only.
pub fn load(dir: &Path, trust: &Trust) -> Result<CapFile, TuningStoreError> {
    store::load(dir, CPU_CAP_FILE, trust)
}

/// Writes the cap's journal into `dir` and flushes it. The folder is created
/// protected when it is missing and must pass the trust check either way;
/// never the old app's folders.
pub fn save(dir: &Path, trust: &Trust, file: &CapFile) -> Result<(), TuningStoreError> {
    store::ensure_dir(dir, trust)?;
    store::save(dir, CPU_CAP_FILE, trust, file)
}

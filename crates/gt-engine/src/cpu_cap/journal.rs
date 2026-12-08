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
//!
//! Version 2 (2026-12-03) holds a value for each class: what was asked and
//! what was written. An entry of version 1, the older form, holds one cap
//! written to every class alike; it is still read, recovered and put back.

use std::path::Path;

use gt_core::cpu_cap::{
    ClassCaps, ClassLimits, CpuCapIncident, CPU_CAP_CLASSES, CPU_CAP_FLOOR_MHZ, CPU_CAP_SANITY_MHZ,
};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use crate::tuning::store::{self, Phase, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the cap's journal is kept in.
pub const CPU_CAP_FILE: &str = "cpu-cap-journal.json";

/// The name an unusable journal is set aside as by `service uninstall`,
/// replacing an older one of that name, as the limits' file is.
pub const CPU_CAP_CORRUPT_FILE: &str = "cpu-cap-journal.json.corrupt";

/// The version the cap's journal is written with: a value for each class.
pub const CPU_CAP_FILE_VERSION: u32 = 2;

/// The versions read: the older form (one cap for every class) and this.
const READABLE: [u32; 2] = [TUNING_FILE_VERSION, CPU_CAP_FILE_VERSION];

/// What this app wrote, or is about to write, to one power plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapEntry {
    /// The power plan's id, as Windows writes it.
    pub plan: String,
    /// What the plan held on mains for each class before this app's first
    /// change: what a put-back writes. A second cap keeps the first's.
    pub before_mhz: ClassCaps,
    /// The highest value written to any class, in megahertz; in an entry of
    /// the older form, the cap written to every class.
    pub applied_mhz: u32,
    /// What was asked for each class (`null`: no limit). `None` in an entry
    /// of the older form: `applied_mhz` for every class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_mhz: Option<ClassLimits>,
    /// What this app wrote to each class (`0`: nothing of this app's; the
    /// class holds what it held before). `None` in an entry of the older
    /// form: `applied_mhz` in every class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_mhz: Option<ClassCaps>,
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
    /// The values of this app's that may still be in the plan beside those
    /// written now, in megahertz: those of the entry this one replaces,
    /// while it is not known to have replaced them in every class (a second
    /// cap that is pending, or whose write failed part way and whose
    /// put-back failed too). Every put-back takes a class that holds any of
    /// them, or its written value, for this app's. Empty once the cap has
    /// read back whole, and in a journal of an older build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_mhz: Vec<u32>,
}

impl CapEntry {
    /// Whether this entry was written by this process of the service.
    pub fn is_this_process(&self) -> bool {
        self.process == crate::ceiling::process_token()
    }

    /// What this app wrote to each class (`0`: nothing).
    pub fn written(&self) -> ClassCaps {
        self.written_mhz.unwrap_or([self.applied_mhz; CPU_CAP_CLASSES])
    }

    /// What was asked for each class.
    pub fn asked(&self) -> ClassLimits {
        self.asked_mhz.unwrap_or([Some(self.applied_mhz); CPU_CAP_CLASSES])
    }

    /// Every value of this app's that may be in the entry's plan: the
    /// values written, and the earlier ones it may not have replaced
    /// everywhere.
    pub fn ours(&self) -> Vec<u32> {
        let mut ours = Vec::new();
        for mhz in self.written().into_iter().chain([self.applied_mhz]).chain(self.earlier_mhz.iter().copied()) {
            if mhz != 0 && !ours.contains(&mhz) {
                ours.push(mhz);
            }
        }
        ours
    }

    /// The values of this app's that may be in `class`: its written value,
    /// and the earlier ones.
    pub fn ours_in(&self, class: usize) -> Vec<u32> {
        let mut ours: Vec<u32> = self.written().get(class).copied().filter(|&mhz| mhz != 0).into_iter().collect();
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
    /// The file version, [`CPU_CAP_FILE_VERSION`] (or `1`, the older form).
    pub version: u32,
    /// What is applied, or about to be; `None` when nothing is.
    pub entry: Option<CapEntry>,
    /// The newest incident, if any.
    pub incident: Option<CpuCapIncident>,
}

impl Default for CapFile {
    fn default() -> Self {
        Self { version: CPU_CAP_FILE_VERSION, entry: None, incident: None }
    }
}

impl Versioned for CapFile {
    fn version(&self) -> u32 {
        self.version
    }

    fn readable_versions(&self) -> &'static [u32] {
        &READABLE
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
        let asked = entry.asked().into_iter().flatten();
        if let Some(mhz) = entry.ours().into_iter().chain(asked).find(|mhz| !(CPU_CAP_FLOOR_MHZ..=CPU_CAP_SANITY_MHZ).contains(mhz)) {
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

/// Moves an unusable journal in `dir` to [`CPU_CAP_CORRUPT_FILE`], by the
/// code that sets the limits' file aside. The folder is checked first.
pub fn set_aside(dir: &Path, trust: &Trust) -> Result<(), String> {
    super::limits::set_aside_as(dir, trust, CPU_CAP_FILE, CPU_CAP_CORRUPT_FILE)
}

/// Writes the cap's journal into `dir` and flushes it, always in the newest
/// version. The folder is created protected when it is missing and must
/// pass the trust check either way; never the old app's folders.
pub fn save(dir: &Path, trust: &Trust, file: &CapFile) -> Result<(), TuningStoreError> {
    store::ensure_dir(dir, trust)?;
    let newest = CapFile { version: CPU_CAP_FILE_VERSION, ..file.clone() };
    store::save(dir, CPU_CAP_FILE, trust, &newest)
}

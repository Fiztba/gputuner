//! What an offline removal or a removal in Safe Mode came to, in plain
//! sentences ready to print or log ([`OfflineReport::lines`]).

use std::path::PathBuf;

use gt_core::GpuId;

/// Which removal a report is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfflineMode {
    /// The offline removal of this app's own values: those the override
    /// journals name, byte for byte.
    Own,
    /// The offline removal of every `romOverride` value of every NVIDIA
    /// adapter, after saving them to a file.
    All,
    /// The removal of this app's own values by the service started in Safe
    /// Mode.
    SafeMode,
    /// The removal of this app's own values of one GPU by the service,
    /// through the registry alone, after a restart of its display adapter
    /// that this app made did not bring the GPU back.
    ReloadFailed,
}

/// One override value in one display adapter's driver key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineValue {
    /// The driver key under the display class key: `"0000"`, `"0001"`, ...
    pub subkey: String,
    /// The adapter's description as stored (`DriverDesc`).
    pub adapter: String,
    /// The value's name as stored.
    pub name: String,
    /// The value's bytes, as lowercase hexadecimal text.
    pub data_hex: String,
}

impl OfflineValue {
    /// The value and where it is, for a sentence.
    fn words(&self) -> String {
        let adapter = if self.adapter.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.adapter)
        };
        format!("{} = {} in the driver key {}{adapter}", self.name, self.data_hex, self.subkey)
    }
}

/// A value that was not deleted, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotDeleted {
    /// The value.
    pub value: OfflineValue,
    /// Why, in a sentence that begins in lower case.
    pub why: String,
}

/// What became of one override journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalOutcome {
    /// The journal's file in the data folder.
    pub file: String,
    /// The GPU it is of, when it could be read.
    pub gpu: Option<GpuId>,
    /// What became of it, in a sentence that begins in lower case.
    pub what: String,
}

/// What an offline removal or a removal in Safe Mode came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineReport {
    /// Which removal it was.
    pub mode: OfflineMode,
    /// Set when nothing was deleted because the removal could not begin or
    /// had to stop before the first deletion: why, in a sentence that
    /// begins in lower case.
    pub refused: Option<String>,
    /// Where every value was saved before anything was deleted (with
    /// `all`), once that file was written and flushed.
    pub backup: Option<PathBuf>,
    /// Every value deleted, and read back as gone.
    pub deleted: Vec<OfflineValue>,
    /// Every value that was to be deleted and was not: the deletion failed,
    /// or the value was still there when the key was read back.
    pub failed: Vec<NotDeleted>,
    /// Every value that was left alone on purpose, and why.
    pub left_alone: Vec<NotDeleted>,
    /// Every open or unreadable override journal, and what became of it.
    pub journals: Vec<JournalOutcome>,
    /// Set when a journal could not record the deletion first (nothing was
    /// deleted for it) or could not be updated after its values were
    /// deleted.
    pub journal_failed: bool,
    /// Further sentences (no journal, no value found), each beginning in
    /// upper case and ending with a full stop.
    pub notes: Vec<String>,
    /// Whether a restart of Windows is needed before the GPU is back at its
    /// factory values: the graphics driver may still hold values it loaded.
    pub restart_needed: bool,
}

impl OfflineReport {
    /// An empty report of `mode`.
    pub(crate) fn new(mode: OfflineMode) -> Self {
        Self {
            mode,
            refused: None,
            backup: None,
            deleted: Vec::new(),
            failed: Vec::new(),
            left_alone: Vec::new(),
            journals: Vec::new(),
            journal_failed: false,
            notes: Vec::new(),
            restart_needed: false,
        }
    }

    /// True when everything that was to be deleted was deleted and every
    /// journal touched could be updated: nothing was refused and nothing
    /// failed.
    pub fn is_complete(&self) -> bool {
        self.refused.is_none() && self.failed.is_empty() && !self.journal_failed
    }

    /// The report in plain sentences, ready to print or log, in this order:
    /// why nothing was deleted (when it was refused), the backup file, each
    /// value deleted, each that could not be, each left alone and why, each
    /// journal and what became of it, the notes, and whether a restart of
    /// Windows is needed.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(why) = &self.refused {
            lines.push(format!("Nothing was deleted: {why}."));
        }
        if let Some(path) = &self.backup {
            lines.push(format!(
                "Every override value found was saved first to {}.",
                path.display()
            ));
        }
        for value in &self.deleted {
            lines.push(format!("Deleted {}.", value.words()));
        }
        for not in &self.failed {
            lines.push(format!("Not deleted: {}: {}.", not.value.words(), not.why));
        }
        for left in &self.left_alone {
            lines.push(format!("Left alone: {}: {}.", left.value.words(), left.why));
        }
        for journal in &self.journals {
            let gpu = journal.gpu.as_ref().map(|gpu| format!(" (GPU {gpu})")).unwrap_or_default();
            lines.push(format!("Override journal {}{gpu}: {}.", journal.file, journal.what));
        }
        lines.extend(self.notes.iter().cloned());
        lines.push(self.restart_line().to_owned());
        lines
    }

    /// The sentence about a restart of Windows.
    fn restart_line(&self) -> &'static str {
        match (self.mode, self.restart_needed, self.deleted.is_empty()) {
            (OfflineMode::ReloadFailed, _, false) => {
                "The display adapter is restarted once more, so that the graphics driver loads \
                 without the values that were deleted; if it does not come back, restart Windows."
            }
            (OfflineMode::SafeMode, _, false) => {
                "Start Windows normally: the graphics driver is not loaded in Safe Mode, and when \
                 it next loads it no longer finds the values that were deleted."
            }
            (_, true, _) => {
                "Restart Windows: the graphics driver may still hold the values it loaded until \
                 it loads again."
            }
            (_, false, true) => "No restart of Windows is needed, because nothing was deleted.",
            (_, false, false) => {
                "No restart of Windows is needed: the graphics driver has not loaded the values \
                 that were deleted."
            }
        }
    }
}

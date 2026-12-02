//! `gputuner override remove --offline [--all] [--yes]`: deletes power-ceiling
//! override values from the display adapters' registry keys **itself**,
//! without the service and without the vendor's libraries. It is the one
//! command of this program that changes something without the service
//! ("If the machine does not come back" in the contract).
//!
//! - It needs an elevated administrator terminal, and refuses with exit
//!   code 3 before it reads or changes anything otherwise. When Windows does
//!   not say whether the terminal is elevated, it is refused as well: no
//!   service decides later.
//! - It never opens the service's pipe and never starts the in-process
//!   engine. `main` sends it here before any source is opened.
//! - Without `--yes` it only reads: the override journals in the data
//!   folder, the NVIDIA adapters of the display class key and the override
//!   values found there, and says what `--yes` would delete.
//! - With `--yes` it calls the engine's `remove_overrides_offline` on the
//!   data folder, which **WRITES THE REGISTRY**, and prints its report.
//!   Without `--all` that deletes the values the open journals name, byte
//!   for byte, and those a journal closed as removed externally (an
//!   override somebody else partly removed) still names byte for byte;
//!   with `--all` every `romOverride` value of every NVIDIA
//!   adapter, another tool's included, after saving them all to a file.
//!
//! Everything that touches the machine goes through [`OfflineMachine`], so
//! that the tests use a fake; the real one is in `offline/real.rs`.

use std::path::{Path, PathBuf};

use crate::source::CliError;

pub(crate) mod real;
pub(crate) mod text;

/// The command as the user types it, for messages.
pub const OFFLINE_COMMAND: &str = "override remove --offline";

/// One override value as found or named: its name and its bytes as
/// hexadecimal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// The value's name, `romOverride00` and the like.
    pub name: String,
    /// Its bytes, as hexadecimal text.
    pub data_hex: String,
}

/// What an override journal says, as far as the offline removal goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalState {
    /// Its values may be in a key: the removal deletes those it finds there
    /// byte for byte.
    Open,
    /// Closed as removed externally: somebody else removed or changed part
    /// of the override before. Its values still in a key byte for byte as
    /// written are this app's own: the removal deletes those, and the
    /// journal stays closed so.
    PartlyRemoved,
    /// Its values were deleted already; the driver may hold them until
    /// Windows is restarted. Nothing is deleted for it.
    RemovalPending,
    /// It is closed; the words say how. Nothing is deleted for it.
    Closed(String),
}

/// One override journal, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSummary {
    /// The GPU's id.
    pub gpu: String,
    /// Its PCI vendor and device id, when the journal names them.
    pub pci: Option<(u16, u16)>,
    /// What has become of it.
    pub state: JournalState,
    /// The values it says were written.
    pub values: Vec<Value>,
}

/// One override journal file in the data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSeen {
    /// The file's name.
    pub file: String,
    /// The journal; `None` for a file that holds none; or why it cannot be
    /// read.
    pub read: Result<Option<JournalSummary>, String>,
}

/// One NVIDIA adapter of the display class key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterSeen {
    /// Its subkey, `0000` and the like.
    pub subkey: String,
    /// Its matching device id, as stored.
    pub matching_device_id: String,
    /// Its description, as stored.
    pub driver_desc: String,
    /// Every value whose name starts with `romOverride`.
    pub values: Vec<Value>,
}

/// What the read-only look found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    /// The override journals in the data folder, or why they cannot be
    /// listed.
    pub journals: Result<Vec<JournalSeen>, String>,
    /// The NVIDIA adapters of the display class key, or why the key cannot
    /// be read.
    pub adapters: Result<Vec<AdapterSeen>, String>,
}

/// What a removal did, as the engine reports it. Also what `service
/// uninstall` prints of the removal it makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    /// The report's sentences, ready to print, one per line.
    pub lines: Vec<String>,
    /// Whether Windows has to be restarted for the driver to drop values it
    /// loaded.
    pub restart_needed: bool,
    /// Whether it did everything it set out to do: `false` when it refused,
    /// when a value could not be deleted or a journal could not be read or
    /// updated.
    pub complete: bool,
}

/// The machine as the offline removal sees it. Only
/// [`OfflineMachine::remove`] writes.
pub trait OfflineMachine {
    /// Whether this terminal is elevated; `None` when Windows would not say.
    fn elevated(&self) -> Option<bool>;
    /// The data folder, or why its path cannot be worked out.
    fn data_dir(&self) -> Result<PathBuf, String>;
    /// Reads the journals in `data_dir` and the NVIDIA adapters of the
    /// display class key with their override values. Read-only.
    fn look(&self, data_dir: &Path) -> Look;
    /// The engine's offline removal on `data_dir`, with `all` as given.
    /// **WRITES THE REGISTRY** (and the journals, and with `all` the backup
    /// file).
    fn remove(&self, data_dir: &Path, all: bool) -> Removal;
}

/// What the command came to: the text to print, and whether it did all it
/// set out to do (otherwise the exit code is 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The text to print on stdout.
    pub text: String,
    /// `false` when a removal with `--yes` did not finish.
    pub complete: bool,
}

/// `override remove --offline`: refuses before anything else from a
/// terminal that is not elevated; then, without `delete` (`--yes`), only
/// looks; with it, removes. `all` is `--all`.
pub fn run(machine: &dyn OfflineMachine, all: bool, delete: bool) -> Result<Outcome, CliError> {
    if machine.elevated() != Some(true) {
        return Err(CliError::OfflineNeedsElevation);
    }
    let data_dir = machine.data_dir().map_err(CliError::DataFolder)?;
    if !delete {
        let look = machine.look(&data_dir);
        return Ok(Outcome { text: text::preview(&data_dir, all, &look), complete: true });
    }
    let removal = machine.remove(&data_dir, all);
    Ok(Outcome { text: text::removed(&data_dir, all, &removal), complete: removal.complete })
}

#[cfg(test)]
mod parse_tests;
#[cfg(test)]
pub(crate) mod tests;

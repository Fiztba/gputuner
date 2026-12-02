//! The ways out of an override that need neither the service's engine nor a
//! GPU backend nor a vendor library: only the data folder and the display
//! class key in the registry ("If the machine does not come back" in
//! `docs/ARCHITECTURE.md`).
//!
//! - [`remove_overrides_offline`]: the command line's `override remove
//!   --offline [--all]`, from an administrator terminal.
//! - [`remove_overrides_in_safe_mode`]: the service, started in Safe Mode,
//!   where the graphics driver is not loaded; the same code as the offline
//!   removal without `all`, and each journal touched is closed as
//!   `removed_in_safe_mode`.
//!
//! Both **delete values from the registry** through an [`OfflineRegistry`]:
//! the real one ([`PlatformRegistry`]) deletes through `gt-platform`; tests
//! use a fake. The rules:
//!
//! - *This app's own values.* For every open override journal (`written`)
//!   in the data folder: among the NVIDIA adapters of the class key whose
//!   matching device id has the journal's vendor and device id, each value
//!   the journal names is deleted where it is there byte for byte as the
//!   journal says it was written. A value with other bytes is left alone and
//!   reported. A journal that cannot be read is reported, and nothing is
//!   deleted for it.
//! - *What a partly removed override left.* A journal closed as
//!   `removed_externally` (somebody else removed or changed part of what
//!   this app wrote) whose values are partly still in the key byte for byte
//!   as it wrote them is treated as the service's `remove_override` treats
//!   that state: those values are still this app's own and are deleted
//!   (journal first, key read back), and the journal stays closed as
//!   `removed_externally`, its record extended with what was deleted, by
//!   whom, and what was left alone because somebody else changed it. A
//!   journal of that kind none of whose values is in the key any more is
//!   left exactly as it is and not reported. Not in the removal after a
//!   failed reload, which is of an open override.
//! - *An open journal part of which is gone.* When the key no longer holds
//!   every value of an open journal as it was written (one is gone, or
//!   holds other bytes), somebody else removed or changed part of the
//!   override, and this removal is the first to find it. It is then
//!   treated as `remove_override` treats that: what is still byte for
//!   byte this app's is deleted, and the journal is closed as
//!   `removed_externally` with what was found, what was deleted and what
//!   was left alone, in Safe Mode too (since 2026-12-02; until then as
//!   `removed` or `removed_in_safe_mode`, which said nothing of a value
//!   somebody else left under one of this app's names). Not in the
//!   removal after a failed reload.
//! - *Journal first.* Every journal records that its values are to be
//!   deleted (`owed`), and is flushed, before the key is touched. When
//!   every value is gone, read back, it is closed (in the run of Windows the
//!   values were written in), or `removal_pending` (in a later run, or one
//!   that cannot be told: the driver may hold them), as `remove_override`
//!   does; in Safe Mode it is closed as `removed_in_safe_mode`. A journal
//!   closed as `removed_externally` stays so, and records
//!   `deleted_after_load` instead of `removal_pending` (offline, in a later
//!   run or one that cannot be told; never in Safe Mode, where the driver is
//!   not loaded). When a deletion fails, the journal stays as it was with
//!   the deletion owed, and the service makes it at its next start.
//! - *With `all`:* every `romOverride` value of every NVIDIA adapter is
//!   first saved to a new file in the data folder ([`SAVED_OVERRIDES_PREFIX`]
//!   and the time), and only once that file is written and flushed is
//!   anything deleted; then every one of them is deleted, and every open
//!   journal is settled as above. When the file cannot be written, nothing
//!   is deleted.
//! - The data folder is used only through its checked functions. When it
//!   does not pass its check or cannot be read, the removal refuses and
//!   says why.
//!
//! The service's `remove_foreign_override` shares the file and the deletion
//! of `--all` for one GPU's adapter, and the values it did not write only
//! (`foreign`, through [`crate::Engine::remove_foreign_override`]).

use std::path::Path;

use gt_platform::class_key::{is_nvidia, ClassKeyAdapter};
use gt_platform::devices::DeviceError;
use gt_platform::secure_dir::Trust;

use super::journal::{self, Closing, OverrideJournal};

mod all;
mod foreign;
mod report;
mod steps;

pub use all::{SavedOverrides, SavedValue};
use all::remove_all;
pub(crate) use foreign::{delete_foreign, ForeignDeletion};
use steps::{delete_all, record_first, settle};

pub use report::{JournalOutcome, NotDeleted, OfflineMode, OfflineReport, OfflineValue};

/// What the name of every file of values saved by `--all` starts with; the
/// rest is the time in milliseconds since the Unix epoch and `.json`.
pub const SAVED_OVERRIDES_PREFIX: &str = "saved-overrides-";

/// Who removed the values, for the journal, in the offline removal.
pub const OFFLINE_WHO: &str = "an administrator, through the offline removal";

/// Who removed the values, for the journal, in Safe Mode.
pub const SAFE_MODE_WHO: &str = "the service, in Safe Mode";

/// Who removed the values, for the journal, after a reload that failed.
pub const RELOAD_FAILED_WHO: &str = "the service, through the registry alone";

/// The three things the ways out need of the registry and of Windows.
pub trait OfflineRegistry {
    /// Every display adapter's driver key under the display class key, with
    /// its `romOverride` values. Read-only.
    fn adapters(&self) -> Result<Vec<ClassKeyAdapter>, DeviceError>;
    /// Deletes the value `name` from the driver key `subkey`. **Writes the
    /// registry** in the real implementation. A value that is not there is
    /// success.
    fn delete_value(&self, subkey: &str, name: &str) -> Result<(), DeviceError>;
    /// The run of Windows this is; `None` when it cannot be told.
    fn boot_session(&self) -> Option<u64>;
}

/// The real [`OfflineRegistry`]: the display class key through
/// `gt-platform`. Its [`OfflineRegistry::delete_value`] **writes the
/// registry**; no test uses it.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformRegistry;

impl OfflineRegistry for PlatformRegistry {
    fn adapters(&self) -> Result<Vec<ClassKeyAdapter>, DeviceError> {
        gt_platform::class_key::class_key_adapters()
    }

    fn delete_value(&self, subkey: &str, name: &str) -> Result<(), DeviceError> {
        gt_platform::class_key::delete_class_key_override_value(subkey, name)
    }

    fn boot_session(&self) -> Option<u64> {
        gt_platform::process::boot_session_marker()
    }
}

/// Deletes override values from the display adapters' driver keys without
/// the service, a GPU backend or a vendor library. **Writes the registry**
/// through `registry`. Without `all`, this app's own values, those the open
/// override journals in `data_dir` name byte for byte; with `all`, every
/// `romOverride` value of every NVIDIA adapter, after saving them to a file
/// in `data_dir`. `data_dir` must pass the machine trust check (the
/// installed service's data folder). See the module's rules.
pub fn remove_overrides_offline(
    data_dir: &Path,
    all: bool,
    registry: &dyn OfflineRegistry,
) -> OfflineReport {
    remove_overrides_offline_with(data_dir, &Trust::machine(), all, registry)
}

/// As [`remove_overrides_offline`], with the data folder checked against
/// `trust`. **Writes the registry** through `registry`.
pub fn remove_overrides_offline_with(
    data_dir: &Path,
    trust: &Trust,
    all: bool,
    registry: &dyn OfflineRegistry,
) -> OfflineReport {
    let _one = journal::lock();
    if all {
        remove_all(data_dir, trust, registry)
    } else {
        remove_own(data_dir, trust, registry, Removal::offline(), None)
    }
}

/// Deletes this app's own override values in Safe Mode, by the same code as
/// the offline removal without `all`, and closes every journal touched as
/// `removed_in_safe_mode`. **Writes the registry** through `registry`. For
/// the service, at its start in Safe Mode.
pub fn remove_overrides_in_safe_mode(
    data_dir: &Path,
    trust: &Trust,
    registry: &dyn OfflineRegistry,
) -> OfflineReport {
    let _one = journal::lock();
    remove_own(data_dir, trust, registry, Removal::safe_mode(), None)
}

/// Deletes this app's own override values of `gpu` by the same code as the
/// offline removal without `all` (no GPU backend, no vendor library), and
/// closes its journal as `reload_failed`: a restart of its display adapter
/// that this app made did not bring the GPU back within the wait. **Writes
/// the registry** through `registry`. For the service; the caller holds the
/// journal's lock ([`journal::lock`]).
pub(crate) fn remove_after_failed_reload(
    data_dir: &Path,
    trust: &Trust,
    registry: &dyn OfflineRegistry,
    gpu: &gt_core::GpuId,
) -> OfflineReport {
    remove_own(data_dir, trust, registry, Removal::reload_failed(), Some(gpu))
}

/// What kind of removal settles the journals.
#[derive(Debug, Clone, Copy)]
struct Removal {
    mode: OfflineMode,
    /// How a journal is closed when it is closed.
    how: Closing,
    /// Who removed the values, for the journal.
    who: &'static str,
    /// Why the values are to go, for the journal's `owed`.
    reason: &'static str,
}

impl Removal {
    fn offline() -> Self {
        Self {
            mode: OfflineMode::Own,
            how: Closing::Removed,
            who: OFFLINE_WHO,
            reason: "an administrator removed the override offline",
        }
    }

    fn all() -> Self {
        Self { mode: OfflineMode::All, ..Self::offline() }
    }

    fn reload_failed() -> Self {
        Self {
            mode: OfflineMode::ReloadFailed,
            how: Closing::ReloadFailed,
            who: RELOAD_FAILED_WHO,
            reason: "GPUTuner restarted the display adapter, and the GPU did not come back within \
                     the wait",
        }
    }

    fn safe_mode() -> Self {
        Self {
            mode: OfflineMode::SafeMode,
            how: Closing::RemovedInSafeMode,
            who: SAFE_MODE_WHO,
            reason: "Windows was started in Safe Mode, where the service removes GPUTuner's \
                     override without being asked",
        }
    }
}

/// A journal whose values are to be deleted, and the file it is in: an
/// open one, or one closed as `removed_externally` (`partly`).
struct Open {
    file: String,
    journal: OverrideJournal,
    /// True for a journal closed as `removed_externally`: somebody else
    /// removed or changed part of the override before.
    partly: bool,
    /// The values of it found in the key byte for byte, to be deleted.
    ours: Vec<OfflineValue>,
    /// The names it wrote that its adapters hold with other bytes: changed
    /// by somebody else, and left alone without `all`.
    theirs: Vec<String>,
    /// The names it wrote that none of its adapters holds any more.
    gone: Vec<String>,
    /// For a journal that was open when this removal read it, and part of
    /// which somebody else had removed or changed: what was found, in the
    /// words the service closes such a journal with. `partly` is then
    /// true as well.
    found_now: Option<String>,
    /// Whether the journal could record the deletion first.
    recorded: bool,
}

impl Open {
    fn new(file: String, journal: OverrideJournal, partly: bool) -> Self {
        Self {
            file,
            journal,
            partly,
            ours: Vec::new(),
            theirs: Vec::new(),
            gone: Vec::new(),
            found_now: None,
            recorded: false,
        }
    }

    /// What was found of a partly removed override: what this removal
    /// found itself, or what the journal's closing says.
    fn found(&self) -> String {
        self.found_now.clone().unwrap_or_else(|| found_text(&self.journal))
    }
}

/// What became of the values `journal` names in the keys of `targets`,
/// its adapters: which are gone and which hold other bytes, in the
/// sentence the service writes when it finds the same. Pure.
fn what_became(journal: &OverrideJournal, targets: &[&ClassKeyAdapter]) -> String {
    let mut parts = Vec::new();
    for written in &journal.written {
        let held: Vec<_> = targets
            .iter()
            .flat_map(|adapter| &adapter.override_values)
            .filter(|held| held.name.eq_ignore_ascii_case(&written.name))
            .collect();
        let other = held.iter().find(|held| !journal.wrote(&held.name, &hex(&held.data)));
        parts.push(match (held.is_empty(), other) {
            (true, _) => format!("{} is gone", written.name),
            (false, Some(other)) => {
                format!("{} holds other bytes ({})", written.name, hex(&other.data))
            }
            (false, None) => format!("{} is still as GPUTuner wrote it", written.name),
        });
    }
    format!(
        "the values GPUTuner wrote are no longer all in the GPU's driver key as it wrote them: {}",
        parts.join("; ")
    )
}

/// What the journal of a partly removed override says was found when it
/// was closed: its closing's sentence. Pure.
fn found_text(journal: &OverrideJournal) -> String {
    match &journal.status {
        journal::JournalStatus::Closed { detail, .. } => detail.clone(),
        _ => String::new(),
    }
}

/// The lowercase hexadecimal text of `bytes`. Pure.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The value `name` with `data` in `adapter`, for the report. Pure.
fn value_of(adapter: &ClassKeyAdapter, name: &str, data: &[u8]) -> OfflineValue {
    OfflineValue {
        subkey: adapter.subkey.clone(),
        adapter: adapter.driver_desc.clone(),
        name: name.to_owned(),
        data_hex: hex(data),
    }
}

/// The PCI vendor and device id of a matching device id
/// (`pci\ven_10de&dev_2757&...`), ASCII case-insensitive; `None` for any
/// other form. Pure.
pub fn matching_ids(matching_id: &str) -> Option<(u16, u16)> {
    let (bus, rest) = matching_id.split_once('\\')?;
    if !bus.eq_ignore_ascii_case("pci") {
        return None;
    }
    let ids = rest.split('\\').next()?;
    let field = |key: &str| {
        ids.split('&').find_map(|field| {
            let (name, value) = field.split_once('_')?;
            let four = value.len() == 4 && name.eq_ignore_ascii_case(key);
            four.then(|| u16::from_str_radix(value, 16).ok()).flatten()
        })
    };
    Some((field("ven")?, field("dev")?))
}

/// The NVIDIA adapters among `adapters` whose matching device id has the
/// vendor and device id of `journal`'s GPU. Pure.
fn adapters_of<'a>(
    journal: &OverrideJournal,
    adapters: &'a [ClassKeyAdapter],
) -> Vec<&'a ClassKeyAdapter> {
    let Some(pci) = &journal.identity.pci else { return Vec::new() };
    let wanted = (pci.vendor_id, pci.device_id);
    let ours = |adapter: &&ClassKeyAdapter| {
        is_nvidia(adapter) && matching_ids(&adapter.matching_device_id) == Some(wanted)
    };
    adapters.iter().filter(ours).collect()
}

/// The journal outcome of `open`, saying `what`.
fn outcome(file: &str, journal: Option<&OverrideJournal>, what: String) -> JournalOutcome {
    JournalOutcome { file: file.to_owned(), gpu: journal.map(|j| j.gpu.clone()), what }
}

/// Reads every override journal in `dir`. The open ones are returned, and
/// (except after a failed reload) those closed as `removed_externally`; one
/// that cannot be read is put in the report. `Err` is why the folder itself
/// cannot be used.
fn open_journals(
    dir: &Path,
    trust: &Trust,
    mode: OfflineMode,
    report: &mut OfflineReport,
) -> Result<Vec<Open>, String> {
    let found = journal::load_others(dir, trust, &[]).map_err(|error| {
        format!("the data folder {} cannot be used ({error})", dir.display())
    })?;
    let mut open = Vec::new();
    for (file, read) in found {
        match read {
            Err(error) => {
                let what = if mode == OfflineMode::All {
                    format!("it cannot be read ({error}), so it was not updated")
                } else {
                    format!("it cannot be read ({error}), so nothing was deleted for it")
                };
                report.journals.push(outcome(&file, None, what));
            }
            Ok(Some(journal)) if journal.is_written() => {
                open.push(Open::new(file, journal, false));
            }
            // Closed as removed externally: what of it is still in the key
            // byte for byte is still this app's own, as `remove_override`
            // holds. The removal after a failed reload is of an open
            // override only.
            Ok(Some(journal))
                if journal.closed_removed_externally() && mode != OfflineMode::ReloadFailed =>
            {
                open.push(Open::new(file, journal, true));
            }
            // Closed otherwise, removal pending, or empty: its values are
            // not meant to be in any key.
            Ok(_) => {}
        }
    }
    Ok(open)
}

/// Finds, for each journal, its values in the key byte for byte. An open
/// journal whose GPU model is not known, or none of whose adapters is under
/// the class key, is reported and gets nothing to delete; it is left as it
/// was. A journal closed as `removed_externally` none of whose values is in
/// the key byte for byte any more is dropped without a word: it is left
/// exactly as it is. An open journal part of which is gone or changed is
/// marked as partly removed, with what was found (by `who`); not after a
/// failed reload. Without `all`, every other override value of the
/// adapters looked at is put in the report as left alone, with why.
fn find_ours(
    open: &mut Vec<Open>,
    adapters: &[ClassKeyAdapter],
    who: &str,
    report: &mut OfflineReport,
) {
    let mode = report.mode;
    let mut looked_at: Vec<&ClassKeyAdapter> = Vec::new();
    open.retain_mut(|entry| {
        let journal = &entry.journal;
        let Some(pci) = &journal.identity.pci else {
            if !entry.partly {
                let what = "it does not say which GPU model its values were written for, so they \
                            cannot be found, and it was left as it was"
                    .to_owned();
                report.journals.push(outcome(&entry.file, Some(journal), what));
            }
            return false;
        };
        let targets = adapters_of(journal, adapters);
        if targets.is_empty() {
            if !entry.partly {
                let what = format!(
                    "no NVIDIA display adapter with the vendor id {:04x} and the device id {:04x} \
                     is under the display class key, so nothing was found for it, and it was left \
                     as it was",
                    pci.vendor_id, pci.device_id
                );
                report.journals.push(outcome(&entry.file, Some(journal), what));
            }
            return false;
        }
        for adapter in &targets {
            for value in &adapter.override_values {
                let found = value_of(adapter, &value.name, &value.data);
                if journal.wrote(&found.name, &found.data_hex) {
                    entry.ours.push(found);
                }
            }
        }
        if entry.partly && entry.ours.is_empty() {
            // Nothing of it is left as this app wrote it.
            return false;
        }
        for written in &journal.written {
            let held: Vec<_> = targets
                .iter()
                .flat_map(|adapter| &adapter.override_values)
                .filter(|held| held.name.eq_ignore_ascii_case(&written.name))
                .collect();
            if held.is_empty() {
                entry.gone.push(written.name.clone());
            } else if held.iter().any(|held| !journal.wrote(&held.name, &hex(&held.data))) {
                entry.theirs.push(written.name.clone());
            }
        }
        let part_gone = !entry.gone.is_empty() || !entry.theirs.is_empty();
        if !entry.partly && part_gone && mode != OfflineMode::ReloadFailed {
            let found = what_became(&entry.journal, &targets);
            entry.found_now = Some(format!("{found} (found by {who})"));
            entry.partly = true;
        }
        for adapter in targets {
            if !looked_at.iter().any(|seen| seen.subkey == adapter.subkey) {
                looked_at.push(adapter);
            }
        }
        true
    });
    if report.mode == OfflineMode::All {
        // Every other value is deleted as well.
        return;
    }
    let claimed = |value: &OfflineValue| {
        open.iter().flat_map(|entry| &entry.ours).any(|own| {
            own.subkey == value.subkey && own.name == value.name
        })
    };
    for adapter in looked_at {
        for value in &adapter.override_values {
            let found = value_of(adapter, &value.name, &value.data);
            if claimed(&found) {
                continue;
            }
            let planned = open
                .iter()
                .flat_map(|entry| &entry.journal.written)
                .find(|written| written.name.eq_ignore_ascii_case(&found.name));
            let why = match planned {
                Some(planned) => format!(
                    "GPUTuner wrote {} under this name, so somebody else changed it",
                    planned.data_hex.to_ascii_lowercase()
                ),
                None => "GPUTuner did not write it".to_owned(),
            };
            report.left_alone.push(NotDeleted { value: found, why });
        }
    }
}

/// The offline removal without `all`, and the removal in Safe Mode.
fn remove_own(
    dir: &Path,
    trust: &Trust,
    registry: &dyn OfflineRegistry,
    removal: Removal,
    only: Option<&gt_core::GpuId>,
) -> OfflineReport {
    let mut report = OfflineReport::new(removal.mode);
    let mut open = match open_journals(dir, trust, removal.mode, &mut report) {
        Ok(open) => open,
        Err(why) => {
            report.refused = Some(why);
            return report;
        }
    };
    if let Some(gpu) = only {
        open.retain(|entry| &entry.journal.gpu == gpu);
        report.journals.retain(|outcome| outcome.gpu.as_ref().is_none_or(|of| of == gpu));
    }
    // Only journals closed as removed externally: whatever finds nothing of
    // them in the key says what it says when there is none at all.
    let none_open = open.iter().all(|entry| entry.partly);
    let no_open_note = |report: &mut OfflineReport| {
        report.notes.push(format!(
            "No open override journal is in {}: GPUTuner has no override values that it knows of \
             to delete.",
            dir.display()
        ));
    };
    if open.is_empty() {
        no_open_note(&mut report);
        return report;
    }
    let adapters = match registry.adapters() {
        Ok(adapters) => adapters,
        Err(error) => {
            report.refused =
                Some(format!("the display adapters' driver keys could not be read ({error})"));
            return report;
        }
    };
    find_ours(&mut open, &adapters, removal.who, &mut report);
    if none_open && open.is_empty() {
        no_open_note(&mut report);
        return report;
    }
    record_first(dir, trust, &mut open, removal, &mut report);
    let targets: Vec<OfflineValue> =
        open.iter().filter(|e| e.recorded).flat_map(|e| e.ours.iter().cloned()).collect();
    let gone = delete_all(registry, targets, &mut report);
    settle(dir, trust, registry, open, &gone, removal, &mut report);
    report
}

#[cfg(test)]
#[path = "offline_tests.rs"]
mod tests;

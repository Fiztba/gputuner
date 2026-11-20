//! The deletion behind `remove_foreign_override`
//! ([`crate::Engine::remove_foreign_override`]): the override values in one
//! GPU's driver key that this app did not write, saved first to a file in
//! the data folder in the form and with the name of the offline removal's
//! `--all` ([`super::SAVED_OVERRIDES_PREFIX`]), then deleted through the
//! display class key, as the offline removal deletes, in that GPU's
//! adapter only. **Writes the registry** through the [`OfflineRegistry`] it
//! is given; tests give a fake.

use std::path::Path;

use gt_core::{OverrideValue, PciIds};
use gt_platform::class_key::{is_nvidia, ClassKeyAdapter};
use gt_platform::secure_dir::Trust;

use super::all::{saved_now, saved_value, write_saved};
use super::report::NotDeleted;
use super::{delete_all, hex, matching_ids, value_of, OfflineMode, OfflineRegistry, OfflineReport};
use super::OfflineValue;
use crate::ceiling::journal::same_bytes;

/// What the deletion came to, once the file was written: its name in the
/// data folder, the values deleted and read back as gone, and those that
/// were not, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ForeignDeletion {
    /// The file the values were saved to, by its name in the data folder.
    pub saved_as: String,
    /// Every value deleted, and read back as gone.
    pub deleted: Vec<OfflineValue>,
    /// Every value that was to be deleted and was not.
    pub failed: Vec<NotDeleted>,
}

/// Whether `adapter` holds `value` under its name (in any case) with
/// exactly its bytes. Pure.
fn holds(adapter: &ClassKeyAdapter, value: &OverrideValue) -> bool {
    adapter.override_values.iter().any(|held| {
        held.name.eq_ignore_ascii_case(&value.name) && same_bytes(&hex(&held.data), &value.data_hex)
    })
}

/// The one adapter under the display class key that is this GPU's: an
/// NVIDIA adapter with the GPU's vendor and device id that holds every one
/// of `values`, byte for byte. `Err` says why there is none, or why it
/// cannot be told which. Pure.
fn adapter_of<'a>(
    adapters: &'a [ClassKeyAdapter],
    pci: &PciIds,
    values: &[OverrideValue],
) -> Result<&'a ClassKeyAdapter, String> {
    let ids = (pci.vendor_id, pci.device_id);
    let candidates: Vec<&ClassKeyAdapter> = adapters
        .iter()
        .filter(|adapter| is_nvidia(adapter))
        .filter(|adapter| matching_ids(&adapter.matching_device_id) == Some(ids))
        .filter(|adapter| values.iter().all(|value| holds(adapter, value)))
        .collect();
    match candidates[..] {
        [one] => Ok(one),
        [] => Err(format!(
            "no NVIDIA display adapter with the vendor id {:04x} and the device id {:04x} under \
             the display class key holds these values as the GPU's driver reports them",
            ids.0, ids.1
        )),
        _ => Err(format!(
            "{} NVIDIA display adapters with the vendor id {:04x} and the device id {:04x} under \
             the display class key hold these values, so it cannot be told which one is this GPU's",
            candidates.len(),
            ids.0,
            ids.1
        )),
    }
}

/// Saves `values`, the override values of the GPU with the PCI ids `pci`
/// that this app did not write, to a new file in `dir` (written and
/// flushed), and only then deletes each of them from that GPU's adapter
/// under the display class key, reading the key back. **Writes the
/// registry** through `registry`. `Err` says why nothing was deleted: the
/// class key cannot be read, the adapter cannot be found or told apart, or
/// the file cannot be written.
pub(crate) fn delete_foreign(
    dir: &Path,
    trust: &Trust,
    registry: &dyn OfflineRegistry,
    pci: &PciIds,
    values: &[OverrideValue],
) -> Result<ForeignDeletion, String> {
    let adapters = registry
        .adapters()
        .map_err(|error| format!("the display adapters' driver keys could not be read ({error})"))?;
    let adapter = adapter_of(&adapters, pci, values)?;
    let mut saved = saved_now(registry);
    let mut targets = Vec::new();
    for held in &adapter.override_values {
        if values.iter().any(|value| {
            held.name.eq_ignore_ascii_case(&value.name)
                && same_bytes(&hex(&held.data), &value.data_hex)
        }) {
            saved.values.push(saved_value(adapter, &held.name, &held.data));
            targets.push(value_of(adapter, &held.name, &held.data));
        }
    }
    let path = write_saved(dir, trust, &saved)?;
    let saved_as = path
        .file_name()
        .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let mut report = OfflineReport::new(OfflineMode::All);
    delete_all(registry, targets, &mut report);
    Ok(ForeignDeletion { saved_as, deleted: report.deleted, failed: report.failed })
}

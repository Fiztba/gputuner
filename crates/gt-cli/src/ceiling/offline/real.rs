//! The real [`OfflineMachine`] and the conversion of the engine's report:
//! the one place where `override remove --offline` (and `service
//! uninstall`'s removal, through `service/real.rs`) reaches the machine.
//!
//! [`RealMachine::remove`] and [`remove_own_overrides`] **WRITE THE
//! REGISTRY**, through the engine's offline removal; no test calls them.
//! Everything else here only reads.

use std::path::{Path, PathBuf};

use gt_engine::ceiling::journal::{self, JournalStatus, OverrideJournal};
use gt_engine::ceiling::offline::{OfflineReport, PlatformRegistry};
use gt_platform::class_key::{class_key_adapters, is_nvidia, ClassKeyAdapter};
use gt_platform::secure_dir::Trust;

use super::{
    AdapterSeen, JournalSeen, JournalState, JournalSummary, Look, OfflineMachine, Removal, Value,
};

/// The machine this program runs on.
pub struct RealMachine;

/// Bytes as lowercase hexadecimal text.
fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the offline removal needs to know of one journal. Pure.
pub(crate) fn summary(journal: &OverrideJournal) -> JournalSummary {
    let state = match &journal.status {
        JournalStatus::Written => JournalState::Open,
        JournalStatus::RemovalPending { .. } => JournalState::RemovalPending,
        JournalStatus::Closed { how, .. } => JournalState::Closed(how.words().to_owned()),
    };
    JournalSummary {
        gpu: journal.gpu.to_string(),
        pci: journal.identity.pci.as_ref().map(|pci| (pci.vendor_id, pci.device_id)),
        state,
        values: journal
            .written
            .iter()
            .map(|value| Value { name: value.name.clone(), data_hex: value.data_hex.clone() })
            .collect(),
    }
}

/// One adapter of the class key as the look shows it. Pure.
fn adapter_seen(adapter: &ClassKeyAdapter) -> AdapterSeen {
    AdapterSeen {
        subkey: adapter.subkey.clone(),
        matching_device_id: adapter.matching_device_id.clone(),
        driver_desc: adapter.driver_desc.clone(),
        values: adapter
            .override_values
            .iter()
            .map(|value| Value { name: value.name.clone(), data_hex: hex(&value.data) })
            .collect(),
    }
}

/// The engine's report as this program prints it. Pure.
pub(crate) fn removal(report: &OfflineReport) -> Removal {
    Removal {
        lines: report.lines(),
        restart_needed: report.restart_needed,
        complete: report.is_complete(),
    }
}

/// The engine's offline removal of this app's own values (without `all`)
/// on `data_dir`. **WRITES THE REGISTRY.** For `service uninstall`.
pub(crate) fn remove_own_overrides(data_dir: &Path) -> Removal {
    removal(&gt_engine::remove_overrides_offline(data_dir, false, &PlatformRegistry))
}

impl OfflineMachine for RealMachine {
    fn elevated(&self) -> Option<bool> {
        gt_platform::elevation::is_elevated()
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        gt_platform::dirs::machine_data_dir().map_err(|e| e.to_string())
    }

    fn look(&self, data_dir: &Path) -> Look {
        // Read-only: the folder is checked, and every file read through
        // the gate; nothing is created.
        let journals = journal::load_others(data_dir, &Trust::machine(), &[])
            .map(|found| {
                found
                    .into_iter()
                    .map(|(file, read)| JournalSeen {
                        file,
                        read: read.map(|journal| journal.as_ref().map(summary)).map_err(|e| {
                            e.to_string()
                        }),
                    })
                    .collect()
            })
            .map_err(|e| e.to_string());
        let adapters = class_key_adapters()
            .map(|all| all.iter().filter(|a| is_nvidia(a)).map(adapter_seen).collect())
            .map_err(|e| e.to_string());
        Look { journals, adapters }
    }

    fn remove(&self, data_dir: &Path, all: bool) -> Removal {
        removal(&gt_engine::remove_overrides_offline(data_dir, all, &PlatformRegistry))
    }
}

#[cfg(test)]
mod tests {
    //! Only the pure conversions; nothing here reads or writes the registry.

    use gt_engine::ceiling::offline::{NotDeleted, OfflineMode, OfflineValue};

    use super::*;

    fn value(name: &str) -> OfflineValue {
        OfflineValue {
            subkey: "0001".to_owned(),
            adapter: "NVIDIA GeForce RTX 4070 Laptop GPU".to_owned(),
            name: name.to_owned(),
            data_hex: "0102".to_owned(),
        }
    }

    fn report() -> OfflineReport {
        OfflineReport {
            mode: OfflineMode::Own,
            refused: None,
            backup: None,
            deleted: vec![value("romOverride00")],
            failed: Vec::new(),
            left_alone: Vec::new(),
            journals: Vec::new(),
            journal_failed: false,
            notes: Vec::new(),
            restart_needed: true,
        }
    }

    #[test]
    fn the_engines_report_is_taken_as_it_is() {
        let mut report = report();
        let taken = removal(&report);
        assert_eq!(taken.lines, report.lines());
        assert!(taken.restart_needed && taken.complete);
        assert!(taken.lines[0].starts_with("Deleted romOverride00 = 0102 in the driver key 0001"));
        report.failed.push(NotDeleted { value: value("romOverride01"), why: "denied".into() });
        report.restart_needed = false;
        let taken = removal(&report);
        assert!(!taken.complete && !taken.restart_needed);
        report.failed.clear();
        report.refused = Some("the data folder does not pass its check".to_owned());
        assert!(!removal(&report).complete);
    }

    #[test]
    fn bytes_are_shown_as_lowercase_hexadecimal() {
        assert_eq!(hex(&[0x95, 0x06, 0x4a, 0x00]), "95064a00");
        let adapter = ClassKeyAdapter {
            subkey: "0000".to_owned(),
            matching_device_id: r"pci\ven_10de&dev_2860".to_owned(),
            driver_desc: "GPU".to_owned(),
            override_values: vec![gt_platform::adapter_registry::BinaryValue {
                name: "romOverride00".to_owned(),
                data: vec![0xab, 0x01],
            }],
        };
        let seen = adapter_seen(&adapter);
        assert_eq!(seen.values, [Value { name: "romOverride00".into(), data_hex: "ab01".into() }]);
    }
}

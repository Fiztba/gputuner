//! The real [`OfflineMachine`] and the conversion of the engine's report:
//! the one place where `override remove --offline` (and `service
//! uninstall`'s removal, through `service/real.rs`) reaches the machine.
//!
//! [`RealMachine::remove`] and [`remove_own_overrides`] **WRITE THE
//! REGISTRY**, through the engine's offline removal; no test calls them.
//! Both go through `remove_with`, which the tests call with a class key in
//! memory. Everything else here only reads.

use std::path::{Path, PathBuf};

use gt_engine::ceiling::journal::{self, JournalStatus, OverrideJournal};
use gt_engine::ceiling::offline::{OfflineRegistry, OfflineReport, PlatformRegistry};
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
        JournalStatus::Closed { .. } if journal.closed_removed_externally() => {
            JournalState::PartlyRemoved
        }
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
    remove_with(data_dir, &Trust::machine(), false, &PlatformRegistry)
}

/// The engine's offline removal on `data_dir`, checked against `trust`,
/// through `registry`, as this program prints it: what `override remove
/// --offline --yes` and `service uninstall` call with the real registry
/// (**WRITES THE REGISTRY** then); the tests give a fake.
fn remove_with(
    data_dir: &Path,
    trust: &Trust,
    all: bool,
    registry: &dyn OfflineRegistry,
) -> Removal {
    removal(&gt_engine::remove_overrides_offline_with(data_dir, trust, all, registry))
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
        remove_with(data_dir, &Trust::machine(), all, &PlatformRegistry)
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

    // The path of `override remove --offline --yes` and of `service
    // uninstall` (`remove_with`, which both call with the real registry),
    // with a partly removed override: a class key in memory
    // (`CeilingRegistry`), and a fresh folder under the system temp
    // directory. No registry value is touched.

    use gt_core::{PciIds, PowerPolicyRole, PowerPolicyUnit};
    use gt_engine::ceiling::journal::Closing;
    use gt_engine::ceiling::offline::OFFLINE_WHO;
    use gt_engine::testing::{
        fake_ceiling_on_trial, fake_key_of, fake_raised_value, CeilingRegistry, FakeCeiling,
    };

    /// The closing at start of the journal of [`partly`].
    const FOUND: &str = "romOverride01 is gone (found by the service, at start)";

    /// A fresh data folder with the journal of two ceilings on
    /// `nvidia:2860:0` (board power `romOverride00`, core rail
    /// `romOverride01`) closed as removed externally, and a driver key
    /// holding `keep` of what it wrote, as written, and `theirs`.
    fn partly(
        name: &str,
        keep: &[&str],
        theirs: &[gt_core::OverrideValue],
    ) -> (PathBuf, FakeCeiling) {
        let dir = std::env::temp_dir().join(format!("gt-cli-partly-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let written = vec![
            fake_raised_value(0, PowerPolicyRole::TotalBoardPower, PowerPolicyUnit::Milliwatt, 175_000, 200_000),
            fake_raised_value(1, PowerPolicyRole::CoreRail, PowerPolicyUnit::Milliampere, 189_000, 200_000),
        ];
        let mut key: Vec<_> =
            fake_key_of(&written).into_iter().filter(|v| keep.contains(&v.name.as_str())).collect();
        key.extend(theirs.iter().cloned());
        let mut entry = fake_ceiling_on_trial("nvidia:2860:0", written);
        entry.identity.pci = Some(PciIds {
            vendor_id: 0x10de,
            device_id: 0x2860,
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
        });
        entry.boot_session = Some(7);
        entry.status =
            JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::RemovedExternally, detail: FOUND.into() };
        journal::save(&dir, &trust(), &entry).unwrap();
        let ceiling = FakeCeiling::new();
        ceiling.set_key_values(key);
        (dir, ceiling)
    }

    fn trust() -> Trust {
        Trust::with_current_user().unwrap()
    }

    fn read(dir: &Path) -> OverrideJournal {
        let id = gt_core::GpuId::new("nvidia:2860:0");
        journal::load(dir, &trust(), &id).unwrap().unwrap()
    }

    fn detail(entry: &OverrideJournal) -> String {
        match &entry.status {
            JournalStatus::Closed { how: Closing::RemovedExternally, detail, .. } => detail.clone(),
            other => panic!("not closed as removed externally: {other:?}"),
        }
    }

    /// The line the removal prints about the journal.
    fn journal_line(removal: &Removal) -> &str {
        removal.lines.iter().find(|l| l.starts_with("Override journal ")).unwrap()
    }

    #[test]
    fn the_offline_removal_and_uninstall_delete_what_a_partly_removed_override_left() {
        // One value gone, one as written; in a later run of Windows.
        let (dir, ceiling) = partly("gone", &["romOverride00"], &[]);
        let registry = CeilingRegistry::new(ceiling.clone(), 0x10de, 0x2860, Some(8));
        let done = remove_with(&dir, &trust(), false, &registry);
        assert!(done.complete && done.restart_needed, "{:?}", done.lines);
        assert_eq!(registry.deleted(), ["romOverride00"]);
        assert!(ceiling.key_now().is_empty());
        let entry = read(&dir);
        assert_eq!(
            detail(&entry),
            format!("{FOUND}; then {OFFLINE_WHO} removed the override: deleted romOverride00, what was still as GPUTuner wrote it")
        );
        assert_eq!(entry.deleted_after_load.and_then(|d| d.in_session), Some(8));
        assert_eq!(
            journal_line(&done),
            "Override journal override-nvidia_3a2860_3a0.json (GPU nvidia:2860:0): the override \
             had been partly removed by somebody else before, so its journal was closed as removed \
             externally; still GPUTuner's own, because they were byte for byte as it wrote them, \
             and deleted now: romOverride00; gone already: romOverride01; it stays closed as \
             removed externally, and now records what was deleted, and that the graphics driver \
             may hold the deleted values until it loads again."
        );
        let _ = std::fs::remove_dir_all(&dir);

        // One value changed by somebody else, one as written.
        let theirs = gt_engine::testing::fake_key_value("romOverride01", 0x104A, 210_000);
        let (dir, ceiling) = partly("changed", &["romOverride00"], &[theirs.clone()]);
        let registry = CeilingRegistry::new(ceiling.clone(), 0x10de, 0x2860, Some(8));
        let done = remove_with(&dir, &trust(), false, &registry);
        assert!(done.complete, "{:?}", done.lines);
        assert_eq!(ceiling.key_now(), [theirs.clone()], "theirs stays");
        assert!(detail(&read(&dir)).ends_with("; left alone, because somebody else changed them: romOverride01"));
        let left = format!(
            "Left alone: romOverride01 = {} in the driver key 0000",
            theirs.data_hex.to_ascii_lowercase()
        );
        assert!(done.lines.iter().any(|l| l.starts_with(&left) && l.ends_with("so somebody else changed it.")), "{:?}", done.lines);
        assert!(journal_line(&done).contains("; left alone, because somebody else changed them since GPUTuner wrote them: romOverride01;"));
        let _ = std::fs::remove_dir_all(&dir);

        // A deletion that fails: owed, and the removal (uninstall's too) is
        // not complete, so uninstall keeps the service that finishes it.
        let (dir, ceiling) = partly("fails", &["romOverride00"], &[]);
        let registry = CeilingRegistry::new(ceiling.clone(), 0x10de, 0x2860, Some(8));
        registry.fail_deleting("romOverride00");
        let done = remove_with(&dir, &trust(), false, &registry);
        assert!(!done.complete);
        let entry = read(&dir);
        assert_eq!(detail(&entry), FOUND);
        assert_eq!(entry.owed.map(|owed| owed.how), Some(Closing::RemovedExternally));
        let _ = std::fs::remove_dir_all(&dir);

        // Nothing of it left: the journal stays exactly as it was, and the
        // report is the one of a folder with no open journal.
        let (dir, ceiling) = partly("nothing", &[], &[theirs]);
        let file = dir.join("override-nvidia_3a2860_3a0.json");
        let before = std::fs::read(&file).unwrap();
        let registry = CeilingRegistry::new(ceiling, 0x10de, 0x2860, Some(8));
        let done = remove_with(&dir, &trust(), false, &registry);
        assert!(done.complete && !done.restart_needed);
        assert!(registry.deleted().is_empty());
        assert_eq!(done.lines.len(), 2, "{:?}", done.lines);
        assert!(done.lines[0].starts_with("No open override journal is in "));
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_partly_removed_journal_is_shown_as_such_in_the_look() {
        let (dir, _) = partly("look", &["romOverride00"], &[]);
        assert_eq!(summary(&read(&dir)).state, JournalState::PartlyRemoved);
        let mut other = read(&dir);
        other.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::Removed, detail: "d".into() };
        assert_eq!(summary(&other).state, JournalState::Closed("removed".into()));
        let _ = std::fs::remove_dir_all(&dir);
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

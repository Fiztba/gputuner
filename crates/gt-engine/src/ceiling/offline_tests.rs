//! The offline removal and the removal in Safe Mode, against a fake
//! registry that lives in memory. No test touches the real registry: the
//! fake holds the class key's adapters and records every deletion. Only
//! fresh folders under the system temp directory are touched.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use gt_core::{OverrideStatus, PciIds};
use gt_platform::adapter_registry::BinaryValue;

use super::*;
use crate::ceiling::journal::tests::ceiling_journal;
use crate::ceiling::journal::{JournalStatus, OverrideJournal};
use crate::ceiling::state::judge;

/// The bytes the test journal says it wrote under `romOverride00`.
const OURS: &str = "01000000000a10000004400d0300";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-engine-offline-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

fn adapter(subkey: &str, matching: &str, values: &[(&str, &str)]) -> ClassKeyAdapter {
    ClassKeyAdapter {
        subkey: subkey.into(),
        matching_device_id: matching.into(),
        driver_desc: format!("Adapter {subkey}"),
        override_values: values
            .iter()
            .map(|(name, hex)| BinaryValue { name: (*name).into(), data: bytes(hex) })
            .collect(),
    }
}

const NVIDIA_2757: &str = r"pci\ven_10de&dev_2757&subsys_12345678";
const OTHER_MODEL: &str = r"pci\ven_10de&dev_2860&subsys_12345678";
const INTEL: &str = r"pci\ven_8086&dev_a788";

/// The journal of a ceiling on `gpu`, a GPU of the model 10de:2757, written
/// in the run of Windows 7.
fn journal(gpu: &str) -> OverrideJournal {
    let mut journal = ceiling_journal(gpu);
    journal.identity.pci = Some(PciIds {
        vendor_id: 0x10DE,
        device_id: 0x2757,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    });
    journal
}

/// A registry in memory.
struct Fake {
    adapters: RefCell<Vec<ClassKeyAdapter>>,
    session: Option<u64>,
    /// A deletion of this value name fails.
    fails: Option<&'static str>,
    /// Every deletion asked for, as `subkey/name`.
    asked: RefCell<Vec<String>>,
    /// When set: every deletion first checks that a file of saved values
    /// is in this folder and holds the value.
    backup_in: Option<PathBuf>,
}

impl Fake {
    fn new(adapters: Vec<ClassKeyAdapter>, session: Option<u64>) -> Self {
        Self {
            adapters: RefCell::new(adapters),
            session,
            fails: None,
            asked: RefCell::new(Vec::new()),
            backup_in: None,
        }
    }

    fn names(&self, subkey: &str) -> Vec<String> {
        let adapters = self.adapters.borrow();
        let found = adapters.iter().find(|a| a.subkey == subkey).unwrap();
        found.override_values.iter().map(|v| v.name.clone()).collect()
    }
}

impl OfflineRegistry for Fake {
    fn adapters(&self) -> Result<Vec<ClassKeyAdapter>, DeviceError> {
        Ok(self.adapters.borrow().clone())
    }

    fn delete_value(&self, subkey: &str, name: &str) -> Result<(), DeviceError> {
        self.asked.borrow_mut().push(format!("{subkey}/{name}"));
        if let Some(dir) = &self.backup_in {
            let saved = fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .find(|n| n.starts_with(SAVED_OVERRIDES_PREFIX))
                .expect("the values were saved before the first deletion");
            let text = fs::read_to_string(dir.join(saved)).unwrap();
            let file: SavedOverrides = serde_json::from_str(&text).unwrap();
            let held = file.values.iter().any(|v| v.subkey == subkey && v.name == name);
            assert!(held, "{subkey}/{name} was saved before it was deleted: {text}");
        }
        if self.fails == Some(name) {
            return Err(DeviceError::Api { call: "RegDeleteValueW", code: 5 });
        }
        let mut adapters = self.adapters.borrow_mut();
        let found = adapters.iter_mut().find(|a| a.subkey == subkey).unwrap();
        found.override_values.retain(|v| v.name != name);
        Ok(())
    }

    fn boot_session(&self) -> Option<u64> {
        self.session
    }
}

fn status_of(dir: &std::path::Path, gpu: &str, now: Option<u64>) -> (OverrideJournal, OverrideStatus) {
    let read = journal::load(dir, &trust(), &gt_core::GpuId::new(gpu)).unwrap().unwrap();
    let judged = judge(&Ok(Some(read.clone())), &Ok(Vec::new()), now);
    (read, judged.status)
}

#[test]
fn the_values_of_a_journal_are_deleted_and_it_is_closed_in_the_run_of_the_write() {
    let dir = temp_dir("own");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    assert_eq!(report.deleted.len(), 1);
    assert_eq!(report.deleted[0].data_hex, OURS);
    assert!(fake.names("0000").is_empty());
    assert!(!report.restart_needed);
    let (read, status) = status_of(&dir, "g0", Some(7));
    assert!(matches!(read.status, JournalStatus::Closed { how: Closing::Removed, .. }));
    assert_eq!(read.owed, None);
    assert_eq!(status, OverrideStatus::None);
    let lines = report.lines();
    assert_eq!(
        lines[0],
        format!("Deleted romOverride00 = {OURS} in the driver key 0000 (Adapter 0000).")
    );
    assert!(lines[1].starts_with("Override journal override-g0.json (GPU g0): closed: "), "{lines:?}");
    assert_eq!(
        lines.last().unwrap(),
        "No restart of Windows is needed: the graphics driver has not loaded the values that were \
         deleted."
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn in_a_later_run_of_windows_the_removal_is_pending_and_a_restart_is_needed() {
    let dir = temp_dir("later");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(8));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete() && report.restart_needed);
    let (read, status) = status_of(&dir, "g0", Some(8));
    assert!(matches!(
        &read.status,
        JournalStatus::RemovalPending { removed_in_session: Some(8), removed_by, .. }
            if removed_by == OFFLINE_WHO
    ));
    assert_eq!(status, OverrideStatus::RemovalPending);
    assert_eq!(status_of(&dir, "g0", Some(9)).1, OverrideStatus::None, "after the next restart");
    // A run of Windows that cannot be told is never the run of the write.
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], None);
    assert!(remove_overrides_offline_with(&dir, &trust(), false, &fake).restart_needed);
    assert_eq!(
        report.lines().last().unwrap(),
        "Restart Windows: the graphics driver may still hold the values it loaded until it loads \
         again."
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_value_with_other_bytes_and_a_value_of_another_tool_are_left_alone() {
    let dir = temp_dir("other-bytes");
    let mut two = journal("g0");
    two.written.push(two.written[0].clone());
    two.written[1].name = "romOverride01".into();
    journal::save(&dir, &trust(), &two).unwrap();
    let values = [
        ("romOverride00", OURS),
        ("romOverride01", "ffffffffffffffffffffffffffff"),
        ("romOverride05", "0000000000000000000000000000"),
    ];
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    assert_eq!(fake.names("0000"), ["romOverride01", "romOverride05"]);
    let left: Vec<(&str, &str)> =
        report.left_alone.iter().map(|l| (l.value.name.as_str(), l.why.as_str())).collect();
    assert_eq!(
        left,
        [
            ("romOverride01", "GPUTuner wrote 01000000000a10000004400d0300 under this name, so somebody else changed it"),
            ("romOverride05", "GPUTuner did not write it"),
        ]
    );
    assert!(report.lines().iter().any(|line| line
        == "Left alone: romOverride05 = 0000000000000000000000000000 in the driver key 0000 \
            (Adapter 0000): GPUTuner did not write it."));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn two_adapters_of_the_same_model_both_lose_the_value_and_other_models_are_not_touched() {
    let dir = temp_dir("two");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let fake = Fake::new(
        vec![
            adapter("0000", INTEL, &[("romOverride00", OURS)]),
            adapter("0001", NVIDIA_2757, &[("romOverride00", OURS)]),
            adapter("0002", &NVIDIA_2757.to_ascii_uppercase(), &[("romOverride00", OURS)]),
            adapter("0003", OTHER_MODEL, &[("romOverride00", OURS)]),
        ],
        Some(7),
    );
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete());
    assert_eq!(*fake.asked.borrow(), ["0001/romOverride00", "0002/romOverride00"]);
    assert_eq!(fake.names("0000"), ["romOverride00"]);
    assert_eq!(fake.names("0003"), ["romOverride00"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn without_a_journal_nothing_is_deleted() {
    let dir = temp_dir("none");
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(7));
    // No folder at all, and a folder without a journal.
    for _ in 0..2 {
        let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
        assert!(report.is_complete() && report.deleted.is_empty());
        assert!(report.notes[0].starts_with("No open override journal is in "), "{:?}", report.notes);
        assert_eq!(
            report.lines().last().unwrap(),
            "No restart of Windows is needed, because nothing was deleted."
        );
        crate::tuning::store::ensure_dir(&dir, &trust()).unwrap();
    }
    // A closed journal names nothing that is meant to be in the key.
    let mut closed = journal("g0");
    closed.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::Removed, detail: "d".into() };
    journal::save(&dir, &trust(), &closed).unwrap();
    assert!(remove_overrides_offline_with(&dir, &trust(), false, &fake).deleted.is_empty());
    assert!(fake.asked.borrow().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_journal_that_cannot_be_read_is_reported_and_nothing_is_deleted_for_it() {
    let dir = temp_dir("unreadable");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let path = dir.join("override-g0.json");
    fs::write(&path, b"{ not json").unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(fake.asked.borrow().is_empty());
    assert_eq!(report.journals.len(), 1);
    assert!(report.journals[0].what.starts_with("it cannot be read ("), "{:?}", report.journals);
    assert!(report.journals[0].what.ends_with("so nothing was deleted for it"));
    assert_eq!(fs::read(&path).unwrap(), b"{ not json", "never rewritten");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_data_folder_that_cannot_be_used_is_refused() {
    let dir = temp_dir("not-a-folder");
    fs::write(&dir, b"a file where the folder should be").unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(7));
    for all in [false, true] {
        let report = remove_overrides_offline_with(&dir, &trust(), all, &fake);
        assert!(report.refused.is_some(), "{:?}", report.lines());
        assert!(report.lines()[0].starts_with("Nothing was deleted: the data folder "));
    }
    assert!(fake.asked.borrow().is_empty());
    let _ = fs::remove_file(&dir);
}

#[test]
fn a_deletion_that_fails_part_way_leaves_the_journal_open_with_the_deletion_owed() {
    let dir = temp_dir("part-way");
    let mut two = journal("g0");
    two.written.push(two.written[0].clone());
    two.written[1].name = "romOverride01".into();
    journal::save(&dir, &trust(), &two).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", OURS)];
    let mut fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(8));
    fake.fails = Some("romOverride01");
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(!report.is_complete());
    assert_eq!(report.deleted.len(), 1);
    assert_eq!(report.failed.len(), 1);
    assert!(report.restart_needed, "the value deleted in a later run may be held by the driver");
    assert!(report.failed[0].why.starts_with("the deletion failed ("), "{:?}", report.failed);
    let (read, _) = status_of(&dir, "g0", Some(8));
    assert!(read.is_written(), "the journal stays open");
    let owed = read.owed.expect("the deletion is owed, for the service's next start");
    assert_eq!(owed.how, Closing::Removed);
    assert!(report.journals[0].what.starts_with("not every value of it could be deleted"));
    // A deleted value is only counted as deleted once it is read back gone.
    assert!(report.lines().iter().any(|l| l.starts_with("Not deleted: romOverride01 = ")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn all_saves_every_value_first_then_deletes_them_all_and_settles_the_journal() {
    let dir = temp_dir("all");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let adapters = vec![
        adapter("0000", INTEL, &[("romOverride00", OURS)]),
        adapter("0001", NVIDIA_2757, &[("romOverride00", OURS), ("romOverride03", "aa")]),
        adapter("0002", OTHER_MODEL, &[("romOverride00", "bb")]),
    ];
    let mut fake = Fake::new(adapters, Some(7));
    fake.backup_in = Some(dir.clone());
    let report = remove_overrides_offline_with(&dir, &trust(), true, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(
        *fake.asked.borrow(),
        ["0001/romOverride00", "0001/romOverride03", "0002/romOverride00"]
    );
    assert_eq!(fake.names("0000"), ["romOverride00"], "not an NVIDIA adapter");
    let backup = report.backup.clone().unwrap();
    let saved: SavedOverrides =
        serde_json::from_str(&fs::read_to_string(&backup).unwrap()).unwrap();
    let names: Vec<(&str, &str, &str)> = saved
        .values
        .iter()
        .map(|v| (v.subkey.as_str(), v.name.as_str(), v.data_hex.as_str()))
        .collect();
    assert_eq!(
        names,
        [("0001", "romOverride00", OURS), ("0001", "romOverride03", "aa"), ("0002", "romOverride00", "bb")]
    );
    assert_eq!(saved.values[0].matching_device_id, NVIDIA_2757);
    // The own journal is closed in the run of its write; another tool's
    // values may have been loaded, so a restart is needed all the same.
    let (read, _) = status_of(&dir, "g0", Some(7));
    assert!(matches!(read.status, JournalStatus::Closed { how: Closing::Removed, .. }));
    assert!(report.restart_needed);
    assert_eq!(
        report.lines()[0],
        format!("Every override value found was saved first to {}.", backup.display())
    );
    // A second run finds nothing, and saves no empty file.
    let again = remove_overrides_offline_with(&dir, &trust(), true, &fake);
    assert!(again.backup.is_none() && again.deleted.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn all_deletes_nothing_when_the_values_cannot_be_saved() {
    let dir = temp_dir("all-unsaved");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    // More values than a file of the data folder may hold.
    let many: Vec<(String, String)> =
        (0..40_000).map(|i| (format!("romOverride{i:x}"), OURS.to_owned())).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(n, h)| (n.as_str(), h.as_str())).collect();
    let fake = Fake::new(vec![adapter("0001", NVIDIA_2757, &many)], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), true, &fake);
    assert!(fake.asked.borrow().is_empty(), "nothing was deleted");
    let refused = report.refused.as_deref().unwrap();
    assert!(refused.starts_with("the values could not be saved to "), "{refused}");
    assert!(report.backup.is_none());
    let (read, _) = status_of(&dir, "g0", Some(7));
    assert_eq!(read.owed, None, "the journal was not touched");
    assert!(read.is_written());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn in_safe_mode_the_journal_is_closed_as_removed_in_safe_mode() {
    let dir = temp_dir("safe-mode");
    journal::save(&dir, &trust(), &journal("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(9));
    let report = remove_overrides_in_safe_mode(&dir, &trust(), &fake);
    assert!(report.is_complete());
    assert_eq!(report.mode, OfflineMode::SafeMode);
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    let (read, status) = status_of(&dir, "g0", Some(9));
    assert!(matches!(read.status, JournalStatus::Closed { how: Closing::RemovedInSafeMode, .. }));
    assert_eq!(read.deleted_after_load, None);
    // The status shows until the next apply, in this run and the next.
    assert_eq!(status, OverrideStatus::RemovedInSafeMode);
    assert_eq!(status_of(&dir, "g0", Some(10)).1, OverrideStatus::RemovedInSafeMode);
    assert_eq!(
        report.lines().last().unwrap(),
        "Start Windows normally: the graphics driver is not loaded in Safe Mode, and when it next \
         loads it no longer finds the values that were deleted."
    );
    assert!(report.journals[0].what == "closed as removed in Safe Mode");
    let _ = fs::remove_dir_all(&dir);
}

/// What the closing at a start of the service said of the partly removed
/// override of [`partly`].
const FOUND: &str = "the values GPUTuner wrote are no longer all in the GPU's driver key as it \
                     wrote them: romOverride00 is still as GPUTuner wrote it; romOverride01 is \
                     gone (found by the service, at start)";

/// Bytes somebody else wrote under `romOverride01`.
const THEIRS: &str = "ffffffffffffffffffffffffffff";

/// The journal of two ceilings on `gpu` (`romOverride00` and
/// `romOverride01`, both [`OURS`]) written in the run of Windows 7 and
/// closed at a later start as `removed_externally`.
fn partly(gpu: &str) -> OverrideJournal {
    let mut two = journal(gpu);
    two.written.push(two.written[0].clone());
    two.written[1].name = "romOverride01".into();
    two.status = JournalStatus::Closed {
        closed_at_unix_s: 1_000,
        how: Closing::RemovedExternally,
        detail: FOUND.into(),
    };
    two
}

fn detail_of(journal: &OverrideJournal) -> &str {
    match &journal.status {
        JournalStatus::Closed { detail, .. } => detail,
        other => panic!("not closed: {other:?}"),
    }
}

/// What the key holds afterwards, as `judge` reads it with the fake's
/// adapter `0000`.
fn key_of(fake: &Fake) -> Vec<gt_core::OverrideValue> {
    let adapters = fake.adapters.borrow();
    adapters[0]
        .override_values
        .iter()
        .map(|v| gt_core::OverrideValue { name: v.name.clone(), data_hex: hex(&v.data), record: None })
        .collect()
}

#[test]
fn a_partly_removed_override_one_value_gone_loses_the_one_still_as_written() {
    // The run of the write: the driver never loaded it, nothing is held.
    let dir = temp_dir("partly-gone-same");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    assert!(fake.names("0000").is_empty());
    assert!(report.left_alone.is_empty(), "{:?}", report.left_alone);
    assert!(!report.restart_needed);
    let (read, status) = status_of(&dir, "g0", Some(7));
    assert!(read.closed_removed_externally(), "the closing stays what it is: {:?}", read.status);
    assert_eq!((read.owed.clone(), read.deleted_after_load), (None, None));
    assert_eq!(
        detail_of(&read),
        format!(
            "{FOUND}; then {OFFLINE_WHO} removed the override: deleted romOverride00, what was \
             still as GPUTuner wrote it"
        )
    );
    assert_eq!(status, OverrideStatus::None);
    let line = report.lines().into_iter().find(|l| l.starts_with("Override journal ")).unwrap();
    assert_eq!(
        line,
        "Override journal override-g0.json (GPU g0): the override had been partly removed by \
         somebody else before, so its journal was closed as removed externally; still GPUTuner's \
         own, because they were byte for byte as it wrote them, and deleted now: romOverride00; \
         gone already: romOverride01; it stays closed as removed externally, and now records what \
         was deleted."
    );
    let _ = fs::remove_dir_all(&dir);

    // A later run: the driver may hold what was deleted, as after the
    // service's `remove_override` in that state.
    let dir = temp_dir("partly-gone-later");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(8));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete() && report.restart_needed);
    let (read, status) = status_of(&dir, "g0", Some(8));
    assert!(read.closed_removed_externally());
    assert_eq!(read.deleted_after_load.and_then(|d| d.in_session), Some(8));
    assert_eq!(status, OverrideStatus::RemovalPending);
    assert_eq!(status_of(&dir, "g0", Some(9)).1, OverrideStatus::None, "after the next restart");
    assert!(report.journals[0].what.ends_with(
        "now records what was deleted, and that the graphics driver may hold the deleted values \
         until it loads again"
    ));
    assert_eq!(
        report.lines().last().unwrap(),
        "Restart Windows: the graphics driver may still hold the values it loaded until it loads \
         again."
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_partly_removed_override_one_value_changed_is_left_alone_and_named() {
    let dir = temp_dir("partly-changed");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(8));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    assert_eq!(fake.names("0000"), ["romOverride01"], "theirs stays");
    let left: Vec<(&str, &str)> =
        report.left_alone.iter().map(|l| (l.value.name.as_str(), l.why.as_str())).collect();
    assert_eq!(
        left,
        [("romOverride01", "GPUTuner wrote 01000000000a10000004400d0300 under this name, so somebody else changed it")]
    );
    let (read, _) = status_of(&dir, "g0", Some(8));
    assert!(read.closed_removed_externally());
    assert!(
        detail_of(&read).ends_with(
            "deleted romOverride00, what was still as GPUTuner wrote it; left alone, because \
             somebody else changed them: romOverride01"
        ),
        "{}",
        detail_of(&read)
    );
    // Theirs is not this app's: nothing of it is the app's own now.
    let judged = judge(&Ok(Some(read.clone())), &Ok(key_of(&fake)), Some(8));
    assert_eq!(judged.status, OverrideStatus::RemovalPending);
    assert!(!read.own_left_in(&key_of(&fake)));
    assert!(report.journals[0].what.contains(
        "; left alone, because somebody else changed them since GPUTuner wrote them: romOverride01"
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_partly_removed_override_whose_deletion_fails_keeps_it_owed_and_closed_as_it_was() {
    let dir = temp_dir("partly-fails");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let mut fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(8));
    fake.fails = Some("romOverride00");
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(!report.is_complete());
    assert_eq!(fake.names("0000"), ["romOverride00", "romOverride01"]);
    assert!(!report.restart_needed, "nothing was deleted");
    let (read, status) = status_of(&dir, "g0", Some(8));
    assert!(read.closed_removed_externally());
    assert_eq!(detail_of(&read), FOUND, "the record of the closing is not changed yet");
    let owed = read.owed.clone().expect("the deletion is owed, for the service's next start");
    assert_eq!(owed.how, Closing::RemovedExternally);
    assert_eq!(
        owed.reason,
        format!(
            "{OFFLINE_WHO} removed the override after somebody else had removed or changed part \
             of it: {FOUND}"
        )
    );
    assert_eq!(status, OverrideStatus::None, "with the key unread");
    let judged = judge(&Ok(Some(read)), &Ok(key_of(&fake)), Some(8));
    assert_eq!(judged.status, OverrideStatus::RemovedExternally, "its value is still its own");
    assert!(report.journals[0].what.starts_with("the override had been partly removed"));
    assert!(report.journals[0].what.contains("stays closed as removed externally and records"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_partly_removed_override_with_nothing_left_is_left_as_it_is_and_not_reported() {
    let dir = temp_dir("partly-nothing");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let path = dir.join("override-g0.json");
    let before = fs::read(&path).unwrap();
    // Nothing of it in the key; then only a value somebody else changed.
    for values in [vec![("romOverride05", "00")], vec![("romOverride00", THEIRS)]] {
        let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(8));
        for safe_mode in [false, true] {
            let report = match safe_mode {
                false => remove_overrides_offline_with(&dir, &trust(), false, &fake),
                true => remove_overrides_in_safe_mode(&dir, &trust(), &fake),
            };
            assert!(report.is_complete(), "{:?}", report.lines());
            assert!(fake.asked.borrow().is_empty());
            assert!(report.journals.is_empty() && report.left_alone.is_empty(), "{report:?}");
            assert!(report.notes[0].starts_with("No open override journal is in "));
            assert_eq!(report.notes.len(), 1);
            assert_eq!(
                report.lines().last().unwrap(),
                "No restart of Windows is needed, because nothing was deleted."
            );
            assert_eq!(fs::read(&path).unwrap(), before, "the journal is left exactly as it is");
        }
    }
    // Beside an open journal of another GPU model: only that one's words.
    let mut other = journal("g1");
    other.identity.pci.as_mut().unwrap().device_id = 0x2860;
    journal::save(&dir, &trust(), &other).unwrap();
    let adapters = vec![
        adapter("0000", NVIDIA_2757, &[("romOverride00", THEIRS)]),
        adapter("0001", OTHER_MODEL, &[("romOverride00", OURS)]),
    ];
    let fake = Fake::new(adapters, Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert_eq!(*fake.asked.borrow(), ["0001/romOverride00"]);
    assert_eq!(report.journals.len(), 1);
    assert_eq!(report.journals[0].file, "override-g1.json");
    assert!(report.left_alone.is_empty(), "the adapter of g0 was not looked at: {report:?}");
    assert_eq!(fs::read(&path).unwrap(), before);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn in_safe_mode_a_partly_removed_override_loses_its_own_values_and_stays_removed_externally() {
    // One gone and one as written, in a run of Windows after the write.
    let dir = temp_dir("partly-safe-gone");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(9));
    let report = remove_overrides_in_safe_mode(&dir, &trust(), &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    let (read, status) = status_of(&dir, "g0", Some(9));
    assert!(read.closed_removed_externally(), "not removed_in_safe_mode: {:?}", read.status);
    assert_eq!(read.deleted_after_load, None, "the driver is not loaded in Safe Mode");
    assert_eq!(
        detail_of(&read),
        format!(
            "{FOUND}; then {SAFE_MODE_WHO} removed the override: deleted romOverride00, what was \
             still as GPUTuner wrote it"
        )
    );
    assert_eq!(status, OverrideStatus::None);
    assert_eq!(status_of(&dir, "g0", Some(10)).1, OverrideStatus::None);
    assert_eq!(
        report.lines().last().unwrap(),
        "Start Windows normally: the graphics driver is not loaded in Safe Mode, and when it next \
         loads it no longer finds the values that were deleted."
    );
    let _ = fs::remove_dir_all(&dir);

    // One changed and one as written.
    let dir = temp_dir("partly-safe-changed");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(9));
    let report = remove_overrides_in_safe_mode(&dir, &trust(), &fake);
    assert!(report.is_complete());
    assert_eq!(fake.names("0000"), ["romOverride01"]);
    assert_eq!(report.left_alone.len(), 1);
    let (read, _) = status_of(&dir, "g0", Some(9));
    assert!(read.closed_removed_externally());
    assert!(detail_of(&read).ends_with("; left alone, because somebody else changed them: romOverride01"));
    let _ = fs::remove_dir_all(&dir);

    // A deletion that fails: owed, for the service's next normal start.
    let dir = temp_dir("partly-safe-fails");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let mut fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(9));
    fake.fails = Some("romOverride00");
    let report = remove_overrides_in_safe_mode(&dir, &trust(), &fake);
    assert!(!report.is_complete());
    let (read, _) = status_of(&dir, "g0", Some(9));
    assert!(read.closed_removed_externally());
    let owed = read.owed.expect("owed");
    assert_eq!(owed.how, Closing::RemovedExternally, "not removed_in_safe_mode");
    assert!(owed.reason.starts_with(SAFE_MODE_WHO), "{}", owed.reason);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn all_settles_a_partly_removed_override_and_does_not_leave_it_naming_values() {
    let dir = temp_dir("partly-all");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let mut fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(7));
    fake.backup_in = Some(dir.clone());
    let report = remove_overrides_offline_with(&dir, &trust(), true, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert!(fake.names("0000").is_empty(), "everything goes with --all");
    let (read, status) = status_of(&dir, "g0", Some(7));
    assert!(read.closed_removed_externally());
    assert_eq!(read.owed, None);
    assert!(!read.own_left_in(&key_of(&fake)));
    assert_eq!(
        detail_of(&read),
        format!(
            "{FOUND}; then {OFFLINE_WHO} removed the override: deleted romOverride00, what was \
             still as GPUTuner wrote it"
        )
    );
    assert_eq!(status, OverrideStatus::None);
    assert!(report.journals[0].what.contains(
        "; changed by somebody else, and deleted as well because of --all: romOverride01"
    ));
    // Another tool's value may have been loaded: a restart all the same.
    assert!(report.restart_needed);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_removal_after_a_failed_reload_leaves_a_partly_removed_override_alone() {
    let dir = temp_dir("partly-reload-failed");
    journal::save(&dir, &trust(), &partly("g0")).unwrap();
    let before = fs::read(dir.join("override-g0.json")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(8));
    let report = remove_after_failed_reload(&dir, &trust(), &fake, &gt_core::GpuId::new("g0"));
    assert!(fake.asked.borrow().is_empty(), "{:?}", report.lines());
    assert_eq!(fs::read(dir.join("override-g0.json")).unwrap(), before);
    let _ = fs::remove_dir_all(&dir);
}

/// The journal of [`partly`], still open: nobody has found yet that part of
/// it is gone.
fn two_open(gpu: &str) -> OverrideJournal {
    let mut two = partly(gpu);
    two.status = journal(gpu).status;
    assert!(two.is_written());
    two
}

/// What a removal by `who` finds of [`two_open`] with `romOverride01` as
/// `second` says it is.
fn found_now(second: &str, who: &str) -> String {
    format!(
        "the values GPUTuner wrote are no longer all in the GPU's driver key as it wrote them: \
         romOverride00 is still as GPUTuner wrote it; romOverride01 {second} (found by {who})"
    )
}

/// An open journal one of whose two values somebody else deleted: the
/// offline removal is the first to find it, and does what `remove_override`
/// does then. Until 2026-12-02 it was closed as `removed`, or left removal
/// pending, with no word of what somebody else had done.
#[test]
fn an_open_override_found_partly_gone_is_closed_as_removed_externally() {
    let dir = temp_dir("found-gone");
    journal::save(&dir, &trust(), &two_open("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(8));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    assert!(fake.names("0000").is_empty());
    let (read, status) = status_of(&dir, "g0", Some(8));
    assert!(read.closed_removed_externally(), "{:?}", read.status);
    assert_eq!(read.owed, None);
    assert_eq!(
        detail_of(&read),
        format!(
            "{}; then {OFFLINE_WHO} removed the override: deleted romOverride00, what was still \
             as GPUTuner wrote it",
            found_now("is gone", OFFLINE_WHO)
        )
    );
    // A later run than the write: the driver may hold what was deleted.
    assert_eq!(read.deleted_after_load.and_then(|d| d.in_session), Some(8));
    assert_eq!(status, OverrideStatus::RemovalPending);
    assert_eq!(status_of(&dir, "g0", Some(9)).1, OverrideStatus::None, "after the next restart");
    assert!(report.restart_needed);
    assert_eq!(
        report.journals[0].what,
        "somebody else had removed or changed part of the override before this removal; still \
         GPUTuner's own, because they were byte for byte as it wrote them, and deleted now: \
         romOverride00; gone already: romOverride01; its journal is closed as removed externally, \
         and records what was found and what was deleted, and that the graphics driver may hold \
         the deleted values until it loads again"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// One of the two values holds somebody else's bytes: it is left alone,
/// and the journal says so, where `removed` would have said the override
/// is gone while a value is still under one of its names.
#[test]
fn an_open_override_found_partly_changed_names_what_was_left_alone() {
    let dir = temp_dir("found-changed");
    journal::save(&dir, &trust(), &two_open("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(fake.names("0000"), ["romOverride01"], "theirs stays");
    assert_eq!(report.left_alone.len(), 1);
    let (read, _) = status_of(&dir, "g0", Some(7));
    assert!(read.closed_removed_externally(), "{:?}", read.status);
    assert_eq!(
        detail_of(&read),
        format!(
            "{}; then {OFFLINE_WHO} removed the override: deleted romOverride00, what was still \
             as GPUTuner wrote it; left alone, because somebody else changed them: romOverride01",
            found_now(&format!("holds other bytes ({THEIRS})"), OFFLINE_WHO)
        )
    );
    // The run of the write: the driver never loaded any of it.
    assert_eq!(read.deleted_after_load, None);
    assert!(!report.restart_needed);
    assert!(!read.own_left_in(&key_of(&fake)));
    assert!(report.journals[0].what.contains(
        "; left alone, because somebody else changed them since GPUTuner wrote them: romOverride01"
    ));
    let _ = fs::remove_dir_all(&dir);
}

/// Every value of an open journal is gone (deleted by hand in the registry
/// editor, as Help says can be done): nothing is deleted, and the journal
/// is closed with what was found, as the service closes it at a start. In
/// a later run of Windows the driver may still hold what was deleted.
#[test]
fn an_open_override_found_wholly_gone_is_closed_with_what_was_found_and_nothing_is_deleted() {
    for (session, restart) in [(7, false), (8, true)] {
        let dir = temp_dir(&format!("found-all-gone-{session}"));
        journal::save(&dir, &trust(), &journal("g0")).unwrap();
        let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[])], Some(session));
        let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
        assert!(report.is_complete(), "{:?}", report.lines());
        assert!(fake.asked.borrow().is_empty());
        let (read, status) = status_of(&dir, "g0", Some(session));
        assert!(read.closed_removed_externally(), "{:?}", read.status);
        assert_eq!((read.owed.clone(), read.deleted_after_load), (None, None));
        assert_eq!(
            detail_of(&read),
            format!(
                "the values GPUTuner wrote are no longer all in the GPU's driver key as it wrote \
                 them: romOverride00 is gone (found by {OFFLINE_WHO})"
            )
        );
        assert_eq!(status, OverrideStatus::None);
        assert_eq!(report.restart_needed, restart);
        assert_eq!(
            report.journals[0].what,
            "somebody else had removed or changed part of the override before this removal; \
             nothing of it was still as GPUTuner wrote it, so nothing was deleted for it; gone \
             already: romOverride00; its journal is closed as removed externally, and records what \
             was found and what was deleted"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

/// In Safe Mode the same holds: `removed_in_safe_mode` is for an override
/// that was whole.
#[test]
fn in_safe_mode_an_open_override_found_partly_gone_is_closed_as_removed_externally() {
    let dir = temp_dir("found-safe");
    journal::save(&dir, &trust(), &two_open("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(9));
    let report = remove_overrides_in_safe_mode(&dir, &trust(), &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    assert_eq!(fake.names("0000"), ["romOverride01"]);
    let (read, _) = status_of(&dir, "g0", Some(9));
    assert!(read.closed_removed_externally(), "not removed_in_safe_mode: {:?}", read.status);
    assert_eq!(read.deleted_after_load, None, "the driver is not loaded in Safe Mode");
    assert!(detail_of(&read).starts_with(&found_now(
        &format!("holds other bytes ({THEIRS})"),
        SAFE_MODE_WHO
    )));
    assert!(detail_of(&read).contains(&format!("; then {SAFE_MODE_WHO} removed the override: ")));
    assert!(!report.restart_needed);
    let _ = fs::remove_dir_all(&dir);
}

/// A deletion that fails leaves the journal open, with the deletion owed
/// and the closing it is to get, so that the service's next start finishes
/// it the same way.
#[test]
fn an_open_override_found_partly_gone_whose_deletion_fails_stays_open_and_owes_that_closing() {
    let dir = temp_dir("found-fails");
    journal::save(&dir, &trust(), &two_open("g0")).unwrap();
    let mut fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(8));
    fake.fails = Some("romOverride00");
    let report = remove_overrides_offline_with(&dir, &trust(), false, &fake);
    assert!(!report.is_complete());
    let (read, _) = status_of(&dir, "g0", Some(8));
    assert!(read.is_written(), "the journal stays open");
    let owed = read.owed.expect("the deletion is owed, for the service's next start");
    assert_eq!(owed.how, Closing::RemovedExternally);
    assert_eq!(
        owed.reason,
        format!(
            "{OFFLINE_WHO} removed the override after somebody else had removed or changed part \
             of it: {}",
            found_now("is gone", OFFLINE_WHO)
        )
    );
    assert!(report.journals[0].what.contains("so it stays open and records"), "{report:?}");
    let _ = fs::remove_dir_all(&dir);
}

/// With `--all` the changed value goes too, and the journal still says
/// what was found.
#[test]
fn all_closes_an_open_override_found_partly_changed_as_removed_externally() {
    let dir = temp_dir("found-all");
    journal::save(&dir, &trust(), &two_open("g0")).unwrap();
    let values = [("romOverride00", OURS), ("romOverride01", THEIRS)];
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &values)], Some(7));
    let report = remove_overrides_offline_with(&dir, &trust(), true, &fake);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert!(fake.names("0000").is_empty());
    let (read, _) = status_of(&dir, "g0", Some(7));
    assert!(read.closed_removed_externally(), "{:?}", read.status);
    assert!(detail_of(&read).starts_with(&found_now(
        &format!("holds other bytes ({THEIRS})"),
        OFFLINE_WHO
    )));
    assert!(report.journals[0].what.contains(
        "; changed by somebody else, and deleted as well because of --all: romOverride01"
    ));
    let _ = fs::remove_dir_all(&dir);
}

/// The removal after a reload that failed is of an override this app has
/// just had in the key: it closes as before.
#[test]
fn the_removal_after_a_failed_reload_closes_an_open_override_as_reload_failed_whatever_is_gone() {
    let dir = temp_dir("found-reload-failed");
    journal::save(&dir, &trust(), &two_open("g0")).unwrap();
    let fake = Fake::new(vec![adapter("0000", NVIDIA_2757, &[("romOverride00", OURS)])], Some(8));
    let report = remove_after_failed_reload(&dir, &trust(), &fake, &gt_core::GpuId::new("g0"));
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(*fake.asked.borrow(), ["0000/romOverride00"]);
    let (read, _) = status_of(&dir, "g0", Some(8));
    assert!(matches!(read.status, JournalStatus::Closed { how: Closing::ReloadFailed, .. }));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn matching_device_ids_are_read_in_any_case_and_only_from_pci() {
    assert_eq!(matching_ids(r"pci\ven_10de&dev_2757&subsys_12345678"), Some((0x10DE, 0x2757)));
    assert_eq!(matching_ids(r"PCI\VEN_10DE&DEV_2757"), Some((0x10DE, 0x2757)));
    assert_eq!(matching_ids(r"pci\ven_10de"), None);
    assert_eq!(matching_ids(r"usb\ven_10de&dev_2757"), None);
    assert_eq!(matching_ids("ven_10de&dev_2757"), None);
    assert_eq!(matching_ids(r"pci\ven_10de&dev_27"), None);
}

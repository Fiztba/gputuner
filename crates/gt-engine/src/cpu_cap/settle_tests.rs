//! [`settle_left_behind`], what `service uninstall` does with the cap's
//! journal: the code a start of the service runs, against the fake power
//! plan and journals in fresh folders under the temp directory. No real
//! power plan is read or written.

use std::path::{Path, PathBuf};

use gt_core::cpu_cap::CpuCapIncidentKind;
use gt_platform::secure_dir::Trust;

use super::*;
use crate::testing::{FakePlanWrite, FakePowerPlan, BALANCED};
use crate::tuning::store::Phase;

/// A fresh folder under the temp directory, removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "gt-engine-settle-{}-{name}-{}",
            std::process::id(),
            gt_platform::secure_dir::random_suffix()
        ));
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

/// A cap of 3000 MHz in every class of "Balanced", where there was none,
/// written by another process of the service.
fn left_behind() -> CapEntry {
    CapEntry {
        plan: BALANCED.into(),
        before_mhz: [0, 0, 0],
        applied_mhz: 3_000,
        asked_mhz: Some([Some(3_000); 3]),
        written_mhz: Some([3_000; 3]),
        phase: Phase::Applied,
        applied_at_unix_s: 1_764_050_000,
        boot_session: Some(7),
        who: "S-1-5-21-1-2-3-1001".into(),
        // Even: a process token is always odd, so no process has it.
        process: 2,
        earlier_mhz: Vec::new(),
    }
}

fn with_entry(dir: &Path, entry: CapEntry) {
    let file = CapFile { entry: Some(entry), ..CapFile::default() };
    journal::save(dir, &trust(), &file).unwrap();
}

fn read(dir: &Path) -> CapFile {
    journal::load(dir, &trust()).unwrap()
}

#[test]
fn no_folder_no_journal_and_no_entry_settle_nothing_and_say_nothing() {
    let plan = FakePowerPlan::laptop();
    let folder = Folder::new("none");
    // No folder: nothing is created.
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    assert_eq!(settled, Settled { lines: Vec::new(), failure: None });
    assert!(!folder.0.exists());
    // A folder without the journal, and a journal without an entry.
    gt_platform::secure_dir::create_protected_dir(&folder.0, &trust(), gt_platform::secure_dir::Kind::Data)
        .unwrap();
    assert_eq!(settle_left_behind(&folder.0, &trust(), &plan), Settled { lines: Vec::new(), failure: None });
    journal::save(&folder.0, &trust(), &CapFile::default()).unwrap();
    assert_eq!(settle_left_behind(&folder.0, &trust(), &plan), Settled { lines: Vec::new(), failure: None });
    assert!(plan.writes().is_empty());
}

#[test]
fn an_entry_left_behind_is_put_back_and_closed() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let folder = Folder::new("putback");
    with_entry(&folder.0, left_behind());
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    assert!(settled.complete(), "{settled:?}");
    assert_eq!(plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(
        settled.lines,
        [format!(
            "cap: a run of the service left a cap behind (written for S-1-5-21-1-2-3-1001), and it \
             was put back by uninstall: the cap of 3000 MHz was put back in the power plan \
             {BALANCED}: 3000 MHz -> no cap"
        )]
    );
    let file = read(&folder.0);
    assert_eq!(file.entry, None);
    let incident = file.incident.unwrap();
    assert_eq!(incident.kind, CpuCapIncidentKind::PutBackAtStart);
    assert!(incident.detail.contains("put back by uninstall"), "{}", incident.detail);
}

#[test]
fn a_cap_somebody_else_replaced_is_left_and_the_entry_closed() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [2_600; 3]);
    let folder = Folder::new("theirs");
    with_entry(&folder.0, left_behind());
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    assert!(settled.complete());
    assert!(plan.writes().is_empty());
    assert_eq!(plan.caps(BALANCED), Some([2_600; 3]));
    assert_eq!(settled.lines.len(), 1);
    assert!(settled.lines[0].contains("and by uninstall the cap of 3000 MHz is no longer in the power plan"));
    assert_eq!(read(&folder.0).entry, None);
}

#[test]
fn a_put_back_windows_refuses_keeps_the_entry_for_the_services_next_start() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    plan.script_writes(vec![FakePlanWrite::Refused("Access is denied.".into())]);
    let folder = Folder::new("refused");
    with_entry(&folder.0, left_behind());
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    assert_eq!(settled.failure, Some(SettleFailure::NotPutBack { plan: BALANCED.to_owned() }));
    assert_eq!(settled.lines.len(), 1);
    let line = &settled.lines[0];
    assert!(line.contains("could not be put back by uninstall: Windows refused"), "{line}");
    // Nothing is promised of what comes next: whether a service is left
    // to try again is the caller's to say.
    assert!(!line.contains("service tries again") && !line.contains("next start"), "{line}");
    let file = read(&folder.0);
    assert_eq!(file.entry, Some(left_behind()));
    assert_eq!(file.incident.unwrap().kind, CpuCapIncidentKind::PutBackFailed);
}

/// Lets the local Users group change `path`, which makes a folder fail its
/// trust check and a file fail the file check.
fn let_users_write(path: &Path) {
    let done = std::process::Command::new("icacls")
        .arg(path)
        .args(["/grant", "*S-1-5-32-545:M"])
        .output()
        .unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}

#[test]
fn a_journal_that_is_not_valid_is_set_aside_and_the_next_settling_finds_none() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let folder = Folder::new("unreadable");
    with_entry(&folder.0, left_behind());
    let path = folder.0.join(CPU_CAP_FILE);
    std::fs::write(&path, b"not json").unwrap();
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    match &settled.failure {
        Some(SettleFailure::SetAside { aside, why }) => {
            assert_eq!(aside, CPU_CAP_CORRUPT_FILE);
            assert!(why.starts_with("it is not valid"), "{why}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(settled.lines.len(), 1);
    assert!(settled.lines[0].starts_with(&format!("cap: the cap's journal {} cannot be used (it is not valid", path.display())));
    assert!(settled.lines[0].ends_with(
        "; it was set aside as cpu-cap-journal.json.corrupt, and what it recorded is not known"
    ));
    // Nothing was written to the plan; the file is beside, byte for byte.
    assert!(plan.writes().is_empty());
    assert!(!path.exists());
    assert_eq!(std::fs::read(folder.0.join(CPU_CAP_CORRUPT_FILE)).unwrap(), b"not json");
    // The next settling finds no journal and has nothing to do.
    assert_eq!(settle_left_behind(&folder.0, &trust(), &plan), Settled { lines: Vec::new(), failure: None });

    // A second unusable journal replaces the one set aside before.
    std::fs::write(&path, b"[]").unwrap();
    assert!(matches!(settle_left_behind(&folder.0, &trust(), &plan).failure, Some(SettleFailure::SetAside { .. })));
    assert_eq!(std::fs::read(folder.0.join(CPU_CAP_CORRUPT_FILE)).unwrap(), b"[]");
}

#[test]
fn a_journal_that_fails_the_file_check_is_set_aside_unread() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let folder = Folder::new("untrustedfile");
    with_entry(&folder.0, left_behind());
    let path = folder.0.join(CPU_CAP_FILE);
    let_users_write(&path);
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    match &settled.failure {
        Some(SettleFailure::SetAside { why, .. }) => assert!(why.contains("can be written by"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(plan.writes().is_empty());
    assert_eq!(plan.caps(BALANCED), Some([3_000; 3]));
    assert!(!path.exists() && folder.0.join(CPU_CAP_CORRUPT_FILE).exists());
}

#[test]
fn a_data_folder_that_fails_its_check_is_left_as_it_is_and_named() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let folder = Folder::new("untrusted");
    with_entry(&folder.0, left_behind());
    let_users_write(&folder.0);
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    match &settled.failure {
        Some(SettleFailure::Unreadable { why }) => assert!(why.contains("is not trusted"), "{why}"),
        other => panic!("{other:?}"),
    }
    let line = &settled.lines[0];
    assert!(line.starts_with("cap: the cap's journal cannot be used"), "{line}");
    assert!(!line.contains("next start"), "{line}");
    assert!(plan.writes().is_empty());
    assert_eq!(plan.caps(BALANCED), Some([3_000; 3]));
    // Nothing in it was renamed.
    assert!(folder.0.join(CPU_CAP_FILE).exists());
    assert!(!folder.0.join(CPU_CAP_CORRUPT_FILE).exists());
}

#[test]
fn a_put_back_that_worked_is_complete_when_the_journal_cannot_be_rewritten() {
    // The plan is put back and read back; then the journal cannot be
    // written (the folder stops passing its check during the write).
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let folder = Folder::new("norewrite");
    with_entry(&folder.0, left_behind());
    let dir = folder.0.clone();
    plan.before_each_write(move |_, _| let_users_write(&dir));
    let settled = settle_left_behind(&folder.0, &trust(), &plan);
    // Complete: nothing of this app's is in the plan any more, read back.
    assert!(settled.complete(), "{settled:?}");
    assert_eq!(plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(settled.lines.len(), 2, "{:?}", settled.lines);
    assert!(settled.lines[0].contains("was put back by uninstall"));
    assert!(settled.lines[1].starts_with("cap: the cap's journal could not be written after its entry was closed"));
}

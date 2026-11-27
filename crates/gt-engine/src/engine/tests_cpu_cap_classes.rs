//! The cap on a Windows that has the setting "maximum processor frequency"
//! for some efficiency classes only (Windows 10 is listed with classes 0
//! and 1): set, read back, a change by somebody else, the put-back at a
//! clear, at a stop and at a start, a journal an earlier build wrote, a
//! change of the active plan, the budget's standing cap; and a Windows with
//! no setting for class 0, where there is no cap. On a power plan in memory:
//! no real one is read or written.

use std::fs;

use gt_core::budget::ClampStatus;
use gt_core::cpu_cap::{CpuCapIncidentKind, CpuCapStatus, NO_CLASS_ZERO};

use super::tests::test_trust;
use super::tests_budget::{curve_file, on_mains, BudgetRig};
use super::tests_cpu_cap::{cap_engine, CapRig, WHO};
use crate::budget::BUDGET_ACCOUNT;
use crate::cpu_cap::journal::{self, CapFile};
use crate::cpu_cap::CpuCapError;
use crate::testing::{FakePowerPlan, BALANCED, HIGH_PERFORMANCE};
use crate::tuning::store::Phase;

/// Classes 0 and 1, as Windows 10 is listed.
const WITHOUT_TWO: [bool; 3] = [true, true, false];
/// Class 0 only.
const ONLY_ZERO: [bool; 3] = [true, false, false];

#[test]
fn without_class_two_the_cap_is_set_read_back_and_watched_on_the_two_classes() {
    let rig = CapRig::new("cap-classes-two", FakePowerPlan::laptop_with_classes(WITHOUT_TWO));
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.status, state.reason.as_deref()), (CpuCapStatus::None, None));
    assert_eq!((state.mains_mhz, state.absent_classes.clone()), (Some([0; 3]), vec![2]));

    let change = rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    assert_eq!(rig.plan.writes(), [(BALANCED.to_owned(), [3_000, 3_000, 0])]);
    assert!(rig.plan.absent_writes().is_empty(), "class 2 was never written");
    let state = &change.state;
    assert_eq!(state.status, CpuCapStatus::Applied);
    assert_eq!((state.mains_mhz, state.before_mhz), (Some([3_000, 3_000, 0]), Some([0; 3])));
    assert_eq!(state.absent_classes, vec![2]);
    let [line] = &change.lines[..] else { panic!("{:?}", change.lines) };
    assert!(line.contains("no setting for efficiency class 2"), "{line}");
    let entry = rig.journal().entry.unwrap();
    assert_eq!((entry.phase, entry.before_mhz), (Phase::Applied, [0; 3]));

    // The absent class reads as 0 where this app wrote 3000 MHz: that is
    // not somebody else's change.
    for _ in 0..3 {
        assert!(rig.engine.check_cpu_cap().is_empty());
    }
    assert_eq!(rig.engine.cpu_cap_state().status, CpuCapStatus::Applied);

    // A second, lower cap keeps the values from before.
    rig.engine.set_cpu_cap(2_500, WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([2_500, 2_500, 0]));

    // Cleared: both classes go back, the absent one is not touched.
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert_eq!(rig.journal().entry, None);
    assert!(rig.plan.absent_writes().is_empty());
    rig.finish();
}

#[test]
fn without_class_two_a_change_by_somebody_else_is_still_seen() {
    let rig = CapRig::new("cap-classes-theirs", FakePowerPlan::laptop_with_classes(WITHOUT_TWO));
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.set_caps(BALANCED, [3_000, 2_600, 0]);
    let lines = rig.engine.check_cpu_cap();
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.contains("dropped"), "{line}");
    // Theirs stays, the class that still held this app's cap goes back.
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 2_600, 0]));
    let incident = rig.engine.cpu_cap_state().last_incident.unwrap();
    assert_eq!(incident.kind, CpuCapIncidentKind::Dropped);
    assert!(incident.detail.contains("3000 MHz / 2600 MHz / absent"), "{}", incident.detail);
    assert!(rig.plan.absent_writes().is_empty());
    rig.finish();
}

#[test]
fn without_class_two_the_cap_follows_a_change_of_plan_and_is_put_back_at_a_stop() {
    let rig = CapRig::new("cap-classes-plan", FakePowerPlan::laptop_with_classes(WITHOUT_TWO));
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.set_active(HIGH_PERFORMANCE);
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert_eq!(rig.plan.caps(HIGH_PERFORMANCE), Some([3_000, 3_000, 0]));
    assert!(rig.engine.check_cpu_cap().is_empty(), "watched in the new plan, quietly");
    let lines = rig.engine.put_back_cpu_cap("for a stop of the service");
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.contains("was put back") && line.contains("for a stop"), "{line}");
    assert_eq!(rig.plan.caps(HIGH_PERFORMANCE), Some([0; 3]));
    assert!(rig.plan.absent_writes().is_empty());
    rig.finish();
}

#[test]
fn with_class_zero_only_the_cap_is_that_one_class() {
    let rig = CapRig::new("cap-classes-one", FakePowerPlan::laptop_with_classes(ONLY_ZERO));
    let change = rig.engine.set_cpu_cap(2_000, WHO).unwrap();
    assert_eq!(rig.plan.writes(), [(BALANCED.to_owned(), [2_000, 0, 0])]);
    assert_eq!(change.state.absent_classes, vec![1, 2]);
    assert_eq!(change.state.highest_mhz, None);
    assert!(rig.engine.check_cpu_cap().is_empty());
    // Somebody else's value in the one class there.
    rig.plan.set_caps(BALANCED, [1_800, 0, 0]);
    assert_eq!(rig.engine.check_cpu_cap().len(), 1);
    assert_eq!(rig.plan.caps(BALANCED), Some([1_800, 0, 0]), "not written over");
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.status, state.highest_mhz), (CpuCapStatus::None, Some(1_800)));
    // Set again under theirs, and cleared.
    rig.engine.set_cpu_cap(1_500, WHO).unwrap();
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([1_800, 0, 0]));
    assert!(rig.plan.absent_writes().is_empty());
    rig.finish();
}

#[test]
fn without_class_zero_there_is_no_cap_and_nothing_is_written() {
    let rig = CapRig::new("cap-classes-none", FakePowerPlan::laptop_with_classes([false, true, true]));
    let state = rig.engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::Unavailable);
    assert_eq!(state.reason.as_deref(), Some(NO_CLASS_ZERO));
    assert_eq!(state.absent_classes, vec![0]);
    match rig.engine.set_cpu_cap(3_000, WHO) {
        Err(CpuCapError::NotAvailable(why)) => assert_eq!(why, NO_CLASS_ZERO),
        other => panic!("{other:?}"),
    }
    assert!(rig.plan.writes().is_empty());
    assert!(!rig.dir.join(crate::cpu_cap::CPU_CAP_FILE).exists(), "no journal either");
    rig.finish();
}

/// The journal file exactly as an earlier build wrote it: three numbers
/// from before (the third one a cap no Windows 10 has a setting for), left
/// by a run that did not put its cap back.
const EARLIER_JOURNAL: &str = r#"{
  "version": 1,
  "entry": {
    "plan": "381b4222-f694-41f0-9685-ff5bb260df2e",
    "before_mhz": [0, 2500, 4000],
    "applied_mhz": 2000,
    "phase": "applied",
    "applied_at_unix_s": 1764050000,
    "boot_session": 1,
    "who": "S-1-5-21-10-20-30-1001",
    "process": 2
  },
  "incident": null
}"#;

#[test]
fn a_journal_of_an_earlier_build_is_read_and_put_back_on_the_classes_that_are_there() {
    let dir = super::tests::temp_dir("cap-classes-earlier");
    let file: CapFile = serde_json::from_str(EARLIER_JOURNAL).unwrap();
    journal::save(&dir, &test_trust(), &file).unwrap();
    let plan = FakePowerPlan::laptop_with_classes(WITHOUT_TWO);
    plan.set_caps(BALANCED, [2_000, 2_000, 0]);
    let mut engine = cap_engine(&dir, &plan);
    let lines = engine.cpu_cap_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("-> no cap / 2500 MHz / absent"), "{lines:?}");
    assert!(lines[0].contains("no setting for efficiency class 2"), "{lines:?}");
    assert_eq!(plan.caps(BALANCED), Some([0, 2_500, 0]));
    assert!(plan.absent_writes().is_empty(), "the third number is not written");
    let file = journal::load(&dir, &test_trust()).unwrap();
    assert_eq!(file.entry, None);
    assert_eq!(file.incident.unwrap().kind, CpuCapIncidentKind::PutBackAtStart);
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_journal_of_an_earlier_build_is_put_back_before_a_new_cap_and_shown_as_there() {
    let dir = super::tests::temp_dir("cap-classes-earlier-set");
    let mut file: CapFile = serde_json::from_str(EARLIER_JOURNAL).unwrap();
    // As this process's own, applied: what the state shows of it.
    file.entry.as_mut().unwrap().process = crate::ceiling::process_token();
    journal::save(&dir, &test_trust(), &file).unwrap();
    let plan = FakePowerPlan::laptop_with_classes(WITHOUT_TWO);
    plan.set_caps(BALANCED, [2_000, 2_000, 0]);
    let engine = cap_engine(&dir, &plan);
    let state = engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::Applied);
    assert_eq!(state.before_mhz, Some([0, 2_500, 0]), "the absent class shows as 0");
    assert_eq!(state.highest_mhz, Some(2_500));
    assert!(engine.check_cpu_cap().is_empty(), "not taken for somebody else's change");
    // A lower cap keeps the values from before; a put-back writes them on
    // the two classes only.
    engine.set_cpu_cap(1_500, WHO).unwrap();
    assert_eq!(plan.caps(BALANCED), Some([1_500, 1_500, 0]));
    assert_eq!(journal::load(&dir, &test_trust()).unwrap().entry.unwrap().before_mhz, [0, 2_500, 0]);
    engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(plan.caps(BALANCED), Some([0, 2_500, 0]));
    assert!(plan.absent_writes().is_empty());
    let mut engine = engine;
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn without_class_two_the_budgets_standing_cap_holds_on_the_two_classes() {
    let rig = BudgetRig::seeded("cap-classes-budget", &curve_file(), true);
    rig.plan.set_present(WITHOUT_TWO);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    let entry = rig.engine.cpu_cap_entry().expect("the standing cap's entry");
    assert_eq!((entry.applied_mhz, entry.who.as_str()), (3_200, BUDGET_ACCOUNT));
    assert_eq!(rig.plan.caps(BALANCED), Some([3_200, 3_200, 0]));
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!((clamp.status, clamp.cap_mhz), (ClampStatus::Holding, Some(3_200)));
    // Within the allowance, second after second: held, nothing more written,
    // and the absent class never taken for somebody else's change.
    let writes = rig.plan.writes().len();
    for second in 0..30 {
        rig.gpu_at(Some(174_000));
        rig.pass(second, on_mains(Some(119_000)));
        assert!(rig.engine.check_cpu_cap().is_empty(), "second {second}");
    }
    assert_eq!(rig.plan.writes().len(), writes);
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::Holding);
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(rig.plan.absent_writes().is_empty());
    rig.finish();
}

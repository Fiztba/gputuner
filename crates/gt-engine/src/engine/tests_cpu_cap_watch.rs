//! The cap on the processor's frequency after it was set: the watch (a value
//! somebody else replaced, a change of the active plan, also to one that
//! already holds a lower cap), a start of the process (an entry another
//! process left, with its value still there and with it gone; an entry of
//! this process, taken over), a failed write that the next start settles,
//! and the stop. On a power plan in memory: no real one is read or written.

use std::fs;

use gt_core::cpu_cap::{CpuCapIncidentKind, CpuCapStatus};

use super::tests::test_trust;
use super::tests_cpu_cap::{cap_engine, CapRig, WHO};
use crate::cpu_cap::journal::{self, CapEntry, CapFile};
use crate::testing::{FakePlanWrite, FakePowerPlan, BALANCED, HIGH_PERFORMANCE};
use crate::tuning::store::Phase;

/// An entry that another process of the service wrote: a run that ended
/// without putting its cap back.
fn left_by_another_run(mhz: u32) -> CapFile {
    let entry = CapEntry {
        plan: BALANCED.to_owned(),
        before_mhz: [0, 0, 0],
        applied_mhz: mhz,
        // The older form: one cap in every class.
        asked_mhz: None,
        written_mhz: None,
        phase: Phase::Applied,
        applied_at_unix_s: 1_764_050_000,
        boot_session: Some(1),
        who: WHO.to_owned(),
        // Even: no process of the service has this token.
        process: 2,
        earlier_mhz: Vec::new(),
    };
    CapFile { entry: Some(entry), ..CapFile::default() }
}

/// The watch cannot read the plan: it decides nothing, and says so once
/// for each cause and once when it reads again. Until 2026-12-02 it said
/// nothing, and a change by somebody else made meanwhile went unseen
/// without a word.
#[test]
fn a_plan_the_watch_cannot_read_is_said_once_and_again_when_it_reads() {
    let rig = CapRig::new("cap-watch-unread", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    assert!(rig.engine.check_cpu_cap().is_empty());
    let writes = rig.plan.writes().len();

    rig.plan.fail_active(Some("access denied"));
    let lines = rig.engine.check_cpu_cap();
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.starts_with("cap: the active power plan cannot be read ("), "{line}");
    assert!(line.contains("access denied"), "{line}");
    assert!(line.contains("the watch over the cap of 3000 MHz") && line.contains("decides nothing"), "{line}");
    assert!(rig.engine.check_cpu_cap().is_empty(), "said once");

    // Another cause is said too.
    rig.plan.fail_active(None);
    rig.plan.fail_reads(Some("the setting is gone"));
    let lines = rig.engine.check_cpu_cap();
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.starts_with("cap: the maximum processor frequency of the power plan "), "{line}");
    assert!(line.contains("the setting is gone"), "{line}");
    assert!(rig.engine.check_cpu_cap().is_empty(), "said once");
    assert_eq!(rig.plan.writes().len(), writes, "nothing is written while it cannot be read");
    assert_eq!(rig.engine.cpu_cap_state().applied_mhz, Some(3_000), "the cap stays applied");

    // It reads again: said once, and the watch decides again.
    rig.plan.fail_reads(None);
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines, ["cap: the power plan can be read again, and the watch over the cap goes on"]);
    assert!(rig.engine.check_cpu_cap().is_empty());
    rig.plan.set_caps(BALANCED, [2_600; 3]);
    let lines = rig.engine.check_cpu_cap();
    assert!(lines.iter().any(|line| line.contains("dropped")), "{lines:?}");
}

#[test]
fn a_value_somebody_else_replaced_drops_the_cap_and_is_not_written_over() {
    let rig = CapRig::new("cap-dropped", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    // Still there: nothing to say, nothing written.
    assert!(rig.engine.check_cpu_cap().is_empty());
    let _ = rig.told();
    let writes = rig.plan.writes().len();

    rig.plan.set_caps(BALANCED, [2_600; 3]);
    let lines = rig.engine.check_cpu_cap();
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.contains("dropped") && line.contains("not applied again"), "{line}");
    assert_eq!(rig.plan.writes().len(), writes, "nothing was written over their value");
    assert_eq!(rig.plan.caps(BALANCED), Some([2_600; 3]));
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.status, state.applied_mhz), (CpuCapStatus::None, None));
    assert_eq!(state.highest_mhz, Some(2_600), "their cap is the upper end now");
    let incident = state.last_incident.clone().unwrap();
    assert_eq!(incident.kind, CpuCapIncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "the power plan holds 2600 MHz on mains where this app wrote 3000 MHz: somebody else \
         changed it; nothing was put back over their value"
    );
    assert_eq!(rig.told(), [state]);
    assert_eq!(rig.journal().entry, None);
    // Not repeated.
    assert!(rig.engine.check_cpu_cap().is_empty());

    // One class changed: theirs stays, the classes still at this app's cap
    // go back.
    rig.plan.set_caps(BALANCED, [0, 0, 0]);
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.set_caps(BALANCED, [2_600, 3_000, 3_000]);
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([2_600, 0, 0]));
    let detail = rig.engine.cpu_cap_state().last_incident.unwrap().detail;
    assert!(detail.contains("still held this app's cap were put back"), "{detail}");
    rig.finish();
}

#[test]
fn a_change_of_the_active_plan_moves_the_cap_to_it() {
    let rig = CapRig::new("cap-plan-change", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    let _ = rig.told();
    rig.plan.set_active(HIGH_PERFORMANCE);
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains(&format!("put back in the power plan {BALANCED}")), "{lines:?}");
    assert!(lines[1].contains(&format!("applied in the active power plan {HIGH_PERFORMANCE}")));
    // Put back in the plan that was left (which is not made active) and
    // applied in the one that is.
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(rig.plan.caps(HIGH_PERFORMANCE), Some([3_000; 3]));
    assert_eq!(rig.plan.active(), HIGH_PERFORMANCE);
    let entry = rig.journal().entry.unwrap();
    assert_eq!((entry.plan.as_str(), entry.phase), (HIGH_PERFORMANCE, Phase::Applied));
    assert_eq!((entry.before_mhz, entry.who.as_str()), ([0, 0, 0], WHO));
    let state = rig.engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::Applied);
    assert_eq!(state.plan.as_deref(), Some(HIGH_PERFORMANCE));
    assert_eq!(rig.told().last(), Some(&state));
    // Watched there from now on, and cleared there.
    assert!(rig.engine.check_cpu_cap().is_empty());
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(HIGH_PERFORMANCE), Some([0, 0, 0]));
    rig.finish();
}

#[test]
fn a_plan_that_already_holds_a_lower_cap_is_left_as_it_is() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(HIGH_PERFORMANCE, [0, 2_000, 0]);
    let rig = CapRig::new("cap-plan-lower", plan);
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.set_active(HIGH_PERFORMANCE);
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(rig.plan.caps(HIGH_PERFORMANCE), Some([0, 2_000, 0]), "left as it is");
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.status, state.applied_mhz), (CpuCapStatus::None, None));
    let incident = state.last_incident.unwrap();
    assert_eq!(incident.kind, CpuCapIncidentKind::PlanChanged);
    assert!(incident.detail.contains("lower cap of 2000 MHz"), "{}", incident.detail);
    assert_eq!(rig.journal().entry, None);
    assert!(rig.engine.check_cpu_cap().is_empty(), "the apply ended there");
    rig.finish();
}

#[test]
fn a_request_that_fails_after_the_cap_moved_leaves_its_lines_for_the_next_look() {
    let plan = FakePowerPlan::laptop();
    plan.set_caps(HIGH_PERFORMANCE, [0, 2_000, 0]);
    let rig = CapRig::new("cap-unlogged", plan);
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.set_active(HIGH_PERFORMANCE);
    // The request first finds the plan changed (the cap is put back, and
    // ends there), then is refused against the new plan's own cap.
    let error = rig.engine.set_cpu_cap(2_500, WHO).unwrap_err();
    assert!(error.to_string().contains("2000 MHz"), "{error}");
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains("lower cap of 2000 MHz"), "{lines:?}");
    assert!(rig.engine.check_cpu_cap().is_empty(), "handed on once");

    // A cap whose put-back in the plan that was left fails is not replaced
    // by a new one in the plan that is active.
    rig.plan.set_active(BALANCED);
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.set_active(HIGH_PERFORMANCE);
    rig.plan.script_writes(vec![FakePlanWrite::Refused("access is denied".into())]);
    let error = rig.engine.set_cpu_cap(1_500, WHO).unwrap_err();
    assert!(error.to_string().contains("no new cap was written"), "{error}");
    assert_eq!(rig.plan.caps(HIGH_PERFORMANCE), Some([0, 2_000, 0]));
    assert_eq!(rig.journal().entry.unwrap().plan, BALANCED, "the entry stays where the cap is");
    rig.finish();
}

#[test]
fn an_entry_another_run_left_is_put_back_at_start_and_closed() {
    let dir = super::tests::temp_dir("cap-left-there");
    journal::save(&dir, &test_trust(), &left_by_another_run(3_000)).unwrap();
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let mut engine = cap_engine(&dir, &plan);
    // Not watched as this run's: the start settles it.
    assert!(engine.check_cpu_cap().is_empty());
    let lines = engine.cpu_cap_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("3000 MHz -> no cap") && lines[0].contains(WHO), "{lines:?}");
    assert_eq!(plan.caps(BALANCED), Some([0, 0, 0]));
    let file = journal::load(&dir, &test_trust()).unwrap();
    assert_eq!(file.entry, None);
    assert_eq!(file.incident.unwrap().kind, CpuCapIncidentKind::PutBackAtStart);
    // Once: a later engine finds nothing.
    assert!(engine.cpu_cap_at_start().is_empty());
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_entry_another_run_left_whose_value_is_gone_is_closed_and_nothing_written() {
    let dir = super::tests::temp_dir("cap-left-gone");
    journal::save(&dir, &test_trust(), &left_by_another_run(3_000)).unwrap();
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [2_600; 3]);
    let mut engine = cap_engine(&dir, &plan);
    let lines = engine.cpu_cap_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("nothing was written over it"), "{lines:?}");
    assert!(plan.writes().is_empty());
    let state = engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::None);
    assert_eq!(state.last_incident.unwrap().kind, CpuCapIncidentKind::PutBackAtStart);
    assert_eq!(journal::load(&dir, &test_trust()).unwrap().entry, None);
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_engine_that_replaces_another_takes_the_cap_over_as_it_is() {
    let rig = CapRig::new("cap-taken-over", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    // Built while the first still serves, as the service does.
    let mut next = cap_engine(&rig.dir, &rig.plan);
    let lines = next.cpu_cap_at_start();
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.contains("taken over"), "{line}");
    assert_eq!(rig.plan.writes().len(), 1, "nothing was put back");
    assert_eq!(next.cpu_cap_state().status, CpuCapStatus::Applied);
    // The new engine watches it.
    rig.plan.set_caps(BALANCED, [2_600; 3]);
    assert_eq!(next.check_cpu_cap().len(), 1);
    assert_eq!(rig.engine.cpu_cap_state().status, CpuCapStatus::None, "one state for both");
    next.shutdown();
    drop(next);
    rig.finish();
}

#[test]
fn a_write_whose_put_back_fails_leaves_an_entry_that_the_next_start_settles() {
    let rig = CapRig::new("cap-left-pending", FakePowerPlan::laptop());
    // Two classes are written, then Windows refuses; the put-back is
    // refused as well.
    rig.plan.script_writes(vec![
        FakePlanWrite::Partly(2),
        FakePlanWrite::Refused("access is denied".into()),
    ]);
    let error = rig.engine.set_cpu_cap(3_000, WHO).unwrap_err();
    assert!(error.to_string().contains("could not be put back"), "{error}");
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 3_000, 0]));
    let state = rig.engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::None, "a write that did not read back is not applied");
    assert_eq!(state.last_incident.unwrap().kind, CpuCapIncidentKind::PutBackFailed);
    let mut file = rig.journal();
    let entry = file.entry.as_mut().expect("the entry stays");
    assert_eq!((entry.phase, entry.applied_mhz), (Phase::Pending, 3_000));

    // The service ends there. The next start is another process.
    let CapRig { dir, plan, mut engine, .. } = rig;
    engine.shutdown();
    drop(engine);
    entry.process = 2;
    journal::save(&dir, &test_trust(), &file).unwrap();
    let mut engine = cap_engine(&dir, &plan);
    let lines = engine.cpu_cap_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(journal::load(&dir, &test_trust()).unwrap().entry, None);
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_stop_puts_the_cap_back_and_says_so() {
    let rig = CapRig::new("cap-stop", FakePowerPlan::laptop());
    let lines = rig.engine.put_back_cpu_cap("for a stop of the service");
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("nothing is put back for a stop of the service"), "{lines:?}");
    assert!(rig.plan.writes().is_empty());

    rig.engine.set_cpu_cap(2_000, WHO).unwrap();
    let _ = rig.told();
    let lines = rig.engine.put_back_cpu_cap("for a shutdown of Windows");
    let [line] = &lines[..] else { panic!("{lines:?}") };
    assert!(line.contains("2000 MHz -> no cap") && line.contains("for a shutdown of Windows"));
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(rig.journal().entry, None);
    assert_eq!(rig.told().last().map(|state| state.status), Some(CpuCapStatus::None));
    rig.finish();
}

/// The cap's journal is held by another program, with no sharing, at the
/// moment the service starts: the read fails. Until 2026-12-02 that left the
/// cap unusable for the whole run, and the cap a crashed run had left in the
/// power plan stayed there. Now it is read again at every look, and what a
/// start does about the entry is done then.
#[test]
fn a_journal_that_could_not_be_read_at_start_is_read_at_a_later_look() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = super::tests::temp_dir("cap-left-unread");
    journal::save(&dir, &test_trust(), &left_by_another_run(3_000)).unwrap();
    let plan = FakePowerPlan::laptop();
    plan.set_caps(BALANCED, [3_000; 3]);
    let file = dir.join(crate::cpu_cap::journal::CPU_CAP_FILE);
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let mut engine = cap_engine(&dir, &plan);
    let lines = engine.cpu_cap_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("the cap's journal cannot be used") && lines[0].contains("it is read again at every look"), "{lines:?}");
    // Still held: nothing is known, and nothing is written.
    assert!(engine.check_cpu_cap().is_empty());
    assert_eq!(plan.caps(BALANCED), Some([3_000; 3]));
    drop(held);
    let lines = engine.check_cpu_cap();
    assert!(lines[0].contains("which could not be read when the service started, is read now"), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("3000 MHz -> no cap")), "{lines:?}");
    assert_eq!(plan.caps(BALANCED), Some([0, 0, 0]), "the cap a run left behind is put back");
    let file = journal::load(&dir, &test_trust()).unwrap();
    assert_eq!(file.entry, None);
    assert_eq!(file.incident.unwrap().kind, CpuCapIncidentKind::PutBackAtStart);
    assert!(engine.check_cpu_cap().is_empty(), "once");
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

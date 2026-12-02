//! Brief P41-R: Keep waits for the two minutes after a reload (R1, the
//! owner's decision of 2026-11-27), the one rule for "this GPU is not
//! well" at the end of the wait after a reload (R2), and a check after a
//! reload that could not read the power policies (R2, the narrower point).
//! On the fake backend of [`Machine`], whose driver key and power policies
//! live in memory; the two minutes are counted in the ticks the test gives.
//! Nothing restarts any device, and no registry value or hardware is
//! touched.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gt_core::{OverrideState, OverrideStatus};

use crate::ceiling::journal::{self, Closing};
use crate::ceiling::OverrideError;
use crate::engine::tests::test_trust;
use crate::engine::tests_ceiling::id;
use crate::engine::tests_ceiling_path::{has, Machine};
use crate::engine::tests_override_after::driver_with_max;
use crate::EngineEvent;

/// The ceiling written, loaded by a reload of this app's, its check passed
/// at once: on trial, with the reload's record in its two minutes.
fn on_trial_by_a_reload(tag: &str) -> Machine {
    let mut machine = Machine::new(tag);
    machine.ceiling_written();
    machine.begin().0.unwrap();
    machine.reloaded_p36(driver_with_max(200_000));
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    machine
}

fn refusal(machine: &Machine) -> String {
    match machine.keep() {
        Err(OverrideError::NotKept(why)) => why,
        other => panic!("not refused as not kept: {other:?}"),
    }
}

/// Every `override` event of `machine`'s engine in use, as it comes.
fn collect_events(machine: &Machine) -> Arc<Mutex<Vec<OverrideState>>> {
    let events = machine.engine().subscribe_events();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&sent);
    std::thread::spawn(move || {
        for event in events {
            if let EngineEvent::Override { state } = event {
                into.lock().unwrap().push(state);
            }
        }
    });
    sent
}

#[test]
fn keep_is_refused_inside_the_two_minutes_after_a_reload_with_the_seconds_left() {
    let machine = on_trial_by_a_reload("keep-wait-reload");
    // Before the watch's first tick: all two minutes.
    assert_eq!(machine.state().keep_possible_in_s, Some(120));
    assert!(machine.tick(5).is_empty());
    assert_eq!(machine.state().keep_possible_in_s, Some(115));
    let why = refusal(&machine);
    assert_eq!(why, "the override is on trial, and 115 s of the two minutes after the reload of the graphics driver are left; keep it then");
    let entry = machine.journal();
    assert!(entry.kept.is_none(), "nothing is written");
    assert!(entry.reload.is_some_and(|record| record.checked_at_unix_s.is_some()));
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    // At 119 s: one second left.
    assert!(machine.tick(114).is_empty());
    assert_eq!(machine.state().keep_possible_in_s, Some(1));
    assert!(refusal(&machine).contains("1 s of the two minutes after the reload of the graphics driver are left"));
    assert!(machine.journal().kept.is_none());
    // The two minutes end: the record is settled, the event says so, and
    // Keep is accepted.
    let sent = collect_events(&machine);
    let lines = machine.tick(1);
    assert!(has(&lines, "has lasted two minutes with the GPU answering, and is settled"), "{lines:?}");
    let state = machine.state();
    assert_eq!((state.status, state.keep_possible_in_s), (OverrideStatus::OnTrial, None));
    let deadline = Instant::now() + Duration::from_secs(30);
    while sent.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let told = sent.lock().unwrap().first().cloned().expect("the override event at the settling");
    assert_eq!((told.status, told.keep_possible_in_s), (OverrideStatus::OnTrial, None));
    assert_eq!(machine.keep().unwrap().status, OverrideStatus::Kept);
    assert!(machine.journal().is_kept());
    assert_eq!(machine.state().keep_possible_in_s, None);
}

#[test]
fn the_seconds_left_stand_still_while_the_engine_is_closed() {
    let machine = on_trial_by_a_reload("keep-wait-closed");
    assert!(machine.tick(30).is_empty());
    assert_eq!(machine.state().keep_possible_in_s, Some(90));
    // The adapter is restarting: a closed engine's time does not count.
    machine.engine().close_hardware(Duration::from_secs(3));
    assert!(machine.tick(60).is_empty());
    assert_eq!(machine.engine().reload_records_in_progress(), 1);
    let left = machine.engine().tuning.overrides.guard_left(&id(), crate::OVERRIDE_CHECK_AFTER);
    assert_eq!(left, Some(Duration::from_secs(90)));
}

#[test]
fn keep_after_a_restart_of_windows_waits_for_nothing() {
    // The first run, with its check two minutes into it: on trial only then,
    // and kept at once.
    let mut machine = Machine::new("keep-wait-windows");
    machine.ceiling_on_trial();
    let state = machine.state();
    assert_eq!((state.status, state.keep_possible_in_s), (OverrideStatus::OnTrial, None));
    assert!(machine.journal().reload.is_none());
    assert_eq!(machine.keep().unwrap().status, OverrideStatus::Kept);
}

#[test]
fn the_proof_on_trial_after_a_reload_names_no_wait_and_is_never_kept() {
    let mut machine = Machine::new("keep-wait-proof");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.reloaded_p36(driver_with_max(174_000));
    let state = machine.state();
    assert_eq!((state.status, state.keep_possible_in_s), (OverrideStatus::OnTrial, None));
    assert_eq!(refusal(&machine), super::PROOF_NOT_KEPT);
}

#[test]
fn a_record_of_another_process_names_no_wait_and_keep_says_the_values_go() {
    // The service's process ended inside the two minutes; the next one
    // finds the record (here: while its decision waits for the GPU).
    let machine = on_trial_by_a_reload("keep-wait-other-process");
    let mut entry = machine.journal();
    entry.reload.as_mut().unwrap().process ^= 0xFFFF;
    journal::save(&machine.dir, &test_trust(), &entry).unwrap();
    let state = machine.state();
    assert_eq!((state.status, state.keep_possible_in_s), (OverrideStatus::OnTrial, None));
    let why = refusal(&machine);
    assert!(why.contains("did not end in an orderly way") && why.contains("there is nothing to keep"), "{why}");
    assert!(machine.journal().kept.is_none());
    // The decision then deletes the values, as before.
    let lines = machine.engine().override_at_start(true);
    assert!(has(&lines, "did not end in an orderly way"), "{lines:?}");
    assert_eq!(machine.closed_how(), Some(Closing::RemovedAtStart));
}

/// What Windows says of the GPU's device, as the test sets it.
struct Problem(Mutex<Option<u32>>);

impl crate::ceiling::at_start::DeviceProblems for Problem {
    fn problem_of(&self, _gpu: &gt_core::GpuIdentity) -> Option<u32> {
        *self.0.lock().unwrap()
    }
}

#[test]
fn a_device_that_reports_a_problem_is_not_well_for_the_wait_after_a_reload() {
    let mut machine = Machine::new("keep-wait-problem");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(3));
    machine.ceiling.set_power(Some(driver_with_max(174_000)));
    let _old = machine.replace_beside(vec![machine.whole()]);
    let problem = Arc::new(Problem(Mutex::new(Some(43))));
    machine.engine().use_device_status(problem.clone());
    // The vendor's library answers, the device reports code 43: the
    // decision leaves it to the wait, and the wait does not end on it.
    let lines = machine.engine().override_at_start(false);
    assert!(has(&lines, "its display adapter's device reports a problem to Windows (code 43"), "{lines:?}");
    assert!(has(&lines, "the wait after Windows' answer decides"), "{lines:?}");
    assert!(!machine.engine().well_for_reload(&id()));
    assert!(machine.journal().reload.is_some_and(|record| record.under_way()));
    // Without the problem the same engine is well.
    *problem.0.lock().unwrap() = None;
    assert!(machine.engine().well_for_reload(&id()));
}

#[test]
fn a_check_after_a_reload_that_could_not_read_is_owed_and_tried_again_at_the_next_tick() {
    let mut machine = Machine::new("keep-wait-unread-check");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(3));
    machine.ceiling.set_power(Some(driver_with_max(174_000)));
    let _old = machine.replace_beside(vec![machine.whole()]);
    // The decision read the policies; the check's own read finds none.
    machine.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer (a test)")));
    let (dir, trust) = (machine.dir.clone(), test_trust());
    let entry = machine.journal();
    let found = &machine.engine().gpus[0];
    let lines = {
        let _one = journal::lock();
        machine.engine().check_after_reload(&dir, &trust, found, entry)
    };
    assert_eq!(lines, ["override on GPU g0: the check after the reload of the graphics driver could not read the power policies; it is no verdict, and it is tried again at the next tick"]);
    // The reload is not settled, and the wait does not end on this engine.
    assert!(machine.journal().reload.is_some_and(|record| record.under_way()));
    assert_eq!(machine.state().reload_begun_at_unix_s, machine.journal().reload.map(|r| r.begun_at_unix_s));
    machine.ceiling.fail_power(None);
    assert!(!machine.engine().well_for_reload(&id()), "a check is owed");
    // Still unread at the next tick: tried, and not logged again.
    machine.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer (a test)")));
    assert!(machine.tick(1).is_empty());
    // It reads: the check is made, and passes.
    machine.ceiling.fail_power(None);
    let lines = machine.tick(1);
    assert!(has(&lines, "the check passed at once after the reload of the graphics driver"), "{lines:?}");
    assert!(has(&lines, "the proof passed"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert!(machine.journal().reload.is_some_and(|record| record.checked_at_unix_s.is_some()));
    assert!(machine.engine().well_for_reload(&id()), "owed no longer");
    assert!(!has(&machine.tick(1), "the check after the reload"), "made once");
}

#[test]
fn an_owed_check_whose_journal_moved_on_is_owed_no_longer() {
    let mut machine = Machine::new("keep-wait-unread-moved");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(3));
    machine.ceiling.set_power(Some(driver_with_max(174_000)));
    let _old = machine.replace_beside(vec![machine.whole()]);
    machine.with_class_key_p41();
    machine.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer (a test)")));
    let (dir, trust) = (machine.dir.clone(), test_trust());
    let entry = machine.journal();
    {
        let _one = journal::lock();
        machine.engine().check_after_reload(&dir, &trust, &machine.engine().gpus[0], entry);
    }
    // The wait passes: the values go through the registry alone.
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert_eq!(machine.closed_how(), Some(Closing::ReloadFailed));
    machine.ceiling.fail_power(None);
    assert!(machine.tick(1).is_empty(), "nothing to check");
    assert!(!machine.engine().tuning.overrides.reload_check_is_owed(&id()));
}

impl Machine {
    /// The display class key in memory over the fake's driver key.
    fn with_class_key_p41(&mut self) {
        let registry = Arc::new(crate::testing::CeilingRegistry::new(
            self.ceiling.clone(),
            0x10de,
            0x2860,
            Some(crate::engine::tests_override::MONDAY),
        ));
        self.engine_mut().use_class_key(registry);
    }
}

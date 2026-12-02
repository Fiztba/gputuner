//! A reload's two minutes and a shutdown of Windows (brief P36-O, item 3):
//! a reload of this app's whose check passed at once and whose record is
//! still inside its two minutes is settled at a shutdown of Windows by the
//! same call and the same rule as a first run before its check, so that
//! the next start begins the first run again; a stop of the service alone
//! and a crash do not call it, and the next start then deletes the values
//! as before. On the fake backend of [`Machine`]; nothing is restarted.

use gt_core::OverrideStatus;

use crate::ceiling::journal::{self, Closing};
use crate::engine::tests::test_trust;
use crate::engine::tests_ceiling_path::{has, Machine};
use crate::engine::tests_override::{MONDAY, TUESDAY};
use crate::engine::tests_override_after::driver_with_max;

/// The proof loaded by a reload in MONDAY, its check passed at once, and
/// the record of the reload inside its two minutes.
fn on_trial_by_a_reload(tag: &str) -> Machine {
    let mut machine = Machine::new(tag);
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.reloaded_p36(driver_with_max(174_000));
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert!(machine.journal().reload.is_some_and(|record| record.checked_at_unix_s.is_some()));
    assert!(machine.tick(60).is_empty(), "inside its two minutes");
    machine
}

/// The override kept inside the reload's two minutes, as an earlier build
/// let a client do: this build refuses Keep there (brief P41-R, R1), so the
/// journal is written as that build wrote it.
fn kept_by_an_earlier_build(machine: &Machine) {
    assert!(machine.keep().is_err(), "this build refuses Keep inside the two minutes");
    let mut entry = machine.journal();
    entry.kept = Some(journal::KeptBy { at_unix_s: 1_794_690_000, by: crate::engine::tests_override::WHO.to_owned() });
    journal::save(&machine.dir, &test_trust(), &entry).unwrap();
    assert_eq!(machine.state().status, OverrideStatus::Kept);
}

/// The next start of the service, in another process of it, after Windows
/// started again into `marker` with the driver loading the proof's value.
fn next_start(machine: &mut Machine, marker: u64) -> Vec<String> {
    // Another process: a record that is still there was written by one
    // that ended.
    if let Some(mut entry) = journal::load(&machine.dir, &test_trust(), &crate::engine::tests_ceiling::id()).unwrap() {
        if let Some(record) = entry.reload.as_mut() {
            record.process ^= 0xFFFF;
            journal::save(&machine.dir, &test_trust(), &entry).unwrap();
        }
    }
    machine.boot(marker, 174_000)
}

#[test]
fn a_shutdown_inside_the_two_minutes_settles_the_record_and_the_next_start_begins_again() {
    let mut machine = on_trial_by_a_reload("shutdown-reload-guard");
    let lines = machine.engine().settle_override_first_runs_at_stop();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("Windows is shutting down inside the two minutes after the reload of the graphics driver that loaded the values GPUTuner wrote; the record of that first run is settled"), "{lines:?}");
    let entry = machine.journal();
    assert!(entry.reload.is_none() && entry.first_run.is_none() && entry.check.is_none());
    assert!(entry.is_written());
    assert!(machine.engine().settle_override_first_runs_at_stop().is_empty(), "once");
    // The next start: the first run under the values again, not a deletion.
    let lines = next_start(&mut machine, TUESDAY);
    assert!(has(&lines, "this is the first run of Windows under the values GPUTuner wrote (romOverride00)"), "{lines:?}");
    assert_eq!(machine.ceiling.key_now().len(), 1, "the value stays");
    assert_eq!(machine.state().status, OverrideStatus::Written);
    assert!(has(&machine.tick(120), "the check passed, and the override is on trial"));
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
}

#[test]
fn a_kept_override_inside_the_two_minutes_stays_kept_across_a_shutdown() {
    // Brief P38, O3: reload, check passed, keep, shutdown, next start.
    let mut machine = Machine::new("shutdown-reload-kept");
    machine.ceiling_written();
    machine.begin().0.unwrap();
    machine.reloaded_p36(driver_with_max(200_000));
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert!(machine.journal().reload.is_some_and(|record| record.checked_at_unix_s.is_some()));
    assert!(machine.tick(60).is_empty(), "inside its two minutes");
    kept_by_an_earlier_build(&machine);
    let lines = machine.engine().settle_override_first_runs_at_stop();
    assert_eq!(lines, ["override on GPU g0: Windows is shutting down inside the two minutes after the reload of the graphics driver, and the override was kept meanwhile; it stays kept, with its check, and only the reload's record is settled"]);
    let entry = machine.journal();
    assert!(entry.reload.is_none(), "the reload's record is settled");
    assert!(entry.check.as_ref().is_some_and(|check| check.passed) && entry.kept.is_some(), "its check and the keep stay");
    assert!(entry.is_kept());
    assert!(machine.engine().settle_override_first_runs_at_stop().is_empty(), "once");
    // The next start, in another process of the service and another run of
    // Windows: still kept, nothing deleted, no first run begun again.
    let lines = machine.boot(crate::engine::tests_override_after::THURSDAY, 200_000);
    assert!(has(&lines, "nothing is done: the override is kept"), "{lines:?}");
    assert!(!has(&lines, "did not end in an orderly way"), "{lines:?}");
    assert_eq!(machine.ceiling.key_now().len(), 1, "the value stays");
    assert_eq!(machine.state().status, OverrideStatus::Kept);
}

/// The end of a reload's two minutes with the GPU's backend degraded: an
/// override that is on trial has its values deleted, as at the end of a
/// first run; one the user has kept meanwhile keeps them (a kept override
/// is never deleted for a GPU that is missing or degraded). Since Keep is
/// refused inside the two minutes (brief P41-R), only a journal an earlier
/// build wrote is kept there; the branch stays as a last line of defence.
#[test]
fn a_gpu_that_degrades_inside_the_two_minutes_costs_a_kept_override_nothing() {
    for kept in [false, true] {
        let mut machine = Machine::new(&format!("reload-guard-degraded-{kept}"));
        machine.ceiling_written();
        machine.begin().0.unwrap();
        machine.reloaded_p36(driver_with_max(200_000));
        assert_eq!(machine.state().status, OverrideStatus::OnTrial);
        if kept {
            kept_by_an_earlier_build(&machine);
        }
        // A discovery in the same run of Windows finds the backend degraded.
        let degraded = gt_core::BackendHealth::Degraded("the library did not start".into());
        let found = machine.gpu_with(degraded);
        let old = machine.replace_beside(vec![found]);
        drop(old);
        let lines = machine.tick(120);
        let entry = machine.journal();
        if kept {
            assert!(has(&lines, "the override is kept, so its values stay, and its record is settled"), "{lines:?}");
            assert!(has(&lines, "its backend was degraded (the library did not start)"), "{lines:?}");
            assert_eq!(machine.ceiling.key_now().len(), 1, "the value stays");
            assert!(entry.is_kept() && entry.reload.is_none());
            assert!(machine.tick(120).is_empty(), "settled once");
        } else {
            assert!(machine.ceiling.key_now().is_empty(), "{lines:?}");
            assert_eq!(machine.closed_how(), Some(Closing::RemovedAtStart));
        }
    }
}

#[test]
fn a_stop_of_the_service_or_a_crash_leaves_the_record_and_the_next_start_deletes_the_values() {
    // Neither a stop of the service alone nor a crash calls the settling
    // (the service calls it at a shutdown of Windows only, as its own tests
    // of `settle_first_runs_at_shutdown` show): the record stays.
    for (tag, marker) in [("stop-reload-guard", MONDAY), ("crash-reload-guard", TUESDAY)] {
        let mut machine = on_trial_by_a_reload(tag);
        let lines = next_start(&mut machine, marker);
        assert!(has(&lines, "did not end in an orderly way"), "{tag}: {lines:?}");
        assert!(machine.ceiling.key_now().is_empty(), "{tag}");
        assert_eq!(machine.closed_how(), Some(Closing::RemovedAtStart), "{tag}");
    }
}

#[test]
fn a_record_of_another_run_or_process_and_one_still_under_way_are_left_alone() {
    // A reload still under way (its check not made) is not this rule's.
    let machine = Machine::new("shutdown-reload-under-way");
    machine.proof_written();
    machine.begin().0.unwrap();
    assert!(machine.engine().settle_override_first_runs_at_stop().is_empty());
    assert!(machine.journal().reload.is_some_and(|record| record.under_way()));
    // A record of another process, or of another run of Windows: that one
    // did not end in an orderly way, and is left for the next start.
    for change in [0u8, 1] {
        let machine = on_trial_by_a_reload(&format!("shutdown-reload-other-{change}"));
        let mut entry = machine.journal();
        let record = entry.reload.as_mut().unwrap();
        if change == 0 {
            record.process ^= 0xFFFF;
        } else {
            record.boot_session = Some(TUESDAY);
        }
        journal::save(&machine.dir, &test_trust(), &entry).unwrap();
        assert!(machine.engine().settle_override_first_runs_at_stop().is_empty(), "{change}");
        assert!(machine.journal().reload.is_some(), "{change}");
    }
}

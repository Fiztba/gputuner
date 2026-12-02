//! What the engine that a display adapter's return brings decides after a
//! reload this app began (brief P18-S, table B), the reload record found at
//! a start of the service's process, the adapter that does not come back
//! (part C, through the offline removal's fake class key), and the hold
//! tied to what the driver reports (part D). Each reload is driven whole:
//! the request, the close, the driver's load (the fake's power policies
//! report what the test says the driver loaded), the new engine beside the
//! closed one over the same data folder, and its decisions in the order the
//! service makes them. Nothing restarts any device, and no registry value
//! or hardware is touched.

use std::sync::Arc;
use std::time::Duration;

use gt_core::{OverrideStatus, ProofRecord};

use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine};
use super::tests_override::{MONDAY, WHO};
use super::tests_override_after::driver_with_max;
use crate::ceiling::journal::{self, Closing, JournalStatus, ReloadPurpose};
use crate::testing::CeilingRegistry;

impl Machine {
    /// The adapter is restarted: the engine in use closes, the driver loads
    /// again and reports the board power maximum at `max_mw`, the power
    /// limit holds no limit of its own, and the engine of the discovery
    /// that the arrival brings is put in its place beside it (one process
    /// of the service). Returns its lines in the service's order: the
    /// hold, the decisions, the hold.
    fn reload_to(&mut self, max_mw: u32) -> Vec<String> {
        self.reload_reading(driver_with_max(max_mw))
    }

    /// [`Machine::reload_to`] with the driver reporting `reading`.
    fn reload_reading(&mut self, reading: gt_core::PowerReading) -> Vec<String> {
        self.engine().close_hardware(Duration::from_secs(3));
        self.ceiling.set_power(Some(reading));
        self.limit.drop_own_limit();
        let old = self.replace_beside(vec![self.whole()]);
        let mut lines = self.engine().hold_ceilings();
        lines.extend(self.engine().override_at_start(false));
        lines.extend(self.engine().hold_ceilings());
        drop(old);
        lines
    }

    fn proof_record(&self) -> Option<ProofRecord> {
        self.state().proof
    }

    /// The display class key in memory over the fake's driver key, for the
    /// removal through the registry alone.
    fn with_class_key(&mut self) -> Arc<CeilingRegistry> {
        let registry = Arc::new(CeilingRegistry::new(self.ceiling.clone(), 0x10de, 0x2860, Some(MONDAY)));
        self.engine_mut().use_class_key(registry.clone());
        registry
    }
}

#[test]
fn the_proof_loaded_by_a_reload_is_checked_at_once_and_its_record_settles_after_two_minutes() {
    let mut machine = Machine::new("reload-proof-passed");
    machine.proof_written();
    machine.begin().0.unwrap();
    let lines = machine.reload_to(174_000);
    assert!(has(&lines, "the driver loaded again after the reload of the graphics driver that GPUTuner began, so the check after the driver loaded is made at once"), "{lines:?}");
    assert!(has(&lines, "The check after the driver loaded passed: the maximum of policy 0 (total board power) reads 174.0 W, as written (175.0 W in the firmware)"), "{lines:?}");
    assert!(has(&lines, "the proof passed, and that is recorded for this GPU model"), "{lines:?}");
    assert!(has(&lines, "the check passed at once after the reload of the graphics driver, and the override is on trial; the reload's record stays in progress until it has lasted two minutes"), "{lines:?}");
    assert!(machine.proof_record().is_some_and(|proof| proof.passed));
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::OnTrial);
    assert_eq!(state.reload_begun_at_unix_s, None, "no longer under way");
    let journal = machine.journal();
    assert_eq!(journal.first_run.map(|first| first.boot_session), Some(MONDAY), "the first run under the values, in the run of the write");
    let record = journal.reload.expect("in progress");
    assert!(record.checked_at_unix_s.is_some());
    assert_eq!(machine.engine().reload_records_in_progress(), 1);
    // The guard's record stays in progress for its two minutes.
    assert!(machine.tick(119).is_empty());
    assert!(machine.journal().reload.is_some());
    let lines = machine.tick(1);
    assert_eq!(lines, ["override on GPU g0: the record of the reload of the graphics driver has lasted two minutes with the GPU answering, and is settled"]);
    assert!(machine.journal().reload.is_none());
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing deleted");
    assert!(machine.engine().wanted_reloads().is_empty());
}

#[test]
fn a_ceiling_loaded_by_a_reload_is_held_before_the_check_and_goes_on_trial_at_once() {
    let mut machine = Machine::new("reload-ceiling");
    machine.ceiling_written();
    assert_eq!(machine.state().status, OverrideStatus::Written);
    machine.begin().0.unwrap();
    let lines = machine.reload_to(200_000);
    let held = lines.iter().position(|line| line.contains("it was written at 175.0 W and reads back so")).expect("the hold");
    let checked = lines.iter().position(|line| line.contains("The check after the driver loaded passed")).expect("the check");
    assert!(held < checked, "the hold before the check: {lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.journal().reload.is_some_and(|record| record.checked_at_unix_s.is_some()));
}

#[test]
fn values_a_reload_did_not_load_are_ineffective_with_no_second_restart() {
    let mut machine = Machine::new("reload-ineffective");
    machine.proof_written();
    let begun = machine.begin().0.unwrap();
    // Windows answered that it restarted the adapter.
    let line = machine.engine().reload_restarted(&id(), begun.begun_at_unix_s, "Windows answered that it restarted the display adapter (a test)");
    assert_eq!(line.as_deref(), Some("override on GPU g0: the restart of the display adapter is known to have happened: Windows answered that it restarted the display adapter (a test)"));
    assert!(machine.engine().reload_restarted(&id(), begun.begun_at_unix_s, "again").is_none(), "the first evidence stays");
    let lines = machine.reload_to(175_000);
    assert!(has(&lines, "found that the override did not take: the maximum of policy 0 (total board power) still reads 175.0 W, where 174.0 W was written"), "{lines:?}");
    assert!(has(&lines, "the proof failed, and that is recorded"), "{lines:?}");
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::Ineffective));
    // The driver holds nothing of them: no restart, no second reload.
    assert_eq!(machine.state().status, OverrideStatus::Ineffective);
    assert!(machine.journal().reload.is_none() && machine.journal().deleted_after_load.is_none());
    assert!(machine.engine().wanted_reloads().is_empty());
    assert!(machine.proof_record().is_some_and(|proof| !proof.passed));
}

/// Brief P46-F, finding 1: a reload whose restart is not known to have
/// happened (the restart's call failed in a way that may have restarted the
/// adapter and Windows did not; the record could not be taken back; the
/// request panicked after the record was written) meets a driver that
/// reports every touched maximum at factory. Before, that was `ineffective`
/// and the proof recorded as failed for good. Now it is no verdict: the
/// override stays written, nothing is deleted, no proof is recorded, and the
/// record is taken back so that the next reload is not refused.
#[test]
fn a_reload_not_known_to_have_happened_with_the_driver_at_factory_is_no_verdict() {
    let mut machine = Machine::new("reload-unseen");
    machine.proof_written();
    machine.begin().0.unwrap();
    assert!(machine.journal().reload.is_some_and(|record| record.restarted.is_none()));
    let lines = machine.reload_to(175_000);
    assert!(has(&lines, "the restart of the display adapter GPUTuner asked for is not known to have happened"), "{lines:?}");
    assert!(has(&lines, "the reload was not made, so nothing can be said of the values; the override stays written, and a restart of Windows or another reload loads it"), "{lines:?}");
    assert!(has(&lines, "the record that a reload of the graphics driver began is taken back; no verdict was made and no proof was recorded"), "{lines:?}");
    assert!(!has(&lines, "The check after the driver loaded"), "{lines:?}");
    assert!(machine.proof_record().is_none(), "no proof recorded");
    let journal = machine.journal();
    assert!(journal.is_written() && journal.reload.is_none() && journal.check.is_none() && journal.first_run.is_none());
    let state = machine.state();
    assert_eq!((state.status, state.reload_begun_at_unix_s), (OverrideStatus::Written, None));
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing deleted");
    assert!(machine.engine().wanted_reloads().is_empty());
    assert!(machine.engine().well_for_reload(&id()), "the wait ends with this engine");
    // The next reload is begun, and one that is known to have happened and
    // finds the factory values is `ineffective` as before.
    let begun = machine.begin().0.expect("not refused as one under way");
    machine.engine().reload_restarted(&id(), begun.begun_at_unix_s, "the watch saw it stop (a test)").unwrap();
    // Evidence for another record (an older one) is not written.
    assert!(machine.engine().reload_restarted(&id(), begun.begun_at_unix_s + 1, "x").is_none());
    machine.reload_to(175_000);
    assert_eq!(machine.state().status, OverrideStatus::Ineffective);
    assert!(machine.proof_record().is_some_and(|proof| !proof.passed));
}

/// Not known to have happened, and the driver reports the planned values or
/// something else: the driver did load, so the verdict is made as before.
#[test]
fn a_reload_not_known_to_have_happened_keeps_every_verdict_but_factory() {
    let mut machine = Machine::new("reload-unseen-planned");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.reload_to(174_000);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert!(machine.proof_record().is_some_and(|proof| proof.passed));
    let mut machine = Machine::new("reload-unseen-other");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.reload_to(170_000);
    assert_eq!(machine.closed_how(), Some(Closing::Unexpected));
    assert_eq!(machine.engine().wanted_reloads(), [id()]);
}

/// A record of an earlier build has no `restarted`, and reads "not known";
/// it is always found by another process, whose decision comes first.
#[test]
fn a_record_without_the_field_reads_not_known() {
    let text = r#"{"begun_at_unix_s":5,"boot_session":7,"attempt":1,"purpose":"load","who":"w","process":3}"#;
    let record: journal::ReloadRecord = serde_json::from_str(text).unwrap();
    assert_eq!(record.restarted, None);
    let written = serde_json::to_string(&record).unwrap();
    assert!(!written.contains("restarted"), "{written}");
}

#[test]
fn anything_else_after_a_reload_is_unexpected_with_one_more_restart_and_no_third() {
    let mut machine = Machine::new("reload-unexpected");
    machine.proof_written();
    machine.begin().0.unwrap();
    let lines = machine.reload_to(170_000);
    assert!(has(&lines, "found something that was not planned: the maximum of policy 0 (total board power) reads 170.0 W"), "{lines:?}");
    assert!(has(&lines, "the override journal is closed as unexpected"), "{lines:?}");
    assert!(has(&lines, "the display adapter is restarted once more (restart 2 of the request), so that the driver lets go of what it loaded"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    let record = machine.journal().reload.expect("the record of the second restart");
    assert_eq!((record.attempt, record.purpose, record.who.as_str()), (2, ReloadPurpose::Unload, WHO));
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    assert_eq!(machine.engine().wanted_reloads(), [id()], "the service restarts it once more");
    assert!(machine.engine().wanted_reloads().is_empty(), "once");
    // The second restart: the driver lets go, and the state says what
    // happened.
    let lines = machine.reload_to(175_000);
    assert!(has(&lines, "the driver reports every maximum the values touched at its factory value: it holds nothing of GPUTuner's override any more, and the removal is complete; the override is unexpected"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::Unexpected);
    assert!(machine.journal().reload.is_none());
    assert!(machine.engine().wanted_reloads().is_empty(), "no third restart");
}

#[test]
fn a_second_restart_the_driver_did_not_follow_asks_for_a_restart_of_windows() {
    let mut machine = Machine::new("reload-unexpected-held");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.reload_to(170_000);
    assert_eq!(machine.engine().wanted_reloads(), [id()]);
    let lines = machine.reload_to(170_000);
    assert!(has(&lines, "after the restart of the display adapter GPUTuner made (restart 2 of the request), the driver still reports a maximum the values touched above its factory value; the override stays removal pending, and a restart of Windows is needed after all"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    assert!(machine.journal().reload.is_none());
    assert!(machine.engine().wanted_reloads().is_empty(), "no third restart");
}

#[test]
fn an_unload_ends_in_none_and_one_the_driver_did_not_follow_stays_pending() {
    let mut machine = Machine::new("reload-unload");
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    machine.begin().0.unwrap();
    let lines = machine.reload_to(175_000);
    assert!(has(&lines, "the removal is complete; the override is none"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::None);
    assert!(matches!(machine.journal().status, JournalStatus::Closed { how: Closing::Removed, .. }));
    assert!(machine.journal().reload.is_none());
    // An unload the driver did not follow.
    let mut machine = Machine::new("reload-unload-held");
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    machine.begin().0.unwrap();
    let lines = machine.reload_to(174_000);
    assert!(has(&lines, "the driver still reports a maximum the values touched above its factory value; the override stays removal pending, and a restart of Windows is needed after all"), "{lines:?}");
    let state = machine.state();
    assert_eq!((state.status, state.reload_begun_at_unix_s), (OverrideStatus::RemovalPending, None));
    assert!(machine.engine().wanted_reloads().is_empty());
}

#[test]
fn a_driver_load_this_app_did_not_make_waits_its_two_minutes() {
    let mut machine = Machine::new("reload-foreign-load");
    machine.proof_written();
    // Somebody else restarted the adapter: no record of this app's.
    let lines = machine.reload_to(174_000);
    assert!(has(&lines, "this is the first run of Windows under the values GPUTuner wrote (romOverride00), with the GPU answering; it is recorded as in progress, and the check that the driver took them is made two minutes from now"), "{lines:?}");
    assert_eq!(machine.journal().first_run.map(|first| first.boot_session), Some(MONDAY));
    assert!(machine.journal().check.is_none());
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::Written);
    assert!(state.own.is_some_and(|own| !own.restart_needed), "the driver has loaded them");
    assert!(machine.tick(119).is_empty());
    assert!(has(&machine.tick(1), "the check passed, and the override is on trial"));
}

/// The contract says (step "the window, elevated", left open) that after an
/// override is closed as `unexpected` following a driver load this app did
/// not make, `reload_driver` is refused and only a restart of Windows
/// clears what the driver holds. As built it is accepted: the deletion in a
/// run in which the driver loaded the values reads `removal_pending` for
/// the rest of that run, which the reload (an unload) and the hold accept.
/// This pins that, end to end on the fake backend.
///
/// The hold covers the time until the reload ([`crate::ceiling::hold`]): a
/// foreign load of the written 200 W with another field moved is held down
/// at the factory maximum, and so is one that left the driver at another
/// raised maximum (190 W), which until 2026-12-02 was not held.
#[test]
fn a_reload_after_a_foreign_load_closed_as_unexpected_is_accepted() {
    // The written maximum loaded, with the default moved as well.
    let mut machine = Machine::new("reload-after-foreign-unexpected");
    machine.ceiling_written();
    let mut reading = driver_with_max(200_000);
    reading.policies[0].default_raw = reading.policies[0].default_raw.map(|mw| mw - 10_000);
    let lines = machine.reload_reading(reading);
    assert!(has(&lines, "the driver reports something that was not planned for the values GPUTuner wrote, so the check after the driver loaded is made at once"), "{lines:?}");
    assert!(has(&lines, "the override journal is closed as unexpected; the driver may still hold them until it next loads"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty(), "the values are deleted");
    assert_eq!(machine.closed_how(), Some(Closing::Unexpected));
    assert!(machine.journal().deleted_after_load.is_some());
    assert!(machine.engine().wanted_reloads().is_empty(), "no restart of this app's was under way");
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    // The hold covers the time until the driver lets go.
    machine.limit.drop_own_limit();
    let held = machine.hold();
    assert!(has(&held, "it was written at 175.0 W and reads back so"), "{held:?}");
    assert_eq!(machine.limit.current(), Some(175_000));
    // `reload_driver`: accepted, to let go of the values.
    let (begun, lines) = machine.begin();
    let begun = begun.unwrap_or_else(|error| panic!("refused: {error:?} {lines:?}"));
    assert_eq!(begun.purpose, ReloadPurpose::Unload);
    // The driver lets go: the state says what happened, and nothing is held.
    let lines = machine.reload_to(175_000);
    assert!(has(&lines, "the removal is complete; the override is unexpected"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::Unexpected);
    assert!(machine.journal().reload.is_none());
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty(), "nothing of this app's is in force");

    // Another raised maximum than the one written: the reload is accepted
    // too, and the hold covers the time until then all the same: what the
    // driver made of this app's values is this app's raise.
    let mut machine = Machine::new("reload-after-foreign-other-max");
    machine.ceiling_written();
    let lines = machine.reload_to(190_000);
    assert!(has(&lines, "the override journal is closed as unexpected"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    machine.limit.drop_own_limit();
    let held = machine.hold();
    assert!(has(&held, "it was written at 175.0 W and reads back so"), "{held:?}");
    assert_eq!(machine.limit.current(), Some(175_000), "held down");
    let (begun, lines) = machine.begin();
    assert_eq!(begun.unwrap_or_else(|error| panic!("refused: {error:?} {lines:?}")).purpose, ReloadPurpose::Unload);
    machine.reload_to(175_000);
    assert_eq!(machine.state().status, OverrideStatus::Unexpected);
}

#[test]
fn a_reload_record_found_at_a_start_of_the_process_removes_a_load_and_settles_an_unload() {
    let mut machine = Machine::new("reload-process-load");
    machine.proof_written();
    machine.begin().0.unwrap();
    // The service's process ended in the middle: the next process finds
    // the record of another one.
    let mut entry = machine.journal();
    entry.reload.as_mut().unwrap().process ^= 0xFFFF;
    journal::save(&machine.dir, &super::tests::test_trust(), &entry).unwrap();
    let lines = machine.reload_to(174_000);
    assert!(has(&lines, "the reload of the graphics driver that GPUTuner began to load the values did not end in an orderly way"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::RemovedAtStart));
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending, "the driver holds 174 W");
    // An unload found so: what the driver reports decides.
    let mut machine = Machine::new("reload-process-unload");
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    machine.begin().0.unwrap();
    let mut entry = machine.journal();
    entry.reload.as_mut().unwrap().process ^= 0xFFFF;
    journal::save(&machine.dir, &super::tests::test_trust(), &entry).unwrap();
    machine.reload_to(175_000);
    assert_eq!(machine.state().status, OverrideStatus::None);
}

#[test]
fn a_record_of_a_passed_check_found_at_a_start_of_the_process_removes_the_values() {
    let mut machine = Machine::new("reload-process-guard");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.reload_to(174_000);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    let mut entry = machine.journal();
    entry.reload.as_mut().unwrap().process ^= 0xFFFF;
    journal::save(&machine.dir, &super::tests::test_trust(), &entry).unwrap();
    machine.restart_with(MONDAY, vec![machine.whole()]);
    let lines = machine.engine().override_at_start(false);
    assert!(has(&lines, "did not end in an orderly way"), "{lines:?}");
    assert_eq!(machine.closed_how(), Some(Closing::RemovedAtStart));
}

#[test]
fn an_adapter_that_does_not_come_back_has_the_values_deleted_through_the_registry_alone() {
    let mut machine = Machine::new("reload-not-back");
    machine.proof_written();
    let registry = machine.with_class_key();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(3));
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert!(has(&done.lines, "no well engine with the GPU came back within the wait after Windows restarted the display adapter, so GPUTuner's values are deleted through the registry alone and the override is closed as reload failed"), "{:?}", done.lines);
    assert!(has(&done.lines, "Deleted romOverride00 = 01000000000a10000004b0a70200 in the driver key 0000"), "{:?}", done.lines);
    assert!(has(&done.lines, "the display adapter is restarted once more (restart 2 of the request)"), "{:?}", done.lines);
    assert_eq!(registry.deleted(), ["romOverride00"]);
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::ReloadFailed));
    let record = machine.journal().reload.expect("the second restart's record");
    assert_eq!((record.attempt, record.purpose), (2, ReloadPurpose::Unload));
    // After the second restart nothing more is done here.
    let again = machine.engine().reload_not_back(&id());
    assert!(!again.restart_again && again.lines.is_empty(), "{:?}", again.lines);
    assert_eq!(registry.deleted().len(), 1);
    // The adapter comes back at last: the record closes, and the state
    // says what happened.
    machine.reload_to(175_000);
    let state = machine.state();
    assert_eq!((state.status, state.reload_begun_at_unix_s), (OverrideStatus::ReloadFailed, None));
    assert!(machine.journal().reload.is_none());
}

#[test]
fn without_the_class_key_nothing_is_deleted_and_no_second_restart_is_made() {
    let machine = Machine::new("reload-not-back-no-key");
    machine.proof_written();
    machine.begin().0.unwrap();
    let done = machine.engine().reload_not_back(&id());
    assert!(!done.restart_again);
    assert!(has(&done.lines, "nothing was deleted, because the service has no access to the display class key; Windows has to be restarted"), "{:?}", done.lines);
    assert_eq!(machine.ceiling.key_now().len(), 1);
    assert!(machine.journal().is_written());
}

#[test]
fn an_unload_that_does_not_come_back_is_closed_as_reload_failed() {
    let mut machine = Machine::new("reload-not-back-unload");
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    machine.begin().0.unwrap();
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert_eq!(machine.closed_how(), Some(Closing::ReloadFailed));
    assert_eq!(machine.state().status, OverrideStatus::ReloadFailed);
}

#[test]
fn the_hold_follows_what_the_driver_reports_of_a_raise_of_this_apps() {
    // Written and not loaded: nothing to hold.
    let mut machine = Machine::new("reload-hold");
    machine.ceiling_written();
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty(), "the driver reports 175 W");
    // Written and loaded by somebody else's restart of the adapter, in the
    // run of the write: held.
    let lines = machine.reload_to(200_000);
    assert!(has(&lines, "it was written at 175.0 W and reads back so"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::Written);
    // On trial and kept: held (as the existing tests of the hold show);
    // removed while the driver still holds the raise: held; once the
    // driver has let go: not held.
    machine.tick(120);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"), "the hold between the removal and the next driver load");
    machine.begin().0.unwrap();
    let lines = machine.reload_to(175_000);
    assert!(!has(&lines, "power limit"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::None);
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty());
    // A proof is never held.
    let machine = Machine::new("reload-hold-proof");
    machine.proof_written();
    assert!(machine.hold().is_empty());
}

#[test]
fn an_unwell_gpu_after_a_reload_leaves_the_decision_to_the_wait() {
    let mut machine = Machine::new("reload-unwell");
    machine.proof_written();
    machine.with_class_key();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(3));
    let degraded = machine.gpu_with(gt_core::BackendHealth::Degraded("nvml.dll could not be loaded".into()));
    let old = machine.replace_beside(vec![degraded]);
    drop(old);
    machine.with_class_key();
    let lines = machine.engine().override_at_start(false);
    assert!(has(&lines, "a reload of the graphics driver that GPUTuner began is under way, and the wait after Windows' answer decides"), "{lines:?}");
    // The built row (a minute, then removed at start) no longer decides.
    assert!(machine.tick(120).is_empty());
    assert_eq!(machine.ceiling.key_now().len(), 1);
    assert!(!machine.engine().well_for_reload(&id()));
    // The wait passes: reload failed, one more restart.
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert_eq!(machine.closed_how(), Some(Closing::ReloadFailed));
    // A whole GPU with readable policies is well.
    machine.ceiling.set_key_values(Vec::new());
    let _ = machine.replace_beside(vec![machine.whole()]);
    assert!(machine.engine().well_for_reload(&id()));
    machine.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer")));
    assert!(!machine.engine().well_for_reload(&id()));
}

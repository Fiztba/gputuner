//! `remove_override` while the override is partly gone (brief P36-O, item
//! 1): somebody else removed or changed one of the two values a ceiling
//! wrote, and the one still as GPUTuner wrote it is deleted by the user's
//! Remove, with the journal open (found by the user) or closed at a start
//! of the service as `removed_externally`. The hold, the `override` event,
//! the reload after it, a failure part-way, and what is owed looked at
//! first at the next start. On the fake backend of [`Machine`]; no
//! registry value or hardware is touched.

use gt_core::{OverrideRequest, OverrideStatus, OverrideWarningId, PowerReading};

use crate::ceiling::journal::{Closing, JournalStatus};
use crate::ceiling::OverrideError;
use crate::engine::tests_ceiling::id;
use crate::engine::tests_ceiling_path::{has, Machine, FRIDAY};
use crate::engine::tests_override::{WEDNESDAY, WHO};
use crate::engine::tests_override_after::THURSDAY;
use crate::testing::{fake_key_value, fake_policies, DeleteFault};
use crate::EngineEvent;

/// Two ceilings: the board power at 200 W (`romOverride00`) and the core
/// rail at 200 A (`romOverride01`).
fn two_ceilings() -> OverrideRequest {
    OverrideRequest {
        power_ceiling_mw: Some(200_000),
        core_rail_ceiling_ma: Some(200_000),
        acknowledged: vec![OverrideWarningId::AdapterRating],
        ..OverrideRequest::default()
    }
}

/// The driver's policies with the board power maximum at `board_mw` and
/// the core rail's at `rail_ma`.
fn driver(board_mw: u32, rail_ma: u32) -> PowerReading {
    let mut reading = fake_policies();
    reading.policies[0].max_raw = Some(board_mw);
    reading.policies[1].max_raw = Some(rail_ma);
    reading
}

/// A restart of Windows into `marker` with the driver reporting `reading`,
/// then the service's decisions at start and the hold.
fn boot_with(machine: &mut Machine, marker: u64, reading: PowerReading) -> Vec<String> {
    machine.ceiling.set_power(Some(reading));
    machine.limit.drop_own_limit();
    machine.restart_with(marker, vec![machine.whole()]);
    let mut lines = machine.engine().override_at_start(false);
    lines.extend(machine.engine().hold_ceilings());
    lines
}

/// The two ceilings written in WEDNESDAY and on trial in THURSDAY, the
/// driver reporting both maxima raised.
fn two_on_trial(tag: &str) -> Machine {
    let mut machine = Machine::new(tag);
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    machine.boot(WEDNESDAY, 175_000);
    machine.switch(true);
    let state = machine.apply(&two_ceilings()).unwrap();
    let names: Vec<String> = state.own.unwrap().values.iter().map(|v| v.name.clone()).collect();
    assert_eq!(names, ["romOverride00", "romOverride01"]);
    boot_with(&mut machine, THURSDAY, driver(200_000, 200_000));
    assert!(has(&machine.tick(120), "the check passed"));
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    machine
}

/// Somebody else deletes the core rail's value: the board power's stays.
fn core_gone(machine: &Machine) {
    let board = machine.ceiling.key_now().into_iter().find(|v| v.name == "romOverride00").unwrap();
    machine.ceiling.set_key_values(vec![board]);
}

fn detail(machine: &Machine) -> String {
    match machine.journal().status {
        JournalStatus::Closed { detail, .. } => detail,
        other => panic!("not closed: {other:?}"),
    }
}

#[test]
fn the_open_case_deletes_what_is_still_its_own_holds_the_raise_and_ends_with_a_reload() {
    let mut machine = two_on_trial("partly-open");
    core_gone(&machine);
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::RemovedExternally);
    assert!(state.key_values.iter().all(|value| value.own), "what is left is its own");
    // A new override is refused while it is there: remove first.
    assert_eq!(machine.apply(&two_ceilings()).unwrap_err(), OverrideError::AlreadyWritten);
    assert!(machine.journal().is_written(), "the refusal changed nothing");

    // Samples would push the few events looked at out of the queue.
    assert!(machine.engine().shutdown_within(std::time::Duration::from_secs(10)), "the sampler stopped");
    let events = machine.engine().subscribe_events();
    let deletes = machine.ceiling.deletes().len();
    let (state, left) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert!(left.is_empty(), "nothing was changed by somebody else, only deleted");
    assert_eq!(machine.ceiling.deletes()[deletes..], [vec!["romOverride00".to_owned()]]);
    assert!(machine.ceiling.key_now().is_empty());
    // The driver loaded the values in this run: pending until it loads again.
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    let journal = machine.journal();
    assert_eq!(journal.deleted_after_load.and_then(|d| d.in_session), Some(THURSDAY));
    assert!(journal.owed.is_none());
    let text = detail(&machine);
    assert!(text.starts_with("the values GPUTuner wrote are no longer all in the GPU's driver key as it wrote them: romOverride00 is still as GPUTuner wrote it; romOverride01 is gone (found by MACHINE\\owner); then MACHINE\\owner removed the override: deleted romOverride00, what was still as GPUTuner wrote it"), "{text}");
    // The event went out with the state afterwards.
    let told: Vec<OverrideStatus> = events
        .try_iter()
        .filter_map(|event| match event {
            EngineEvent::Override { state } => Some(state.status),
            _ => None,
        })
        .collect();
    assert_eq!(told.last(), Some(&OverrideStatus::RemovalPending), "{told:?}");
    // The hold keeps the raised board power maximum down meanwhile.
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
    assert_eq!(machine.limit.current(), Some(175_000));
    // A second Remove has nothing to do.
    let (again, _) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(again.status, OverrideStatus::RemovalPending);
    // The reload lets go of it, and the record stays truthful.
    let (begun, lines) = machine.begin();
    assert_eq!(begun.unwrap_or_else(|e| panic!("{e:?} {lines:?}")).purpose, crate::ceiling::journal::ReloadPurpose::Unload);
    machine.engine().close_hardware(std::time::Duration::from_secs(3));
    machine.ceiling.set_power(Some(driver(175_000, 189_000)));
    machine.limit.drop_own_limit();
    let old = machine.replace_beside(vec![machine.whole()]);
    let lines = machine.engine().override_at_start(false);
    drop(old);
    assert!(has(&lines, "the removal is complete; the override is none"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::None);
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally), "still says what was found");
    assert!(machine.journal().deleted_after_load.is_none() && machine.journal().reload.is_none());
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty(), "nothing to hold any more");
}

#[test]
fn a_value_somebody_else_changed_beside_an_own_one_is_left_named_and_not_checked() {
    let mut machine = two_on_trial("partly-changed");
    let theirs = fake_key_value("romOverride01", 0x104A, 210_000);
    let board = machine.ceiling.key_now().into_iter().find(|v| v.name == "romOverride00").unwrap();
    machine.ceiling.set_key_values(vec![board, theirs.clone()]);
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::RemovedExternally);
    let own: Vec<(String, bool)> = state.key_values.iter().map(|v| (v.name.clone(), v.own)).collect();
    assert_eq!(own, [("romOverride00".to_owned(), true), ("romOverride01".to_owned(), false)]);
    let (state, left) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(left.iter().map(|v| v.data_hex.clone()).collect::<Vec<_>>(), [theirs.data_hex.clone()]);
    assert_eq!(machine.ceiling.key_now(), [theirs.clone()], "theirs stays");
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    assert!(detail(&machine).ends_with("; left alone, because somebody else changed them: romOverride01"), "{}", detail(&machine));
    // After the reload the driver reports their 210 A on the core rail: that
    // field is theirs, and the removal is complete on the board power's.
    machine.begin().0.unwrap();
    machine.engine().close_hardware(std::time::Duration::from_secs(3));
    machine.ceiling.set_power(Some(driver(175_000, 210_000)));
    let old = machine.replace_beside(vec![machine.whole()]);
    let lines = machine.engine().override_at_start(false);
    drop(old);
    assert!(has(&lines, "the removal is complete"), "{lines:?}");
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::None);
    assert!(!state.key_values[0].own, "theirs, as before");
}

#[test]
fn the_closed_case_after_a_start_deletes_nothing_at_start_and_the_users_remove_does() {
    let mut machine = two_on_trial("partly-closed");
    core_gone(&machine);
    // The next start finds it partly gone and closes the journal, deleting
    // nothing.
    let deletes = machine.ceiling.deletes().len();
    let lines = boot_with(&mut machine, FRIDAY, driver(200_000, 189_000));
    assert!(has(&lines, "romOverride01 is gone (found by the service, at start); the override journal is closed as removed externally"), "{lines:?}");
    assert_eq!(machine.ceiling.deletes().len(), deletes, "nothing deleted at start");
    assert_eq!(machine.ceiling.key_now().len(), 1);
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert!(!machine.journal().written.is_empty(), "the written list stays");
    // The state still says what is left, and that it is GPUTuner's own.
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::RemovedExternally);
    assert!(state.key_values[0].own);
    // A later look at start leaves it as it is.
    let again = machine.engine().override_at_start(false);
    assert!(again.iter().all(|line| !line.contains("override on GPU")), "{again:?}");
    let before = detail(&machine);
    // The user's Remove deletes it.
    let (state, left) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert!(left.is_empty());
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    let after = detail(&machine);
    assert!(after.starts_with(&before), "the closing at start is kept: {after}");
    assert!(after.ends_with("then MACHINE\\owner removed the override: deleted romOverride00, what was still as GPUTuner wrote it"), "{after}");
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W"), "held until the driver loads again");
    // The next run of Windows: none.
    boot_with(&mut machine, crate::engine::tests_ceiling_path::SATURDAY, driver(175_000, 189_000));
    assert_eq!(machine.state().status, OverrideStatus::None);
}

#[test]
fn a_removal_that_fails_part_way_is_finished_at_the_next_start_and_is_not_somebody_elses() {
    // Partly gone, and the deletion fails: the journal records it as owed.
    let mut machine = two_on_trial("partly-fails");
    core_gone(&machine);
    machine.ceiling.set_delete_fault(Some(DeleteFault::Fails(gt_core::GpuError::other("refused"))));
    let error = machine.engine().remove_override(&id(), WHO).unwrap_err();
    assert!(matches!(&error, OverrideError::ReadbackMismatch(text) if text.contains("the service deletes what is left of them at its next start")), "{error:?}");
    let owed = machine.journal().owed.expect("owed");
    assert_eq!(owed.how, Closing::RemovedExternally);
    assert!(machine.journal().is_written());
    assert_eq!(machine.state().status, OverrideStatus::RemovedExternally);
    // The next start makes the deletion that is owed first.
    machine.ceiling.set_delete_fault(None);
    let lines = boot_with(&mut machine, FRIDAY, driver(200_000, 189_000));
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending, "the driver holds 200 W");

    // An ordinary removal that failed part-way: one value deleted, the
    // other not. Before, the next start took the rest for somebody else's.
    let mut machine = two_on_trial("ordinary-fails-part-way");
    machine.ceiling.set_delete_fault(Some(DeleteFault::Ignored));
    machine.engine().remove_override(&id(), WHO).unwrap_err();
    assert_eq!(machine.journal().owed.map(|owed| owed.how), Some(Closing::Removed));
    machine.ceiling.set_delete_fault(None);
    core_gone(&machine);
    let lines = boot_with(&mut machine, FRIDAY, driver(200_000, 200_000));
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    assert!(!has(&lines, "closed as removed externally"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::Removed));
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending, "the driver holds the raise");
}

#[test]
fn a_partly_removed_override_the_driver_still_holds_is_held_down() {
    // Brief P38, O1. Open, partly gone, found by the user: held.
    let mut machine = two_on_trial("partly-held-open");
    core_gone(&machine);
    assert_eq!(machine.state().status, OverrideStatus::RemovedExternally);
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
    assert_eq!(machine.limit.current(), Some(175_000));

    // Closed at a start as removed externally, with the board power's value
    // still in the key as written and the driver loading it: held, at that
    // start and at every later one while it stays so.
    let lines = boot_with(&mut machine, FRIDAY, driver(200_000, 189_000));
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert_eq!(machine.state().status, OverrideStatus::RemovedExternally);
    assert!(has(&lines, "it was written at 175.0 W and reads back so"), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000));
    let lines = boot_with(&mut machine, crate::engine::tests_ceiling_path::SATURDAY, driver(200_000, 189_000));
    assert!(has(&lines, "it was written at 175.0 W and reads back so"), "{lines:?}");
    // The key cannot be read: what is left in it is not known, and the
    // driver's report of the written maximum decides alone (until
    // 2026-12-02 nothing was held then).
    machine.ceiling.fail_key(gt_core::GpuError::other("the key cannot be opened"));
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
    machine.ceiling.set_key_values(machine.ceiling.key_now());
    // A driver that does not report the board power maximum this app
    // wrote: nothing held.
    let lines = boot_with(&mut machine, crate::engine::tests_ceiling_path::SATURDAY + 1, driver(210_000, 189_000));
    assert!(!has(&lines, "it was written at"), "{lines:?}");

    // An ordinary removal that fails part-way: the rest of the run.
    let machine = two_on_trial("partly-held-fails");
    machine.ceiling.set_delete_fault(Some(DeleteFault::Ignored));
    machine.engine().remove_override(&id(), WHO).unwrap_err();
    machine.ceiling.set_delete_fault(None);
    core_gone(&machine);
    assert_eq!(machine.state().status, OverrideStatus::RemovedExternally);
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
}

#[test]
fn a_pending_removal_is_not_settled_when_somebody_else_holds_every_name() {
    // Brief P38, O2: the user's Remove deletes the board power's value; the
    // core rail's is somebody else's; the driver still holds the raise.
    let mut machine = two_on_trial("partly-emptied");
    let board = machine.ceiling.key_now().into_iter().find(|v| v.name == "romOverride00").unwrap();
    machine.ceiling.set_key_values(vec![board, fake_key_value("romOverride01", 0x104A, 210_000)]);
    let (state, _) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    // Somebody else then writes a value under the board power's name too:
    // nothing of GPUTuner's is left to judge by.
    let mut key = machine.ceiling.key_now();
    key.push(fake_key_value("romOverride00", 0x100A, 180_000));
    machine.ceiling.set_key_values(key);
    // At the next look the driver reports every touched field at its
    // factory value; before, that was settled as "the removal is complete".
    machine.ceiling.set_power(Some(driver(175_000, 189_000)));
    let lines = machine.engine().override_at_start(false);
    assert!(has(&lines, "whether the driver still holds what GPUTuner deleted is not known (somebody else holds a value under every name GPUTuner wrote (romOverride00, romOverride01) now"), "{lines:?}");
    assert!(!has(&lines, "the removal is complete"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending, "the session rule decides");
    assert!(machine.journal().deleted_after_load.is_some());
    // The next run of Windows ends it, as for every pending removal.
    boot_with(&mut machine, FRIDAY, driver(175_000, 189_000));
    assert_eq!(machine.state().status, OverrideStatus::None);
}

#[test]
fn nothing_left_as_written_is_closed_and_nothing_is_deleted_as_before() {
    let machine = two_on_trial("partly-nothing-left");
    let theirs = vec![fake_key_value("romOverride00", 0x100A, 210_000)];
    machine.ceiling.set_key_values(theirs.clone());
    let deletes = machine.ceiling.deletes().len();
    let (state, left) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(machine.ceiling.deletes().len(), deletes);
    assert_eq!(machine.ceiling.key_now(), theirs);
    assert_eq!(state.status, OverrideStatus::None);
    assert!(machine.journal().deleted_after_load.is_none());
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
}

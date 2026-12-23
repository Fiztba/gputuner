//! The `override` event: sent to the engine's listeners after every change
//! of the override's state on a GPU, by a client's call or by the service
//! itself, with the state as `get_override` gives it, and not when nothing
//! changed. On the fake backend of [`Machine`]: the driver key is a list
//! held in memory, the data folder a fresh folder under the system temp
//! directory. No registry value is created, changed or deleted anywhere,
//! and no hardware is touched.

use std::sync::mpsc::Receiver;

use gt_core::{GpuError, OverrideRequest, OverrideState, OverrideStatus};

use super::tests_ceiling::{id, image};
use super::tests_ceiling_path::{ceiling_request, has, Machine};
use super::tests_override::{TUESDAY, WEDNESDAY, WHO};
use super::tests_override_after::driver_with_max;
use super::Engine;
use crate::ceiling::OverrideError;
use crate::EngineEvent;

/// The engine's listener, with its sampler stopped first, so that the few
/// events a test looks at are not pushed out of the queue by samples.
fn listen(engine: &Engine) -> Receiver<EngineEvent> {
    assert!(engine.shutdown_within(std::time::Duration::from_secs(10)), "the sampler stopped");
    engine.subscribe_events()
}

/// The override states the engine sent since the last look, in order.
fn told(events: &Receiver<EngineEvent>) -> Vec<OverrideState> {
    events
        .try_iter()
        .filter_map(|event| match event {
            EngineEvent::Override { state } => Some(state),
            EngineEvent::Sample(_)
            | EngineEvent::Tuning { .. }
            | EngineEvent::Profiles { .. }
            | EngineEvent::CpuCap { .. }
            | EngineEvent::Budget { .. }
            | EngineEvent::Test { .. } | EngineEvent::Search { .. } => None,
        })
        .collect()
}

/// A restart of Windows into `marker` with the driver reporting the board
/// power maximum at `max_mw`, the service's engine listened to from its
/// first moment, and the decisions at start made.
fn boot_listened(machine: &mut Machine, marker: u64, max_mw: u32) -> (Receiver<EngineEvent>, Vec<String>) {
    machine.ceiling.set_power(Some(driver_with_max(max_mw)));
    machine.limit.drop_own_limit();
    machine.restart_with(marker, vec![machine.whole()]);
    let events = listen(machine.engine());
    let lines = machine.engine().override_at_start(false);
    (events, lines)
}

#[test]
fn each_call_of_a_client_that_changes_the_state_sends_it_and_one_that_does_not_sends_nothing() {
    let machine = Machine::new("event-calls");
    let events = listen(machine.engine());
    // An image taken.
    let bytes = image(5, 4096);
    let taken = machine.engine().put_firmware_image(&id(), &bytes).unwrap();
    assert_eq!(told(&events), [taken.clone()]);
    // An apply, its refusals, a removal and one with nothing to do.
    let written = machine.apply(&OverrideRequest::proof()).unwrap();
    assert_eq!(written.status, OverrideStatus::Written);
    assert_eq!(told(&events), [written.clone()]);
    assert_eq!(told(&events), [], "told once");
    assert_eq!(machine.apply(&OverrideRequest::proof()).unwrap_err(), OverrideError::AlreadyWritten);
    assert!(machine.keep().is_err(), "the proof is not kept");
    assert_eq!(told(&events), [], "nothing changed");
    let (removed, _) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(removed.status, OverrideStatus::None);
    assert_eq!(told(&events), [removed.clone()]);
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(told(&events), [], "a removal with nothing to remove changes nothing");
    // What it carries is what `get_override` gives.
    assert_eq!(removed, machine.state());
}

#[test]
fn an_apply_that_failed_after_changing_the_key_sends_the_state_it_left() {
    let machine = Machine::new("event-failed");
    let events = listen(machine.engine());
    let before = machine.state();
    let fault = GpuError::other("the key is read-only");
    machine.ceiling.set_write_fault(Some(crate::testing::WriteFault::Fails(fault)));
    assert!(matches!(machine.apply(&OverrideRequest::proof()), Err(OverrideError::ReadbackMismatch(_))));
    // The journal was written and closed again: the clients are told the
    // state it left, when that is not the state from before.
    let after = machine.state();
    let expected = if after == before { Vec::new() } else { vec![after] };
    assert_eq!(told(&events), expected);
    // Refused before anything was written: nothing.
    machine.ceiling.set_write_fault(None);
    assert!(machine.apply(&ceiling_request()).is_err());
    assert_eq!(told(&events), []);
}

#[test]
fn the_decisions_at_start_the_check_and_keep_send_what_they_changed() {
    let mut machine = Machine::new("event-service");
    machine.apply(&OverrideRequest::proof()).unwrap();
    // TUESDAY: the first run under the value begins, then its check passes.
    let (events, lines) = boot_listened(&mut machine, TUESDAY, 174_000);
    assert!(has(&lines, "this is the first run of Windows"), "{lines:?}");
    let begun = told(&events);
    assert!(begun.iter().all(|state| *state == machine.state()), "{begun:?}");
    let lines = machine.tick(60);
    assert!(lines.is_empty() && told(&events).is_empty(), "no verdict yet, nothing sent");
    assert!(has(&machine.tick(60), "the proof passed"));
    let checked = told(&events);
    let [state] = &checked[..] else { panic!("one event: {checked:?}") };
    assert_eq!(state.status, OverrideStatus::OnTrial);
    assert!(state.check.as_ref().is_some_and(|check| check.passed));
    assert!(state.proof.as_ref().is_some_and(|proof| proof.passed));
    assert_eq!(*state, machine.state());
    // Removed in this later run: pending.
    let (pending, _) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(pending.status, OverrideStatus::RemovalPending);
    assert_eq!(told(&events), [pending]);
    // WEDNESDAY: the removal is done with; a decision that changes nothing
    // sends nothing.
    let (events, _) = boot_listened(&mut machine, WEDNESDAY, 175_000);
    assert_eq!(told(&events), []);
    assert_eq!(machine.state().status, OverrideStatus::None);
}

#[test]
fn a_first_run_that_did_not_end_in_order_is_removed_at_start_and_sent() {
    let mut machine = Machine::new("event-at-start");
    machine.apply(&OverrideRequest::proof()).unwrap();
    let (_, lines) = boot_listened(&mut machine, TUESDAY, 174_000);
    assert!(has(&lines, "this is the first run of Windows"), "{lines:?}");
    // WEDNESDAY, with the first run's record still in progress.
    let (events, lines) = boot_listened(&mut machine, WEDNESDAY, 174_000);
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    let sent = told(&events);
    let [state] = &sent[..] else { panic!("one event: {sent:?}") };
    // Deleted after the driver loaded it: pending until Windows starts
    // again, and closed as removed at start.
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    assert_eq!(machine.closed_how(), Some(crate::ceiling::journal::Closing::RemovedAtStart));
    assert!(state.key_values.is_empty());
    assert_eq!(*state, machine.state());
}

#[test]
fn keep_and_a_removal_by_the_hold_send_the_state() {
    let mut machine = Machine::new("event-hold");
    machine.ceiling_on_trial();
    let events = listen(machine.engine());
    let kept = machine.keep().unwrap();
    assert_eq!(kept.status, OverrideStatus::Kept);
    assert_eq!(told(&events), [kept.clone()]);
    assert!(machine.keep().is_err(), "kept already");
    assert_eq!(told(&events), []);
    // The hold cannot hold three times in a row: the override goes. (A
    // missing map no longer makes it fail: the journal's factory maximum
    // answers, brief P38, O4.)
    machine.limit.drop_own_limit();
    machine.limit.fail_next_writes(3, GpuError::other("the driver refused the limit"));
    machine.hold();
    machine.hold();
    assert_eq!(told(&events), [], "a hold that only fails changes nothing");
    let lines = machine.hold();
    assert!(has(&lines, "the override journal is closed as unexpected"), "{lines:?}");
    let sent = told(&events);
    let [state] = &sent[..] else { panic!("one event: {sent:?}") };
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    assert_eq!(machine.closed_how(), Some(crate::ceiling::journal::Closing::Unexpected));
    assert_eq!(*state, machine.state());
}

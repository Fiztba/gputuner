//! The override after a start of Windows in Safe Mode, as an engine sees it
//! at the next start: the removal in Safe Mode closes the journal as
//! `removed_in_safe_mode`, which the state shows until the next apply, the
//! removal answers with the state, and an apply is made from it as from the
//! other closed states. A partly removed override (closed as
//! `removed_externally`, a value still as written) removed in Safe Mode or
//! offline is read as after `remove_override`, and a deletion it could not
//! make is made at the next start. On the fake backend and a class key in memory over
//! its driver key: no registry value is created, changed or deleted
//! anywhere.

use gt_core::{OverrideRequest, OverrideStatus, PowerReading};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY, SATURDAY};
use super::tests_override::{proof_value, TUESDAY, WEDNESDAY, WHO};
use super::tests_override_after::{After, THURSDAY};
use crate::ceiling::journal::{Closing, JournalStatus};
use crate::ceiling::offline::SAFE_MODE_WHO;
use crate::ceiling::{remove_overrides_in_safe_mode, remove_overrides_offline_with};
use crate::testing::{fake_policies, CeilingRegistry};

#[test]
fn an_override_removed_in_safe_mode_shows_so_until_the_next_apply() {
    let mut rig = After::new("safe-mode-closure");
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    // Windows starts in Safe Mode on TUESDAY: no engine, no backend.
    let registry = CeilingRegistry::new(rig.ceiling.clone(), 0x10DE, 0x2860, Some(TUESDAY));
    let report = remove_overrides_in_safe_mode(&rig.dir, &test_trust(), &registry);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(registry.deleted(), ["romOverride00"]);
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::RemovedInSafeMode));

    // The next normal start: the state says what happened, the decisions at
    // start have nothing to do, and a removal answers with the state.
    let lines = rig.restart(WEDNESDAY);
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(rig.state().status, OverrideStatus::RemovedInSafeMode);
    let (state, left) = rig.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!((state.status, left.len()), (OverrideStatus::RemovedInSafeMode, 0));
    assert!(rig.engine().keep_override(&id(), WHO).is_err(), "nothing to keep");

    // An apply is made from it, as from the other closed states.
    rig.restart(THURSDAY);
    let state = rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::Written);
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
}

// A partly removed override (brief P43-O): two ceilings on trial, the core
// rail's value deleted by somebody else, and the journal closed as
// `removed_externally` at the next start with the board power's value still
// in the key as written. The ways out that need no engine delete that value
// as `remove_override` does, and an engine reads the same thing afterwards.

/// Two ceilings: the board power at 200 W (`romOverride00`) and the core
/// rail at 200 A (`romOverride01`).
fn two_ceilings() -> OverrideRequest {
    OverrideRequest {
        power_ceiling_mw: Some(200_000),
        core_rail_ceiling_ma: Some(200_000),
        acknowledged: vec![gt_core::OverrideWarningId::AdapterRating],
        ..OverrideRequest::default()
    }
}

/// The driver's policies with the board power maximum at `board_mw` and the
/// core rail's at `rail_ma`.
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

/// The two ceilings on trial in THURSDAY; somebody else deletes the core
/// rail's value; the start in FRIDAY closes the journal as removed
/// externally, deleting nothing. Returns the closing's sentence.
fn partly_closed(machine: &mut Machine) -> String {
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    machine.boot(WEDNESDAY, 175_000);
    machine.switch(true);
    machine.apply(&two_ceilings()).unwrap();
    boot_with(machine, THURSDAY, driver(200_000, 200_000));
    assert!(has(&machine.tick(120), "the check passed"));
    let board = machine.ceiling.key_now().into_iter().find(|v| v.name == "romOverride00").unwrap();
    machine.ceiling.set_key_values(vec![board]);
    boot_with(machine, FRIDAY, driver(200_000, 189_000));
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert_eq!(machine.state().status, OverrideStatus::RemovedExternally);
    match machine.journal().status {
        JournalStatus::Closed { detail, .. } => detail,
        other => panic!("not closed: {other:?}"),
    }
}

#[test]
fn a_partly_removed_override_removed_in_safe_mode_is_read_as_after_remove_override() {
    let mut machine = Machine::new("safe-mode-partly");
    let found = partly_closed(&mut machine);
    // Windows starts in Safe Mode on SATURDAY: no engine, no backend.
    let registry = CeilingRegistry::new(machine.ceiling.clone(), 0x10DE, 0x2860, Some(SATURDAY));
    let report = remove_overrides_in_safe_mode(&machine.dir, &test_trust(), &registry);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(registry.deleted(), ["romOverride00"]);
    assert!(machine.ceiling.key_now().is_empty());
    let journal = machine.journal();
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally), "the closing stays");
    assert!(journal.owed.is_none() && journal.deleted_after_load.is_none());
    let JournalStatus::Closed { detail, .. } = &journal.status else { unreachable!() };
    assert_eq!(
        *detail,
        format!(
            "{found}; then {SAFE_MODE_WHO} removed the override: deleted romOverride00, what was \
             still as GPUTuner wrote it"
        )
    );
    // The next normal start: nothing to do, the override is none, and the
    // hold has nothing to hold.
    let lines = boot_with(&mut machine, SATURDAY + 1, driver(175_000, 189_000));
    assert!(!has(&lines, "deleted"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::None);
    let (state, left) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!((state.status, left.len()), (OverrideStatus::None, 0));
}

#[test]
fn a_partly_removed_override_removed_offline_in_a_later_run_is_pending_until_the_driver_loads() {
    let mut machine = Machine::new("offline-partly");
    partly_closed(&mut machine);
    // The offline removal, from an administrator terminal, in FRIDAY: the
    // driver loaded the board power's value in this run.
    let registry = CeilingRegistry::new(machine.ceiling.clone(), 0x10DE, 0x2860, Some(FRIDAY));
    let report = remove_overrides_offline_with(&machine.dir, &test_trust(), false, &registry);
    assert!(report.is_complete() && report.restart_needed, "{:?}", report.lines());
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert_eq!(machine.journal().deleted_after_load.and_then(|d| d.in_session), Some(FRIDAY));
    // The engine of this run reads it as after `remove_override`: pending,
    // and the raised board power maximum held down meanwhile.
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W"), "held until the driver loads again");
    // The next run of Windows: none.
    boot_with(&mut machine, SATURDAY, driver(175_000, 189_000));
    assert_eq!(machine.state().status, OverrideStatus::None);
}

#[test]
fn a_deletion_owed_by_the_removal_in_safe_mode_is_made_at_the_next_start() {
    let mut machine = Machine::new("safe-mode-partly-owed");
    let found = partly_closed(&mut machine);
    let registry = CeilingRegistry::new(machine.ceiling.clone(), 0x10DE, 0x2860, Some(SATURDAY));
    registry.fail_deleting("romOverride00");
    let report = remove_overrides_in_safe_mode(&machine.dir, &test_trust(), &registry);
    assert!(!report.is_complete());
    assert_eq!(machine.ceiling.key_now().len(), 1, "still there");
    let owed = machine.journal().owed.expect("owed");
    assert_eq!(owed.how, Closing::RemovedExternally);
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert_eq!(machine.state().status, OverrideStatus::RemovedExternally, "still its own");
    // The next normal start makes the deletion that is owed, before
    // anything else, and the journal stays closed as removed externally.
    let lines = boot_with(&mut machine, SATURDAY + 1, driver(200_000, 189_000));
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    let journal = machine.journal();
    assert_eq!(machine.closed_how(), Some(Closing::RemovedExternally));
    assert!(journal.owed.is_none());
    let JournalStatus::Closed { detail, .. } = &journal.status else { unreachable!() };
    assert!(detail.starts_with(&format!("{SAFE_MODE_WHO} removed the override after somebody else had removed or changed part of it: {found}")), "{detail}");
    // The driver loaded the value at this start: pending until it loads again.
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
}

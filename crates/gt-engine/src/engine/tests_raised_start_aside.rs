//! One crash under a raised start-up apply is set aside once. Recovery
//! finds the raised journal entry the crash left and sets it aside; the
//! boot guard then finds the record of the same start-up apply "in
//! progress" from the earlier run of Windows. Until 2026-12-02 it set the
//! same profile aside a second time and wrote a second incident over the
//! first. On the machine of `tests_ceiling_path`; no registry value is
//! touched and no hardware is written but the fake's.

use gt_core::{IncidentKind, ProfileState};

use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY, SATURDAY};
use super::tests_raised_start::kept_and_marked;
use crate::tuning::FOUND_AT_START;

#[test]
fn a_crash_under_a_raised_start_up_apply_is_set_aside_once() {
    let mut machine = Machine::new("raised-start-aside-once");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    assert!(has(&machine.engine().start_up_apply(), "was applied"));
    // The machine goes down within the two minutes.
    let lines = machine.service_start(SATURDAY, 200_000);
    assert!(has(&lines, "safeguard for g0"), "recovery sets the entry aside: {lines:?}");
    let after_recovery = machine.engine().tuning_state(&id()).last_incident.expect("an incident");
    assert_eq!(after_recovery.kind, IncidentKind::SetAside);
    let detail = machine.profile(&raised.id).state_detail;

    let writes = machine.limit.writes();
    let lines = machine.engine().start_up_apply();
    assert!(!has(&lines, "safeguard for g0"), "set aside a second time: {lines:?}");
    assert!(
        has(&lines, "was set aside already at this start, by the recovery of the tuning journal"),
        "{lines:?}"
    );
    assert_eq!(machine.limit.writes(), writes, "nothing was applied");
    // The incident and the profile are recovery's, written once.
    let incident = machine.engine().tuning_state(&id()).last_incident.expect("an incident");
    assert_eq!(incident, after_recovery);
    assert!(incident.detail.contains(FOUND_AT_START), "{}", incident.detail);
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Suspect, false));
    assert_eq!(after.state_detail, detail);
    assert_eq!(machine.start_record(), None, "the record is cleared");

    // The start after that has nothing left to trip on.
    machine.service_start(SATURDAY + 1, 200_000);
    let lines = machine.engine().start_up_apply();
    assert!(!has(&lines, "boot guard"), "{lines:?}");
}

/// The boot guard still sets aside on its own a raised start-up apply whose
/// journal entry recovery did not find (the record was written, and the
/// machine went down before the apply's entry was).
#[test]
fn the_boot_guard_alone_still_sets_a_raised_start_up_apply_aside() {
    let mut machine = Machine::new("raised-start-aside-guard");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    assert!(has(&machine.engine().start_up_apply(), "was applied"));
    // Only the record is left: the entry is gone from the journal.
    let mut journal = crate::tuning::store::load_journal(&machine.dir, &super::tests::test_trust()).unwrap();
    journal.close_entry(&id());
    crate::tuning::store::save_journal(&machine.dir, &super::tests::test_trust(), &journal).unwrap();
    let lines = machine.service_start(SATURDAY, 200_000);
    assert!(!has(&lines, "safeguard for g0"), "{lines:?}");
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "safeguard for g0"), "{lines:?}");
    assert!(has(&lines, "the boot guard found that the start-up apply which brought it"), "{lines:?}");
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Suspect, false));
}

//! Windows shuts down while the engine in use is closed for a display
//! adapter's restart. A raised limit (above its control's factory maximum)
//! that is applied then cannot be put back (the engine has closed its
//! hardware), and its journal entry, left behind, would be taken at the next
//! start for the sign of a run that did not end in an orderly way: the
//! profile set aside, suspect, its start mark lost, although the user did
//! nothing but shut down. On the machine of `tests_ceiling_path` (fake
//! backend, data folder under the system temp directory); no registry value
//! is touched and no hardware is written but the fake's.

use std::time::Duration;

use gt_core::{IncidentKind, ProfileState, TuningStatus};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY, SATURDAY};
use super::tests_raised_start::{kept_and_marked, power_limit};
use crate::profiles::store::StartPhase;
use crate::profiles::Settle;
use crate::tuning::store::load_journal;
use crate::ApplyLevel::{Override, Tune};

const LIMIT: Duration = Duration::from_secs(3);

/// What the service's stop does at a shutdown of Windows while the engine
/// in use is closed (`settle_while_closed` in the service, with the call
/// the lead adds for this brief), and the end of the stop. Returns the
/// lines of the call this brief adds.
fn shutdown_while_closed(machine: &Machine) -> Vec<String> {
    let engine = machine.engine();
    engine.settle_start_up_apply(Settle::Stopped);
    engine.settle_override_first_runs_at_stop();
    let lines = engine.settle_tuning_at_shutdown_while_closed();
    engine.write_what_is_behind(true);
    lines
}

#[test]
fn a_raised_kept_profile_keeps_its_mark_through_a_shutdown_while_closed() {
    let mut machine = Machine::new("close-shutdown-raised");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));
    machine.engine().close_hardware(LIMIT);
    let writes = machine.limit.writes();
    let lines = shutdown_while_closed(&machine);
    assert_eq!(machine.limit.writes(), writes, "nothing was written");
    // What the journal says is true: nothing was put back.
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.starts_with("stopping: Windows is shutting down while the engine has closed its hardware for a display adapter's restart"), "{line}");
    assert!(line.contains("was not put back"), "{line}");
    assert!(!line.contains("was put back"), "{line}");
    let journal = load_journal(&machine.dir, &test_trust()).unwrap();
    assert!(journal.entry(&id()).is_none(), "the entry is closed");
    let incident = journal.incident(&id()).expect("an incident").clone();
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert!(incident.detail.contains("nothing was put back"), "{}", incident.detail);
    assert!(incident.detail.contains("the driver's default"), "{}", incident.detail);
    let profile = machine.profile(&raised.id);
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Kept, true));

    // The next start of Windows: nothing is set aside, and the profile is
    // applied at start again.
    let lines = machine.service_start(FRIDAY, 200_000);
    assert!(!has(&lines, "safeguard"), "{lines:?}");
    let profile = machine.profile(&raised.id);
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Kept, true));
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "was applied: the power limit of 190.0 W"), "{lines:?}");
}

#[test]
fn a_raised_start_up_apply_inside_its_two_minutes_is_stopped_and_applied_again() {
    let mut machine = Machine::new("close-shutdown-start-up");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    assert!(has(&machine.engine().start_up_apply(), "was applied"));
    machine.engine().close_hardware(LIMIT);
    shutdown_while_closed(&machine);
    assert_eq!(machine.start_record(), Some((StartPhase::Stopped, true)));
    let lines = machine.service_start(SATURDAY, 200_000);
    assert!(!has(&lines, "safeguard"), "{lines:?}");
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "was applied: the power limit of 190.0 W"), "{lines:?}");
    let profile = machine.profile(&raised.id);
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Kept, true));
}

#[test]
fn a_raised_profile_on_trial_is_untested_again_as_after_a_put_back() {
    let mut machine = Machine::new("close-shutdown-on-trial");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    let raised = engine
        .put_profile_as(&super::tests_raised_start::draft("Raised", 190_000, false), Override)
        .unwrap();
    engine.apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(machine.profile(&raised.id).state, ProfileState::OnTrial);
    engine.close_hardware(LIMIT);
    shutdown_while_closed(&machine);
    assert_eq!(machine.profile(&raised.id).state, ProfileState::Untested);
    let lines = machine.service_start(FRIDAY, 200_000);
    assert!(!has(&lines, "safeguard"), "{lines:?}");
    assert_eq!(machine.profile(&raised.id).state, ProfileState::Untested);
}

#[test]
fn values_at_or_below_the_factory_maximum_are_left_to_the_next_start_as_an_open_engine_leaves_them() {
    let mut machine = Machine::new("close-shutdown-within");
    machine.ceiling_on_trial();
    machine.engine().apply(&id(), &power_limit(160_000), Tune).unwrap();
    machine.engine().close_hardware(LIMIT);
    let lines = shutdown_while_closed(&machine);
    assert!(lines.is_empty(), "{lines:?}");
    let journal = load_journal(&machine.dir, &test_trust()).unwrap();
    assert!(journal.entry(&id()).is_some(), "the entry stays for the next start's recovery");
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::Applied);
}

#[test]
fn an_open_engine_is_not_touched_its_stop_puts_back() {
    let mut machine = Machine::new("close-shutdown-open");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    assert!(machine.engine().settle_tuning_at_shutdown_while_closed().is_empty());
    assert!(machine.engine().holds_raised_limit(&id()));
    assert_eq!(machine.limit.current(), Some(190_000));
}

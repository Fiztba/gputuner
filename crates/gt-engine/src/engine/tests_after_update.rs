//! What was applied before an update is applied again, through the engine,
//! on fake controls that live in memory: what comes back and what stays
//! off, that only the service that replaced the one that left the note goes
//! by it, once, and what the boot guard and the power source make of it. No
//! service is installed and no hardware is touched.

use gt_core::{
    Automatic, IncidentKind, OverrideStatus, ProfileState, TuningSource, TuningStatus, TuningValues,
};

use super::tests::test_trust;
use super::tests_ceiling_path::{has, Machine, FRIDAY};
use super::tests_raised_start::{kept_and_marked, marked};
use super::tests_startup::{MONDAY, TUESDAY};
use super::tests_switching::{clock, power, Laptop};
use super::tests_tuning::id;
use crate::profiles::store::{load_applied_at_stop, save_applied_at_stop, AppliedAtStop, StartPhase};
use crate::profiles::APPLIED_AT_STOP_FILE;
use crate::{ApplyLevel, Settle};

/// The process the service before the update ran in.
const OLD: u32 = 4712;

fn note(dir: &std::path::Path) -> AppliedAtStop {
    load_applied_at_stop(dir, &test_trust()).unwrap()
}

#[test]
fn a_kept_profile_applied_by_hand_is_applied_again_under_the_boot_guard() {
    let (laptop, fast, _) = Laptop::new("update-kept");
    laptop.engine.apply_profile(&id(), &fast.id, ApplyLevel::Tune).unwrap();
    assert_eq!(laptop.applied().1, Some(TuningSource::Profile));
    let (laptop, lines) = laptop.updated(OLD, MONDAY, Some(OLD));
    let said = format!("after the update, g0: the profile `Fast` ({}) was applied: the memory", fast.id);
    assert!(lines.len() == 1 && lines[0].starts_with(&said), "{lines:?}");
    let source = Some(TuningSource::AfterUpdate);
    assert_eq!(laptop.applied(), (Some(fast.id.clone()), source, Some(clock(150_000))));
    assert_eq!(laptop.state().last_incident, None);
    assert_eq!(laptop.profile(&fast.id).state, ProfileState::Kept);
    // Used once.
    assert_eq!(note(&laptop.dir), AppliedAtStop::default());

    // Watched for its two minutes: a machine that goes down inside them
    // finds the profile suspect, and nothing applied.
    assert_eq!(laptop.engine.start_up_applies_pending(), 1);
    let (laptop, _) = laptop.crashed(true);
    assert_eq!(laptop.state().status, TuningStatus::None);
    assert_eq!(laptop.profile(&fast.id).state, ProfileState::Suspect);
    laptop.finish();
}

#[test]
fn one_update_after_another_and_a_settled_apply_change_nothing_about_it() {
    let (laptop, fast, _) = Laptop::new("update-again");
    laptop.engine.apply_profile(&id(), &fast.id, ApplyLevel::Tune).unwrap();
    let (laptop, _) = laptop.updated(OLD, MONDAY, Some(OLD));
    let settled = laptop.engine.settle_start_up_apply(Settle::Survived);
    assert!(has(&settled, "is recorded as survived"), "{settled:?}");
    let (laptop, lines) = laptop.updated(OLD + 1, MONDAY, Some(OLD + 1));
    assert!(has(&lines, "after the update, g0: the profile `Fast`"), "{lines:?}");
    assert_eq!(laptop.applied().1, Some(TuningSource::AfterUpdate));
    laptop.finish();
}

#[test]
fn only_the_service_that_replaced_it_in_the_same_run_of_windows_goes_by_the_note() {
    for (tag, session, replaces) in [
        ("update-plain", MONDAY, None),
        ("update-other", MONDAY, Some(OLD + 1)),
        ("update-anew", TUESDAY, Some(OLD)),
    ] {
        let (laptop, _, quiet) = Laptop::new(tag);
        // Marked for the battery only: the start itself applies nothing of it.
        laptop.engine.apply_profile(&id(), &quiet.id, ApplyLevel::Tune).unwrap();
        let (laptop, lines) = laptop.updated(OLD, session, replaces);
        assert!(!has(&lines, "after the update"), "{tag}: {lines:?}");
        assert_ne!(laptop.applied().0, Some(quiet.id.clone()), "{tag}");
        laptop.finish();
    }
}

#[test]
fn a_note_that_was_used_is_not_used_again() {
    let (laptop, _, quiet) = Laptop::new("update-once");
    laptop.engine.apply_profile(&id(), &quiet.id, ApplyLevel::Tune).unwrap();
    let (laptop, _) = laptop.updated(OLD, MONDAY, Some(OLD));
    assert_eq!(laptop.applied().0, Some(quiet.id));
    // The new service fails and is started with the same arguments.
    laptop.engine.revert(&id()).unwrap();
    let (laptop, lines) = laptop.started_again(MONDAY, Some(OLD));
    assert!(!has(&lines, "after the update"), "{lines:?}");
    assert_eq!(laptop.state().status, TuningStatus::None);
    laptop.finish();
}

#[test]
fn a_profile_on_trial_stays_off_without_an_incident() {
    let (laptop, _, quiet) = Laptop::new("update-trial");
    let draft = gt_core::ProfileDraft {
        id: None,
        name: "New".into(),
        gpu: Some(id()),
        values: power(120_000),
        automatic: Automatic::NONE,
    };
    let new = laptop.engine.put_profile(&draft).unwrap();
    laptop.engine.apply_profile(&id(), &new.id, ApplyLevel::Tune).unwrap();
    assert_eq!(laptop.profile(&new.id).state, ProfileState::OnTrial);
    let (laptop, lines) = laptop.updated(OLD, MONDAY, Some(OLD));
    let said = format!("the profile `New` ({}) is not applied again: it is untested", new.id);
    assert!(has(&lines, &said), "{lines:?}");
    assert_eq!((laptop.state().status, laptop.state().last_incident), (TuningStatus::None, None));

    // Kept without a stability test: the user said it is good.
    laptop.engine.apply_profile(&id(), &new.id, ApplyLevel::Tune).unwrap();
    laptop.engine.keep(&id()).unwrap();
    let (laptop, _) = laptop.updated(OLD, MONDAY, Some(OLD));
    assert_eq!(laptop.applied(), (Some(new.id), Some(TuningSource::AfterUpdate), Some(power(120_000))));
    assert_eq!(laptop.profile(&quiet.id).state, ProfileState::Kept);
    laptop.finish();
}

#[test]
fn values_set_by_hand_come_back_when_they_cannot_make_the_gpu_unstable() {
    let (laptop, ..) = Laptop::new("update-hand");
    laptop.engine.apply(&id(), &power(130_000), ApplyLevel::Tune).unwrap();
    let (laptop, lines) = laptop.updated(OLD, MONDAY, Some(OLD));
    let said = "after the update, g0: what was set by hand was applied again: the power limit of 130.0 W";
    assert_eq!(lines, [said]);
    assert_eq!(laptop.applied(), (None, Some(TuningSource::Manual), Some(power(130_000))));
    assert_eq!(laptop.engine.start_up_applies_pending(), 0);

    // With a clock in it, all of it stays off.
    let both = TuningValues { power_limit_mw: Some(130_000), ..clock(100_000) };
    laptop.engine.apply(&id(), &both, ApplyLevel::Tune).unwrap();
    let (laptop, lines) = laptop.updated(OLD, MONDAY, Some(OLD));
    assert!(has(&lines, "what was set by hand is not applied again: it holds a clock"), "{lines:?}");
    assert_eq!((laptop.state().status, laptop.state().last_incident), (TuningStatus::None, None));
    assert_eq!(laptop.controls.power_limit().current(), Some(175_000));
    laptop.finish();
}

#[test]
fn with_nothing_applied_there_is_no_note() {
    let (laptop, ..) = Laptop::new("update-nothing");
    let (laptop, lines) = laptop.updated(OLD, MONDAY, Some(OLD));
    assert!(!laptop.dir.join(APPLIED_AT_STOP_FILE).exists());
    assert!(!has(&lines, "after the update"), "{lines:?}");
    laptop.finish();
}

#[test]
fn what_the_service_had_applied_keeps_where_it_came_from_and_follows_the_plug() {
    let (laptop, fast, quiet) = Laptop::new("update-plug");
    laptop.on(false, 11);
    laptop.on(true, 11);
    assert_eq!(laptop.applied().1, Some(TuningSource::PluggedIn));
    // The plug is pulled while the update runs.
    laptop.feed(false);
    let (laptop, lines) = laptop.updated(OLD, MONDAY, Some(OLD));
    assert!(has(&lines, "after the update, g0: the profile `Fast`"), "{lines:?}");
    assert_eq!(laptop.applied().0, Some(fast.id));
    assert_eq!(laptop.applied().1, Some(TuningSource::PluggedIn));
    // As at any other time, ten seconds later.
    assert_eq!(laptop.on(false, 10), Vec::<String>::new());
    assert!(has(&laptop.on(false, 1), "went on battery, and the profile `Quiet`"));
    assert_eq!(laptop.applied().0, Some(quiet.id));
    laptop.finish();
}

#[test]
fn a_raised_profile_comes_back_only_under_a_ceiling_in_force() {
    for in_force in [true, false] {
        let mut machine = Machine::new(if in_force { "update-raised" } else { "update-lowered" });
        machine.ceiling_on_trial();
        let raised = kept_and_marked(&machine);
        // Not marked: only the update brings it back, which needs no mark.
        machine.engine().put_profile_as(&marked(&raised, false), ApplyLevel::Override).unwrap();
        machine.service_start(FRIDAY, 200_000);
        let applied = machine.engine().apply_profile(&id(), &raised.id, ApplyLevel::Tune);
        assert!(applied.is_ok(), "a kept one needs `tune` only: {applied:?}");
        assert_eq!(machine.engine().note_applied_at_stop(OLD), None);
        machine.engine().revert(&id()).unwrap();
        if !in_force {
            machine.engine().remove_override(&id(), super::tests_override::WHO).unwrap();
        }
        machine.service_start(FRIDAY, 200_000);
        machine.engine_mut().set_replaces(OLD);
        let writes = machine.limit.writes().len();
        let lines = machine.engine().start_up_apply();
        let state = machine.engine().tuning_state(&id());
        if in_force {
            assert_eq!(machine.state().status, OverrideStatus::OnTrial);
            assert!(has(&lines, "was applied: the power limit of 190.0 W"), "{lines:?}");
            assert_eq!(state.status, TuningStatus::Applied);
            assert_eq!(state.source, Some(TuningSource::AfterUpdate));
            assert_eq!(machine.start_record(), Some((StartPhase::InProgress, true)));
        } else {
            assert!(has(&lines, "is not applied again: it holds the power limit of 190.0 W"), "{lines:?}");
            assert_eq!(machine.limit.writes().len(), writes);
            // The user can expect it to be in force: said, not only logged.
            let kind = state.last_incident.map(|incident| incident.kind);
            assert_eq!(kind, Some(IncidentKind::StartApplyRefused));
            assert_eq!(machine.profile(&raised.id).state, ProfileState::Kept);
        }
    }
}

#[test]
fn a_gpu_that_is_gone_is_named_in_the_log() {
    let (laptop, _, quiet) = Laptop::new("update-no-gpu");
    laptop.engine.apply_profile(&id(), &quiet.id, ApplyLevel::Tune).unwrap();
    laptop.stopped(OLD);
    let mut left = note(&laptop.dir);
    left.gpus[0].gpu = gt_core::GpuId::new("g9");
    save_applied_at_stop(&laptop.dir, &test_trust(), &left).unwrap();
    let (laptop, lines) = laptop.started_again(MONDAY, Some(OLD));
    let said = "after the update, g9: what was applied is not applied again: this GPU was not found";
    assert!(has(&lines, said), "{lines:?}");
    assert_eq!(laptop.state().status, TuningStatus::None);
    laptop.finish();
}

#[test]
fn a_profile_that_is_no_longer_stored_stays_off() {
    let (laptop, _, quiet) = Laptop::new("update-gone");
    laptop.engine.apply_profile(&id(), &quiet.id, ApplyLevel::Tune).unwrap();
    laptop.stopped(OLD);
    laptop.engine.delete_profile(&quiet.id).unwrap();
    let (laptop, lines) = laptop.started_again(MONDAY, Some(OLD));
    assert!(has(&lines, "it is no longer stored"), "{lines:?}");
    assert_eq!(laptop.state().status, TuningStatus::None);
    laptop.finish();
}

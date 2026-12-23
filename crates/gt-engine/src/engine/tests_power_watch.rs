//! The watch over an applied power limit and platform power budget, and
//! what a new run of the service does with a journal entry that names them.
//! On fake controls; no hardware is touched.

use gt_core::{IncidentKind, ProfileDraft, ProfileState, TuningState, TuningStatus, TuningValues};

use super::tests_power::{both, power, power_rig, PowerRig, BUDGET, LIMIT};
use super::tests_tuning::{id, tuning_events};
use super::*;
use crate::tuning::{DROPPED_ON_TRIAL, LEFT_UNWATCHED};

impl PowerRig {
    /// Stores a new profile for `g0` that holds `values`.
    pub(super) fn save(&self, name: &str, values: TuningValues) -> gt_core::Profile {
        let draft = ProfileDraft {
            id: None,
            name: name.into(),
            gpu: Some(id()),
            values,
            automatic: gt_core::Automatic::NONE,
        };
        self.engine.put_profile(&draft).unwrap()
    }

    /// The state of the profile with this id, and its reason.
    pub(super) fn profile_state(&self, profile: &str) -> (ProfileState, Option<String>) {
        let found = self.engine.profiles().into_iter().find(|listed| listed.id == profile);
        let found = found.expect("the profile is listed");
        (found.state, found.state_detail)
    }

    /// The one line recovery returns for the one entry.
    pub(super) fn recover(&self) -> String {
        let mut lines = self.engine.recover_tuning_at_start();
        assert_eq!(lines.len(), 1, "{lines:?}");
        lines.remove(0)
    }

    /// Checks that the entry is closed, nothing is applied and `kind` is the
    /// newest incident, in memory and on disk; returns its detail.
    pub(super) fn closed_with(&self, kind: IncidentKind) -> String {
        let state = self.state();
        assert_eq!(state.status, TuningStatus::None);
        assert!(state.applied.is_none() && state.before.is_none());
        let incident = state.last_incident.expect("an incident");
        assert_eq!(incident.kind, kind);
        let journal = self.journal();
        assert!(journal.entries.is_empty(), "{journal:?}");
        assert_eq!(journal.incident(&id()), Some(&incident));
        incident.detail
    }
}

/// A service run that lowered both (100 W and 200 W) and then ended
/// without putting them back; the rig that comes back is the next run,
/// before recovery.
fn after_a_crash(name: &str) -> PowerRig {
    let first = power_rig(name);
    first.apply(both(100_000, 200_000)).unwrap();
    let next = first.restarted();
    next.written();
    next
}

#[test]
fn the_watch_notices_a_power_limit_the_platform_changed_and_writes_nothing() {
    let rig = power_rig("power-dropped");
    rig.apply(power(Some(150_000), None)).unwrap();
    rig.written();
    let events = rig.engine.subscribe_events();
    // Still there: nothing to report.
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.state().status, TuningStatus::Applied);
    // Something else sets the power limit behind the engine's back.
    rig.controls.power_limit().set_current(170_000);
    let dropped = rig.engine.check_applied();
    let [state] = &dropped[..] else { panic!("one GPU dropped: {dropped:?}") };
    assert_eq!(state.status, TuningStatus::None);
    assert!(state.applied.is_none() && state.before.is_none());
    let incident = state.last_incident.as_ref().expect("an incident");
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "the power limit reads 170.0 W where 150.0 W was applied: the driver was reset or \
         another program changed it"
    );
    // Nothing was written, the entry is closed, and the listeners are told.
    assert!(rig.written().is_empty());
    assert_eq!(rig.held(), (Some(170_000), Some(305_000)));
    assert!(rig.journal().entries.is_empty());
    assert_eq!(tuning_events(&events), dropped);
    // Reported once, and never applied again by itself.
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.control(LIMIT).applied, None);
    assert_eq!(rig.held(), (Some(170_000), Some(305_000)));
    rig.finish();
}

#[test]
fn one_changed_value_of_an_apply_by_hand_puts_the_others_back_and_leaves_itself_alone() {
    let rig = power_rig("power-dropped-one");
    rig.apply(both(150_000, 250_000)).unwrap();
    rig.written();
    let events = rig.engine.subscribe_events();
    // The platform changes the GPU target and leaves the budget alone.
    rig.controls.power_limit().set_current(170_000);
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty(), "not the line that says nothing was written: {dropped:?}");
    let detail = rig.closed_with(IncidentKind::Dropped);
    assert_eq!(
        detail,
        "the power limit reads 170.0 W where 150.0 W was applied: the driver was reset or \
         another program changed it; the platform power budget of 250.0 W, applied with it, was \
         put back to 305.0 W"
    );
    assert_eq!(lines, [format!("tuning: part of what was applied to GPU g0 is gone: {detail}")]);
    // The budget is put back; what somebody else set is not written over.
    assert_eq!(rig.written(), [(BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(170_000), Some(305_000)));
    assert_eq!(tuning_events(&events), [rig.state()], "told once");
    assert!(rig.engine.check_applied().is_empty());
    rig.finish();

    // The put-back fails: the budget stays applied and can be reverted.
    let rig = power_rig("power-dropped-stuck");
    rig.apply(both(150_000, 250_000)).unwrap();
    rig.controls.power_limit().set_current(170_000);
    rig.controls.budget().fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let (_, lines) = rig.engine.check_applied_logged();
    assert!(
        lines[0].ends_with(
            "the platform power budget of 250.0 W, applied with it, could not be put back to \
             305.0 W: the platform power budget: the driver did not accept the write (NVAPI \
             failed with vendor status -5); the platform power budget of 250.0 W stays applied \
             and a revert can be tried again"
        ),
        "{lines:?}"
    );
    let state = rig.state();
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::PutBackFailed);
    assert_eq!((state.applied, state.before), (Some(power(None, Some(250_000))), Some(power(None, Some(305_000)))));
    assert!(rig.engine.check_applied().is_empty(), "watched, and still there");
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(None, Some(305_000)));
    assert_eq!(rig.held(), (Some(170_000), Some(305_000)));
    rig.finish();

    // Both changed: both are named.
    let rig = power_rig("power-dropped-both");
    rig.apply(both(150_000, 250_000)).unwrap();
    rig.controls.power_limit().set_current(175_000);
    rig.controls.budget().set_current(305_000);
    let dropped = rig.engine.check_applied();
    assert_eq!(
        dropped[0].last_incident.as_ref().unwrap().detail,
        "the power limit reads 175.0 W where 150.0 W was applied, the platform power budget \
         reads 305.0 W where 250.0 W was applied: the driver was reset or another program \
         changed them"
    );
    // A value that cannot be read is not judged, and not called in place.
    let all = TuningValues { gpu_temp_limit_mc: Some(80_000), ..both(150_000, 250_000) };
    rig.apply(all).unwrap();
    rig.controls.budget().fail_reads(Some(GpuError::DeviceNotFound));
    assert!(rig.engine.check_applied().is_empty());
    rig.controls.power_limit().set_current(175_000);
    let (_, lines) = rig.engine.check_applied_logged();
    assert!(lines[0].contains("the power limit reads 175.0 W where 150.0 W was applied: the"), "{lines:?}");
    assert!(!lines[0].contains("the platform power budget reads"), "{lines:?}");
    // It cannot be shown to be back either, so it stays in the journal.
    assert_eq!(rig.state().applied, Some(power(None, Some(250_000))), "{lines:?}");
    rig.finish();
}

#[test]
fn a_profile_on_trial_fails_when_its_power_limit_is_dropped_and_a_kept_one_stays_kept() {
    let rig = power_rig("power-dropped-profile");
    let quiet = rig.save("Quiet", both(150_000, 250_000));
    rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap();
    assert_eq!(rig.profile_state(&quiet.id), (ProfileState::OnTrial, None));
    rig.controls.power_limit().set_current(175_000);
    assert_eq!(rig.engine.check_applied_logged().1.len(), 1);
    assert_eq!(
        rig.profile_state(&quiet.id),
        (ProfileState::Failed, Some(DROPPED_ON_TRIAL.to_owned()))
    );
    // Nothing of a trial that failed stays in the driver.
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.state().status, TuningStatus::None);
    // Applied again by hand, and kept: a later drop leaves it kept.
    rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap();
    rig.engine.keep(&id()).unwrap();
    rig.controls.power_limit().set_current(175_000);
    rig.written();
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty());
    assert!(
        lines[0].ends_with("the platform power budget of 250.0 W, applied with it, stays applied"),
        "{lines:?}"
    );
    assert_eq!(rig.profile_state(&quiet.id), (ProfileState::Kept, None));
    // Nothing is written, and the rest of it stays applied and watched.
    assert!(rig.written().is_empty());
    let state = rig.state();
    assert_eq!(state.last_incident.as_ref().unwrap().kind, IncidentKind::Dropped);
    assert_eq!((state.applied, state.before), (Some(power(None, Some(250_000))), Some(power(None, Some(305_000)))));
    assert_eq!(state.profile.as_deref(), Some(quiet.id.as_str()));
    assert!(rig.engine.check_applied().is_empty(), "told once");
    assert_eq!(rig.held(), (Some(175_000), Some(250_000)));
    // It can be put back, and the limit somebody else set is left alone.
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(None, Some(305_000)));
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));

    // The rest of it gone as well: nothing is applied any more.
    rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap();
    rig.controls.power_limit().set_current(160_000);
    assert!(rig.engine.check_applied().is_empty());
    rig.controls.budget().set_current(305_000);
    assert_eq!(rig.engine.check_applied().len(), 1);
    assert_eq!(rig.state().status, TuningStatus::None);
    assert_eq!(rig.profile_state(&quiet.id), (ProfileState::Kept, None));
    rig.finish();
}

#[test]
fn values_still_applied_at_start_are_put_back_in_the_fixed_order() {
    let rig = after_a_crash("power-recover-still-there");
    // Only the service restarted: both are still what it applied.
    assert_eq!(rig.held(), (Some(100_000), Some(200_000)));
    assert_eq!(rig.state().status, TuningStatus::Applied);
    let line = rig.recover();
    let detail = rig.closed_with(IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "the power limit of 100.0 W, the platform power budget of 200.0 W were still applied \
         when the service started, with nobody watching them; they were put back to the power \
         limit of 175.0 W, the platform power budget of 305.0 W"
    );
    assert!(line.starts_with("tuning recovery for g0: ") && line.contains(&detail), "{line}");
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    rig.finish();
}

#[test]
fn values_that_are_gone_at_start_close_the_entry_and_nothing_is_written() {
    let rig = after_a_crash("power-recover-lost");
    // Windows restarted: the platform's own values are back.
    rig.controls.power_limit().set_current(175_000);
    rig.controls.budget().set_current(305_000);
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::Lost),
        "the power limit of 100.0 W, the platform power budget of 200.0 W, applied earlier, are \
         gone (the power limit reads 175.0 W, the platform power budget reads 305.0 W): Windows \
         or the driver restarted; the journal entry was closed as lost and nothing was written"
    );
    assert!(rig.written().is_empty());
    assert!(rig.engine.check_applied().is_empty());
    rig.finish();

    // The power limit is back at the default the hardware reports, which is
    // not what was there before: gone all the same.
    let rig = after_a_crash("power-recover-default");
    rig.controls.power_limit().set_current(150_000);
    rig.controls.budget().set_current(305_000);
    rig.recover();
    rig.closed_with(IncidentKind::Lost);
    assert!(rig.written().is_empty());
    rig.finish();

    // One value alone, of one control.
    let first = power_rig("power-recover-one");
    first.apply(power(Some(150_000), None)).unwrap();
    let rig = first.restarted();
    rig.controls.power_limit().set_current(175_000);
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::Lost),
        "the power limit of 150.0 W, applied earlier, is gone (the power limit reads 175.0 W): \
         Windows or the driver restarted; the journal entry was closed as lost and nothing was \
         written"
    );
    rig.finish();
}

#[test]
fn something_else_at_start_is_left_alone() {
    // The platform came back with a budget of its own, which is neither
    // what was applied nor what was there before.
    let rig = after_a_crash("power-recover-other");
    rig.controls.power_limit().set_current(175_000);
    rig.controls.budget().set_current(280_000);
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::UnresolvedAtStart),
        "the power limit of 100.0 W, the platform power budget of 200.0 W, applied earlier, \
         could not be accounted for at start: the platform power budget reads 280.0 W, which is \
         neither what was applied (200.0 W) nor what was there before (305.0 W); nothing was \
         written and the journal entry was closed"
    );
    assert!(rig.written().is_empty());
    assert_eq!(rig.held(), (Some(175_000), Some(280_000)));
    rig.finish();

}

#[test]
fn what_is_still_applied_at_start_beside_what_is_not_is_put_back() {
    // The power limit went, as it does when the power source changes, and
    // the service died with the budget still in place.
    let rig = after_a_crash("power-recover-mixed");
    rig.controls.power_limit().set_current(175_000);
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::RevertedAtStart),
        "the power limit of 100.0 W, the platform power budget of 200.0 W, applied earlier, \
         could not all be accounted for at start: some values are still applied and others are \
         not (the power limit reads 175.0 W); the platform power budget of 200.0 W was put back \
         to 305.0 W"
    );
    assert_eq!(rig.written(), [(BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    rig.finish();

    // Beside a value of somebody else's, which is left alone.
    let rig = after_a_crash("power-recover-mixed-other");
    rig.controls.power_limit().set_current(90_000);
    rig.recover();
    let detail = rig.closed_with(IncidentKind::RevertedAtStart);
    assert!(detail.contains("the power limit reads 90.0 W, which is neither"), "{detail}");
    assert_eq!(rig.held(), (Some(90_000), Some(305_000)));
    rig.finish();

    // The put-back fails: it stays applied, watched, and can be reverted.
    let rig = after_a_crash("power-recover-mixed-stuck");
    rig.controls.power_limit().set_current(175_000);
    rig.controls.budget().fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let line = rig.recover();
    assert!(line.contains("stays applied and a revert can be tried again"), "{line}");
    assert_eq!(rig.state().applied, Some(power(None, Some(200_000))));
    assert_eq!(rig.state().last_incident.unwrap().kind, IncidentKind::PutBackFailed);
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(None, Some(305_000)));
    rig.finish();
}

#[test]
fn a_value_applied_where_it_was_already_does_not_hide_that_the_rest_is_gone() {
    // The budget was applied at the value it had: after a restart of Windows
    // it reads the same.
    let first = power_rig("power-recover-same");
    first.apply(both(100_000, 305_000)).unwrap();
    let rig = first.restarted();
    rig.written();
    rig.controls.power_limit().set_current(175_000);
    rig.recover();
    rig.closed_with(IncidentKind::Lost);
    assert!(rig.written().is_empty());
    rig.finish();
    // With nothing gone it is still there, as before.
    let first = power_rig("power-recover-same-there");
    first.apply(power(None, Some(305_000))).unwrap();
    let rig = first.restarted();
    rig.recover();
    rig.closed_with(IncidentKind::RevertedAtStart);
    rig.finish();
}

#[test]
fn a_put_back_at_start_that_gets_part_of_the_way_keeps_what_is_left_applied_and_watched() {
    let rig = after_a_crash("power-recover-partly");
    rig.controls.budget().fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let line = rig.recover();
    assert!(line.contains("could not all be put back"), "{line}");
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(200_000)));
    // What is still in place is reported as applied, watched, and can be
    // reverted; the power limit, which is back, is no longer named.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(power(None, Some(200_000))), Some(power(None, Some(305_000)))));
    let incident = state.last_incident.unwrap();
    assert_eq!(incident.kind, IncidentKind::PutBackFailed);
    assert_eq!(
        incident.detail,
        "the power limit of 100.0 W, the platform power budget of 200.0 W were still applied \
         when the service started and could not all be put back to the power limit of 175.0 W, \
         the platform power budget of 305.0 W: the platform power budget: the driver did not \
         accept the write (NVAPI failed with vendor status -5); what was not put back (the \
         platform power budget of 200.0 W) stays applied and a revert can be tried again"
    );
    assert!(rig.engine.check_applied().is_empty(), "watched, and still there");
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(None, Some(305_000)));
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.state(), TuningState { last_incident: rig.state().last_incident, ..TuningState::none(id()) });
    rig.finish();
}

#[test]
fn a_profile_left_applied_with_both_values_is_suspect_after_the_put_back() {
    let first = power_rig("power-recover-profile");
    let quiet = first.save("Quiet", both(100_000, 200_000));
    first.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap();
    first.engine.keep(&id()).unwrap();
    let rig = first.restarted();
    rig.written();
    rig.recover();
    rig.closed_with(IncidentKind::RevertedAtStart);
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(
        rig.profile_state(&quiet.id),
        (ProfileState::Suspect, Some(LEFT_UNWATCHED.to_owned()))
    );
    rig.finish();
}

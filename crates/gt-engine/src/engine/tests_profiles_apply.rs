//! Applying a profile, keeping it, and what becomes of it when its values
//! are replaced, put back or dropped: the profile's state machine through
//! the engine. On a fake temperature limit; no hardware is touched.

use gt_core::{
    ControlId, IncidentKind, ProfileDraft, ProfileState, TuningSource, TuningState, TuningStatus,
};

use super::tests_profiles::{change_of, profile_events};
use super::tests_tuning::{changes, id, limit_mc, rig, tuning_events, Rig};
use super::*;
use crate::events::EngineEvent;
use crate::profiles::ProfileError;
use crate::tuning::store::Phase;
use crate::tuning::{TuningError, DROPPED_ON_TRIAL};

use ProfileState::{Failed, Kept, OnTrial, Untested};

impl Rig {
    /// Applies the profile with this id to `g0`.
    pub(super) fn apply_profile(&self, id: &str) -> gt_core::Applied {
        self.engine.apply_profile(&super::tests_tuning::id(), id, crate::ApplyLevel::Tune).unwrap()
    }

    /// Stores a profile for `g0`, applies it and keeps it.
    pub(super) fn kept(&self, name: &str, mc: i32) -> gt_core::Profile {
        let profile = self.save(name, mc);
        self.apply_profile(&profile.id);
        self.engine.keep(&id()).unwrap().0
    }
}

/// The sentence a `keep` with nothing to keep is refused with.
fn not_kept(rig: &Rig) -> String {
    let error = rig.engine.keep(&id()).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    error.to_string()
}

#[test]
fn applying_a_profile_puts_it_on_trial_and_names_it_in_the_state_and_the_journal() {
    let rig = rig("profile-apply");
    let quiet = rig.save("Quiet", 80_000);
    let events = rig.engine.subscribe_events();
    let applied = rig.apply_profile(&quiet.id);

    // The same apply as values named by hand: validated, journaled first,
    // written once, read back, and the first write is the control's test.
    assert_eq!(applied.first_confirmed, [ControlId::GpuTempLimit]);
    assert_eq!(rig.limit.writes(), [80_000]);
    let state = &applied.state;
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(limit_mc(80_000)), Some(limit_mc(87_000))));
    assert_eq!(state.source, Some(TuningSource::Profile));
    assert_eq!(state.profile.as_deref(), Some(quiet.id.as_str()));
    assert_eq!(rig.state(), applied.state);
    let journal = rig.journal();
    let entry = journal.entry(&id()).expect("an entry");
    assert_eq!((entry.phase, entry.source), (Phase::Applied, TuningSource::Profile));
    assert_eq!(entry.profile.as_deref(), Some(quiet.id.as_str()));

    // The profile is on trial, and says when it was applied.
    let on_trial = rig.profile(&quiet.id);
    assert_eq!((on_trial.state, on_trial.state_detail.clone()), (OnTrial, None));
    assert_eq!(on_trial.last_applied_at_unix_s, state.applied_at_unix_s);
    assert_eq!(rig.stored_profiles(), [on_trial.clone()]);
    // The listeners hear of the profile first, then of the apply.
    let told = changes(&events);
    assert_eq!(
        told,
        [
            EngineEvent::Profiles { profiles: vec![on_trial.clone()] },
            EngineEvent::Tuning { state: applied.state.clone() },
        ]
    );
    // Applying it again keeps it on trial and is not a first write.
    let again = rig.apply_profile(&quiet.id);
    assert!(again.first_confirmed.is_empty());
    assert_eq!(rig.profile_state(&quiet.id), (OnTrial, None));
    assert_eq!(again.state.before, Some(limit_mc(87_000)));

    // Requests that name nothing that is there.
    let nobody = GpuId::new("nope");
    assert!(matches!(rig.engine.apply_profile(&nobody, &quiet.id, crate::ApplyLevel::Tune), Err(TuningError::UnknownGpu(_))));
    let missing = rig.engine.apply_profile(&id(), "p-0000000000000000", crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(&missing, TuningError::NoSuchProfile(id) if id == "p-0000000000000000"));
    assert_eq!(missing.to_string(), "there is no profile with the id p-0000000000000000");
    assert_eq!(rig.limit.writes(), [80_000, 80_000]);
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn keep_marks_the_applied_profile_as_kept_and_changes_nothing_else() {
    let rig = rig("profile-keep");
    // With nothing applied there is nothing to keep.
    assert_eq!(not_kept(&rig), "there is no profile to keep on GPU g0: nothing is applied to it");
    assert!(matches!(rig.engine.keep(&GpuId::new("nope")), Err(TuningError::UnknownGpu(_))));
    // Values applied by hand belong to no profile.
    rig.apply(80_000).unwrap();
    let by_hand = not_kept(&rig);
    assert!(by_hand.contains("were applied by hand, not from a profile"), "{by_hand}");
    rig.engine.revert(&id()).unwrap();

    let quiet = rig.save("Quiet", 80_000);
    let applied = rig.apply_profile(&quiet.id);
    let events = rig.engine.subscribe_events();
    let writes = rig.limit.writes();
    let (kept, state) = rig.engine.keep(&id()).unwrap();
    assert_eq!((kept.id.as_str(), kept.state, kept.state_detail.clone()), (quiet.id.as_str(), Kept, None));
    assert_eq!(kept.last_applied_at_unix_s, state.applied_at_unix_s);
    // What is applied is as it was, and names the profile.
    assert_eq!(state, applied.state);
    assert_eq!(rig.limit.writes(), writes, "keeping writes nothing to hardware");
    assert_eq!(rig.stored_profiles(), [kept.clone()]);
    assert_eq!(changes(&events), [EngineEvent::Profiles { profiles: vec![kept.clone()] }]);
    // Keeping it twice is fine, and news to nobody.
    assert_eq!(rig.engine.keep(&id()).unwrap(), (kept.clone(), state));
    assert!(changes(&events).is_empty());
    // A kept profile stays kept when it is applied again.
    rig.apply_profile(&quiet.id);
    assert_eq!(rig.profile_state(&quiet.id), (Kept, None));
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn values_applied_by_hand_on_top_end_the_profiles_hold() {
    let rig = rig("profile-manual-on-top");
    let quiet = rig.save("Quiet", 80_000);
    rig.apply_profile(&quiet.id);
    let events = rig.engine.subscribe_events();
    let manual = rig.apply(79_000).unwrap();
    assert_eq!(manual.state.source, Some(TuningSource::Manual));
    assert_eq!(manual.state.profile, None, "the state is manual again");
    assert_eq!(manual.state.before, Some(limit_mc(87_000)), "the first before is kept");
    assert_eq!(rig.journal().entry(&id()).unwrap().profile, None);
    // The profile was on trial and is untested again.
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    assert_eq!(profile_events(&events).len(), 1);
    assert!(not_kept(&rig).contains("applied by hand"));

    // A kept profile stays kept when values are applied on top of it.
    rig.engine.revert(&id()).unwrap();
    rig.apply_profile(&quiet.id);
    rig.engine.keep(&id()).unwrap();
    rig.apply(79_000).unwrap();
    assert_eq!(rig.profile_state(&quiet.id), (Kept, None));
    assert_eq!(rig.state().profile, None);
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn another_profile_on_top_takes_the_place_of_the_first() {
    let rig = rig("profile-on-profile");
    let (quiet, cool) = (rig.save("Quiet", 80_000), rig.save("Cool", 78_000));
    rig.apply_profile(&quiet.id);
    let applied = rig.apply_profile(&cool.id);
    assert_eq!(applied.state.profile.as_deref(), Some(cool.id.as_str()));
    assert_eq!(applied.state.applied, Some(limit_mc(78_000)));
    assert_eq!(applied.state.before, Some(limit_mc(87_000)));
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    assert_eq!(rig.profile_state(&cool.id), (OnTrial, None));
    // Keep keeps the one that is applied.
    assert_eq!(rig.engine.keep(&id()).unwrap().0.id, cool.id);
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_revert_makes_a_profile_on_trial_untested_and_leaves_a_kept_one_kept() {
    let rig = rig("profile-revert");
    let quiet = rig.save("Quiet", 80_000);
    rig.apply_profile(&quiet.id);
    let events = rig.engine.subscribe_events();
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.state, TuningState::none(id()));
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    // Still listed as applied once: the time it was applied stays.
    assert!(rig.profile(&quiet.id).last_applied_at_unix_s.is_some());
    // The profile first, then the revert.
    let told = changes(&events);
    assert!(matches!(&told[..], [EngineEvent::Profiles { .. }, EngineEvent::Tuning { .. }]), "{told:?}");

    let kept = rig.kept("Cool", 78_000);
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.profile_state(&kept.id), (Kept, None));
    assert_eq!(rig.stored_profiles(), rig.engine.profiles());
    rig.finish();
}

#[test]
fn dropped_values_fail_a_profile_on_trial_and_leave_a_kept_one_kept() {
    let rig = rig("profile-dropped");
    let quiet = rig.save("Quiet", 80_000);
    rig.apply_profile(&quiet.id);
    let events = rig.engine.subscribe_events();
    // The driver is reset behind the engine's back.
    rig.limit.set_current(87_000);
    let [dropped] = &rig.engine.check_applied()[..] else { panic!("one GPU dropped") };
    assert_eq!(dropped.status, TuningStatus::None);
    assert_eq!(dropped.profile, None);
    assert_eq!(dropped.last_incident.as_ref().unwrap().kind, IncidentKind::Dropped);
    // The profile has failed, and says why in the words of the wire example.
    let failed = rig.profile(&quiet.id);
    assert_eq!(failed.state, Failed);
    assert_eq!(failed.state_detail.as_deref(), Some(DROPPED_ON_TRIAL));
    assert_eq!(
        DROPPED_ON_TRIAL,
        "the values were dropped while this profile was on trial: the driver was reset or \
         another program changed them"
    );
    assert_eq!(rig.stored_profiles(), [failed.clone()]);
    assert_eq!(
        changes(&events),
        [
            EngineEvent::Profiles { profiles: vec![failed.clone()] },
            EngineEvent::Tuning { state: dropped.clone() },
        ]
    );
    assert_eq!(rig.limit.writes(), [80_000], "nothing was written, and nothing is applied again");
    // There is nothing to keep any more.
    assert!(not_kept(&rig).contains("nothing is applied"));
    // A failed profile can be tried again: applying it puts it on trial
    // and clears the reason.
    rig.apply_profile(&quiet.id);
    assert_eq!(rig.profile_state(&quiet.id), (OnTrial, None));

    // Kept, it stays kept when its values are dropped; the incident is
    // recorded on the GPU.
    rig.engine.keep(&id()).unwrap();
    rig.limit.set_current(87_000);
    let [dropped] = &rig.engine.check_applied()[..] else { panic!("one GPU dropped") };
    assert_eq!(dropped.last_incident.as_ref().unwrap().kind, IncidentKind::Dropped);
    assert_eq!(rig.profile_state(&quiet.id), (Kept, None));
    rig.finish();
}

#[test]
fn an_apply_that_fails_leaves_no_profile_on_trial() {
    let rig = rig("profile-apply-fails");
    let quiet = rig.save("Quiet", 80_000);
    // The write does not read back: nothing stays applied, and the profile
    // was never on trial.
    rig.limit.ignore_next_writes(1);
    let error = rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(rig.state().status, TuningStatus::None);
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    assert_eq!(rig.profile(&quiet.id).last_applied_at_unix_s, None);
    rig.finish();

    // A refusal before anything is written moves nothing either.
    let rig = super::tests_tuning::rig("profile-apply-refused");
    let quiet = rig.save("Quiet", 80_000);
    rig.limit.set_range(Some(82_000), Some(87_000), Some(87_000));
    let error = rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    assert!(rig.limit.writes().is_empty());
    rig.limit.set_range(Some(75_000), Some(87_000), Some(87_000));

    // On trial, applied again, and that write fails: what was there before
    // the first change is put back, so the profile is not applied any more.
    rig.apply_profile(&quiet.id);
    rig.limit.next_write_lands_on(83_000);
    let error = rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(rig.state().status, TuningStatus::None);
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    rig.finish();
}

#[test]
fn a_profile_that_is_applied_cannot_be_deleted() {
    let rig = rig("profile-delete-applied");
    let (quiet, cool) = (rig.save("Quiet", 80_000), rig.save("Cool", 78_000));
    rig.apply_profile(&quiet.id);
    let refused = rig.engine.delete_profile(&quiet.id).unwrap_err();
    assert!(matches!(refused, ProfileError::NotAvailable(_)), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        "the profile `Quiet` is applied to GPU g0; put back what is applied, or apply something \
         else, before deleting it"
    );
    assert_eq!(refused.wire_code(), "not_available");
    assert_eq!(rig.engine.profiles().len(), 2);
    // Kept or on trial makes no difference, and another profile is free.
    rig.engine.keep(&id()).unwrap();
    assert!(matches!(rig.engine.delete_profile(&quiet.id), Err(ProfileError::NotAvailable(_))));
    assert_eq!(rig.engine.delete_profile(&cool.id).unwrap().name, "Cool");
    // Once it is put back, it can go.
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.engine.delete_profile(&quiet.id).unwrap().state, Kept);
    assert!(rig.engine.profiles().is_empty());
    rig.finish();
}

#[test]
fn changing_the_values_of_an_applied_profile_makes_what_is_applied_manual() {
    let rig = rig("profile-change-applied");
    let quiet = rig.kept("Quiet", 80_000);
    let events = rig.engine.subscribe_events();
    // A new name does not touch what is applied, nor the state.
    let renamed = ProfileDraft { name: "Evening".into(), ..change_of(&quiet) };
    assert_eq!(rig.engine.put_profile(&renamed).unwrap().state, Kept);
    assert_eq!(rig.state().profile.as_deref(), Some(quiet.id.as_str()));
    assert!(tuning_events(&events).is_empty());

    // New values: the profile is untested again, and what is applied (the
    // old values, untouched) is no longer that profile.
    let cooler = ProfileDraft { values: limit_mc(79_000), ..renamed };
    let changed = rig.engine.put_profile(&cooler).unwrap();
    assert_eq!((changed.state, changed.values), (Untested, limit_mc(79_000)));
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.applied, Some(limit_mc(80_000)));
    assert_eq!((state.source, state.profile.clone()), (Some(TuningSource::Manual), None));
    assert_eq!(rig.journal().entry(&id()).unwrap().profile, None);
    assert_eq!(rig.limit.writes(), [80_000], "nothing was written to hardware");
    // The listeners hear of the profile and of the state.
    let told = changes(&events);
    assert!(
        matches!(&told[..], [EngineEvent::Profiles { .. }, EngineEvent::Tuning { state: after }] if *after == state),
        "{told:?}"
    );
    // The new values were never applied, so there is nothing to keep, and
    // the profile can be deleted or applied afresh.
    assert!(not_kept(&rig).contains("applied by hand"));
    assert_eq!(rig.apply_profile(&quiet.id).state.applied, Some(limit_mc(79_000)));
    assert_eq!(rig.profile_state(&quiet.id), (OnTrial, None));
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn every_state_of_a_profile_is_reached_and_left_through_the_engine() {
    let rig = rig("profile-states");
    let quiet = rig.save("Quiet", 80_000);
    let state = || rig.profile(&quiet.id).state;
    assert_eq!(state(), Untested);
    rig.apply_profile(&quiet.id);
    assert_eq!(state(), OnTrial);
    rig.engine.keep(&id()).unwrap();
    assert_eq!(state(), Kept);
    // Kept survives a revert, a new apply and a drop.
    rig.engine.revert(&id()).unwrap();
    rig.apply_profile(&quiet.id);
    rig.limit.set_current(87_000);
    rig.engine.check_applied();
    assert_eq!(state(), Kept);
    // New values: untested, whatever it was.
    let cooler = ProfileDraft { values: limit_mc(79_000), ..change_of(&quiet) };
    rig.engine.put_profile(&cooler).unwrap();
    assert_eq!(state(), Untested);
    // On trial and dropped: failed. Keep is refused for it: it is not applied.
    rig.apply_profile(&quiet.id);
    rig.limit.set_current(87_000);
    rig.engine.check_applied();
    assert_eq!(state(), Failed);
    assert!(rig.engine.keep(&id()).is_err());
    // Failed, with new values: untested, and the reason is gone.
    let warmer = ProfileDraft { values: limit_mc(81_000), ..change_of(&quiet) };
    let changed = rig.engine.put_profile(&warmer).unwrap();
    assert_eq!((changed.state, changed.state_detail), (Untested, None));
    // Applied, kept, and the mark for start-up is its own matter.
    rig.apply_profile(&quiet.id);
    let marked = ProfileDraft { automatic: gt_core::Automatic::BOTH, ..change_of(&rig.profile(&quiet.id)) };
    assert_eq!(rig.engine.put_profile(&marked).unwrap().state, OnTrial);
    assert_eq!(rig.engine.keep(&id()).unwrap().0.state, Kept);
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.stored_profiles(), rig.engine.profiles());
    rig.finish();
}

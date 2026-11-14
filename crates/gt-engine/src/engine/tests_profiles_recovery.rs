//! What recovery at start does to the profile a journal entry names: lost
//! values fail a profile on trial, values left applied make it suspect.
//! Decided from what the fake hardware holds.

use gt_core::{IncidentKind, Profile, ProfileState, TuningSource, TuningStatus};

use super::tests::test_trust;
use super::tests_profiles::profile_events;
use super::tests_tuning::{changes, engine_in, id, limit_mc, rig, Rig};
use super::tests_tuning_recovery::{closed_with, recover};
use super::*;
use crate::events::EngineEvent;
use crate::profiles::store;
use crate::tuning::{LEFT_UNWATCHED, LOST_ON_TRIAL, REPLACED_ON_TRIAL};

use ProfileState::{Failed, Kept, OnTrial, Suspect, Untested};

/// A service run that stored the profile `Quiet` (80 C), applied it, kept
/// it when `keep` says so, and then ended without putting it back. The rig
/// that comes back is the next run, before recovery.
fn after_a_crash(name: &str, keep: bool) -> (Rig, Profile) {
    let first = rig(name);
    let quiet = first.save("Quiet", 80_000);
    first.apply_profile(&quiet.id);
    if keep {
        first.engine.keep(&id()).unwrap();
    }
    let Rig { dir, limit, engine } = first;
    drop(engine);
    let next = Rig { engine: engine_in(&dir, &limit), dir, limit };
    // The next run knows what the journal and the profiles file say.
    let state = next.state();
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::Profile)));
    assert_eq!(state.profile.as_deref(), Some(quiet.id.as_str()));
    assert_eq!(next.profile(&quiet.id).state, if keep { Kept } else { OnTrial });
    (next, quiet)
}

#[test]
fn values_gone_at_start_fail_a_profile_that_was_on_trial() {
    let (rig, quiet) = after_a_crash("profile-recover-lost", false);
    // Windows or the driver restarted: the limit is back at its default.
    rig.limit.set_current(87_000);
    let events = rig.engine.subscribe_events();
    recover(&rig);
    closed_with(&rig, IncidentKind::Lost);
    let failed = rig.profile(&quiet.id);
    assert_eq!((failed.state, failed.state_detail.as_deref()), (Failed, Some(LOST_ON_TRIAL)));
    assert_eq!(rig.stored_profiles(), [failed.clone()]);
    assert_eq!(rig.limit.writes(), [80_000], "nothing was written at start");
    // The profile first, then the state of the GPU.
    let told = changes(&events);
    assert_eq!(
        told,
        [
            EngineEvent::Profiles { profiles: vec![failed] },
            EngineEvent::Tuning { state: rig.state() },
        ]
    );
    rig.finish();

    // Kept, it stays kept: the incident on the GPU is the record.
    let (rig, quiet) = after_a_crash("profile-recover-lost-kept", true);
    rig.limit.set_current(87_000);
    let events = rig.engine.subscribe_events();
    recover(&rig);
    closed_with(&rig, IncidentKind::Lost);
    assert_eq!(rig.profile_state(&quiet.id), (Kept, None));
    assert!(profile_events(&events).is_empty(), "nothing about the profile changed");
    rig.finish();
}

#[test]
fn values_still_applied_at_start_are_put_back_and_make_the_profile_suspect() {
    for (name, keep) in [("profile-recover-there", false), ("profile-recover-there-kept", true)] {
        let (rig, quiet) = after_a_crash(name, keep);
        // Only the service restarted: nobody was watching the values.
        assert_eq!(rig.limit.current(), Some(80_000));
        recover(&rig);
        closed_with(&rig, IncidentKind::RevertedAtStart);
        assert_eq!(rig.limit.writes(), [80_000, 87_000]);
        // Suspect whatever it was: it has to be applied and kept again.
        let suspect = rig.profile(&quiet.id);
        assert_eq!((suspect.state, suspect.state_detail.as_deref()), (Suspect, Some(LEFT_UNWATCHED)));
        assert_eq!(rig.stored_profiles(), [suspect]);
        // By hand: apply it, and it is on trial; keep it, and it is kept.
        rig.apply_profile(&quiet.id);
        assert_eq!(rig.profile_state(&quiet.id), (OnTrial, None));
        assert_eq!(rig.engine.keep(&id()).unwrap().0.state, Kept);
        rig.engine.revert(&id()).unwrap();
        rig.finish();
    }
}

#[test]
fn values_that_cannot_be_put_back_at_start_stay_applied_with_a_suspect_profile() {
    let (rig, quiet) = after_a_crash("profile-recover-stuck", false);
    rig.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let line = recover(&rig);
    assert!(line.contains("could not be put back to 87.0 C"), "{line}");
    // Still applied, still named, watched again; the profile is suspect,
    // and a suspect profile is not kept without being applied again.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.profile.as_deref(), Some(quiet.id.as_str()));
    assert_eq!(rig.profile(&quiet.id).state, Suspect);
    let refused = rig.engine.keep(&id()).unwrap_err().to_string();
    assert!(refused.contains("the profile `Quiet` is suspect, not on trial"), "{refused}");
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.profile(&quiet.id).state, Suspect, "a revert does not clear the suspicion");
    rig.finish();
}

#[test]
fn other_values_found_at_start_fail_a_profile_that_was_on_trial() {
    let (rig, quiet) = after_a_crash("profile-recover-other", false);
    // Another program has set a value of its own.
    rig.limit.set_current(83_000);
    recover(&rig);
    closed_with(&rig, IncidentKind::UnresolvedAtStart);
    assert_eq!(rig.profile_state(&quiet.id), (Failed, Some(REPLACED_ON_TRIAL.to_owned())));
    assert_eq!(rig.limit.writes(), [80_000]);
    rig.finish();
}

#[test]
fn the_journal_entry_is_the_proof_that_a_profile_was_applied() {
    // The service ended after the hardware was written and before the
    // profile's new state reached the file: the file still says untested.
    let (rig, quiet) = after_a_crash("profile-recover-window", false);
    let Rig { dir, limit, engine } = rig;
    drop(engine);
    let mut on_disk = store::load_profiles(&dir, &test_trust()).unwrap();
    on_disk[0].state = Untested;
    on_disk[0].last_applied_at_unix_s = None;
    store::save_profiles(&dir, &test_trust(), &on_disk).unwrap();
    limit.set_current(87_000);
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert_eq!(rig.profile(&quiet.id).state, Untested);
    recover(&rig);
    // The values were applied and are gone: it failed while on trial.
    let failed = rig.profile(&quiet.id);
    assert_eq!((failed.state, failed.state_detail.as_deref()), (Failed, Some(LOST_ON_TRIAL)));
    assert!(failed.last_applied_at_unix_s.is_some());
    rig.finish();
}

#[test]
fn a_profile_whose_values_changed_since_is_not_blamed_for_the_old_ones() {
    // The file holds other values for the profile than the journal says
    // were applied from it: what was applied is not that profile any more.
    let (rig, quiet) = after_a_crash("profile-recover-changed", false);
    let Rig { dir, limit, engine } = rig;
    drop(engine);
    let mut on_disk = store::load_profiles(&dir, &test_trust()).unwrap();
    on_disk[0].values = limit_mc(79_000);
    on_disk[0].state = Untested;
    store::save_profiles(&dir, &test_trust(), &on_disk).unwrap();
    limit.set_current(87_000);
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    recover(&rig);
    closed_with(&rig, IncidentKind::Lost);
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    rig.finish();
}

#[test]
fn a_profile_on_trial_that_nothing_names_any_more_is_untested_again() {
    // The service ended between taking a profile's values away and writing
    // that down: the journal is clean, and the file still says on trial.
    let first = rig("profile-recover-orphan");
    let quiet = first.save("Quiet", 80_000);
    let cool = first.kept("Cool", 78_000);
    first.engine.revert(&id()).unwrap();
    let Rig { dir, limit, engine } = first;
    drop(engine);
    let mut on_disk = store::load_profiles(&dir, &test_trust()).unwrap();
    on_disk[0].state = OnTrial;
    store::save_profiles(&dir, &test_trust(), &on_disk).unwrap();
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert_eq!(rig.profile(&quiet.id).state, OnTrial);

    let lines = rig.engine.recover_tuning_at_start();
    let [nothing, orphan] = &lines[..] else { panic!("two lines: {lines:?}") };
    assert!(nothing.contains("the journal holds no entry"), "{nothing}");
    assert!(orphan.contains("the profile `Quiet`") && orphan.contains("untested again"), "{orphan}");
    assert_eq!(rig.profile_state(&quiet.id), (Untested, None));
    assert_eq!(rig.profile_state(&cool.id), (Kept, None), "a kept profile needs no entry");
    assert_eq!(rig.stored_profiles(), rig.engine.profiles());
    // Said once.
    assert_eq!(rig.engine.recover_tuning_at_start().len(), 1);
    rig.finish();
}

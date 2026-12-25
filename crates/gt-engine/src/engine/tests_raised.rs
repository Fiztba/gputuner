//! A limit above the factory maximum, through the engine (slice 6, part
//! (a)): the ceiling `get_controls` shows, an apply above the factory
//! maximum with and without the `override` level, the revert and the hold
//! beside it, profiles that hold such a value, and the removal of the
//! override while one is applied. On the machine of `tests_ceiling_path`:
//! the fake backend's driver key is a list held in memory and its power
//! limit lives in memory and follows the board power maximum the fake
//! driver reports (200 W under the ceiling, 175 W at factory); the data
//! folder is a fresh folder under the system temp directory. No registry
//! value is created, changed or deleted anywhere, and no hardware is
//! touched.

use gt_core::{
    ControlId, ControlInfo, GpuError, OverrideStatus, ProfileDraft, ProfileState, TuningStatus,
    TuningValues,
};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY};
use super::tests_override::WHO;
use super::tests_override_after::driver_with_max;
use crate::ceiling::OverrideError;
use crate::profiles::store::{load_profiles, load_start_records, save_profiles};
use crate::profiles::ProfileError;
use crate::tuning::TuningError;
use crate::ApplyLevel::{Override, Tune};

fn power_limit(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

fn limit_of(machine: &Machine) -> ControlInfo {
    let controls = machine.engine().controls(&id()).unwrap();
    controls.into_iter().find(|control| control.id == ControlId::PowerLimit).expect("listed")
}

/// The power limit's factory maximum and ceiling, as `get_controls` shows
/// them.
fn max_and_ceiling(machine: &Machine) -> (Option<i64>, Option<i64>) {
    let limit = limit_of(machine);
    (limit.max, limit.ceiling)
}

fn draft(name: &str, mw: u32, apply_at_start: bool) -> ProfileDraft {
    ProfileDraft {
        id: None,
        name: name.into(),
        gpu: Some(id()),
        values: power_limit(mw),
        automatic: apply_at_start.into(),
    }
}

#[test]
fn the_ceiling_is_shown_only_while_a_ceiling_is_in_force_and_never_above_the_reported_maximum() {
    let mut machine = Machine::new("raised-shown");
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), None), "factory");
    // Written, in the run of the write: nothing in force yet.
    machine.ceiling_written();
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), None), "written only");
    // The first run under it, before the check: not yet.
    machine.boot(super::tests_override_after::THURSDAY, 200_000);
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), None), "before the check");
    // On trial: the ceiling, with `max` still the factory maximum.
    machine.tick(120);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), Some(200_000)));
    // Kept: the same.
    machine.keep().unwrap();
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), Some(200_000)));
    // Capped by the maximum the driver reports now.
    machine.ceiling.set_power(Some(driver_with_max(190_000)));
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), Some(190_000)));
    machine.ceiling.set_power(Some(driver_with_max(175_000)));
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), None), "not above the factory maximum");
    machine.ceiling.set_power(Some(driver_with_max(200_000)));
    // The key changed behind the app's back: gone at once.
    let held = machine.ceiling.key_now();
    machine.ceiling.set_key_values(Vec::new());
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), None), "removed externally");
    machine.ceiling.set_key_values(held);
    assert_eq!(max_and_ceiling(&machine).1, Some(200_000));
    // Removed: gone at once, although the driver still reports 200 W.
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), None), "after removal");
}

#[test]
fn the_proof_gives_no_ceiling() {
    let mut machine = Machine::new("raised-proof");
    machine.proof_on_trial();
    let limit = limit_of(&machine);
    assert_eq!(limit.ceiling, None, "{limit:?}");
}

#[test]
fn above_the_factory_maximum_needs_the_override_level_and_stays_within_the_ceiling() {
    let mut machine = Machine::new("raised-apply");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    let writes = machine.limit.writes();
    // `tune`: refused, nothing written, nothing journalled.
    let error = engine.apply(&id(), &power_limit(190_000), Tune).unwrap_err();
    let TuningError::NeedsOverride(text) = &error else { panic!("{error:?}") };
    assert_eq!(
        text,
        "nothing was applied: the power limit of 190.0 W, above its factory maximum of 175.0 W, \
         is asked for, and a limit above the factory maximum needs an elevated administrator (the \
         `override` access level, held by a terminal opened with \"Run as administrator\"). Up \
         to 175.0 W, the `tune` level is enough."
    );
    assert_eq!(machine.limit.writes(), writes);
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::None);
    // Above the ceiling, or off the step: out of range at any level.
    let error = engine.apply(&id(), &power_limit(201_000), Override).unwrap_err();
    assert!(matches!(&error, TuningError::OutOfRange(_)), "{error:?}");
    assert_eq!(error.to_string(), "201.0 W is outside the 5.0 W to 200.0 W this GPU allows for the power limit");
    let error = engine.apply(&id(), &power_limit(190_500), Override).unwrap_err();
    assert_eq!(error.to_string(), "190.5 W is not a whole multiple of 1.0 W, the step of the power limit");
    let error = engine.apply(&id(), &power_limit(201_000), Tune).unwrap_err();
    assert!(matches!(&error, TuningError::OutOfRange(_)), "out of range first: {error:?}");
    assert_eq!(machine.limit.writes(), writes, "nothing was written");
    // The ceiling itself is accepted whatever the grid.
    machine.ceiling.set_power(Some(driver_with_max(190_500)));
    assert_eq!(max_and_ceiling(&machine).1, Some(190_500));
    let applied = engine.apply(&id(), &power_limit(190_500), Override).unwrap();
    assert_eq!(applied.state.applied.and_then(|values| values.power_limit_mw), Some(190_500));
    assert_eq!(engine.revert(&id()).unwrap().restored.power_limit_mw, Some(175_000));
    machine.ceiling.set_power(Some(driver_with_max(200_000)));
    // At or below the factory maximum, `tune` is enough, as before.
    for mw in [160_000, 175_000] {
        engine.apply(&id(), &power_limit(mw), Tune).unwrap();
        assert_eq!(machine.limit.current(), Some(i64::from(mw)));
        engine.revert(&id()).unwrap();
    }
    // `override` within the ceiling: applied, journal first, read back.
    let applied = engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    assert_eq!(applied.state.before.and_then(|before| before.power_limit_mw), Some(175_000));
    assert_eq!(machine.limit.current(), Some(190_000));
    let limit = limit_of(&machine);
    assert_eq!((limit.applied, limit.max, limit.ceiling), (Some(190_000), Some(175_000), Some(200_000)));
}

#[test]
fn a_raised_limit_is_put_back_at_the_factory_maximum_and_the_hold_waits_for_it() {
    let mut machine = Machine::new("raised-hold");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    // While it is applied the hold writes nothing.
    let writes = machine.limit.writes().len();
    for _ in 0..3 {
        assert!(machine.hold().is_empty());
    }
    assert_eq!(machine.limit.writes().len(), writes);
    assert_eq!(machine.limit.current(), Some(190_000));
    // The revert puts back the factory maximum, which the hold had made the
    // value there before.
    let reverted = engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored.power_limit_mw, Some(175_000));
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.hold().is_empty(), "held already");
    // A driver reset while it is applied: the policy reads the raised
    // maximum, and the watch finds the apply changed. It is a raised one, so
    // the safeguard sets it aside (slice 6, part (b)): the factory maximum
    // is put back at once, and the hold finds nothing left to do.
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty(), "applied: left to the apply's watch");
    let (dropped, lines) = engine.check_applied_logged();
    assert_eq!(dropped.len(), 1, "dropped");
    assert!(has(&lines, "was set aside"), "{lines:?}");
    let state = engine.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(gt_core::IncidentKind::SetAside));
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.hold().is_empty(), "{:?}", machine.hold());
    // Another program changes the raised value: set aside too, and put
    // back.
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    machine.limit.set_current(185_000);
    assert_eq!(engine.check_applied().len(), 1);
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.hold().is_empty());
}

#[test]
fn a_profile_with_a_raised_value_needs_override_and_a_mark_without_it_is_not_applied_at_start() {
    // Without a ceiling in force such a profile is not even stored.
    let plain = Machine::new("raised-profile-plain");
    let error = plain.engine().put_profile(&draft("Raised", 190_000, false)).unwrap_err();
    assert!(matches!(&error, ProfileError::OutOfRange(_)), "{error:?}");
    drop(plain);

    let mut machine = Machine::new("raised-profile");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    // Stored with `tune` (storing writes the profiles file and nothing else).
    let raised = engine.put_profile(&draft("Raised", 190_000, false)).unwrap();
    // Marking it to be applied at start is refused with `tune` (part (b)
    // allows it to `override`, once it is kept), and nothing changes.
    let marked = ProfileDraft { id: Some(raised.id.clone()), ..draft("Raised", 190_000, true) };
    let error = engine.put_profile(&marked).unwrap_err();
    assert!(matches!(&error, ProfileError::NeedsOverride(_)), "{error:?}");
    assert_eq!(error.wire_code(), "access_denied");
    let error = engine.put_profile(&draft("Raised at start", 190_000, true)).unwrap_err();
    assert!(matches!(&error, ProfileError::NeedsOverride(_)), "a new one neither: {error:?}");
    assert!(engine.profiles().iter().all(|profile| !profile.automatic.any()));
    // Applied with `tune`: refused, and nothing written.
    let writes = machine.limit.writes();
    let error = engine.apply_profile(&id(), &raised.id, Tune).unwrap_err();
    assert!(matches!(&error, TuningError::NeedsOverride(_)), "{error:?}");
    assert_eq!(machine.limit.writes(), writes);
    // Applied with `override`: on trial, then kept.
    let applied = engine.apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(applied.state.profile.as_deref(), Some(raised.id.as_str()));
    assert_eq!(machine.limit.current(), Some(190_000));
    let (kept, _) = engine.keep(&id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    engine.revert(&id()).unwrap();
    // Kept: from now on `tune` is enough, within the ceiling in force.
    engine.apply_profile(&id(), &raised.id, Tune).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));
    assert!(engine.holds_raised_limit(&id()));
    engine.revert(&id()).unwrap();
    machine.ceiling.set_power(Some(driver_with_max(185_000)));
    let error = engine.apply_profile(&id(), &raised.id, Tune).unwrap_err();
    assert!(matches!(&error, TuningError::OutOfRange(_)), "{error:?}");
    machine.ceiling.set_power(Some(driver_with_max(200_000)));
    // The same values by hand still need `override`, and so does the
    // profile once its values were changed.
    let error = engine.apply(&id(), &power_limit(190_000), Tune).unwrap_err();
    assert!(matches!(&error, TuningError::NeedsOverride(_)), "{error:?}");
    let other = ProfileDraft { id: Some(raised.id.clone()), ..draft("Raised", 189_000, false) };
    assert_eq!(engine.put_profile(&other).unwrap().state, ProfileState::Untested);
    let error = engine.apply_profile(&id(), &raised.id, Tune).unwrap_err();
    assert!(matches!(&error, TuningError::NeedsOverride(_)), "{error:?}");
    let same = ProfileDraft { id: Some(raised.id.clone()), ..draft("Raised", 190_000, false) };
    engine.put_profile(&same).unwrap();
    engine.apply_profile(&id(), &raised.id, Override).unwrap();
    engine.keep(&id()).unwrap();
    engine.revert(&id()).unwrap();
    // A mark that got there without the `override` level (a factory
    // maximum that was higher when the profile was marked, say) is passed
    // over at start, with the reason, and the boot guard's record is not
    // even written.
    let mut list = load_profiles(&machine.dir, &test_trust()).unwrap();
    list.iter_mut().find(|profile| profile.id == raised.id).unwrap().automatic = gt_core::Automatic::BOTH;
    save_profiles(&machine.dir, &test_trust(), &list).unwrap();
    machine.boot(FRIDAY, 200_000);
    let writes = machine.limit.writes();
    let lines = machine.engine().start_up_apply();
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert_eq!(
        line,
        &format!(
            "start-up apply for g0: the profile `Raised` ({}) is not applied: it holds the power \
             limit of 190.0 W, above its factory maximum of 175.0 W, and its mark to be applied at \
             start was not made by an elevated administrator (the `override` access level), which \
             a limit above the factory maximum needs; an elevated administrator can mark it again",
            raised.id
        )
    );
    assert_eq!(machine.limit.writes(), writes, "nothing was written");
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::None);
    let records = load_start_records(&machine.dir, &test_trust()).unwrap();
    assert!(records.record(&id()).is_none(), "no record of a start-up apply");
}

#[test]
fn removing_the_override_puts_a_raised_limit_back_first() {
    let mut machine = Machine::new("raised-remove");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    // The values are deleted only once the limit is back.
    let limit = machine.limit.clone();
    machine.ceiling.check_before_change(std::sync::Arc::new(move || limit.current() == Some(175_000)));
    let (removed, lines) = engine.remove_override_logged(&id(), WHO);
    let (state, left) = removed.unwrap();
    assert_eq!((state.status, left), (OverrideStatus::RemovalPending, Vec::new()));
    assert_eq!(machine.ceiling.checks(), [true], "put back before the deletion");
    assert_eq!(
        lines,
        [format!(
            "override on GPU g0: {WHO} removes the override while the power limit of 190.0 W, \
             above its factory maximum of 175.0 W, is applied, so what is applied is put back \
             first: the power limit of 175.0 W"
        )]
    );
    assert_eq!(machine.limit.current(), Some(175_000));
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::None);
    assert!(machine.ceiling.key_now().is_empty());
}

#[test]
fn a_put_back_that_fails_deletes_nothing() {
    let mut machine = Machine::new("raised-remove-fails");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    let (key, deletes) = (machine.ceiling.key_now(), machine.ceiling.deletes().len());
    machine.limit.fail_next_writes(1, GpuError::other("the driver refused the limit"));
    let (removed, lines) = engine.remove_override_logged(&id(), WHO);
    let error = removed.unwrap_err();
    let OverrideError::NotPutBack(text) = &error else { panic!("{error:?}") };
    assert_eq!(
        text,
        "the override was not removed, and nothing was deleted: a limit above the factory maximum \
         is put back before the values are deleted, and that could not be done: the driver did \
         not accept the change: the driver refused the limit"
    );
    assert_eq!(lines, [format!("override on GPU g0: {text}")]);
    assert_eq!(machine.ceiling.deletes().len(), deletes, "nothing was deleted");
    assert_eq!(machine.ceiling.key_now(), key);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    let tuned = engine.tuning_state(&id());
    assert_eq!(tuned.applied.and_then(|values| values.power_limit_mw), Some(190_000), "still applied");
    assert_eq!(machine.limit.current(), Some(190_000));
}

#[test]
fn a_raised_apply_whose_way_back_fails_stays_raised_watched_and_revertable() {
    let mut machine = Machine::new("raised-undo-fails");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    // The next raise is refused, and so is the way back to 175 W: the
    // hardware keeps the 190 W of the earlier apply.
    machine.limit.fail_next_writes(2, GpuError::other("the driver refused the limit"));
    let error = engine.apply(&id(), &power_limit(195_000), Override).unwrap_err();
    assert!(matches!(&error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("it stays applied in part, is watched, and putting back what was there before (a revert) can be tried again"), "{text}");
    assert_eq!(machine.limit.current(), Some(190_000), "above the factory maximum still");
    // The entry is not closed: it is a raised one still, for the safeguard,
    // the removal of the override and an orderly stop.
    let state = engine.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(gt_core::IncidentKind::PutBackFailed));
    assert!(engine.holds_raised_limit(&id()));
    // The watch finds it changed and the safeguard puts it back at once.
    let (dropped, lines) = engine.check_applied_logged();
    assert_eq!(dropped.len(), 1);
    assert!(has(&lines, "was set aside"), "{lines:?}");
    assert!(has(&lines, "what was applied was put back at once, to 175.0 W"), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(!engine.holds_raised_limit(&id()));

    // The same again on a fresh machine (the control is read-only for the
    // rest of this run), settled by a revert (what an orderly stop does).
    drop(machine);
    let mut machine = Machine::new("raised-undo-fails-revert");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    machine.limit.fail_next_writes(2, GpuError::other("the driver refused the limit"));
    engine.apply(&id(), &power_limit(195_000), Override).unwrap_err();
    assert!(engine.holds_raised_limit(&id()));
    assert_eq!(engine.revert(&id()).unwrap().restored.power_limit_mw, Some(175_000));
    assert_eq!(machine.limit.current(), Some(175_000));
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::None);
}

#[test]
fn without_a_map_a_ceiling_in_force_keeps_its_factory_maximum_from_the_journal() {
    let mut machine = Machine::new("raised-no-map");
    machine.ceiling_on_trial();
    // The image held no longer gives a map: the journal's factory maximum
    // of 175 W stands, not the 200 W the driver reports under the ceiling.
    // (This machine's trusted baseline recorded 175 W as well, so this walks
    // the engine's path; the pure cases without such a baseline, which the
    // journal alone answers, are in `tuning::view::limits_factory_tests`.)
    let image = machine.ceiling.handed().last().cloned().unwrap();
    machine.ceiling.set_map(&image, Err(gt_core::MapError::DoesNotReconcile("another maximum".into())));
    machine.limit.set_current(200_000);
    assert_eq!(max_and_ceiling(&machine), (Some(175_000), Some(200_000)));
    let engine = machine.engine();
    let writes = machine.limit.writes();
    let error = engine.apply(&id(), &power_limit(190_000), Tune).unwrap_err();
    assert!(matches!(&error, TuningError::NeedsOverride(_)), "{error:?}");
    assert_eq!(machine.limit.writes(), writes, "nothing was written");
    // With `override` it is applied, and recorded as raised.
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    assert!(engine.holds_raised_limit(&id()));
}

#[test]
fn a_limit_within_the_factory_range_is_left_applied_by_the_removal() {
    let mut machine = Machine::new("raised-remove-within");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(160_000), Tune).unwrap();
    let (removed, lines) = engine.remove_override_logged(&id(), WHO);
    assert_eq!(removed.unwrap().0.status, OverrideStatus::RemovalPending);
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(160_000));
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::Applied);
}

//! Profiles that hold a power limit and a platform power budget (stored,
//! applied, kept, applied at start), and the factory maximum that comes
//! from the map of a firmware image. On fake controls, a fake key and
//! images built in memory; no hardware is touched.

use gt_core::{
    MapError, ProfileDraft, ProfileState, TuningSource, TuningStatus, TuningValues,
};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_power::{
    both, power, power_engine_in, power_rig, power_rig_over, PowerRig, BUDGET, LIMIT,
};
use super::tests_startup::MONDAY;
use super::tests_tuning::{id, start_in};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::profiles::store::StartPhase;
use crate::profiles::{ProfileError, Settle};
use crate::testing::{fake_map, Fake, FakeCeiling, FakeControls, FakeLimit};
use crate::tuning::store::JOURNAL_FILE;
use crate::tuning::{ApplyLevel, TuningError};

/// A draft of a new profile for `g0` that holds `values`.
fn draft(name: &str, values: TuningValues) -> ProfileDraft {
    ProfileDraft { id: None, name: name.into(), gpu: Some(id()), values, automatic: gt_core::Automatic::NONE }
}

#[test]
fn the_values_of_a_profile_are_checked_the_way_an_apply_checks_them() {
    let rig = power_rig("power-profile-check");
    let refused = |values: TuningValues, text: &str| {
        let error = rig.engine.put_profile(&draft("Quiet", values)).unwrap_err();
        assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
        assert_eq!((error.to_string().as_str(), error.wire_code()), (text, "out_of_range"));
    };
    // Each value in its own range and on its step.
    refused(
        power(Some(176_000), None),
        "176.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit",
    );
    refused(
        both(100_000, 200_500),
        "200.5 W is not a whole multiple of 1.0 W, the step of the platform power budget",
    );
    // The budget below the lowest value the platform controller keeps.
    refused(
        power(None, Some(150_000)),
        "150.0 W is outside the 175.0 W to 305.0 W this GPU allows for the platform power budget",
    );
    assert!(rig.engine.profiles().is_empty());
    // Nothing across the two: a power limit above the budget it is stored
    // with is fine, each in its own range.
    rig.controls.budget().set_range(Some(100_000), None, None);
    rig.save("Tight", both(175_000, 150_000));
    rig.controls.budget().set_range(Some(175_000), None, None);

    // A profile that holds both, and one that holds all three.
    let quiet = rig.save("Quiet", both(100_000, 200_000));
    assert_eq!(quiet.values, both(100_000, 200_000));
    assert_eq!((quiet.state, quiet.can_apply_automatically), (ProfileState::Untested, true));
    let all = TuningValues { gpu_temp_limit_mc: Some(80_000), ..both(120_000, 200_000) };
    assert!(rig.save("Cool", all).can_apply_automatically);
    // Whether a control can be written at this moment is for the apply to
    // say: the values of a profile are still checked and stored.
    rig.controls.power_limit().set_writable(false);
    rig.save("Later", power(Some(150_000), None));
    rig.controls.power_limit().set_writable(true);
    // Storing reads the ranges and touches nothing else.
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    rig.finish();

    // A control the machine does not have cannot be in a profile for it.
    let sentence = "this machine has no platform power controller";
    let controls = FakeControls::laptop().without(BUDGET, GpuError::not_supported(sentence));
    let rig = power_rig_over("power-profile-no-controller", controls);
    let error = rig.engine.put_profile(&draft("Quiet", both(100_000, 200_000))).unwrap_err();
    assert!(matches!(error, ProfileError::NotAvailable(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        format!("the platform power budget cannot be changed here: {sentence}")
    );
    rig.save("Quiet", power(Some(100_000), None));
    rig.finish();
}

#[test]
fn a_profile_with_both_values_is_applied_on_trial_and_kept() {
    let rig = power_rig("power-profile-apply");
    let quiet = rig.save("Quiet", both(100_000, 200_000));
    let applied = rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap();
    // The same apply as values named by hand: the fixed order,
    // read back, and the first write of each control is its test.
    assert_eq!(rig.written(), [(LIMIT, 100_000), (BUDGET, 200_000)]);
    assert_eq!(applied.first_confirmed, [LIMIT, BUDGET]);
    let state = &applied.state;
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::Profile)));
    assert_eq!(state.profile.as_deref(), Some(quiet.id.as_str()));
    assert_eq!((state.applied, state.before), (Some(both(100_000, 200_000)), Some(both(175_000, 305_000))));
    assert_eq!(rig.profile_state(&quiet.id), (ProfileState::OnTrial, None));
    // Kept, and nothing is written for that.
    let (kept, _) = rig.engine.keep(&id()).unwrap();
    assert_eq!((kept.id.as_str(), kept.state), (quiet.id.as_str(), ProfileState::Kept));
    assert!(rig.written().is_empty());
    // Both are of the kind that may be applied at start.
    let marked = ProfileDraft {
        id: Some(kept.id.clone()),
        name: kept.name.clone(),
        gpu: None,
        values: kept.values,
        automatic: gt_core::Automatic::BOTH,
    };
    let marked = rig.engine.put_profile(&marked).unwrap();
    assert!(marked.automatic.any() && marked.state == ProfileState::Kept);
    // Put back, in the same order. A kept profile stays kept.
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, both(175_000, 305_000));
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.profile_state(&quiet.id), (ProfileState::Kept, None));

    // The next run of the service, in a run of Windows it can tell.
    let PowerRig { dir, controls, engine } = rig;
    drop(engine);
    let mut engine = power_engine_in(&dir, &controls);
    engine.set_boot_session_source(Arc::new(|| Some(MONDAY)));
    engine.recover_tuning_at_start();
    let rig = PowerRig { dir, controls, engine };
    let lines = rig.engine.start_up_apply();
    assert_eq!(
        lines,
        [format!(
            "start-up apply for g0: the profile `Quiet` ({}) was applied: the power limit of \
             100.0 W, the platform power budget of 200.0 W; before: the power limit of 175.0 W, \
             the platform power budget of 305.0 W",
            quiet.id
        )]
    );
    assert_eq!(rig.written(), [(LIMIT, 100_000), (BUDGET, 200_000)]);
    let state = rig.state();
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(state.applied, Some(both(100_000, 200_000)));
    let records = crate::profiles::store::load_start_records(&rig.dir, &test_trust()).unwrap();
    let record = records.record(&id()).expect("the record of the start-up apply");
    assert_eq!((record.profile.as_str(), record.phase), (quiet.id.as_str(), StartPhase::InProgress));
    // Two minutes later both are still in place: it survived.
    let settled = rig.engine.settle_start_up_apply(Settle::Survived);
    assert!(settled[0].contains("is recorded as survived"), "{settled:?}");
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, both(175_000, 305_000));
    rig.finish();
}

#[test]
fn a_start_up_apply_that_the_platform_no_longer_allows_is_refused_and_nothing_is_written() {
    // Kept and marked while the budget stood at 305 W.
    let rig = power_rig("power-start-refused");
    let quiet = rig.save("Quiet", both(100_000, 250_000));
    rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap();
    rig.engine.keep(&id()).unwrap();
    let marked = ProfileDraft {
        id: Some(quiet.id.clone()),
        name: quiet.name.clone(),
        gpu: None,
        values: quiet.values,
        automatic: gt_core::Automatic::BOTH,
    };
    rig.engine.put_profile(&marked).unwrap();
    rig.engine.revert(&id()).unwrap();
    let PowerRig { dir, controls, engine } = rig;
    drop(engine);
    // After a restart of Windows the platform's own budget is lower than
    // the one the profile holds: this app may not raise it.
    controls.budget().set_current(230_000);
    controls.forget_writes();
    let mut engine = power_engine_in(&dir, &controls);
    engine.set_boot_session_source(Arc::new(|| Some(MONDAY)));
    engine.recover_tuning_at_start();
    let rig = PowerRig { dir, controls, engine };
    let lines = rig.engine.start_up_apply();
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("was not applied"), "{line}");
    assert!(
        line.contains("250.0 W is outside the 175.0 W to 230.0 W this GPU allows for the platform power budget"),
        "{line}"
    );
    assert!(rig.controls.writes().is_empty(), "nothing was written, not even the power limit");
    assert_eq!(rig.state().status, TuningStatus::None);
    assert_eq!(rig.profile_state(&quiet.id).0, ProfileState::Kept, "the profile stays kept");
    rig.finish();
}

/// `g0` with the laptop's controls, except that its driver reports a power
/// limit raised to 250 W, and with a driver key and maps as `ceiling` has
/// them; its data folder is `dir`.
fn raised_engine(dir: &Path, controls: &FakeControls, ceiling: &FakeCeiling) -> Engine {
    let fake = Fake {
        name: "fake",
        controls: Some(controls.clone()),
        ceiling: Some(ceiling.clone()),
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    start_in(vec![gpu("g0", fake)], store)
}

#[test]
fn the_factory_maximum_comes_from_the_map_of_the_image_the_engine_holds() {
    let dir = temp_dir("power-map");
    let ceiling = FakeCeiling::new();
    // The driver reports 250 W as default and maximum, and a baseline taken
    // now records that as what the hardware reported.
    let controls = FakeControls::laptop().with(FakeLimit::power(5_000, 250_000, 250_000, 250_000));
    let engine = raised_engine(&dir, &controls, &ceiling);
    let limit = |engine: &Engine| {
        let controls = engine.controls(&id()).unwrap();
        controls.into_iter().find(|info| info.id == LIMIT).expect("the power limit")
    };
    // No image yet: the reported maximum of a trusted baseline, and the
    // backend is not asked for any map.
    assert!(engine.baseline(&id()).unwrap().is_trusted());
    assert_eq!(limit(&engine).max, Some(250_000));
    assert!(ceiling.handed().is_empty());

    // The image says that the factory maximum is 175 W.
    let image: Vec<u8> = (0..64).collect();
    ceiling.set_map(&image, Ok(fake_map()));
    engine.put_firmware_image(&id(), &image).unwrap();
    let handed = ceiling.handed().len();
    assert_eq!(limit(&engine).max, Some(175_000));
    assert_eq!(ceiling.handed().len(), handed + 1, "the map is built once for one look");
    assert_eq!(ceiling.handed().last(), Some(&image));
    // An apply goes by it too, and builds it once.
    let refused = engine.apply(&id(), &power(Some(176_000), None), crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(refused, TuningError::OutOfRange(_)), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        "176.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit"
    );
    assert_eq!(ceiling.handed().len(), handed + 2);
    assert!(controls.writes().is_empty());
    engine.apply(&id(), &power(Some(170_000), None), crate::ApplyLevel::Tune).unwrap();
    assert_eq!(ceiling.handed().len(), handed + 3);
    assert_eq!(controls.writes(), [(LIMIT, 170_000)]);
    // So does the check of a profile's values.
    let error = engine.put_profile(&draft("Loud", power(Some(200_000), None))).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    assert_eq!(ceiling.handed().len(), handed + 4);
    // Putting back what was there needs no range, and no map: 250 W, which
    // no apply would be allowed to set here.
    assert_eq!(engine.revert(&id()).unwrap().restored, power(Some(250_000), None));
    assert_eq!(controls.power_limit().current(), Some(250_000));
    assert_eq!(ceiling.handed().len(), handed + 4);
    // Neither does the watch.
    assert!(engine.check_applied().is_empty());
    assert_eq!(ceiling.handed().len(), handed + 4);

    // A backend that cannot write the control is not asked for the map.
    controls.power_limit().set_writable(false);
    assert_eq!(limit(&engine).state, CapabilityState::ReadOnly);
    assert_eq!(ceiling.handed().len(), handed + 4);
    controls.power_limit().set_writable(true);
    // An image that gives no map today: the next source decides.
    ceiling.set_map(&image, Err(MapError::DoesNotReconcile("it does not fit today".into())));
    assert_eq!(limit(&engine).max, Some(250_000));
    assert_eq!(ceiling.handed().len(), handed + 5, "it was asked, and gave none");
    drop(engine);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_gpu_without_a_power_limit_never_has_its_map_built_for_a_look_at_its_controls() {
    let dir = temp_dir("power-map-unused");
    let ceiling = FakeCeiling::new();
    let limit = FakeLimit::laptop();
    let fake = Fake {
        name: "fake",
        limit: Some(limit.clone()),
        ceiling: Some(ceiling.clone()),
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let engine = start_in(vec![gpu("g0", fake)], store);
    let image: Vec<u8> = (0..64).collect();
    ceiling.set_map(&image, Ok(fake_map()));
    engine.put_firmware_image(&id(), &image).unwrap();
    let handed = ceiling.handed().len();
    assert_eq!(engine.controls(&id()).unwrap().len(), 1);
    let values = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
    engine.apply(&id(), &values, crate::ApplyLevel::Tune).unwrap();
    engine.revert(&id()).unwrap();
    assert_eq!(ceiling.handed().len(), handed, "the temperature limit has no factory value in a map");
    assert_eq!(limit.writes(), [80_000, 87_000]);
    drop(engine);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_profile_takes_the_place_of_all_that_was_applied() {
    let rig = power_rig("power-profile-replaces");
    let quiet = rig.save("Quiet", both(100_000, 200_000));
    let desk = rig.save("Desk", power(Some(120_000), None));
    let tight = rig.save("Tight", power(Some(150_000), None));
    let apply = |id_of: &str| rig.engine.apply_profile(&id(), id_of, ApplyLevel::Tune);
    apply(&quiet.id).unwrap();
    rig.written();

    // One that names less: what it does not name goes back first.
    let applied = apply(&desk.id).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000), (LIMIT, 120_000)]);
    let state = applied.state;
    assert_eq!((state.applied, state.before), (Some(desk.values), Some(power(Some(175_000), None))));
    assert_eq!(state.profile.as_deref(), Some(desk.id.as_str()));
    assert_eq!(rig.profile_state(&quiet.id), (ProfileState::Untested, None));

    // One that names all that is applied is written over it.
    apply(&quiet.id).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 100_000), (BUDGET, 200_000)]);

    // One that is refused leaves everything as it is.
    rig.controls.power_limit().set_range(Some(5_000), Some(140_000), Some(140_000));
    let before = rig.state();
    let error = apply(&tight.id).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    rig.controls.power_limit().set_range(Some(5_000), Some(175_000), Some(175_000));
    rig.controls.power_limit().set_writable(false);
    apply(&tight.id).unwrap_err();
    rig.controls.power_limit().set_writable(true);
    assert!(rig.written().is_empty());
    assert_eq!(rig.state(), before);

    // Values named by hand still go on top of what is there.
    let by_hand = rig.engine.apply(&id(), &power(Some(130_000), None), ApplyLevel::Tune).unwrap();
    assert_eq!(by_hand.state.applied, Some(both(130_000, 200_000)));
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

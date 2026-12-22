//! The current limits after an apply: the watch noticing one changed behind
//! the engine's back, recovery at start, and a profile that holds one
//! (stored, applied, kept, applied at start). On fake controls; no hardware
//! is touched.

use gt_core::{IncidentKind, ProfileDraft, ProfileState, TuningSource, TuningStatus, TuningValues};

use super::tests_current::{amps, one, CORE, INPUT};
use super::tests_power::{power_engine_in, power_rig_over, PowerRig, LIMIT};
use super::tests_startup::MONDAY;
use super::tests_tuning::id;
use super::*;
use crate::profiles::Settle;
use crate::testing::FakeControls;
use crate::tuning::LEFT_UNWATCHED;

fn rig(name: &str) -> PowerRig {
    power_rig_over(name, FakeControls::laptop_with_currents())
}

#[test]
fn the_watch_notices_a_current_limit_changed_behind_its_back_and_writes_nothing() {
    let rig = rig("current-dropped");
    rig.apply(amps(Some(188_000), Some(12_000), None)).unwrap();
    rig.written();
    assert!(rig.engine.check_applied().is_empty(), "still there");
    // The driver puts the core rail back by itself.
    rig.controls.current_limit(CORE).set_current(189_000);
    let dropped = rig.engine.check_applied();
    let [state] = &dropped[..] else { panic!("one GPU dropped: {dropped:?}") };
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.as_ref().expect("an incident");
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "the core rail current limit reads 189.0 A where 188.0 A was applied: the driver was \
         reset or another program changed it; the input current limit of 12.0 A, applied with \
         it, is still in place: it is no longer watched, and nothing puts it back"
    );
    assert!(rig.written().is_empty());
    assert!(rig.journal().entries.is_empty());
    assert!(rig.engine.check_applied().is_empty(), "reported once");
    assert_eq!(rig.controls.current_limit(INPUT).current(), Some(12_000));
    rig.finish();
}

#[test]
fn current_limits_still_applied_at_start_are_put_back_in_the_fixed_order() {
    let first = rig("current-recover");
    let values = TuningValues { power_limit_mw: Some(150_000), ..amps(Some(188_000), Some(12_000), None) };
    first.apply(values).unwrap();
    let rig = first.restarted();
    rig.written();
    let line = rig.recover();
    let detail = rig.closed_with(IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "the power limit of 150.0 W, the core rail current limit of 188.0 A, the input current \
         limit of 12.0 A were still applied when the service started, with nobody watching them; \
         they were put back to the power limit of 175.0 W, the core rail current limit of 189.0 \
         A, the input current limit of 12.434 A"
    );
    assert!(line.contains(&detail), "{line}");
    assert_eq!(rig.written(), [(LIMIT, 175_000), (CORE, 189_000), (INPUT, 12_434)]);
    rig.finish();

    // Gone: Windows or the driver restarted, and nothing is written.
    let first = self::rig("current-recover-lost");
    first.apply(one(CORE, 188_000)).unwrap();
    let rig = first.restarted();
    rig.controls.current_limit(CORE).set_current(189_000);
    rig.written();
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::Lost),
        "the core rail current limit of 188.0 A, applied earlier, is gone (the core rail current \
         limit reads 189.0 A): Windows or the driver restarted; the journal entry was closed as \
         lost and nothing was written"
    );
    assert!(rig.written().is_empty());
    rig.finish();
}

#[test]
fn a_profile_with_a_current_limit_is_stored_applied_kept_and_applied_at_start() {
    let rig = rig("current-profile");
    // Checked the way an apply checks it.
    let draft = |values| ProfileDraft { id: None, name: "Rails".into(), gpu: Some(id()), values, automatic: gt_core::Automatic::NONE };
    let error = rig.engine.put_profile(&draft(one(CORE, 187_223))).unwrap_err();
    assert_eq!(error.to_string(), "187.223 A is not a whole multiple of 0.1 A, the step of the core rail current limit");
    let rails = rig.save("Rails", amps(Some(188_000), Some(12_000), None));
    assert_eq!(rails.values, amps(Some(188_000), Some(12_000), None));
    assert_eq!((rails.state, rails.can_apply_automatically), (ProfileState::Untested, true));
    assert!(rig.written().is_empty(), "storing writes nothing to hardware");

    let applied = rig.engine.apply_profile(&id(), &rails.id, crate::ApplyLevel::Tune).unwrap();
    assert_eq!(rig.written(), [(CORE, 188_000), (INPUT, 12_000)]);
    assert_eq!(applied.first_confirmed, [CORE, INPUT]);
    assert_eq!(applied.state.profile.as_deref(), Some(rails.id.as_str()));
    assert_eq!(rig.profile_state(&rails.id), (ProfileState::OnTrial, None));
    let (kept, _) = rig.engine.keep(&id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    let marked = ProfileDraft {
        id: Some(kept.id.clone()),
        name: kept.name.clone(),
        gpu: None,
        values: kept.values,
        automatic: gt_core::Automatic::BOTH,
    };
    let marked = rig.engine.put_profile(&marked).unwrap();
    assert!(marked.automatic.any() && marked.state == ProfileState::Kept);
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, amps(Some(189_000), Some(12_434), None));
    assert_eq!(rig.written(), [(CORE, 189_000), (INPUT, 12_434)]);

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
            "start-up apply for g0: the profile `Rails` ({}) was applied: the core rail current \
             limit of 188.0 A, the input current limit of 12.0 A; before: the core rail current \
             limit of 189.0 A, the input current limit of 12.434 A",
            rails.id
        )]
    );
    assert_eq!(rig.written(), [(CORE, 188_000), (INPUT, 12_000)]);
    let state = rig.state();
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    let settled = rig.engine.settle_start_up_apply(Settle::Survived);
    assert!(settled[0].contains("is recorded as survived"), "{settled:?}");
    assert_eq!(rig.profile_state(&rails.id).0, ProfileState::Kept);

    // Left applied by a run that ended without putting it back: put back at
    // the next start, and the profile is suspect.
    let rig = rig.restarted();
    rig.written();
    rig.recover();
    rig.closed_with(IncidentKind::RevertedAtStart);
    assert_eq!(rig.written(), [(CORE, 189_000), (INPUT, 12_434)]);
    assert_eq!(rig.profile_state(&rails.id), (ProfileState::Suspect, Some(LEFT_UNWATCHED.to_owned())));
    rig.finish();
}

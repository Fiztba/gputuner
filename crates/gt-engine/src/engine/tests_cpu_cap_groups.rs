//! A limit for each group of cores through the engine (since 2026-12-03),
//! on a power plan in memory: the refusals, the classes written, the
//! user's limits kept across a restart, the guard's hold and the watch that
//! ends it. No real power plan is read or written.

use std::fs;

use gt_core::cpu_cap::{CoreGroupKind, CpuCapRefusal, CpuLimit};

use super::tests::test_trust;
use super::tests_cpu_cap::{cap_engine, CapRig, WHO};
use crate::cpu_cap::journal;
use crate::cpu_cap::limits::{self, LimitsFile};
use crate::cpu_cap::{CpuCapError, LIMITS_CORRUPT_FILE, LIMITS_FILE};
use crate::testing::{group, FakePowerPlan, BALANCED};

fn limit(class: usize, mhz: Option<u32>) -> CpuLimit {
    CpuLimit { class, mhz }
}

/// The stored limits on disk.
fn stored(rig: &CapRig) -> [Option<u32>; 3] {
    limits::load(&rig.dir, &test_trust()).limits
}

/// A guard's account for a hold.
const GUARD: &str = "the drain guard";

#[test]
fn each_refusal_of_a_limit_by_class_writes_nothing() {
    let rig = CapRig::new("groups-refused", FakePowerPlan::laptop_groups());
    let refused = |limits: &[CpuLimit]| match rig.engine.set_cpu_limits(limits, WHO) {
        Err(CpuCapError::Refused(refusal)) => refusal,
        other => panic!("{limits:?}: {other:?}"),
    };
    assert_eq!(refused(&[limit(1, Some(4_500)), limit(1, None)]), CpuCapRefusal::Repeated { class: 1 });
    let none = refused(&[limit(2, Some(4_500))]);
    assert!(matches!(none, CpuCapRefusal::NoSuchGroup { class: 2, .. }), "{none:?}");
    assert_eq!(none.to_string(), "this processor has no cores of efficiency class 2; it has classes 0 and 1");
    assert!(matches!(refused(&[limit(0, Some(500))]), CpuCapRefusal::BelowFloor { .. }));
    // A class Windows has no setting for.
    rig.plan.set_present([true, false, true]);
    match rig.engine.set_cpu_limits(&[limit(1, Some(4_500))], WHO) {
        Err(CpuCapError::NotAvailable(why)) => {
            assert_eq!(why, "Windows has no setting for efficiency class 1 here, so its cores get no limit")
        }
        other => panic!("{other:?}"),
    }
    assert!(rig.plan.writes().is_empty());
    assert_eq!(stored(&rig), [None; 3], "nothing is stored");
    rig.finish();
}

#[test]
fn one_class_is_written_and_the_others_are_left_untouched() {
    let rig = CapRig::new("groups-one", FakePowerPlan::laptop_groups());
    rig.plan.set_caps(BALANCED, [0, 0, 3_700]);
    let change = rig.engine.set_cpu_limits(&[limit(1, Some(4_500))], WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 4_500, 3_700]));
    assert_eq!((rig.plan.writes_of(0), rig.plan.writes_of(1), rig.plan.writes_of(2)), (0, 1, 0));
    let groups = change.state.groups.expect("the groups");
    assert_eq!(groups.len(), 2, "a class without cores is no group");
    assert_eq!((groups[0].class, groups[0].kind, groups[0].cores), (1, CoreGroupKind::Performance, 8));
    assert_eq!((groups[1].class, groups[1].kind, groups[1].cores), (0, CoreGroupKind::Efficiency, 16));
    assert_eq!((groups[0].limit_mhz, groups[0].written_mhz, groups[0].before_mhz), (Some(4_500), Some(4_500), Some(0)));
    assert_eq!((groups[1].limit_mhz, groups[1].written_mhz), (None, None));
    assert_eq!(groups[0].logical_processors.len(), 16);
    assert_eq!(stored(&rig), [None, Some(4_500), None]);
    // The second group; the first stays as it is and is not written again.
    rig.engine.set_cpu_limits(&[limit(0, Some(3_000))], WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 4_500, 3_700]));
    assert_eq!((rig.plan.writes_of(0), rig.plan.writes_of(1), rig.plan.writes_of(2)), (1, 1, 0));
    assert_eq!(stored(&rig), [Some(3_000), Some(4_500), None]);
    // One taken away: only its class is put back.
    rig.engine.set_cpu_limits(&[limit(1, None)], WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 0, 3_700]));
    assert_eq!(stored(&rig), [Some(3_000), None, None]);
    rig.finish();
}

#[test]
fn an_older_clients_single_number_limits_every_group_and_never_a_class_without_cores() {
    let rig = CapRig::new("groups-every", FakePowerPlan::laptop_groups());
    let change = rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 3_000, 0]));
    assert_eq!(rig.plan.writes_of(2), 0, "class 2 has no cores");
    assert_eq!(change.state.applied_mhz, Some(3_000));
    assert_eq!(stored(&rig), [Some(3_000), Some(3_000), None]);
    // Clear forgets them.
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert_eq!(stored(&rig), [None; 3]);
    rig.finish();
}

#[test]
fn a_machine_with_one_class_has_one_group_called_all() {
    let rig = CapRig::new("groups-all", FakePowerPlan::laptop());
    rig.plan.set_groups(vec![group(0, 8, 0)]);
    rig.plan.set_top(0, Some(4_650));
    let state = rig.engine.cpu_cap_state();
    let groups = state.groups.expect("the groups");
    assert_eq!(groups.len(), 1);
    assert_eq!((groups[0].kind, groups[0].top_mhz), (CoreGroupKind::All, 4_700), "rounded up to 100 MHz");
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 0, 0]));
    assert_eq!((rig.plan.writes_of(1), rig.plan.writes_of(2)), (0, 0));
    rig.finish();
}

/// The wire example of a state with holds is the engine's: a hold below a
/// user's limit, a hold where there is none, and a limit with no hold.
#[test]
fn the_held_example_is_what_the_engine_answers() {
    let rig = CapRig::new("groups-held-example", FakePowerPlan::laptop());
    rig.engine.set_cpu_limits(&[limit(2, Some(4_500)), limit(0, Some(3_000))], WHO).unwrap();
    rig.engine.hold_cpu_classes(&[limit(2, Some(2_800)), limit(1, Some(3_200))], GUARD).unwrap();
    let state = serde_json::to_value(rig.engine.cpu_cap_state()).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/get_cpu_cap_held.response.json");
    let example: serde_json::Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let mut wanted = example["result"]["state"].clone();
    wanted["applied_at_unix_s"] = state["applied_at_unix_s"].clone();
    assert_eq!(state, wanted);
    rig.finish();
}

#[test]
fn a_hold_below_at_and_above_the_users_limit_and_with_none() {
    let rig = CapRig::new("groups-hold", FakePowerPlan::laptop_groups());
    rig.engine.set_cpu_limits(&[limit(1, Some(4_500))], WHO).unwrap();
    let written = |class: usize| rig.plan.caps(BALANCED).unwrap()[class];
    // Below: the hold.
    let change = rig.engine.hold_cpu_classes(&[limit(1, Some(3_000))], GUARD).unwrap();
    assert_eq!(written(1), 3_000);
    let group = change.state.groups.unwrap().into_iter().find(|g| g.class == 1).unwrap();
    assert_eq!((group.limit_mhz, group.guard_mhz, group.written_mhz), (Some(4_500), Some(3_000), Some(3_000)));
    // At: the same.
    rig.engine.hold_cpu_classes(&[limit(1, Some(4_500))], GUARD).unwrap();
    assert_eq!(written(1), 4_500);
    // Above: the user's limit holds.
    rig.engine.hold_cpu_classes(&[limit(1, Some(5_000))], GUARD).unwrap();
    assert_eq!(written(1), 4_500);
    // A hold where the user asked for nothing.
    rig.engine.hold_cpu_classes(&[limit(0, Some(2_800))], GUARD).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([2_800, 4_500, 0]));
    // A hold is never stored.
    assert_eq!(stored(&rig), [None, Some(4_500), None]);
    // The holds taken away: the user's limit is left.
    rig.engine.hold_cpu_classes(&[limit(0, None), limit(1, None)], GUARD).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 4_500, 0]));
    rig.finish();
}

#[test]
fn the_users_change_during_a_hold_is_stored_and_the_hold_stays() {
    let rig = CapRig::new("groups-hold-user", FakePowerPlan::laptop_groups());
    rig.engine.hold_cpu_classes(&[limit(1, Some(3_000))], GUARD).unwrap();
    // A user limit below the hold.
    rig.engine.set_cpu_limits(&[limit(1, Some(2_500))], WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 2_500, 0]));
    // Above it: the hold.
    rig.engine.set_cpu_limits(&[limit(1, Some(4_000))], WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 3_000, 0]));
    assert_eq!(stored(&rig), [None, Some(4_000), None]);
    // A clear forgets the user's limits; the hold stays.
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 3_000, 0]));
    assert_eq!(stored(&rig), [None; 3]);
    assert_eq!(rig.engine.cpu_cap_state().groups.unwrap()[0].guard_mhz, Some(3_000));
    rig.finish();
}

#[test]
fn the_watch_ends_a_hold_somebody_else_overrode() {
    let rig = CapRig::new("groups-hold-ended", FakePowerPlan::laptop_groups());
    rig.engine.hold_cpu_classes(&[limit(0, Some(2_800))], GUARD).unwrap();
    assert!(rig.engine.ended_cpu_holds().is_empty());
    rig.plan.set_caps(BALANCED, [2_400, 0, 0]);
    let lines = rig.engine.check_cpu_cap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(rig.engine.ended_cpu_holds(), vec![0]);
    assert!(rig.engine.ended_cpu_holds().is_empty(), "said once");
    assert_eq!(rig.engine.cpu_cap_state().groups.unwrap()[1].guard_mhz, None);
    assert_eq!(rig.plan.caps(BALANCED), Some([2_400, 0, 0]), "their value stays");
    rig.finish();
}

/// The service stops (the cap is put back), and a new process starts on
/// the same folder.
fn restart(rig: CapRig, safe_mode: bool) -> (CapRig, Vec<String>) {
    rig.engine.put_back_cpu_cap("for a stop of the service");
    let CapRig { dir, plan, mut engine, .. } = rig;
    engine.shutdown();
    drop(engine);
    // Another process wrote whatever entry is left.
    if let Ok(mut file) = journal::load(&dir, &test_trust()) {
        if let Some(entry) = file.entry.as_mut() {
            entry.process = 2;
            journal::save(&dir, &test_trust(), &file).unwrap();
        }
    }
    let mut engine = cap_engine(&dir, &plan);
    engine.set_safe_mode(safe_mode);
    let lines = engine.cpu_cap_at_start();
    let events = engine.subscribe_events();
    (CapRig { dir, plan, engine, events }, lines)
}

#[test]
fn the_stored_limits_are_applied_again_at_start_but_not_in_safe_mode() {
    let rig = CapRig::new("groups-restart", FakePowerPlan::laptop_groups());
    rig.engine.set_cpu_limits(&[limit(1, Some(4_500)), limit(0, Some(3_000))], WHO).unwrap();
    let (rig, lines) = restart(rig, false);
    assert!(lines.iter().any(|l| l == "cap: the stored CPU limits were applied again at start"), "{lines:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 4_500, 0]));
    let entry = rig.engine.cpu_cap_entry().expect("an entry");
    assert_eq!(entry.who, "the stored CPU limits");
    // Safe Mode: nothing is applied, and they stay stored.
    let (rig, lines) = restart(rig, true);
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert_eq!(stored(&rig), [Some(3_000), Some(4_500), None]);
    rig.finish();
}

#[test]
fn a_stored_limit_that_cannot_be_applied_stays_stored() {
    let rig = CapRig::new("groups-kept", FakePowerPlan::laptop_groups());
    rig.engine.set_cpu_limits(&[limit(1, Some(4_500)), limit(0, Some(3_000))], WHO).unwrap();
    rig.engine.put_back_cpu_cap("for a stop of the service");
    // Somebody set a lower value in class 1 while the service was stopped.
    rig.plan.set_caps(BALANCED, [0, 2_000, 0]);
    let (rig, lines) = restart(rig, false);
    let kept = lines.iter().find(|l| l.contains("a stored CPU limit could not be applied at start"));
    let kept = kept.unwrap_or_else(|| panic!("{lines:?}"));
    assert!(kept.contains("class 1: ") && kept.ends_with("; it stays stored"), "{kept}");
    // The other is applied; theirs stays.
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000, 2_000, 0]));
    assert_eq!(stored(&rig), [Some(3_000), Some(4_500), None]);
    rig.finish();
}

#[test]
fn an_unusable_limits_file_is_set_aside_at_start() {
    let rig = CapRig::new("groups-unusable", FakePowerPlan::laptop_groups());
    rig.engine.set_cpu_limits(&[limit(1, Some(4_500))], WHO).unwrap();
    let file = LimitsFile { limits_mhz: [Some(500), None, None], ..LimitsFile::default() };
    let text = serde_json::to_string(&file).unwrap();
    rig.engine.put_back_cpu_cap("for a stop of the service");
    fs::write(rig.dir.join(LIMITS_FILE), text).unwrap();
    let (rig, lines) = restart(rig, false);
    let said = lines.iter().find(|l| l.contains("cannot be used, so none are applied"));
    let said = said.unwrap_or_else(|| panic!("{lines:?}"));
    assert!(said.ends_with(&format!("it was moved to {LIMITS_CORRUPT_FILE}")), "{said}");
    assert!(rig.dir.join(LIMITS_CORRUPT_FILE).exists() && !rig.dir.join(LIMITS_FILE).exists());
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]), "nothing is applied");
    rig.finish();
}

#[test]
fn a_journal_of_the_older_form_is_put_back_at_start() {
    let rig = CapRig::new("groups-older", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    // The journal as a build before 2026-12-03 wrote it: version 1, one
    // value for every class.
    let mut older = serde_json::to_value(rig.journal()).unwrap();
    older["version"] = 1.into();
    let entry = older["entry"].as_object_mut().unwrap();
    entry.remove("asked_mhz");
    entry.remove("written_mhz");
    entry.insert("process".into(), 2.into());
    let CapRig { dir, plan, mut engine, .. } = rig;
    engine.shutdown();
    drop(engine);
    fs::write(dir.join(crate::cpu_cap::CPU_CAP_FILE), serde_json::to_string(&older).unwrap()).unwrap();
    // No limits stored, so nothing is applied again after the put-back.
    let _ = fs::remove_file(dir.join(LIMITS_FILE));
    let mut engine = cap_engine(&dir, &plan);
    let lines = engine.cpu_cap_at_start();
    assert!(lines[0].contains("3000 MHz -> no cap"), "{lines:?}");
    assert_eq!(plan.caps(BALANCED), Some([0; 3]));
    assert!(journal::load(&dir, &test_trust()).unwrap().entry.is_none());
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

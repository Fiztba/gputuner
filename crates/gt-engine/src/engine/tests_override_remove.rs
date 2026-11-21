//! Removing the power-ceiling override through the engine, the settling of
//! a journal at start, a new engine over the same folder, and the app's own
//! values in reports and baselines. On the fake backend, whose driver key
//! is a list held in memory, and fresh folders under the system temp
//! directory. No registry value is created, changed or deleted anywhere.

use std::sync::Mutex;

use gt_core::{ExternalModification, GpuError, ModificationKind, OverrideStatus};

use super::tests_ceiling::id;
use super::tests_override::{proof_value, Rig, MONDAY, TUESDAY, WEDNESDAY, WHO};
use super::*;
use crate::baseline_store::BASELINE_FILE;
use crate::ceiling::journal::{Closing, JournalStatus};
use crate::ceiling::{OverrideError, OWN_MAY_BE_IN_EFFECT};
use crate::testing::{fake_key_value, DeleteFault, Fake, FakeCeiling};

fn closed_how(rig: &Rig) -> Option<Closing> {
    match rig.journal()?.status {
        JournalStatus::Closed { how, .. } => Some(how),
        _ => None,
    }
}

#[test]
fn a_removal_in_the_run_of_windows_of_the_write_closes_the_journal() {
    let rig = Rig::new("remove-same-run");
    rig.proof().unwrap();
    rig.check_journal_first();
    let (state, left) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(rig.ceiling.checks(), [true], "the journal still said written before the deletion");
    assert_eq!(rig.ceiling.deletes(), [vec!["romOverride00".to_owned()]]);
    assert!(rig.ceiling.key_now().is_empty());
    assert!(left.is_empty());
    assert_eq!((state.status, state.own.clone()), (OverrideStatus::None, None));
    assert!(state.key_values.is_empty());
    assert_eq!(closed_how(&rig), Some(Closing::Removed));
    let Some(JournalStatus::Closed { detail, .. }) = rig.journal().map(|j| j.status) else { panic!() };
    assert!(detail.starts_with(WHO) && detail.ends_with("deleted romOverride00"), "{detail}");
    // Nothing more to remove: the state is the answer, and nothing is
    // deleted.
    let (again, left) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!((again, left), (state, Vec::new()));
    assert_eq!(rig.ceiling.deletes().len(), 1);
}

#[test]
fn a_removal_in_a_later_run_of_windows_is_pending_until_the_next() {
    let rig = Rig::new("remove-later-run");
    rig.proof().unwrap();
    rig.run_of_windows(TUESDAY);
    // The driver loaded the values in that run (brief P18-S: the driver's
    // report, not the run of Windows, says whether it holds them).
    rig.ceiling.set_power(Some(super::tests_override_after::driver_with_max(174_000)));
    assert!(!rig.state().own.unwrap().restart_needed, "the driver may have loaded them");
    let (state, left) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    assert!(left.is_empty() && rig.ceiling.key_now().is_empty());
    let Some(JournalStatus::RemovalPending { removed_in_session: boot_session, removed_by, .. }) = rig.journal().map(|j| j.status)
    else {
        panic!("{:?}", rig.journal())
    };
    assert_eq!((boot_session, removed_by.as_str()), (Some(TUESDAY), WHO));
    // Asking again changes nothing.
    let (again, _) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(again.status, OverrideStatus::RemovalPending);
    assert_eq!(rig.ceiling.deletes().len(), 1);
    rig.run_of_windows(WEDNESDAY);
    assert_eq!(rig.state().status, OverrideStatus::None);
    // A run of Windows that cannot be told is never taken for the one it
    // was written in.
    // That rule decides only while the driver's report cannot be read: the
    // report decides first (brief P18-S).
    let rig = Rig::new("remove-untold-run");
    rig.proof().unwrap();
    rig.run_of_windows(0);
    rig.ceiling.fail_power(Some(GpuError::other("the driver did not answer")));
    let (state, _) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    // A driver that reports the factory values holds nothing of them,
    // whatever the run of Windows.
    let rig = Rig::new("remove-untold-run-factory");
    rig.proof().unwrap();
    rig.run_of_windows(0);
    let (state, _) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::None);
}

#[test]
fn a_value_somebody_else_changed_is_left_alone_and_reported() {
    let rig = Rig::new("remove-changed");
    rig.proof().unwrap();
    let theirs = fake_key_value("romOverride00", 0x100A, 250_000);
    rig.ceiling.set_key_values(vec![theirs.clone()]);
    assert_eq!(rig.state().status, OverrideStatus::RemovedExternally);
    let (state, left) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].name.as_str(), left[0].data_hex.as_str()), ("romOverride00", theirs.data_hex.as_str()));
    assert!(!left[0].own);
    assert_eq!(left[0].touches.expect("the map explains it").factory, 175_000);
    assert!(rig.ceiling.deletes().is_empty(), "nothing is deleted");
    assert_eq!(rig.ceiling.key_now(), [theirs]);
    assert_eq!(state.status, OverrideStatus::None);
    assert!(!state.key_values[0].own, "it is somebody else's now");
    assert_eq!(closed_how(&rig), Some(Closing::RemovedExternally));
}

#[test]
fn a_value_changed_while_it_is_deleted_is_left_and_reported() {
    let rig = Rig::new("remove-in-between");
    rig.proof().unwrap();
    let theirs = fake_key_value("romOverride00", 0x100A, 250_000);
    rig.ceiling.interfere_after_next_change(vec![theirs.clone()]);
    let (state, left) = rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(left.iter().map(|v| v.data_hex.clone()).collect::<Vec<_>>(), [theirs.data_hex.clone()]);
    assert_eq!(rig.ceiling.key_now(), [theirs]);
    assert_eq!(state.status, OverrideStatus::None);
    assert_eq!(closed_how(&rig), Some(Closing::Removed));
}

#[test]
fn a_deletion_that_fails_or_does_not_take_keeps_the_journal_open() {
    for (tag, fault, said) in [
        ("remove-fails", DeleteFault::Fails(GpuError::other("refused")), "the deletion failed (refused)"),
        ("remove-ignored", DeleteFault::Ignored, "the deletion did not take"),
    ] {
        let rig = Rig::new(tag);
        rig.proof().unwrap();
        rig.ceiling.set_delete_fault(Some(fault));
        let error = rig.engine.remove_override(&id(), WHO).unwrap_err();
        let OverrideError::ReadbackMismatch(text) = &error else { panic!("{error:?}") };
        assert!(text.starts_with(&format!("the override was not removed: {said}. To be deleted: romOverride00. ")), "{text}");
        assert!(text.contains("The key now holds romOverride00 = 01000000000a10000004b0a70200"), "{text}");
        assert!(rig.journal().unwrap().is_written(), "{tag}");
        assert_eq!(rig.state().status, OverrideStatus::Written, "{tag}");
        // Once the fault is gone, the removal can be tried again.
        rig.ceiling.set_delete_fault(None);
        assert_eq!(rig.engine.remove_override(&id(), WHO).unwrap().0.status, OverrideStatus::None);
    }
}

#[test]
fn a_removal_refuses_an_unknown_state_and_a_folder_it_may_not_write() {
    let rig = Rig::new("remove-unknown");
    rig.proof().unwrap();
    rig.ceiling.fail_key(GpuError::other("the key cannot be opened"));
    assert_eq!(rig.state().status, OverrideStatus::Unknown);
    let error = rig.engine.remove_override(&id(), WHO).unwrap_err();
    assert!(matches!(&error, OverrideError::StateUnknown(why) if why.ends_with("the key cannot be opened")), "{error:?}");
    assert!(rig.ceiling.deletes().is_empty());
    let nobody = rig.engine.remove_override(&GpuId::new("nope"), WHO).unwrap_err();
    assert_eq!(nobody, OverrideError::UnknownGpu(GpuId::new("nope")));
}

#[test]
fn a_new_engine_over_the_same_folder_finds_the_same_state() {
    let rig = Rig::new("override-restart");
    let written = rig.proof().unwrap();
    let again = Rig::service(&rig.dir, &rig.ceiling, &rig.session);
    assert_eq!(again.override_state(&id()).unwrap(), written);
    drop(again);
    rig.run_of_windows(TUESDAY);
    // The driver loaded the values in that run (brief P18-S: the driver's
    // report, not the run of Windows, says whether it holds them).
    rig.ceiling.set_power(Some(super::tests_override_after::driver_with_max(174_000)));
    rig.engine.remove_override(&id(), WHO).unwrap();
    let again = Rig::service(&rig.dir, &rig.ceiling, &rig.session);
    assert_eq!(again.override_state(&id()).unwrap().status, OverrideStatus::RemovalPending);
    assert_eq!(again.override_state(&id()).unwrap(), rig.state());
}

#[test]
fn the_service_settles_an_override_somebody_else_removed_when_it_starts() {
    let rig = Rig::new("override-settle");
    rig.proof().unwrap();
    // Nothing to settle while the values are there.
    let overrides = |lines: Vec<String>| -> Vec<String> {
        lines.into_iter().filter(|line| line.starts_with("override")).collect()
    };
    let nothing = overrides(rig.engine.override_at_start(false));
    assert!(nothing.iter().all(|line| line.contains("nothing is done")), "{nothing:?}");
    assert!(overrides(rig.engine.recover_tuning_at_start()).is_empty(), "tuning recovery leaves it alone");
    rig.ceiling.set_key_values(Vec::new());
    let again = Rig::service(&rig.dir, &rig.ceiling, &rig.session);
    let lines = overrides(again.override_at_start(false));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("override on GPU g0: the values GPUTuner wrote are no longer all in the GPU's driver key as it wrote them: romOverride00 is gone"), "{}", lines[0]);
    assert!(lines[0].ends_with("GPUTuner does not write these values again by itself"), "{}", lines[0]);
    assert_eq!(closed_how(&rig), Some(Closing::RemovedExternally));
    assert_eq!(again.override_state(&id()).unwrap().status, OverrideStatus::None);
    assert!(overrides(again.override_at_start(false)).is_empty(), "once");
    assert!(rig.ceiling.writes().len() == 1 && rig.ceiling.deletes().is_empty(), "the key is not touched");
}

/// A fake whose check for modifications finds what `found` holds, as the
/// NVIDIA backend reports override values in the key.
fn reporting_gpu(ceiling: &FakeCeiling, found: &Arc<Mutex<Vec<ExternalModification>>>) -> DiscoveredGpu {
    let fake = Fake {
        name: "fake",
        ceiling: Some(ceiling.clone()),
        modifications_now: Some(Arc::clone(found)),
        ..Fake::default()
    };
    let mut gpu = super::tests::gpu("g0", fake);
    gpu.identity.pci.as_mut().unwrap().device_id = 0x2860;
    gpu
}

fn override_found(names: &str) -> ExternalModification {
    ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Another tool has stored power-ceiling override values".into(),
        evidence: names.into(),
    }
}

#[test]
fn the_apps_own_values_are_no_external_modification() {
    let rig = Rig::new("override-own-report");
    rig.proof().unwrap();
    let found = Arc::new(Mutex::new(vec![override_found("1 value(s): romOverride00")]));
    // The run of Windows is set from the start: the baselines are built
    // then.
    let start_in = |marker: u64| {
        let discovery = super::tests::discovery_of(vec![reporting_gpu(&rig.ceiling, &found)]);
        let store = super::tests_ceiling_store::in_dir(&rig.dir);
        let session: BootSessionSource = Arc::new(move || Some(marker));
        let (journal, config) = (JournalFinding::default(), SamplerConfig::fast(5));
        let system = Arc::new(crate::testing::FakeSystem::default());
        Engine::start_in_boot_session(discovery, store, journal, config, system, session).unwrap()
    };
    // The report: only somebody else's values are a modification.
    let engine = start_in(MONDAY);
    assert!(engine.report("t").gpus[0].modifications.is_empty());
    rig.ceiling.set_key_values(vec![proof_value(), fake_key_value("romOverride01", 0x7000, 1)]);
    *found.lock().unwrap() = vec![override_found("2 value(s): romOverride00, romOverride01")];
    let report = engine.report("t");
    assert_eq!(report.gpus[0].modifications.len(), 1);
    assert_eq!(report.gpus[0].modifications[0].evidence, "1 value(s): romOverride01");
    drop(engine);
    // A baseline built in the run of Windows the value was written in:
    // the driver has not loaded it, and the baseline is trusted.
    rig.ceiling.set_key_values(vec![proof_value()]);
    *found.lock().unwrap() = vec![override_found("1 value(s): romOverride00")];
    let _ = std::fs::remove_file(rig.dir.join(BASELINE_FILE));
    let engine = start_in(MONDAY);
    let baseline = engine.baseline(&id()).expect("built at start");
    assert!(baseline.is_trusted(), "{baseline:?}");
    drop(engine);
    // In a later one the driver may hold it: the baseline says so and is
    // not trusted.
    let _ = std::fs::remove_file(rig.dir.join(BASELINE_FILE));
    let engine = start_in(TUESDAY);
    let baseline = engine.baseline(&id()).expect("built at start");
    assert!(!baseline.is_trusted());
    let descriptions: Vec<&str> = baseline.modifications.iter().map(|m| m.description.as_str()).collect();
    assert_eq!(descriptions, [OWN_MAY_BE_IN_EFFECT]);
}

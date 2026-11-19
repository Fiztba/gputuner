//! What the supervisor does to the hardware at start, beyond the first
//! recovery (which `tests` covers): the recovery is repeated on an engine
//! that replaces another, and the start-up apply is made once per run of
//! the service, on its first engine, and not once the service is stopping.
//! On the engine crate's fake temperature limit; no hardware is touched.

use std::sync::atomic::AtomicU32;

use gt_core::{GpuId, IncidentKind, ProfileState, TuningSource, TuningStatus};
use gt_engine::profiles::store::load_profiles;
use gt_engine::testing::FakeLimit;
use gt_engine::Settle;

use super::at_start::{START_UP_IN_SAFE_MODE, START_UP_LEFT_OUT, START_UP_NO_GPU};
use super::tests::{fast, left_applied, Rig};
use super::*;
use crate::testing::{
    engine_in, in_session, kept_and_marked, start_record, temp_dir, test_trust, tuning_engine,
    unique_gpu, wait_for, Gate, MONDAY,
};

/// The log lines that contain `marker`.
fn logged(marker: &str) -> Vec<String> {
    log::capture::containing(marker)
}

#[test]
fn an_entry_a_degraded_discovery_could_not_look_at_is_settled_by_the_engine_that_replaces_it() {
    let dir = temp_dir("supervisor-recover-again");
    let (gpu, limit) = (unique_gpu("recover-again"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    // A previous run ended without putting back what it had applied.
    left_applied(&dir, &gpu, &limit);

    // The first discovery of this run does not find the GPU (its driver is
    // not up yet); the second, which the test holds back, does.
    let (calls, gate) = (Arc::new(AtomicU32::new(0)), Gate::new());
    let rig = {
        let (dir, gpu, limit) = (dir.clone(), gpu.clone(), limit.clone());
        let (counted, held) = (Arc::clone(&calls), gate.clone());
        Rig::start(fast(), move || {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                return Ok(engine_in(&dir, Vec::new()));
            }
            held.wait();
            Ok(tuning_engine(&dir, &gpu, &limit))
        })
    };
    wait_for("the first engine", || rig.slot.get().is_some());
    let first = rig.slot.get().unwrap();
    // The entry could not be looked at: it is kept, what is applied is not
    // known, and nothing was read from or written to the hardware.
    let state = first.tuning_state(&id);
    assert_eq!(state.status, TuningStatus::Unknown);
    assert_eq!(state.last_incident.map(|i| i.kind), Some(IncidentKind::UnknownAtStart));
    assert_eq!((limit.current(), limit.writes()), (Some(80_000), vec![80_000]));
    let recovery = format!("tuning recovery for {gpu}");
    wait_for("the first recovery to be logged", || !logged(&recovery).is_empty());
    let lines = logged(&recovery);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("that GPU was not found"), "{lines:?}");
    assert!(lines[0].contains("the journal entry is kept"), "{lines:?}");

    // The better engine arrives: the journal is sorted out again, on it,
    // before it serves anybody, and the value that was still applied with
    // nobody watching is put back.
    gate.open();
    wait_for("the better engine", || rig.slot.get().is_some_and(|e| e.degraded().is_none()));
    assert_eq!((limit.current(), limit.writes()), (Some(87_000), vec![80_000, 87_000]));
    let better = rig.slot.get().unwrap();
    assert!(!Arc::ptr_eq(&first, &better));
    let state = better.tuning_state(&id);
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|i| i.kind), Some(IncidentKind::RevertedAtStart));
    // And it is logged, after the discovery it belongs to.
    wait_for("the second recovery to be logged", || logged(&recovery).len() >= 2);
    let lines = logged(&recovery);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains("was still applied when the service started"), "{lines:?}");
    assert!(lines[1].contains("it was put back to 87.0 C"), "{lines:?}");
    // From here on the control works again.
    better.apply(&id, &crate::testing::limit_mc(79_000), gt_engine::ApplyLevel::Tune).unwrap();
    better.revert(&id).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "a complete result is not repeated");
    assert!(!rig.stop.is_set(), "{:?}", rig.stop.failures());
    drop((first, better));
    rig.end();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_start_up_apply_is_made_on_the_first_engine_only_and_not_again_on_a_replacement() {
    let dir = temp_dir("supervisor-start-once");
    let (gpu, limit) = (unique_gpu("start-once"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    let quiet = kept_and_marked(&dir, &gpu, &limit);
    let made = limit.writes();

    // The first discovery does not find the GPU; the second, held back,
    // does. Both engines are told the same run of Windows.
    let (calls, gate) = (Arc::new(AtomicU32::new(0)), Gate::new());
    let rig = {
        let (dir, gpu, limit) = (dir.clone(), gpu.clone(), limit.clone());
        let (counted, held) = (Arc::clone(&calls), gate.clone());
        Rig::start(fast(), move || {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                return Ok(in_session(engine_in(&dir, Vec::new()), Some(MONDAY)));
            }
            held.wait();
            Ok(in_session(tuning_engine(&dir, &gpu, &limit), Some(MONDAY)))
        })
    };
    wait_for("the first engine", || rig.slot.get().is_some());
    // With no GPU of the profile's model there was nothing to apply to, and
    // the log says so.
    assert_eq!(limit.writes(), made);
    assert_eq!(start_record(&dir, &gpu), None);
    wait_for("the decision to be logged", || !logged(START_UP_NO_GPU).is_empty());

    gate.open();
    wait_for("the better engine", || rig.slot.get().is_some_and(|e| e.degraded().is_none()));
    let better = rig.slot.get().unwrap();
    // The journal was sorted out again on it (there was nothing in it)...
    wait_for("the repeated recovery to be logged", || {
        logged("tuning recovery: the journal holds no entry").len() >= 2
    });
    // ...and the start-up apply was not made again: once per run of the
    // service, on its first engine.
    thread::sleep(Duration::from_millis(200));
    assert_eq!(limit.writes(), made, "nothing was applied on the replacement");
    assert_eq!(better.tuning_state(&id).status, TuningStatus::None);
    assert_eq!(better.start_up_applies_pending(), 0);
    assert_eq!(start_record(&dir, &gpu), None);
    assert!(logged(&format!("start-up apply for {gpu}")).is_empty());
    // The profile is as it was: kept, marked, and applied by hand when asked.
    assert_eq!(load_profiles(&dir, &test_trust()).unwrap(), [quiet.clone()]);
    let applied = better.apply_profile(&id, &quiet.id, gt_engine::ApplyLevel::Tune).unwrap();
    assert_eq!(applied.state.source, Some(TuningSource::Profile));
    better.revert(&id).unwrap();
    assert!(!rig.stop.is_set(), "{:?}", rig.stop.failures());
    drop(better);
    rig.end();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_is_applied_at_start_once_the_service_is_stopping() {
    let dir = temp_dir("supervisor-start-stopping");
    let (gpu, limit) = (unique_gpu("start-stopping"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    let quiet = kept_and_marked(&dir, &gpu, &limit);
    let made = limit.writes();
    let engine = in_session(tuning_engine(&dir, &gpu, &limit), Some(MONDAY));
    let reads = limit.reads();

    // Windows began to shut down before discovery had finished: nothing is
    // written to the hardware, and the engine is not put into use by this.
    let stopping = Stop::new();
    stopping.request_shutdown();
    let slot = EngineSlot::new();
    let (found, lines) = start_up_apply(engine, &slot, &stopping);
    assert_eq!(lines, [START_UP_LEFT_OUT]);
    let FoundEngine::Fresh(engine) = found else { panic!("the engine was taken into use") };
    assert!(slot.get().is_none());
    // The stop has already closed the gate for changes to hardware.
    let closed = EngineSlot::new();
    closed.end_tuning();
    let (found, lines) = start_up_apply(engine, &closed, &Stop::new());
    assert_eq!(lines, [START_UP_LEFT_OUT]);
    let FoundEngine::Fresh(engine) = found else { panic!("the engine was taken into use") };
    assert!(closed.get().is_none());
    assert_eq!((limit.reads(), limit.writes()), (reads, made.clone()), "the driver was not asked");
    assert_eq!(start_record(&dir, &gpu), None, "no record was started");

    // In a run that goes on, the profile is applied and the engine is in
    // use from the same moment on.
    let slot = EngineSlot::new();
    let (found, lines) = start_up_apply(engine, &slot, &Stop::new());
    let FoundEngine::InUse(engine) = found else { panic!("the engine was not taken into use") };
    assert!(Arc::ptr_eq(&slot.get().unwrap(), &engine));
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.starts_with(&format!("start-up apply for {gpu}: the profile `Quiet`")), "{line}");
    assert!(line.contains("was applied"), "{line}");
    assert_eq!(limit.current(), Some(80_000));
    assert_eq!(engine.tuning_state(&id).source, Some(TuningSource::StartUp));
    assert_eq!(engine.start_up_applies_pending(), 1, "the service owes a settling");

    engine.settle_start_up_apply(Settle::Stopped);
    engine.revert(&id).unwrap();
    assert_eq!(load_profiles(&dir, &test_trust()).unwrap()[0].state, ProfileState::Kept);
    assert_eq!(quiet.state, ProfileState::Kept);
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop((slot.take(), engine));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_start_up_apply_that_hangs_in_the_driver_is_caught_by_the_discovery_limit() {
    let dir = temp_dir("supervisor-start-hangs");
    let (gpu, limit) = (unique_gpu("start-hangs"), FakeLimit::laptop());
    kept_and_marked(&dir, &gpu, &limit);
    // The driver call that would apply the profile does not return.
    let gate = Gate::new();
    let held = gate.clone();
    limit.on_write(move |_| held.wait());

    // Long enough for the engine to start and the journal to be looked at,
    // so that the limit passes while the profile is being applied.
    let timing = Timing { discovery_limit: Duration::from_secs(1), ..fast() };
    let rig = {
        let (dir, gpu, limit) = (dir.clone(), gpu.clone(), limit.clone());
        Rig::start(timing, move || Ok(in_session(tuning_engine(&dir, &gpu, &limit), Some(MONDAY))))
    };
    wait_for("the time limit to pass", || rig.stop.is_set());
    let failures = rig.stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::DiscoveryTimedOut);
    assert!(failures[0].abandon, "a stuck thread cannot be waited for");
    // The phase is named.
    let phase = "applying the profile that is marked to be applied at start";
    assert!(failures[0].reason.contains(phase), "{}", failures[0].reason);
    assert!(gate.reached());
    // No client was ever served by an engine whose start-up apply had not
    // ended, and the record says that one is in progress.
    assert!(rig.slot.get().is_none());
    assert_eq!(start_record(&dir, &gpu).map(|record| record.1), Some(MONDAY));
    rig.thread.join().unwrap();
    // Let the "driver call" return so the test leaves no thread behind.
    gate.open();
    wait_for("the discovery thread to end", || !rig.discovering.load(Ordering::SeqCst));
    if let Some(engine) = rig.slot.take() {
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn in_safe_mode_a_profile_marked_for_start_is_not_applied_and_the_engine_is_in_use() {
    let dir = temp_dir("supervisor-start-safe-mode");
    let (gpu, limit) = (unique_gpu("start-safe-mode"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    kept_and_marked(&dir, &gpu, &limit);
    let made = limit.writes();
    let engine = in_session(tuning_engine(&dir, &gpu, &limit), Some(MONDAY));
    let reads = limit.reads();
    let slot = EngineSlot::new().with_safe_mode(true);
    let (found, lines) = start_up_apply(engine, &slot, &Stop::new());
    assert_eq!(lines, [START_UP_IN_SAFE_MODE]);
    let FoundEngine::InUse(engine) = found else { panic!("the engine was not taken into use") };
    assert!(Arc::ptr_eq(&slot.get().unwrap(), &engine), "clients can read");
    assert_eq!((limit.reads(), limit.writes()), (reads, made), "the driver was not asked");
    assert_eq!(start_record(&dir, &gpu), None, "no record was started");
    assert_eq!(engine.tuning_state(&id).status, TuningStatus::None);
    assert_eq!(engine.start_up_applies_pending(), 0);
    // Nor is anything recovered, decided or held at start.
    let lines = recover_tuning(&engine, &slot, &Stop::new());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("tuning recovery: Windows is running in Safe Mode, so nothing is put back or written"), "{lines:?}");
    assert!(lines[1].starts_with("override: Windows is running in Safe Mode, so nothing is decided about the override"), "{lines:?}");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop((slot.take(), engine));
    let _ = std::fs::remove_dir_all(&dir);
}

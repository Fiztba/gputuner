//! The watch over what is applied and what a stop does about it, on engines
//! whose only control is a temperature limit that lives in memory. No
//! hardware is touched.

use std::fs;

use gt_core::{GpuError, GpuId, IncidentKind, TuningIncident, TuningStatus};
use gt_engine::testing::FakeLimit;
use gt_engine::tuning::store::load_journal;

use super::*;
use crate::supervisor::Timing;
use crate::testing::{limit_mc, temp_dir, test_trust, tuning_engine, unique_gpu, wait_for};

/// The log lines about `gpu` that contain `part`.
fn lines(gpu: &str, part: &str) -> Vec<String> {
    log::capture::containing(gpu).into_iter().filter(|line| line.contains(part)).collect()
}

/// Stops the engine in `slot` and removes its folder.
fn tidy(slot: &EngineSlot, dir: &std::path::Path) {
    if let Some(engine) = slot.take() {
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn values_and_dropped_states_read_plainly_in_the_log() {
    assert_eq!(values_text(&limit_mc(80_000)), "gpu_temp_limit 80.0 C");
    assert_eq!(values_text(&limit_mc(80_500)), "gpu_temp_limit 80.5 C");
    assert_eq!(values_text(&TuningValues::default()), "no values");
    // Every unit a control can have.
    assert_eq!(value_text(ControlId::GpuTempLimit, 87_000), "87.0 C");
    assert_eq!(value_text(ControlId::PowerLimit, 150_000), "150.0 W");
    assert_eq!(value_text(ControlId::CoreRailCurrentLimit, 189_000), "189.0 A");
    assert_eq!(value_text(ControlId::MemClockOffset, -500_000), "-500 MHz");
    assert_eq!(value_text(ControlId::MemClockOffset, 150_000), "+150 MHz");
    assert_eq!(value_text(ControlId::VfCurve, 15_000), "+15 MHz");
    assert_eq!(value_text(ControlId::Fans, 40), "40 %");

    let mut state = TuningState::none(GpuId::new("g0"));
    state.last_incident = Some(TuningIncident {
        at_unix_s: 1_762_790_000,
        kind: IncidentKind::Dropped,
        detail: "the GPU temperature limit reads 87.0 C where 80.0 C was applied: the driver \
                 was reset or another program changed it"
            .into(),
    });
    assert_eq!(
        dropped_line(&state),
        "tuning: what was applied to GPU g0 is gone: the GPU temperature limit reads 87.0 C \
         where 80.0 C was applied: the driver was reset or another program changed it; nothing \
         was written, and it is not applied again by itself"
    );
    let bare = dropped_line(&TuningState::none(GpuId::new("g1")));
    assert!(bare.contains("GPU g1") && bare.contains("the engine recorded no detail"), "{bare}");
}

#[test]
fn a_look_logs_a_dropped_value_once_and_writes_nothing() {
    let dir = temp_dir("applied-look");
    let (gpu, limit) = (unique_gpu("look"), FakeLimit::laptop());
    let engine = tuning_engine(&dir, &gpu, &limit);
    let id = GpuId::new(gpu.as_str());

    // With nothing applied the hardware is not even read.
    let reads = limit.reads();
    assert_eq!(look(&engine), 0);
    assert_eq!(limit.reads(), reads);

    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    // Still there: read back, nothing to report.
    let reads = limit.reads();
    assert_eq!(look(&engine), 0);
    assert_eq!(limit.reads(), reads + 1);
    assert!(lines(&gpu, "is gone").is_empty());

    // The driver is reset behind the service's back.
    limit.set_current(87_000);
    assert_eq!(look(&engine), 1);
    // However often it looks afterwards, the incident is logged once.
    for _ in 0..5 {
        assert_eq!(look(&engine), 0);
    }
    let gone = lines(&gpu, "is gone");
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert!(gone[0].contains("reads 87.0 C where 80.0 C was applied"), "{gone:?}");
    assert!(gone[0].contains("nothing was written"), "{gone:?}");
    assert!(gone[0].contains("not applied again by itself"), "{gone:?}");

    // Nothing was written to the hardware, and nothing is applied again.
    assert_eq!(limit.writes(), [80_000]);
    assert_eq!(limit.current(), Some(87_000));
    let state = engine.tuning_state(&id);
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::Dropped));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_watch_reads_back_at_its_pace_and_logs_a_drop_once() {
    // The contract's pace.
    assert_eq!(CHECK_EVERY, Duration::from_secs(5));
    assert_eq!(Timing::default().applied_check_every, CHECK_EVERY);

    let dir = temp_dir("applied-watch");
    let (gpu, limit) = (unique_gpu("watch"), FakeLimit::laptop());
    let slot = Arc::new(EngineSlot::new());
    let stop = Stop::new();
    let watch = Watch {
        slot: Arc::clone(&slot),
        stop: Arc::clone(&stop),
        every: Duration::from_millis(40),
        poll: Duration::from_millis(10),
        settle_after: START_UP_SURVIVAL,
        check_after: gt_engine::OVERRIDE_CHECK_AFTER,
        discovery_minute: crate::applied::DISCOVERY_MINUTE,
    };
    let thread = watch.spawn().unwrap();
    // Before the first discovery there is nothing to look at.
    thread::sleep(Duration::from_millis(100));
    assert!(!thread.is_finished());

    let (engine, _) = slot.install(tuning_engine(&dir, &gpu, &limit));
    let id = GpuId::new(gpu.as_str());
    // Nothing applied: the watch leaves the hardware alone.
    let reads = limit.reads();
    thread::sleep(Duration::from_millis(150));
    assert_eq!(limit.reads(), reads);

    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    // What is applied is read back again and again.
    let reads = limit.reads();
    wait_for("the watch to read the limit back three times", || limit.reads() >= reads + 3);
    assert!(engine.tuning_state(&id).is_applied());
    assert!(lines(&gpu, "is gone").is_empty());

    // The driver is reset: the watch notices by itself.
    limit.set_current(87_000);
    wait_for("the dropped value to be logged", || !lines(&gpu, "is gone").is_empty());
    assert!(!engine.tuning_state(&id).is_applied());
    // Many more looks later it is still one line, and nothing was written.
    let reads = limit.reads();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(lines(&gpu, "is gone").len(), 1);
    assert_eq!(limit.reads(), reads, "nothing is applied any more, so nothing is read back");
    assert_eq!(limit.writes(), [80_000]);
    assert_eq!(limit.current(), Some(87_000));

    // The watch ends when the service stops.
    stop.request();
    wait_for("the watch to end", || thread.is_finished());
    thread.join().unwrap();
    drop(engine);
    tidy(&slot, &dir);
}

#[test]
fn a_stop_puts_back_what_was_applied_and_a_shutdown_writes_nothing() {
    for shutdown in [false, true] {
        let dir = temp_dir(if shutdown { "applied-shutdown" } else { "applied-stop" });
        let (gpu, limit) = (unique_gpu("settle"), FakeLimit::laptop());
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(tuning_engine(&dir, &gpu, &limit));
        let id = GpuId::new(gpu.as_str());
        engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
        let reads = limit.reads();

        let stopping = if shutdown { Stopping::Shutdown } else { Stopping::Requested };
        settle_at_stop(&slot, stopping);

        // Either way no client changes anything afterwards.
        assert_eq!(slot.tune(|| ()), None);
        let journal = load_journal(&dir, &test_trust()).unwrap();
        if shutdown {
            // Nothing was written, and the hardware was not even read.
            assert_eq!(limit.writes(), [80_000]);
            assert_eq!(limit.current(), Some(80_000));
            assert_eq!(limit.reads(), reads);
            // The journal keeps the entry for the next start of the service.
            assert!(engine.tuning_state(&id).is_applied());
            assert!(journal.entry(&id).is_some(), "{journal:?}");
            let left = lines(&gpu, "Windows is shutting down");
            assert_eq!(left.len(), 1, "{left:?}");
            assert!(left[0].contains("(gpu_temp_limit 80.0 C) is left as it is"), "{left:?}");
            assert!(left[0].contains("nothing is written"), "{left:?}");
            assert!(lines(&gpu, "was put back").is_empty());
        } else {
            // Put back to what was there before, and read back by the engine.
            assert_eq!(limit.writes(), [80_000, 87_000]);
            assert_eq!(limit.current(), Some(87_000));
            assert!(!engine.tuning_state(&id).is_applied());
            assert!(journal.entries.is_empty(), "{journal:?}");
            let put_back = lines(&gpu, "was put back");
            assert_eq!(put_back.len(), 1, "{put_back:?}");
            assert!(
                put_back[0].ends_with(&format!(
                    "stopping: what was applied to GPU {gpu} (gpu_temp_limit 80.0 C) was put \
                     back: gpu_temp_limit 87.0 C"
                )),
                "{put_back:?}"
            );
        }
        drop(engine);
        tidy(&slot, &dir);
    }
}

#[test]
fn a_stop_with_nothing_applied_touches_no_hardware() {
    // Before the first discovery: there is no engine to ask.
    let slot = EngineSlot::new();
    settle_at_stop(&slot, Stopping::Requested);
    assert_eq!(slot.tune(|| ()), None, "the gate is closed all the same");

    // An engine with nothing applied.
    let dir = temp_dir("applied-nothing");
    let (gpu, limit) = (unique_gpu("nothing"), FakeLimit::laptop());
    let slot = EngineSlot::new();
    slot.install(tuning_engine(&dir, &gpu, &limit));
    let reads = limit.reads();
    settle_at_stop(&slot, Stopping::Requested);
    assert_eq!(limit.reads(), reads, "nothing applied, so nothing is asked of the driver");
    assert!(limit.writes().is_empty());
    assert!(lines(&gpu, "stopping").is_empty(), "no line names a GPU with nothing applied");
    assert!(!log::capture::containing("stopping: the service has nothing applied").is_empty());
    tidy(&slot, &dir);
}

#[test]
fn a_put_back_that_fails_at_stop_is_logged_and_kept_for_the_next_start() {
    let dir = temp_dir("applied-stuck");
    let (gpu, limit) = (unique_gpu("stuck"), FakeLimit::laptop());
    let slot = EngineSlot::new();
    let (engine, _) = slot.install(tuning_engine(&dir, &gpu, &limit));
    let id = GpuId::new(gpu.as_str());
    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    // The driver refuses the write that would put the value back.
    limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));

    settle_at_stop(&slot, Stopping::Requested);

    assert_eq!(limit.writes(), [80_000, 87_000], "it was tried");
    assert_eq!(limit.current(), Some(80_000));
    // Not claimed as put back: the journal keeps the entry.
    assert!(engine.tuning_state(&id).is_applied());
    assert!(load_journal(&dir, &test_trust()).unwrap().entry(&id).is_some());
    let failed = lines(&gpu, "could not be put back");
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].contains("NVAPI failed with vendor status -5"), "{failed:?}");
    assert!(failed[0].contains("looked at again when the service starts next"), "{failed:?}");
    assert!(lines(&gpu, "was put back").is_empty());
    drop(engine);
    tidy(&slot, &dir);
}

#[test]
fn a_run_that_ends_without_winding_down_says_what_stays_applied() {
    let dir = temp_dir("applied-left");
    let (gpu, limit) = (unique_gpu("left"), FakeLimit::laptop());
    let slot = EngineSlot::new();
    let (engine, _) = slot.install(tuning_engine(&dir, &gpu, &limit));
    let id = GpuId::new(gpu.as_str());
    // Nothing applied: nothing to say.
    note_left_applied(&slot);
    assert!(lines(&gpu, "left as it is").is_empty());

    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    let reads = limit.reads();
    note_left_applied(&slot);
    let left = lines(&gpu, "left as it is");
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("(gpu_temp_limit 80.0 C)"), "{left:?}");
    assert!(left[0].contains("ended without winding down"), "{left:?}");
    // It only says so: nothing is read, nothing is written, the gate stays.
    assert_eq!((limit.reads(), limit.writes()), (reads, vec![80_000]));
    assert!(engine.tuning_state(&id).is_applied());
    assert_eq!(slot.tune(|| 1), Some(1));
    // Nothing is said before an engine exists.
    note_left_applied(&EngineSlot::new());

    engine.revert(&id).unwrap();
    drop(engine);
    tidy(&slot, &dir);
}

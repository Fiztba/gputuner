//! What the service does about the power-ceiling override in the runs of
//! Windows after the write: the decisions at start (beside the tuning
//! recovery) and the check on the watch's tick, with the log lines. The GPU
//! is on the engine crate's fake backend, whose driver key is a list held
//! in memory: no registry value is created, changed or deleted anywhere,
//! no hardware is touched, and the data folder is a fresh folder under the
//! system temp directory.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::{GpuId, OverrideRequest, OverrideStatus};
use gt_engine::testing::{fake_map, fake_policies, FakeCeiling};

use super::*;
use crate::supervisor::recover_tuning;
use crate::testing::{ceiling_gpu, engine_in, temp_dir, unique_gpu, wait_for, MONDAY, TUESDAY};

const WEDNESDAY: u64 = 134_074_080_000_000_789;

/// The proof written to a GPU of its own in the run of Windows MONDAY, by
/// an engine that is gone again; each `engine` is a new start.
struct Written {
    dir: PathBuf,
    gpu: String,
    ceiling: FakeCeiling,
    session: Arc<AtomicU64>,
}

impl Written {
    fn new(tag: &str) -> Self {
        let (dir, gpu, ceiling) = (temp_dir(tag), unique_gpu(tag), FakeCeiling::new());
        let image: Vec<u8> = (0..512u32).map(|i| (i % 251) as u8).collect();
        ceiling.set_map(&image, Ok(fake_map()));
        ceiling.set_power(Some(fake_policies()));
        let written = Self { dir, gpu, ceiling, session: Arc::new(AtomicU64::new(MONDAY)) };
        let engine = written.engine(MONDAY, true);
        engine.put_firmware_image(&written.id(), &image).unwrap();
        engine.apply_override(&written.id(), &OverrideRequest::proof(), r"MACHINE\owner").unwrap();
        engine.shutdown_within(Duration::from_secs(5));
        written
    }

    fn id(&self) -> GpuId {
        GpuId::new(self.gpu.as_str())
    }

    /// A service engine in the run of Windows `marker`, with the GPU found
    /// or not.
    fn engine(&self, marker: u64, with_gpu: bool) -> Engine {
        self.session.store(marker, Ordering::SeqCst);
        let gpus = if with_gpu { vec![ceiling_gpu(&self.gpu, Some(self.ceiling.clone()))] } else { Vec::new() };
        let mut engine = engine_in(&self.dir, gpus);
        let session = Arc::clone(&self.session);
        engine.set_boot_session_source(Arc::new(move || Some(session.load(Ordering::SeqCst))));
        engine
    }

    /// The board power maximum as the driver reports it after the restart.
    fn driver_reports(&self, max_mw: u32) {
        let mut reading = fake_policies();
        reading.policies[0].max_raw = Some(max_mw);
        self.ceiling.set_power(Some(reading));
    }

    fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|line| line.contains(part)).collect()
    }

    fn finish(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_start_records_the_first_run_and_the_tick_checks_it_after_two_minutes() {
    let written = Written::new("svc-ovr-check");
    written.driver_reports(174_000);
    let (slot, stop) = (EngineSlot::new(), Stop::new());
    let engine = written.engine(TUESDAY, true);
    let lines = recover_tuning(&engine, &slot, &stop);
    let first = format!("override on GPU {}: this is the first run of Windows under the values GPUTuner wrote (romOverride00)", written.gpu);
    assert!(lines.iter().any(|line| line.starts_with(&first)), "{lines:?}");
    let (engine, _) = slot.install(engine);
    // The supervisor logs the recovery lines; here the tick logs its own.
    override_tick(&engine, &slot, Duration::from_secs(119), gt_engine::OVERRIDE_CHECK_AFTER, true);
    assert!(written.lines("The check after the driver loaded").is_empty(), "not before two minutes");
    override_tick(&engine, &slot, Duration::from_secs(1), gt_engine::OVERRIDE_CHECK_AFTER, true);
    let checked = written.lines("The check after the driver loaded passed: the maximum of policy 0 (total board power) reads 174.0 W, as written (175.0 W in the firmware)");
    assert_eq!(checked.len(), 1, "{checked:?}");
    assert!(checked[0].contains("No platform power controller was read, then or now."), "{}", checked[0]);
    assert_eq!(written.lines("the check passed, and the override is on trial").len(), 1);
    assert_eq!(written.lines("the proof passed, and that is recorded for this GPU model, firmware version 1.0, driver branch r1.0").len(), 1);
    assert_eq!(engine.override_state(&written.id()).unwrap().status, OverrideStatus::OnTrial);
    assert_eq!(written.ceiling.key_now().len(), 1, "nothing was deleted");
    // Once the service is stopping the tick changes nothing.
    slot.end_tuning();
    override_tick(&engine, &slot, Duration::from_secs(600), gt_engine::OVERRIDE_CHECK_AFTER, true);
    engine.shutdown_within(Duration::from_secs(5));
    written.finish();
}

#[test]
fn the_watch_deletes_an_ineffective_override_and_logs_every_value_deleted() {
    let written = Written::new("svc-ovr-ineffective");
    // The driver loaded the value at the start, and by the check it
    // reports the factory maximum: the value did not take. (A driver that
    // reports the factory maximum at the start has not loaded the values,
    // and nothing is checked: brief P18-S.)
    written.driver_reports(174_000);
    let (slot, stop) = (Arc::new(EngineSlot::new()), Stop::new());
    let engine = written.engine(TUESDAY, true);
    recover_tuning(&engine, &slot, &stop);
    written.driver_reports(175_000);
    slot.install(engine);
    let watch = Watch {
        slot: Arc::clone(&slot),
        stop: Arc::clone(&stop),
        every: Duration::from_secs(3_600),
        poll: Duration::from_millis(10),
        settle_after: START_UP_SURVIVAL,
        check_after: Duration::from_millis(300),
        discovery_minute: Duration::from_millis(100),
    };
    let thread = watch.spawn().unwrap();
    wait_for("the values to be deleted", || written.ceiling.key_now().is_empty());
    wait_for("the closing line", || !written.lines("the override journal is closed as ineffective").is_empty());
    let gpu = &written.gpu;
    assert_eq!(written.lines(&format!("override on GPU {gpu}: deleted romOverride00 = 01000000000a10000004b0a70200")).len(), 1);
    assert_eq!(written.lines("found that the override did not take: the maximum of policy 0 (total board power) still reads 175.0 W, where 174.0 W was written").len(), 1);
    assert_eq!(written.lines("the proof failed, and that is recorded").len(), 1);
    let closed = written.lines(&format!("override on GPU {gpu}: the override journal is closed as ineffective"));
    assert_eq!(closed.len(), 1, "{closed:?}");
    // The driver reports the factory maximum: it holds nothing of the
    // values, so no restart is needed (brief P18-S: from what the driver
    // reports, which replaces "a restart of Windows is needed").
    assert!(closed[0].ends_with("closed as ineffective"), "{}", closed[0]);
    let engine = slot.get().unwrap();
    assert_eq!(engine.override_state(&written.id()).unwrap().status, OverrideStatus::Ineffective);
    stop.request();
    wait_for("the watch to end", || thread.is_finished());
    thread.join().unwrap();
    engine.shutdown_within(Duration::from_secs(5));
    drop(engine);
    // In the next run of Windows the state says what happened.
    let engine = written.engine(WEDNESDAY, true);
    let state = engine.override_state(&written.id()).unwrap();
    assert_eq!(state.status, OverrideStatus::Ineffective);
    assert!(state.proof.is_some_and(|proof| !proof.passed));
    engine.shutdown_within(Duration::from_secs(5));
    written.finish();
}

/// A shutdown of Windows inside the first run under the values settles its
/// record, so that the next start begins the first run again. A stop of the
/// service does not, asked for or not: the values stay with the driver and
/// the run of Windows goes on, so if no service of that run settles it, the
/// next run of Windows removes the values as before.
#[test]
fn only_a_shutdown_of_windows_inside_the_first_run_settles_it() {
    for stopping in [Stopping::Requested, Stopping::Shutdown, Stopping::Failed] {
        let written = Written::new(&format!("svc-ovr-stop-{stopping:?}"));
        written.driver_reports(174_000);
        let (slot, stop) = (EngineSlot::new(), Stop::new());
        let engine = written.engine(TUESDAY, true);
        recover_tuning(&engine, &slot, &stop);
        slot.install(engine);
        settle_at_stop(&slot, stopping);
        let settled = written.lines("the record of that first run is settled, so the next start begins the first run again instead of deleting the values");
        assert_eq!(settled.len(), usize::from(stopping == Stopping::Shutdown), "{stopping:?}: {settled:?}");
        assert_eq!(written.ceiling.key_now().len(), 1, "nothing is deleted at a stop");
        let engine = slot.get().unwrap();
        engine.shutdown_within(Duration::from_secs(5));
        drop(engine);
        drop(slot);
        // The next run of Windows.
        let (slot, stop) = (EngineSlot::new(), Stop::new());
        let engine = written.engine(WEDNESDAY, true);
        let lines = recover_tuning(&engine, &slot, &stop);
        if stopping != Stopping::Shutdown {
            assert!(lines.iter().any(|line| line.contains("did not end in an orderly way")), "{lines:?}");
            assert!(written.ceiling.key_now().is_empty());
        } else {
            assert!(lines.iter().any(|line| line.contains("this is the first run of Windows under the values GPUTuner wrote")), "{stopping:?}: {lines:?}");
            assert_eq!(written.ceiling.key_now().len(), 1);
        }
        engine.shutdown_within(Duration::from_secs(5));
        written.finish();
    }
}

#[test]
fn a_gpu_missing_at_start_is_decided_on_by_the_watch_once_discovery_had_a_minute() {
    let written = Written::new("svc-ovr-missing");
    let (slot, stop) = (Arc::new(EngineSlot::new()), Stop::new());
    let engine = written.engine(TUESDAY, false);
    let lines = recover_tuning(&engine, &slot, &stop);
    let waits = format!("override on GPU {}: the GPU was not found; the decision waits until discovery has had a minute", written.gpu);
    assert!(lines.contains(&waits), "{lines:?}");
    slot.install(engine);
    let watch = Watch {
        slot: Arc::clone(&slot),
        stop: Arc::clone(&stop),
        every: Duration::from_secs(3_600),
        poll: Duration::from_millis(10),
        settle_after: START_UP_SURVIVAL,
        check_after: Duration::from_millis(300),
        discovery_minute: Duration::from_millis(150),
    };
    let thread = watch.spawn().unwrap();
    wait_for("the decision", || !written.lines("nothing was deleted, because the GPU was not found").is_empty());
    assert_eq!(written.lines("the GPU was not found once discovery had had a minute").len(), 1);
    assert_eq!(written.ceiling.key_now().len(), 1, "nothing could be deleted without the GPU");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(written.lines("nothing was deleted, because the GPU was not found").len(), 1, "decided once");
    stop.request();
    wait_for("the watch to end", || thread.is_finished());
    thread.join().unwrap();
    let engine = slot.get().unwrap();
    engine.shutdown_within(Duration::from_secs(5));
    written.finish();
}

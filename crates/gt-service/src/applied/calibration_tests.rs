//! A calibration of the reserve while the service runs and when it stops:
//! the samples handed over through the gate for changes, the lines in the
//! log, and the stop that ends a calibration before the CPU limits' own
//! put-back, at a stop and at a shutdown of Windows. The power plan, the
//! load and the clock are fakes: no real power plan is read or written and
//! no core is kept busy.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

use gt_core::budget::CalibrationStep;
use gt_core::SystemSample;
use gt_engine::testing::{FakeControls, FakeLoad, FakePowerPlan};
use gt_engine::SampleEvent;

use super::calibration::calibration_left_line;
use super::*;
use crate::testing::{budget_engine, budget_engine_over, cap_plan, controls_gpu, temp_dir, unique_plan};

/// When the runs of these tests begin, in seconds since 1970.
const START_S: u64 = 1_764_050_000;

/// A slot holding an engine with a power plan, a load and a clock in
/// memory, and a stream of samples the test sends as the sampler would.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    load: FakeLoad,
    clock: Arc<AtomicU64>,
    slot: EngineSlot,
    send: SyncSender<SampleEvent>,
    samples: Receiver<SampleEvent>,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let dir = temp_dir(tag);
        let plan = cap_plan(&unique_plan(), &unique_plan());
        let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(START_S * 1_000)));
        let slot = EngineSlot::new();
        slot.install(budget_engine(&dir, &plan, &load, &clock));
        let (send, samples) = mpsc::sync_channel(1_024);
        Self { dir, plan, load, clock, slot, send, samples }
    }

    fn engine(&self) -> Arc<Engine> {
        self.slot.get().unwrap()
    }

    /// Sends the pass of `second` and hands every sample sent so far to
    /// the engine, as the watch does at each wait. Returns how many were
    /// handed on.
    fn pass(&self, second: u64, sample: SystemSample) -> usize {
        self.clock.store((START_S + second) * 1_000, Ordering::SeqCst);
        self.send.send(SampleEvent::System { sample }).unwrap();
        feed_calibration(&self.engine(), &self.slot, &self.samples)
    }

    fn finish(self) {
        if let Some(engine) = self.slot.take() {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A sample on battery: the battery's rate and the CPU package's draw.
fn battery(rate: i32, cpu: u32) -> SystemSample {
    SystemSample {
        on_ac: Some(false),
        battery_present: Some(true),
        discharging: Some(true),
        battery_rate_mw: Some(rate),
        battery_percent: Some(80),
        cpu_package_power_mw: Some(cpu),
        ..SystemSample::empty(0)
    }
}

/// The idle phase's reading: 24 W of the machine beside the package's 16 W.
fn idle() -> SystemSample {
    battery(-40_000, 16_000)
}

/// The loaded phase's: 31 W beside the package's 150 W.
fn loaded() -> SystemSample {
    battery(-181_000, 150_000)
}

/// The log lines that contain both `who` and `part`, in the order logged.
fn lines(who: &str, part: &str) -> Vec<String> {
    log::capture::containing(who).into_iter().filter(|line| line.contains(part)).collect()
}

/// A rig whose reserve, for `who`, is in its loaded phase, its load running.
fn loading(tag: &str, who: &str) -> Rig {
    let rig = Rig::new(tag);
    rig.pass(0, idle());
    rig.engine().start_calibration(CalibrationStep::Reserve, who).unwrap();
    for second in 0..45 {
        assert_eq!(rig.pass(second, idle()), 1);
    }
    assert_eq!(rig.pass(45, loaded()), 1);
    assert!(rig.load.running());
    rig
}

#[test]
fn the_watch_hands_every_sample_over_through_the_gate_and_logs_each_phase_and_the_end() {
    const WHO: &str = "S-1-5-21-9-9-9-1001";
    let rig = loading("calibration-feed", WHO);
    for second in 46..90 {
        assert_eq!(rig.pass(second, loaded()), 1);
    }
    rig.pass(90, idle());
    assert_eq!(lines(WHO, "idle phase over").len(), 1);
    let ended = lines(WHO, "ended: the system reserve is 31.0 W");
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(!rig.load.running());
    assert!(rig.plan.writes().is_empty(), "the reserve writes no plan");
    // Once the gate is closed (the service is stopping) the samples are let
    // go of unread.
    rig.slot.end_tuning();
    assert_eq!(rig.pass(91, idle()), 0);
    rig.finish();
}

#[test]
fn a_stop_ends_the_calibration_before_the_cpu_limits_are_put_back() {
    const WHO: &str = "S-1-5-21-9-9-9-2001";
    let rig = loading("calibration-stop", WHO);
    rig.clock.store((START_S + 49) * 1_000, Ordering::SeqCst);
    settle_at_stop(&rig.slot, Stopping::Requested);
    // The load stopped, the outcome written: and only then did the CPU
    // limits' own put-back look, and find nothing.
    assert!(!rig.load.running());
    let state = rig.engine().budget_state();
    assert_eq!(state.calibration, None);
    let text = state.last_calibration.unwrap().text;
    assert!(text.contains("ended after 49 s for a stop of the service; nothing was stored"), "{text}");
    let ended = lines(WHO, &format!("stopping: calibration: the system reserve, for {WHO}, ended"));
    assert_eq!(ended.len(), 1, "{ended:?}");
    // The calibration's lines come before the CPU limits' line about the
    // stop.
    let all = log::capture::containing("stopping: ");
    let end_at = all.iter().position(|line| line.contains(WHO) && line.contains("ended after 49 s"));
    let put_back_at = all.iter().rposition(|line| line.contains("nothing is put back for a stop of the service"));
    assert!(end_at.is_some() && put_back_at.is_some(), "{all:?}");
    assert!(end_at < put_back_at, "{all:?}");
    rig.finish();
}

#[test]
fn a_shutdown_of_windows_ends_it_too() {
    const WHO: &str = "S-1-5-21-9-9-9-3001";
    let rig = loading("calibration-shutdown", WHO);
    settle_at_stop(&rig.slot, Stopping::Shutdown);
    assert!(!rig.load.running());
    let text = rig.engine().budget_state().last_calibration.unwrap().text;
    assert!(text.contains("for a shutdown of Windows"), "{text}");
    rig.finish();
}

#[test]
fn a_run_ended_without_winding_down_says_what_is_left() {
    let rig = Rig::new("calibration-left");
    assert_eq!(calibration_left_line(&rig.engine()), None);
    rig.pass(0, idle());
    rig.engine().start_calibration(CalibrationStep::Reserve, "S-1-5-21-9-9-9-4001").unwrap();
    let line = calibration_left_line(&rig.engine()).unwrap();
    assert_eq!(
        line,
        "stopping: the calibration (reserve) under way is not ended: the process ends without winding down. \
         Its load ends with it; nothing is stored."
    );
    rig.engine().cancel_calibration("S-1-5-21-9-9-9-4001");
    rig.finish();
}

/// The line is worked out when the service abandons its threads because one
/// is stuck in a driver call: it reads memory only, never a GPU's controls.
#[test]
fn the_line_about_a_run_left_reads_no_gpu() {
    const WHO: &str = "S-1-5-21-9-9-9-4002";
    let dir = temp_dir("calibration-left-reads");
    let plan = cap_plan(&unique_plan(), &unique_plan());
    let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(START_S * 1_000)));
    let controls = FakeControls::laptop();
    let engine = budget_engine_over(&dir, &plan, &load, &clock, vec![controls_gpu("g0", &controls)]);
    engine.set_adapter_rating(Some(330_000)).unwrap();
    engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let reads = controls.power_limit().reads();
    assert_eq!(calibration_left_line(&engine), None);
    assert_eq!(controls.power_limit().reads(), reads, "the line read the GPU's controls");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    let _ = fs::remove_dir_all(&dir);
}

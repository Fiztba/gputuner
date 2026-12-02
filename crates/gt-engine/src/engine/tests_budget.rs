//! The calibration through the engine, with fakes throughout: a power plan
//! in memory, a load that makes none, a meter and samples the test chooses,
//! and a clock the test moves. Here: every refusal at the start, a whole
//! run of the CPU minimum second by second, a cap that does nothing, an
//! engine with no data folder, and Safe Mode. No real power plan is read or
//! written and no core is kept busy.

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;

use gt_core::budget::{BudgetState, CalibrationStep, CurvePoint};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;
use gt_core::TelemetrySample;

use super::tests::{discovery_of, temp_dir, test_trust};
use super::tests_power::controls_gpu;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::budget::{file, BudgetError, BudgetFile};
use crate::events::EngineEvent;
use crate::testing::{
    FakeBusy, FakeControls, FakeCpuMeter, FakeLoad, FakePowerPlan, FakeSystem,
};

/// The account the tests ask for.
pub(super) const WHO: &str = "S-1-5-21-10-20-30-1001";
/// When every run of these tests begins, in milliseconds since 1970.
pub(super) const START_MS: u64 = 1_764_050_000_000;

/// A sample on mains with the CPU package drawing `cpu` (`None`: no
/// reading).
pub(super) fn on_mains(cpu: Option<u32>) -> SystemSample {
    SystemSample {
        on_ac: Some(true),
        battery_present: Some(true),
        battery_percent: Some(80),
        battery_rate_mw: Some(0),
        cpu_package_power_mw: cpu,
        ..SystemSample::empty(0)
    }
}

/// A sample on battery: the battery's rate, the CPU's draw and the charge.
pub(super) fn on_battery(rate: Option<i32>, cpu: Option<u32>, percent: u32) -> SystemSample {
    SystemSample {
        on_ac: Some(false),
        battery_present: Some(true),
        discharging: Some(true),
        battery_percent: Some(percent),
        battery_rate_mw: rate,
        cpu_package_power_mw: cpu,
        ..SystemSample::empty(0)
    }
}

/// An hour, in milliseconds: how far the tests set a wall clock back or
/// forward.
pub(super) const HOUR_MS: i64 = 3_600_000;

/// What a wall clock reads at `second` after the start when it was set by
/// `shift_ms` (back when negative) at second `from`, in milliseconds since
/// 1970.
pub(super) fn wall_ms(second: u64, from: u64, shift_ms: i64) -> u64 {
    let ms = START_MS + second * 1_000;
    if second >= from {
        ms.checked_add_signed(shift_ms).expect("a wall clock after 1970")
    } else {
        ms
    }
}

/// An engine with no GPU over a new data folder, with a power plan, a
/// load, a meter and a clock in memory, and its events.
pub(super) struct BudgetRig {
    pub dir: PathBuf,
    pub plan: FakePowerPlan,
    pub load: FakeLoad,
    pub clock: Arc<AtomicU64>,
    /// How busy the processors read: 100 % unless a test says otherwise.
    pub busy: FakeBusy,
    pub engine: Engine,
    pub events: Receiver<EngineEvent>,
}

/// An engine over `dir` with the fakes of a rig; its processors read 100 %
/// busy.
pub(super) fn budget_engine(
    dir: &Path,
    plan: &FakePowerPlan,
    load: &FakeLoad,
    clock: &Arc<AtomicU64>,
) -> Engine {
    budget_engine_with(dir, plan, load, clock, &FakeBusy::reading(Some(100.0)))
}

/// As [`budget_engine`], with `busy` as the meter of how busy the
/// processors are.
pub(super) fn budget_engine_with(
    dir: &Path,
    plan: &FakePowerPlan,
    load: &FakeLoad,
    clock: &Arc<AtomicU64>,
    busy: &FakeBusy,
) -> Engine {
    budget_engine_over(dir, plan, load, clock, busy, Vec::new())
}

/// As [`budget_engine_with`], over the GPUs `gpus`.
pub(super) fn budget_engine_over(
    dir: &Path,
    plan: &FakePowerPlan,
    load: &FakeLoad,
    clock: &Arc<AtomicU64>,
    busy: &FakeBusy,
    gpus: Vec<DiscoveredGpu>,
) -> Engine {
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    let meter = FakeCpuMeter::reading(Some(20_000));
    let system = Arc::new(FakeSystem::default().with_cpu_meter(&meter).with_busy(busy));
    let config = SamplerConfig::new(5_000);
    let journal = JournalFinding::default();
    let mut engine =
        Engine::start_with(discovery_of(gpus), store, journal, config, system).unwrap();
    engine.use_power_plan(Arc::new(plan.clone()));
    engine.use_calibration_load(Arc::new(load.clone()));
    let clock = Arc::clone(clock);
    engine.use_calibration_clock(Arc::new(move || clock.load(Ordering::SeqCst)));
    engine
}

impl BudgetRig {
    pub(super) fn new(name: &str) -> Self {
        let dir = temp_dir(name);
        let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
        let clock = Arc::new(AtomicU64::new(START_MS));
        let busy = FakeBusy::reading(Some(100.0));
        let engine = budget_engine_with(&dir, &plan, &load, &clock, &busy);
        let events = engine.subscribe_events();
        Self { dir, plan, load, clock, busy, engine, events }
    }

    /// A rig whose data folder holds `file` before the engine starts, over
    /// one GPU, `g0`, with the development laptop's controls (a power limit
    /// whose highest is 175 W) when `gpu` is true, and none otherwise.
    pub(super) fn seeded(name: &str, file: &BudgetFile, gpu: bool) -> Self {
        let controls = gpu.then(FakeControls::laptop);
        Self::seeded_over(name, file, controls.as_ref())
    }

    /// As [`BudgetRig::seeded`], over one GPU, `g0`, with `controls` (a
    /// handle the test keeps) when given, and none otherwise.
    pub(super) fn seeded_over(name: &str, file: &BudgetFile, controls: Option<&FakeControls>) -> Self {
        let dir = temp_dir(name);
        file::save(&dir, &test_trust(), file).unwrap();
        let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
        let clock = Arc::new(AtomicU64::new(START_MS));
        let busy = FakeBusy::reading(Some(100.0));
        let gpus = controls.map(controls_gpu).into_iter().collect();
        let engine = budget_engine_over(&dir, &plan, &load, &clock, &busy, gpus);
        Self::over(dir, plan, load, clock, busy, engine)
    }

    /// The cap the cap's journal holds, in megahertz.
    pub(super) fn cap(&self) -> Option<u32> {
        self.engine.cpu_cap_entry().map(|entry| entry.applied_mhz)
    }

    /// Hands the engine the sample of `g0` with the draw `draw` and its
    /// limit in force at 175 W.
    pub(super) fn gpu_at(&self, draw: Option<u32>) {
        let sample = TelemetrySample {
            power_mw: draw,
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(0)
        };
        let event = SampleEvent::Gpu { gpu: gt_core::GpuId::new("g0"), sample };
        assert!(self.engine.calibration_sample(&event).is_empty());
    }

    /// Every write of the power plan from now on, with whether the load ran
    /// at that moment: the cap written to the first class, and that.
    pub(super) fn watch_writes(&self) -> Arc<std::sync::Mutex<Vec<(u32, bool)>>> {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (kept, load) = (Arc::clone(&seen), self.load.clone());
        self.plan.before_each_write(move |_, caps| kept.lock().unwrap().push((caps[0], load.running())));
        seen
    }

    /// A rig over an engine a test built itself from these fakes.
    pub(super) fn over(
        dir: PathBuf,
        plan: FakePowerPlan,
        load: FakeLoad,
        clock: Arc<AtomicU64>,
        busy: FakeBusy,
        engine: Engine,
    ) -> Self {
        let events = engine.subscribe_events();
        Self { dir, plan, load, clock, busy, engine, events }
    }

    /// Parts the two clocks: from now on the rig's clock ([`BudgetRig::at`])
    /// is only the one that never goes back, and the engine reads Unix time
    /// from the clock returned, which stands where the rig's clock stands
    /// now and moves only when the test sets it (as a user, a time
    /// synchronisation or a second system on the machine would).
    pub(super) fn part_wall(&mut self) -> Arc<AtomicU64> {
        let wall = Arc::new(AtomicU64::new(self.clock.load(Ordering::SeqCst)));
        let read = Arc::clone(&wall);
        self.engine.use_calibration_wall_clock(Arc::new(move || read.load(Ordering::SeqCst)));
        wall
    }

    /// Moves the clock to `second` seconds after the start.
    pub(super) fn at(&self, second: u64) {
        self.clock.store(START_MS + second * 1_000, Ordering::SeqCst);
    }

    /// Hands the engine `sample` as the pass of `second`.
    pub(super) fn pass(&self, second: u64, sample: SystemSample) -> Vec<String> {
        self.at(second);
        let stamped = SystemSample { timestamp_ms: START_MS + second * 1_000, ..sample };
        self.engine.calibration_sample(&SampleEvent::System { sample: stamped })
    }

    /// Hands the engine one GPU's sample with the draw `power`.
    pub(super) fn gpu(&self, power: Option<u32>) {
        let sample = TelemetrySample { power_mw: power, ..TelemetrySample::empty(0) };
        let event = SampleEvent::Gpu { gpu: gt_core::GpuId::new("g0"), sample };
        assert!(self.engine.calibration_sample(&event).is_empty());
    }

    /// The budget's states the engine published since the last look.
    pub(super) fn told(&self) -> Vec<BudgetState> {
        let budget = |event| match event {
            EngineEvent::Budget { state } => Some(state),
            _ => None,
        };
        self.events.try_iter().filter_map(budget).collect()
    }

    /// The numbers' file as it is now.
    pub(super) fn file(&self) -> BudgetFile {
        file::load(&self.dir, &test_trust()).unwrap()
    }

    pub(super) fn finish(mut self) {
        self.engine.shutdown();
        drop(self.engine);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The experiment's table as a stored curve: 26 W at 1000 MHz up to 152 W
/// at 4000 MHz.
pub(super) fn laptop_curve() -> Vec<CurvePoint> {
    [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)]
        .into_iter()
        .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
        .collect()
}

/// A numbers' file with [`laptop_curve`] in it, and nothing else.
pub(super) fn curve_file() -> BudgetFile {
    BudgetFile { cpu_curve: laptop_curve(), ..BudgetFile::default() }
}

/// What the package draws with every core busy under `cap` (`None`: no
/// cap): the experiment's table joined by straight lines, level from 4000
/// MHz.
pub(super) fn laptop_draw(cap: Option<u32>) -> u32 {
    let cap = cap.unwrap_or(u32::MAX);
    gt_core::budget::curve_draw_mw(&laptop_curve(), cap).unwrap_or(0)
}

/// The text of a refusal, checked to be of the kind `kind` names.
fn refused(outcome: Result<crate::BudgetChange, BudgetError>, kind: &str) -> String {
    let error = outcome.err().expect("a refusal");
    let named = match &error {
        BudgetError::Underway(_) => "underway",
        BudgetError::WrongState(_) => "wrong_state",
        BudgetError::NotAvailable(_) => "not_available",
        BudgetError::CapApplied(_) => "cap_applied",
        BudgetError::OutOfRange(_) => "out_of_range",
        BudgetError::LimitRefused(_) => "limit_refused",
        BudgetError::Store(_) => "store",
    };
    assert_eq!(named, kind, "{error}");
    error.to_string()
}

#[test]
fn nothing_measured_reads_as_the_wire_example_has_it() {
    let rig = BudgetRig::new("budget-empty");
    let state = rig.engine.budget_state();
    let json = serde_json::to_value(&state).unwrap();
    let example: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../schemas/get_budget.response.json"
    ))
    .unwrap();
    assert_eq!(json, example["result"]["state"]);
    // The adapter rating comes from the machine's settings.
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    assert_eq!(rig.engine.budget_state().adapter_rating_mw, Some(330_000));
    assert!(!rig.engine.calibration_under_way());
    rig.finish();
}

#[test]
fn each_refusal_at_the_start_says_what_to_do_and_changes_nothing() {
    let rig = BudgetRig::new("budget-refusals");
    let start = |step| rig.engine.start_calibration(step, WHO);
    // Before the first sample the power state is not known.
    let text = refused(start(CalibrationStep::Reserve), "wrong_state");
    assert!(text.contains("not been read yet"), "{text}");
    // The CPU minimum off mains, the reserve off battery.
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    let text = refused(start(CalibrationStep::CpuMinimum), "wrong_state");
    assert!(text.contains("on mains") && text.contains("plug the power adapter in"), "{text}");
    rig.pass(1, on_mains(Some(16_000)));
    let text = refused(start(CalibrationStep::Reserve), "wrong_state");
    assert!(text.contains("on battery") && text.contains("unplug"), "{text}");
    // A battery whose rate cannot be read, or shows no discharge yet.
    rig.pass(2, on_battery(None, Some(16_000), 80));
    let text = refused(start(CalibrationStep::Reserve), "wrong_state");
    assert!(text.contains("rate cannot be read"), "{text}");
    rig.pass(3, on_battery(Some(0), Some(16_000), 80));
    let text = refused(start(CalibrationStep::Reserve), "wrong_state");
    assert!(text.contains("no discharge yet"), "{text}");
    // A battery below 30 %.
    rig.pass(4, on_battery(Some(-40_000), Some(16_000), 29));
    let text = refused(start(CalibrationStep::Reserve), "wrong_state");
    assert!(text.contains("29 %") && text.contains("30 %") && text.contains("charge it"), "{text}");
    // The cap unavailable: no nominal frequency above the floor.
    rig.pass(5, on_mains(Some(16_000)));
    rig.plan.set_nominal(Some(CPU_CAP_FLOOR_MHZ));
    let text = refused(start(CalibrationStep::CpuMinimum), "not_available");
    assert!(text.contains("cannot be set here") && text.contains("nominal frequency"), "{text}");
    rig.plan.set_nominal(Some(2_200));
    // A cap of this app's applied by hand.
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    let text = refused(start(CalibrationStep::CpuMinimum), "cap_applied");
    assert!(text.contains("3000 MHz") && text.contains("clear it first"), "{text}");
    rig.engine.clear_cpu_cap(WHO).unwrap();
    // Nothing of it was started, stored or published.
    assert_eq!(rig.load.starts(), 0);
    assert!(rig.told().is_empty());
    assert_eq!(rig.file(), BudgetFile::default());
    assert_eq!(rig.engine.budget_state().calibration, None);
    rig.finish();
}

#[test]
fn no_energy_meter_and_no_load_are_refusals() {
    let dir = temp_dir("budget-no-meter");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let meter = FakeCpuMeter::unopenable("this machine has no \"Energy Meter\" counters");
    let system = Arc::new(FakeSystem::default().with_cpu_meter(&meter));
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let mut engine =
        Engine::start_with(discovery_of(Vec::new()), store, journal, config, system).unwrap();
    engine.use_power_plan(Arc::new(FakePowerPlan::laptop()));
    // No load given: refused before anything else is looked at.
    let text = refused(engine.start_calibration(CalibrationStep::CpuMinimum, WHO), "not_available");
    assert!(text.contains("no load"), "{text}");
    let load = FakeLoad::new();
    engine.use_calibration_load(Arc::new(load.clone()));
    let text = refused(engine.start_calibration(CalibrationStep::CpuMinimum, WHO), "not_available");
    assert!(text.contains("CPU package's draw cannot be read"), "{text}");
    assert!(text.contains("Energy Meter"), "{text}");
    assert_eq!(load.starts(), 0);
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_engine_with_no_data_folder_calibrates_and_stores_nothing() {
    let dir = temp_dir("budget-direct");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let meter = FakeCpuMeter::reading(Some(20_000));
    let system = Arc::new(FakeSystem::default().with_cpu_meter(&meter));
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let mut direct =
        Engine::read_only_with(discovery_of(Vec::new()), store, journal, config, system).unwrap();
    let load = FakeLoad::new();
    direct.use_power_plan(Arc::new(FakePowerPlan::laptop()));
    direct.use_calibration_load(Arc::new(load.clone()));
    let sample = on_battery(Some(-40_000), Some(1), 80);
    direct.calibration_sample(&SampleEvent::System { sample });
    for step in [CalibrationStep::CpuMinimum, CalibrationStep::Reserve] {
        let text = refused(direct.start_calibration(step, WHO), "not_available");
        assert!(text.contains("only by the installed service"), "{text}");
    }
    let text = refused(direct.set_system_reserve(Some(35_000), WHO), "not_available");
    assert!(text.contains("only by the installed service"), "{text}");
    assert_eq!(direct.budget_state().reserve, None);
    assert_eq!(load.starts(), 0);
    assert!(!dir.join(crate::BUDGET_FILE).exists());
    // Cancel and the stop have nothing to end.
    assert!(direct.cancel_calibration(WHO).lines.is_empty());
    assert!(direct.end_calibration("for a stop of the service")[0].contains("none is under way"));
    direct.shutdown();
    drop(direct);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn in_safe_mode_nothing_is_calibrated() {
    let mut rig = BudgetRig::new("budget-safe-mode");
    rig.engine.set_safe_mode(true);
    rig.pass(0, on_mains(Some(16_000)));
    let outcome = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO);
    let text = refused(outcome, "not_available");
    assert!(text.contains("Safe Mode"), "{text}");
    rig.pass(1, on_battery(Some(-40_000), Some(16_000), 80));
    let outcome = rig.engine.start_calibration(CalibrationStep::Reserve, WHO);
    let text = refused(outcome, "not_available");
    assert!(text.contains("Safe Mode"), "{text}");
    assert_eq!(rig.load.starts(), 0);
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

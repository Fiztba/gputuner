//! The calibration through the engine, with fakes throughout: a power plan
//! in memory, a load that makes none, a meter and samples the test chooses,
//! and a clock the test moves. Here: every refusal at the start, a whole
//! run of the CPU minimum second by second, a cap that does nothing, an
//! engine with no data folder, and Safe Mode. No real power plan is read or
//! written and no core is kept busy.

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;

use gt_core::budget::{BudgetState, CalibrationPhase, CalibrationStep};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;
use gt_core::TelemetrySample;

use super::tests::{discovery_of, temp_dir, test_trust};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::budget::{file, BudgetError, BudgetFile};
use crate::events::EngineEvent;
use crate::testing::{FakeBusy, FakeCpuMeter, FakeLoad, FakePowerPlan, FakeSystem, BALANCED};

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
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    let meter = FakeCpuMeter::reading(Some(20_000));
    let system = Arc::new(FakeSystem::default().with_cpu_meter(&meter).with_busy(busy));
    let config = SamplerConfig::new(5_000);
    let journal = JournalFinding::default();
    let mut engine =
        Engine::start_with(discovery_of(Vec::new()), store, journal, config, system).unwrap();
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
fn a_whole_cpu_minimum_run_sets_the_cap_after_five_seconds_and_stores_the_median() {
    let rig = BudgetRig::new("budget-cpu-minimum");
    rig.pass(0, on_mains(Some(16_000)));
    let started = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    let run = started.state.calibration.unwrap();
    assert_eq!((run.step, run.phase), (CalibrationStep::CpuMinimum, CalibrationPhase::Loaded));
    assert_eq!(run.started_at_unix_s, START_MS / 1_000);
    assert_eq!(run.ends_at_unix_s, START_MS / 1_000 + 20);
    assert!(started.lines[0].contains(WHO) && started.lines[0].contains("started"));
    assert_eq!(rig.told(), [started.state.clone()]);
    // The load runs from the start.
    assert!(rig.load.running());
    // Five seconds without the cap: 150 to 154 W.
    for second in 0..5 {
        assert!(rig.pass(second, on_mains(Some(150_000 + second as u32 * 1_000))).is_empty());
        assert_eq!(rig.engine.cpu_cap_entry(), None);
        assert!(rig.plan.writes().is_empty());
    }
    // At five seconds the cap goes to its floor, through the cap's control:
    // the journal holds its entry, with an account that says who set it.
    let lines = rig.pass(5, on_mains(Some(151_000)));
    assert!(lines.iter().any(|line| line.contains("set to its floor")), "{lines:?}");
    let entry = rig.engine.cpu_cap_entry().expect("the cap's journal entry");
    assert_eq!(entry.applied_mhz, CPU_CAP_FLOOR_MHZ);
    assert_eq!(entry.who, format!("the calibration of the CPU minimum, for {WHO}"));
    assert_eq!(rig.plan.caps(BALANCED), Some([CPU_CAP_FLOOR_MHZ; 3]));
    // Settling (6 to 9 s) does not count; the last ten seconds do.
    for second in 6..20 {
        let draw = if second < 10 { 90_000 } else { 25_000 + (second as u32 - 10) * 200 };
        assert!(rig.pass(second, on_mains(Some(draw))).is_empty(), "second {second}");
        assert!(rig.engine.cpu_cap_entry().is_some(), "the entry stays while the cap is set");
    }
    let lines = rig.pass(20, on_mains(Some(150_000)));
    // The load stopped, the cap cleared, its entry gone.
    assert!(!rig.load.running());
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    let minimum = state.cpu_minimum.expect("a CPU minimum");
    // The median of 25.0 to 26.8 W in steps of 0.2 W: 25.9 W.
    assert_eq!(minimum.mw, 25_900);
    assert_eq!(minimum.uncapped_mw, 152_000);
    assert_eq!(minimum.cap_mhz, CPU_CAP_FLOOR_MHZ);
    assert_eq!(minimum.at_unix_s, START_MS / 1_000 + 20);
    let outcome = state.last_calibration.clone().unwrap();
    assert!(outcome.stored && outcome.step == CalibrationStep::CpuMinimum);
    let said = &outcome.text;
    assert!(said.contains("25.9 W") && said.contains("152.0 W"), "{said}");
    assert!(lines[0].contains(WHO) && lines[0].contains(&outcome.text), "{lines:?}");
    // On disk as in memory.
    let file = rig.file();
    assert_eq!(file.cpu_minimum, Some(minimum));
    assert_eq!(file.last_calibration, Some(outcome));
    assert_eq!(rig.told().last(), Some(&state));
    rig.finish();
}

#[test]
fn a_cap_that_does_nothing_stores_nothing_and_is_cleared() {
    let rig = BudgetRig::new("budget-cap-nothing");
    rig.pass(0, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    for second in 0..20 {
        rig.pass(second, on_mains(Some(150_000)));
    }
    rig.pass(20, on_mains(Some(150_000)));
    let state = rig.engine.budget_state();
    assert_eq!(state.cpu_minimum, None);
    let outcome = state.last_calibration.unwrap();
    assert!(!outcome.stored);
    let said = &outcome.text;
    assert!(said.contains("stored nothing") && said.contains("did not lower"), "{said}");
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(!rig.load.running());
    assert_eq!(rig.file().cpu_minimum, None);
    rig.finish();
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

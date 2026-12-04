//! The budget and the idle GPU ("The idle GPU" in the contract), with fakes
//! throughout: two GPUs with the development laptop's controls, `g0` in use
//! and `g1` switched off by "Windows", an adapter of 500 W and a reserve of
//! 31 W. Here: the budget's work (the state a client asks for every few
//! seconds, the passes, a switch on and off) reads no GPU's controls at
//! all; the measured total is made of the samples alone, and a GPU that
//! Windows switched off counts 0 W. No real power plan is read or written,
//! no driver is called.

use gt_core::GpuState;

use super::tests::{gpu, temp_dir};
use super::tests_budget::{budget_engine_over, on_mains, BudgetRig, START_MS, WHO};
use super::*;
use crate::testing::{discrete, switched_off, Fake, FakeBusy, FakeControls, FakeLoad, FakePowerPlan, FakeWindows};

/// The rig, and the controls of `g0` and `g1`.
struct Two {
    rig: BudgetRig,
    g0: FakeControls,
    g1: FakeControls,
}

impl Two {
    fn new(name: &str) -> Self {
        let dir = temp_dir(name);
        let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(START_MS));
        let busy = FakeBusy::reading(Some(100.0));
        let (g0, g1) = (FakeControls::laptop(), FakeControls::laptop());
        let on = |controls: &FakeControls| Fake { name: "fake", controls: Some(controls.clone()), ..Fake::default() };
        let gpus = vec![gpu("g0", on(&g0)), gpu("g1", on(&g1))];
        let mut engine = budget_engine_over(&dir, &plan, &load, &clock, &busy, gpus);
        let windows = FakeWindows::shared();
        windows.set("g0", discrete(true));
        windows.set("g1", switched_off());
        engine.use_windows_facts(windows);
        // One pass of the sampler's judgement, as the sampler makes it.
        engine.idle.judge(&[GpuId::new("g0"), GpuId::new("g1")], 1_000);
        assert_eq!(engine.gpu_state(&GpuId::new("g1")), GpuState::PoweredDown);
        assert_eq!(engine.gpu_state(&GpuId::new("g0")), GpuState::Awake);
        let rig = BudgetRig::over(dir, plan, load, clock, busy, engine);
        rig.engine.set_adapter_rating(Some(500_000)).unwrap();
        rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
        Self { rig, g0, g1 }
    }

    /// How often each GPU's power limit was read.
    fn reads(&self) -> (usize, usize) {
        (self.g0.power_limit().reads(), self.g1.power_limit().reads())
    }

    /// One pass at `second`: `g0` drawing 100 W at a limit of 175 W, `g1`
    /// switched off (a sample with no readings), the package 60 W, on mains.
    fn pass(&self, second: u64) -> Vec<String> {
        let sample = TelemetrySample { power_mw: Some(100_000), power_limit_mw: Some(175_000), ..TelemetrySample::empty(0) };
        let event = SampleEvent::Gpu { gpu: GpuId::new("g0"), sample };
        assert!(self.rig.engine.calibration_sample(&event).is_empty());
        let rests = TelemetrySample { state: GpuState::PoweredDown, ..TelemetrySample::empty(0) };
        let event = SampleEvent::Gpu { gpu: GpuId::new("g1"), sample: rests };
        assert!(self.rig.engine.calibration_sample(&event).is_empty());
        self.rig.pass(second, on_mains(Some(60_000)))
    }
}

#[test]
fn the_budgets_work_reads_no_gpus_controls() {
    let two = Two::new("budget-resting");
    let before = two.reads();
    // A client asks for the state, as an open window does every few
    // seconds, before any pass and after some: nothing is read.
    two.rig.engine.budget_state();
    for second in 1..10 {
        two.pass(second);
    }
    let state = two.rig.engine.budget_state();
    assert_eq!(two.reads(), before, "the budget off read a GPU");
    let measured = state.measured.expect("a measured total");
    assert_eq!((measured.cpu_mw, measured.gpus_mw), (Some(60_000), Some(100_000)));
    assert_eq!((measured.total_mw, measured.limit_mw), (Some(191_000), 500_000));
    assert!(measured.gpus_unknown.is_empty(), "{:?}", measured.gpus_unknown);
    // Switched on, a minute of passes, and off: still nothing read.
    two.rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 10..80 {
        two.pass(second);
    }
    two.rig.engine.budget_state();
    two.rig.engine.set_budget_enabled(false, WHO).unwrap();
    two.rig.engine.budget_state();
    assert_eq!(two.reads(), before, "the budget's work read a GPU");
    two.rig.finish();
}

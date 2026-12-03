//! The budget and the idle GPU ("The idle GPU" in the contract), with fakes
//! throughout: two GPUs with the development laptop's controls (a highest
//! power limit of 175 W each), `g0` in use and `g1` switched off by
//! "Windows", the stored curve, an adapter of 500 W and a reserve of 31 W.
//! Here: the budget's own work (the state a client asks for every few
//! seconds, a publish, a pass that sees a limit move, the clamp's pass)
//! does not read the controls of a GPU that rests, and uses what was read of
//! it last ("not known" where nothing was); a client's switch-on, made on
//! purpose, reads it. No real power plan is read or written, no driver is
//! called.

use gt_core::GpuState;

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_budget::{budget_engine_over, curve_file, on_mains, BudgetRig, START_MS, WHO};
use super::*;
use crate::budget::file;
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
        file::save(&dir, &test_trust(), &curve_file()).unwrap();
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

    /// One pass at `second`: `g0` drawing 100 W with `limit_mw` in force
    /// (`g1` is not sampled: it rests), the package 60 W, on mains.
    fn pass(&self, second: u64, limit_mw: u32) -> Vec<String> {
        let sample = TelemetrySample { power_mw: Some(100_000), power_limit_mw: Some(limit_mw), ..TelemetrySample::empty(0) };
        let event = SampleEvent::Gpu { gpu: GpuId::new("g0"), sample };
        assert!(self.rig.engine.calibration_sample(&event).is_empty());
        self.rig.pass(second, on_mains(Some(60_000)))
    }
}

#[test]
fn the_budgets_own_work_does_not_read_a_resting_gpu_and_a_switch_on_does() {
    let two = Two::new("budget-resting");
    let (_, g1_before) = two.reads();
    // A client asks for the state, as an open window does every few
    // seconds: `g0` may be read, `g1` is not; nothing was ever read of it,
    // so its limit is not known and neither is the CPU's share.
    let state = two.rig.engine.budget_state();
    assert_eq!(two.reads().1, g1_before, "the state read the resting GPU");
    assert_eq!((state.clamp.allowance_mw, state.clamp.gpu_limits_mw, state.clamp.cpu_share_mw), (Some(469_000), None, None));
    // A pass whose `g0` shows another limit in force reads the limits
    // again: `g0` only.
    let (g0_before, _) = two.reads();
    two.pass(1, 175_000);
    two.pass(2, 150_000);
    assert!(two.reads().0 > g0_before, "a limit that moved is read again");
    assert_eq!(two.reads().1, g1_before, "a pass read the resting GPU");
    // A client switches the budget on: on purpose, so `g1` is read.
    let change = two.rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert!(two.reads().1 > g1_before, "the switch-on reads every GPU");
    assert_eq!(change.state.clamp.gpu_limits_mw, Some(350_000));
    // From then on the clamp's passes, each refresh ten seconds apart, read
    // `g0` and use what was read of `g1`.
    let g1_read = two.reads().1;
    for second in 3..40 {
        two.pass(second, 175_000);
    }
    assert_eq!(two.reads().1, g1_read, "the clamp's pass read the resting GPU");
    assert_eq!(two.rig.engine.budget_state().clamp.gpu_limits_mw, Some(350_000));
    // Off again: the state and a publish use what was read last.
    two.rig.engine.set_budget_enabled(false, WHO).unwrap();
    let state = two.rig.engine.budget_state();
    assert_eq!((state.clamp.gpu_limits_mw, state.clamp.cpu_share_mw), (Some(350_000), Some(119_000)));
    assert_eq!(two.reads().1, g1_read);
    two.rig.finish();
}

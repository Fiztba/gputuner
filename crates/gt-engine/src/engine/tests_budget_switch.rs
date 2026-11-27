//! Switching the budget on and off, the total draw limit, and what the
//! budget being on refuses elsewhere, through the engine, with fakes
//! throughout: a power plan in memory, a meter and samples the test
//! chooses, a clock the test moves. No real power plan is read or written.

use std::fs;
use std::sync::atomic::AtomicU64;

use gt_core::budget::{CalibrationStep, ClampStatus, FittingNone};

use super::tests::{discovery_of, temp_dir, test_trust};
use super::tests_budget::{
    budget_engine, budget_engine_over, curve_file, on_battery, on_mains, BudgetRig, START_MS, WHO,
};
use super::tests::gpu;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::budget::{BudgetError, BudgetFile};
use crate::cpu_cap::CpuCapError;
use crate::testing::{Fake, FakeBusy, FakeCpuMeter, FakeLoad, FakePowerPlan, FakeSystem, BALANCED};

/// A rig with the curve stored, an adapter rating of 330 W and a reserve
/// of 31 W entered: an allowance of 299 W, and no GPU.
pub(super) fn ready(name: &str) -> BudgetRig {
    let rig = BudgetRig::seeded(name, &curve_file(), false);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig
}

/// The text of a refusal, checked to be of the kind `kind` names.
pub(super) fn refused(outcome: Result<crate::BudgetChange, BudgetError>, kind: &str) -> String {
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
fn switching_on_is_refused_for_each_thing_missing_and_changes_nothing() {
    let rig = BudgetRig::seeded("budget-on-refusals", &curve_file(), false);
    let on = || rig.engine.set_budget_enabled(true, WHO);
    let text = refused(on(), "not_available");
    assert!(text.contains("no adapter rating") && text.contains("power adapter"), "{text}");
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    let text = refused(on(), "not_available");
    assert!(text.contains("no system reserve") && text.contains("enter it"), "{text}");
    // A limit that leaves nothing once the reserve has grown past it.
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(40_000), WHO).unwrap();
    rig.engine.set_system_reserve(Some(45_000), WHO).unwrap();
    let text = refused(on(), "not_available");
    assert!(text.contains("leaves nothing beside the system reserve of 45.0 W"), "{text}");
    rig.engine.set_total_draw_limit(None, WHO).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    // The cap cannot be set: no nominal frequency above the floor.
    rig.plan.set_nominal(Some(1_000));
    let text = refused(on(), "not_available");
    assert!(text.contains("no lever") && text.contains("nominal frequency"), "{text}");
    rig.plan.set_nominal(Some(2_200));
    // A cap set by hand.
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    let text = refused(on(), "cap_applied");
    assert!(text.contains("3000 MHz") && text.contains("clear it first"), "{text}");
    rig.engine.clear_cpu_cap(WHO).unwrap();
    // A calibration under way.
    rig.pass(0, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    let text = refused(on(), "underway");
    assert!(text.contains("calibration is under way"), "{text}");
    rig.engine.cancel_calibration(WHO);
    // Nothing of it was stored, and the budget is still off.
    assert!(!rig.file().enabled);
    assert!(!rig.engine.budget_enabled());
    let state = rig.engine.budget_state();
    assert!(!state.enabled);
    assert_eq!(state.clamp.status, ClampStatus::Off);
    // With everything there it goes on.
    let change = on().unwrap();
    assert!(change.state.enabled && rig.file().enabled);
    // The cap stands at once, where the curve stops rising.
    assert_eq!((change.state.clamp.status, change.state.clamp.cap_mhz), (ClampStatus::Holding, Some(4_000)));
    assert_eq!(change.state.clamp.allowance_mw, Some(299_000));
    assert!(change.lines[0].contains("switched on by") && change.lines[0].contains("299.0 W"));
    assert!(change.lines[0].contains("standing cap is set at once"), "{:?}", change.lines);
    assert!(change.lines.iter().any(|line| line.contains("where the curve stops rising")), "{:?}", change.lines);
    // Asked again: nothing changes, and the line says so.
    let again = on().unwrap();
    assert!(again.lines[0].contains("on already"), "{:?}", again.lines);
    rig.finish();
}

#[test]
fn no_energy_meter_no_data_folder_and_safe_mode_keep_the_budget_off() {
    // No meter of the CPU package's draw.
    let dir = temp_dir("budget-on-no-meter");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let meter = FakeCpuMeter::unopenable("this machine has no \"Energy Meter\" counters");
    let system = Arc::new(FakeSystem::default().with_cpu_meter(&meter));
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let mut engine = Engine::start_with(discovery_of(Vec::new()), store, journal, config, system).unwrap();
    engine.use_power_plan(Arc::new(FakePowerPlan::laptop()));
    engine.set_adapter_rating(Some(330_000)).unwrap();
    engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let text = refused(engine.set_budget_enabled(true, WHO), "not_available");
    assert!(text.contains("nothing to steer by") && text.contains("Energy Meter"), "{text}");
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);

    // An engine with no data folder it writes (the command line's direct
    // mode) switches nothing and stores no limit.
    let dir = temp_dir("budget-on-direct");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let meter = FakeCpuMeter::reading(Some(20_000));
    let system = Arc::new(FakeSystem::default().with_cpu_meter(&meter));
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let mut direct =
        Engine::read_only_with(discovery_of(Vec::new()), store, journal, config, system).unwrap();
    direct.use_power_plan(Arc::new(FakePowerPlan::laptop()));
    let text = refused(direct.set_budget_enabled(true, WHO), "not_available");
    assert!(text.contains("only by the installed service"), "{text}");
    let text = refused(direct.set_total_draw_limit(Some(300_000), WHO), "not_available");
    assert!(text.contains("only by the installed service"), "{text}");
    assert!(!dir.join(crate::BUDGET_FILE).exists());
    direct.shutdown();
    drop(direct);
    let _ = fs::remove_dir_all(&dir);

    // In Safe Mode on an engine that has all it needs otherwise.
    let mut rig = ready("budget-on-safe-mode");
    rig.engine.set_safe_mode(true);
    let text = refused(rig.engine.set_budget_enabled(true, WHO), "not_available");
    assert!(text.contains("Safe Mode"), "{text}");
    rig.finish();
}

#[test]
fn the_total_draw_limit_is_judged_and_null_goes_back_to_the_rating() {
    let rig = BudgetRig::seeded("budget-limit", &curve_file(), false);
    // No rating to stay within.
    let text = refused(rig.engine.set_total_draw_limit(Some(300_000), WHO), "limit_refused");
    assert!(text.contains("no adapter rating"), "{text}");
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    // Above the rating.
    let text = refused(rig.engine.set_total_draw_limit(Some(331_000), WHO), "limit_refused");
    assert!(text.contains("331.0 W") && text.contains("330.0 W"), "{text}");
    // Nothing beside the reserve.
    let text = refused(rig.engine.set_total_draw_limit(Some(31_000), WHO), "limit_refused");
    assert!(text.contains("leaves nothing") && text.contains("31.0 W"), "{text}");
    assert_eq!(rig.file().total_draw_limit_mw, None);
    // Stored: the allowance follows, on and off alike.
    let change = rig.engine.set_total_draw_limit(Some(300_000), WHO).unwrap();
    assert_eq!(change.state.total_draw_limit_mw, Some(300_000));
    assert!(change.lines[0].contains("300.0 W") && change.lines[0].contains(WHO), "{:?}", change.lines);
    assert!(change.lines[0].contains("269.0 W"), "{:?}", change.lines);
    assert_eq!(rig.file().total_draw_limit_mw, Some(300_000));
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(rig.engine.budget_state().clamp.allowance_mw, Some(269_000));
    // `None`: the adapter's rating again.
    let change = rig.engine.set_total_draw_limit(None, WHO).unwrap();
    assert_eq!(change.state.total_draw_limit_mw, None);
    assert_eq!(change.state.clamp.allowance_mw, Some(299_000));
    assert!(change.lines[0].contains("rating again"), "{:?}", change.lines);
    assert_eq!(rig.file().total_draw_limit_mw, None);
    // Every change was published.
    let told = rig.told();
    assert!(told.iter().any(|state| state.total_draw_limit_mw == Some(300_000)));
    assert_eq!(told.last(), Some(&rig.engine.budget_state()));
    rig.finish();
}

#[test]
fn while_the_budget_is_on_a_cap_by_hand_and_the_cpu_minimum_are_refused() {
    let rig = ready("budget-on-owns-cap");
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    // The standing cap is the one write; the refusals below add none.
    let writes = rig.plan.writes().len();
    let error = rig.engine.set_cpu_cap(3_000, WHO).unwrap_err();
    assert!(matches!(error, CpuCapError::NotAvailable(_)), "{error:?}");
    assert!(error.to_string().contains("switch the budget off first"), "{error}");
    let error = rig.engine.clear_cpu_cap(WHO).unwrap_err();
    assert!(error.to_string().contains("switch the budget off first"), "{error}");
    assert_eq!(rig.plan.writes().len(), writes);
    // The CPU minimum is measured with the cap, which the budget owns.
    rig.pass(0, on_mains(Some(150_000)));
    let text = refused(rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO), "not_available");
    assert!(text.contains("budget is on") && text.contains("switch the budget off first"), "{text}");
    // The reserve runs on battery, where the clamp does nothing: allowed.
    rig.pass(1, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::OnBattery);
    rig.engine.cancel_calibration(WHO);
    // Off again: a cap by hand is allowed again.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.engine.clear_cpu_cap(WHO).unwrap();
    rig.finish();
}

#[test]
fn a_new_engine_reads_the_budget_back_on_and_its_clamp_waits_for_mains_to_stand() {
    let rig = ready("budget-on-again");
    rig.engine.set_total_draw_limit(Some(300_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    let dir = rig.dir.clone();
    // The rig's engine is gone first: a new process would not share it.
    let mut old = rig;
    old.engine.shutdown();
    let BudgetRig { engine, .. } = old;
    drop(engine);
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    let again = budget_engine(&dir, &plan, &load, &clock);
    assert!(again.budget_enabled());
    let state = again.budget_state();
    assert!(state.enabled);
    assert_eq!(state.total_draw_limit_mw, Some(300_000));
    assert_eq!((state.clamp.status, state.clamp.cap_mhz), (ClampStatus::Idle, None));
    // The cap the run before left is the cap control's to put back.
    again.cpu_cap_at_start();
    let writes = plan.writes().len();
    let lines = again.budget_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("where the curve stops rising") && lines[0].contains("269.0 W"), "{lines:?}");
    assert!(lines[0].contains("first sample on mains"), "{lines:?}");
    // An engine taken into use after it in the same start, before any
    // sample has come, says the same: nothing has begun to go on with.
    let second = again.budget_at_start();
    assert!(second[0].contains("first sample on mains"), "{second:?}");
    assert_eq!(plan.writes().len(), writes, "the budget writes nothing at a start");
    // Once a sample has come, one that replaces another says that the
    // clamp goes on as it was.
    again.calibration_sample(&SampleEvent::System { sample: on_mains(Some(20_000)) });
    let later = again.budget_at_start();
    assert!(later[0].contains("goes on as it was"), "{later:?}");
    drop(again);
    let _ = fs::remove_dir_all(&dir);
    let _ = BALANCED;
}

#[test]
fn switching_on_needs_a_curve_and_a_highest_limit_for_every_gpu() {
    // Everything but the curve.
    let rig = BudgetRig::new("budget-on-no-curve");
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let text = refused(rig.engine.set_budget_enabled(true, WHO), "not_available");
    assert!(text.contains("no curve of the CPU") && text.contains("calibration of the CPU minimum"), "{text}");
    assert!(!rig.file().enabled && rig.plan.writes().is_empty());
    rig.finish();

    // A GPU that has no power limit this app reads.
    let dir = temp_dir("budget-on-no-limit");
    crate::budget::file::save(&dir, &test_trust(), &curve_file()).unwrap();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let gpus = vec![gpu("g0", Fake::default())];
    let engine = budget_engine_over(&dir, &plan, &load, &clock, &busy, gpus);
    let rig = BudgetRig::over(dir, plan, load, clock, busy, engine);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let text = refused(rig.engine.set_budget_enabled(true, WHO), "not_available");
    assert!(text.contains("highest power limit of GPU g0 is not known"), "{text}");
    assert!(!rig.file().enabled && rig.plan.writes().is_empty());
    rig.finish();
}

/// While the budget is off the clamp says what would hold if it were
/// switched on, as far as each number is known, and writes nothing.
#[test]
fn off_the_clamp_says_what_would_hold_as_far_as_the_numbers_are_known() {
    let rig = BudgetRig::seeded("budget-off-would-hold", &BudgetFile::default(), true);
    let clamp = || rig.engine.budget_state().clamp;
    let empty = gt_core::budget::ClampState::off();
    // No rating: nothing at all.
    assert_eq!(clamp(), empty);
    let state = rig.engine.budget_state();
    assert_eq!((state.curve_margin_percent, state.curve_rise_end_mhz), (15, None));
    // A rating and no reserve: no allowance, and nothing after it.
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    assert_eq!(clamp(), empty);
    // A reserve: the allowance, the GPU's highest limit (175 W), the share
    // and the sustained limit that fits beside the 175 W in force; no curve,
    // so no standing cap.
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let off = clamp();
    assert_eq!(off.status, ClampStatus::Off);
    assert_eq!((off.allowance_mw, off.gpu_limits_mw, off.cpu_share_mw), (Some(299_000), Some(175_000), Some(124_000)));
    assert_eq!((off.fitting_sustained_mw, off.standing_cap_mhz, off.over_by_mw), (Some(124_000), None, None));
    assert_eq!((off.cap_mhz, off.cpu_mw, off.gpus_mw), (None, None, None));
    // A limit that leaves nothing for the CPU, with no curve: no share.
    rig.engine.set_total_draw_limit(Some(200_000), WHO).unwrap();
    let off = clamp();
    assert_eq!((off.allowance_mw, off.cpu_share_mw, off.standing_cap_mhz), (Some(169_000), None, None));
    // The 175 W in force take the whole allowance: no sustained limit fits,
    // and the state says that this is why there is none.
    assert_eq!((off.fitting_sustained_mw, off.fitting_none), (None, Some(FittingNone::NothingLeft)));
    assert!(rig.plan.writes().is_empty(), "a reading writes nothing");
    rig.finish();

    // With the curve: the standing cap, and the curve's last rise.
    let rig = BudgetRig::seeded("budget-off-would-hold-curve", &curve_file(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let state = rig.engine.budget_state();
    assert_eq!((state.curve_margin_percent, state.curve_rise_end_mhz), (15, Some(4_000)));
    assert_eq!((state.clamp.standing_cap_mhz, state.clamp.over_by_mw), (Some(3_200), None));
    // No share: the floor, over by the margined floor (29.9 W) and the
    // GPU's 175 W beyond the allowance of 169 W.
    rig.engine.set_total_draw_limit(Some(200_000), WHO).unwrap();
    let off = rig.engine.budget_state().clamp;
    assert_eq!((off.cpu_share_mw, off.standing_cap_mhz, off.over_by_mw), (None, Some(1_000), Some(35_900)));
    assert!(rig.plan.writes().is_empty(), "a reading writes nothing");
    // The events of the changes carry the figures too.
    let told = rig.told();
    assert!(told.iter().any(|state| state.clamp.standing_cap_mhz == Some(3_200)), "{told:?}");
    assert_eq!(told.last().map(|state| state.clamp.over_by_mw), Some(Some(35_900)));
    rig.finish();

    // A GPU whose highest limit is not known: none of the share's figures.
    let dir = temp_dir("budget-off-no-limit");
    crate::budget::file::save(&dir, &test_trust(), &curve_file()).unwrap();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let engine = budget_engine_over(&dir, &plan, &load, &clock, &busy, vec![gpu("g0", Fake::default())]);
    let rig = BudgetRig::over(dir, plan, load, clock, busy, engine);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let off = rig.engine.budget_state().clamp;
    assert_eq!(off.allowance_mw, Some(299_000));
    assert_eq!((off.gpu_limits_mw, off.cpu_share_mw, off.standing_cap_mhz), (None, None, None));
    assert_eq!(off.fitting_sustained_mw, None);
    // Not because nothing fits: the GPU's limit in force is not known.
    assert_eq!(off.fitting_none, Some(FittingNone::LimitNotKnown));
    rig.finish();
}

/// The answer to switching on already says what sustained limit fits beside
/// the GPU's limit in force, before any pass has read it.
#[test]
fn the_answer_to_switching_on_has_the_fitting_sustained_limit() {
    let rig = BudgetRig::seeded("budget-on-fitting", &curve_file(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    let change = rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(change.state.clamp.fitting_sustained_mw, Some(124_000));
    assert_eq!(change.state.clamp.cap_mhz, Some(3_200));
    rig.finish();
}

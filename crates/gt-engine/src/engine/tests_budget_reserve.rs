//! The system reserve through the engine: a whole run, too few figures, a
//! reserve out of bounds, a GPU that cannot be read, the reserve a user
//! enters, and the numbers' file read back by a new engine. Fakes
//! throughout; no real battery, no real load.

use std::sync::atomic::AtomicU64;

use gt_core::budget::{CalibrationPhase, CalibrationStep, Reserve, ReserveOrigin};

use super::tests_budget::{budget_engine, on_battery, BudgetRig, START_MS, WHO};
use super::tests::test_trust;
use super::*;
use crate::budget::{file, BudgetError, BudgetFile};
use crate::testing::{FakeLoad, FakePowerPlan};

/// Runs a whole reserve: `idle(second)` and `loaded(second)` give each
/// pass's battery rate and CPU draw. Checks on the way that the load runs
/// only in the second phase. Returns the log's lines of the last pass.
fn run_reserve(
    rig: &BudgetRig,
    idle: impl Fn(u64) -> (i32, u32),
    loaded: impl Fn(u64) -> (i32, u32),
) -> Vec<String> {
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    let started = rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    assert_eq!(started.state.calibration.unwrap().phase, CalibrationPhase::Idle);
    for second in 0..45 {
        let (rate, cpu) = idle(second);
        assert!(rig.pass(second, on_battery(Some(rate), Some(cpu), 80)).is_empty());
        assert!(!rig.load.running(), "no load in the idle phase (second {second})");
    }
    let (rate, cpu) = loaded(45);
    let lines = rig.pass(45, on_battery(Some(rate), Some(cpu), 80));
    assert!(lines[0].contains("idle phase over"), "{lines:?}");
    assert!(rig.load.running());
    assert_eq!(rig.engine.budget_state().calibration.unwrap().phase, CalibrationPhase::Loaded);
    for second in 46..90 {
        let (rate, cpu) = loaded(second);
        assert!(rig.pass(second, on_battery(Some(rate), Some(cpu), 80)).is_empty());
        assert!(rig.load.running());
    }
    let lines = rig.pass(90, on_battery(Some(-40_000), Some(16_000), 80));
    assert!(!rig.load.running());
    assert_eq!(rig.load.starts(), 1);
    lines
}

#[test]
fn a_whole_reserve_leaves_out_fifteen_seconds_of_each_phase_and_stores_the_higher_figure() {
    let rig = BudgetRig::new("budget-reserve-whole");
    // The battery reports a wild rate in the first fifteen seconds of each
    // phase: if they counted, the figures would be far off.
    let idle = |s: u64| if s < 15 { (-400_000, 16_000) } else { (-40_000, 16_000) };
    let loaded = |s: u64| if s < 60 { (-400_000, 150_000) } else { (-181_000, 150_000) };
    let lines = run_reserve(&rig, idle, loaded);
    let state = rig.engine.budget_state();
    let reserve = state.reserve.expect("a reserve");
    assert_eq!(reserve.idle_mw, Some(24_000));
    assert_eq!(reserve.loaded_mw, Some(31_000));
    assert_eq!(reserve.mw, 31_000, "the higher of the two");
    assert_eq!(reserve.origin, ReserveOrigin::Measured);
    assert!(!reserve.gpu_uncounted);
    let outcome = state.last_calibration.clone().unwrap();
    assert!(outcome.stored && outcome.step == CalibrationStep::Reserve);
    assert_eq!(
        outcome.text,
        "the system reserve is 31.0 W: 24.0 W with the machine idle and 31.0 W with every core \
         busy, and the higher of the two is stored"
    );
    assert!(lines[0].contains(WHO) && lines[0].contains(&outcome.text));
    assert_eq!(rig.file().reserve, Some(reserve));
    // The start, the phase and the end were published.
    let told = rig.told();
    assert_eq!(told.len(), 3);
    assert_eq!(told[1].calibration.unwrap().phase, CalibrationPhase::Loaded);
    assert_eq!(told[2], state);
    rig.finish();
}

#[test]
fn a_wall_clock_set_back_neither_holds_the_load_nor_stretches_the_reserve() {
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

    // The rig's clock never goes back: it is the one lengths are taken
    // from. The wall clock beside it is set back an hour at 30 s, as a
    // time correction or a user would.
    let mut rig = BudgetRig::new("budget-reserve-wall-back");
    let wall = Arc::new(AtomicU64::new(START_MS));
    let read = Arc::clone(&wall);
    rig.engine.use_calibration_wall_clock(Arc::new(move || read.load(Ordering::SeqCst)));
    let wall_at = |second: u64| {
        let back = if second >= 30 { 3_600_000 } else { 0 };
        START_MS + second * 1_000 - back
    };
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 0..90 {
        wall.store(wall_at(second), Ordering::SeqCst);
        let (rate, cpu) = if second < 45 { (-40_000, 16_000) } else { (-181_000, 150_000) };
        rig.pass(second, on_battery(Some(rate), Some(cpu), 80));
        assert_eq!(rig.load.running(), second >= 45, "second {second}");
    }
    assert!(rig.engine.calibration_under_way());
    wall.store(wall_at(90), Ordering::SeqCst);
    rig.pass(90, on_battery(Some(-40_000), Some(16_000), 80));
    // It ended at ninety seconds of the clock that does not go back: the
    // load stopped, the reserve stored.
    assert!(!rig.load.running());
    assert!(!rig.engine.calibration_under_way());
    let state = rig.engine.budget_state();
    let reserve = state.reserve.expect("a reserve");
    assert_eq!((reserve.idle_mw, reserve.loaded_mw, reserve.mw), (Some(24_000), Some(31_000), 31_000));
    // What is stored in seconds since 1970: the reserve, at its start plus
    // its length; the outcome, as the wall clock says when it ended.
    assert_eq!(reserve.at_unix_s, START_MS / 1_000 + 90);
    assert_eq!(state.last_calibration.unwrap().at_unix_s, wall_at(90) / 1_000);
    rig.finish();
}

#[test]
fn too_few_figures_store_nothing() {
    let rig = BudgetRig::new("budget-reserve-few");
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    // The battery's rate comes every five seconds only (and is missing in
    // between, for less than ten seconds each time).
    for second in 0..90 {
        let rate = (second % 5 == 0).then_some(-40_000);
        rig.pass(second, on_battery(rate, Some(16_000), 80));
    }
    rig.pass(90, on_battery(Some(-40_000), Some(16_000), 80));
    let state = rig.engine.budget_state();
    assert_eq!(state.reserve, None);
    let outcome = state.last_calibration.unwrap();
    assert!(!outcome.stored);
    assert!(outcome.text.contains("did not come often enough"), "{}", outcome.text);
    assert!(!rig.load.running());
    rig.finish();
}

#[test]
fn a_reserve_out_of_bounds_stores_nothing() {
    let rig = BudgetRig::new("budget-reserve-bounds");
    // The CPU's draw alone is about the whole discharge: 1 W is left.
    run_reserve(&rig, |_| (-17_000, 16_000), |_| (-151_000, 150_000));
    let state = rig.engine.budget_state();
    assert_eq!(state.reserve, None);
    let text = state.last_calibration.unwrap().text;
    assert!(text.contains("do not add up") && text.contains("1.0 W"), "{text}");
    rig.finish();
}

#[test]
fn a_gpu_whose_draw_cannot_be_read_is_counted_in_and_said() {
    let rig = BudgetRig::new("budget-reserve-gpu");
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 0..=90 {
        // Two GPUs: one reads 4 W throughout, the other fails at 70 s.
        rig.gpu(Some(4_000));
        rig.gpu(if second == 70 { None } else { Some(2_000) });
        let (rate, cpu) = if second < 45 { (-46_000, 16_000) } else { (-187_000, 150_000) };
        rig.pass(second, on_battery(Some(rate), Some(cpu), 80));
    }
    let reserve = rig.engine.budget_state().reserve.expect("a reserve");
    // 46 - 16 - 6 = 24 W and 187 - 150 - 6 = 31 W: both GPUs taken off.
    assert_eq!((reserve.idle_mw, reserve.loaded_mw), (Some(24_000), Some(31_000)));
    assert!(reserve.gpu_uncounted);
    let text = rig.engine.budget_state().last_calibration.unwrap().text;
    assert!(text.contains("on the high side"), "{text}");
    rig.finish();
}

#[test]
fn an_entered_reserve_is_stored_kept_beside_the_measured_figures_and_forgotten() {
    let rig = BudgetRig::new("budget-reserve-entered");
    // Entered with nothing measured: as the wire example has it.
    rig.at(700);
    let change = rig.engine.set_system_reserve(Some(35_000), WHO).unwrap();
    let reserve = change.state.reserve.unwrap();
    let expected = Reserve {
        mw: 35_000,
        origin: ReserveOrigin::Entered,
        at_unix_s: START_MS / 1_000 + 700,
        idle_mw: None,
        loaded_mw: None,
        gpu_uncounted: false,
    };
    assert_eq!(reserve, expected);
    assert!(change.lines[0].contains("35.0 W") && change.lines[0].contains(WHO));
    assert_eq!(rig.file().reserve, Some(expected));
    assert_eq!(rig.told(), [change.state.clone()]);
    // Out of bounds: refused with the sentence, nothing changed.
    for mw in [1_999, 150_001] {
        let error = rig.engine.set_system_reserve(Some(mw), WHO).unwrap_err();
        assert!(matches!(error, BudgetError::OutOfRange(_)), "{error}");
        assert!(error.to_string().contains("2 W") && error.to_string().contains("150 W"));
    }
    assert_eq!(rig.file().reserve, Some(expected));
    // Measured, then adjusted: the two figures stay beside the entered one.
    run_reserve(&rig, |_| (-40_000, 16_000), |_| (-181_000, 150_000));
    rig.at(800);
    let adjusted = rig.engine.set_system_reserve(Some(33_500), WHO).unwrap().state.reserve.unwrap();
    assert_eq!(adjusted.origin, ReserveOrigin::Entered);
    let figures = (adjusted.mw, adjusted.idle_mw, adjusted.loaded_mw);
    assert_eq!(figures, (33_500, Some(24_000), Some(31_000)));
    // `None` forgets it.
    let forgotten = rig.engine.set_system_reserve(None, WHO).unwrap();
    assert_eq!(forgotten.state.reserve, None);
    assert!(forgotten.lines[0].contains("forgotten"));
    assert_eq!(rig.file().reserve, None);
    rig.finish();
}

#[test]
fn a_new_engine_reads_the_numbers_back_and_a_file_that_cannot_be_read_stores_nothing() {
    let rig = BudgetRig::new("budget-reserve-again");
    rig.engine.set_system_reserve(Some(35_000), WHO).unwrap();
    let before = rig.engine.budget_state();
    let dir = rig.dir.clone();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    // The rig's engine is gone first: a new process would not share it.
    let mut old = rig;
    old.engine.shutdown();
    let BudgetRig { engine, .. } = old;
    drop(engine);
    let again = budget_engine(&dir, &plan, &load, &clock);
    assert_eq!(again.budget_state(), before);
    drop(again);

    // A file that is not valid is not read, never rewritten, and nothing is
    // stored or calibrated while it is there.
    std::fs::write(dir.join(crate::BUDGET_FILE), b"{ not json").unwrap();
    let broken = budget_engine(&dir, &plan, &load, &clock);
    assert_eq!(broken.budget_state().reserve, None);
    let error = broken.set_system_reserve(Some(30_000), WHO).unwrap_err();
    assert!(matches!(error, BudgetError::NotAvailable(_)));
    assert!(error.to_string().contains("cannot be used"), "{error}");
    broken.calibration_sample(&SampleEvent::System { sample: on_battery(Some(-40_000), Some(16_000), 80) });
    let error = broken.start_calibration(CalibrationStep::Reserve, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::NotAvailable(_)));
    assert_eq!(std::fs::read(dir.join(crate::BUDGET_FILE)).unwrap(), b"{ not json");
    assert!(file::load(&dir, &test_trust()).is_err());
    drop(broken);
    let _ = BudgetFile::default();
    let _ = std::fs::remove_dir_all(&dir);
}

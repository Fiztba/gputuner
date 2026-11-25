//! The check that a calibration's load was one, and the end of a run seen
//! from another thread: a load that kept too few of the processors busy
//! stores nothing and says so; a meter that cannot be read lets the run go
//! on and its outcome says that the load could not be checked; and no
//! client ever reads a state with the run gone and its outcome not there
//! yet. Fakes throughout; no real counter, load or power plan.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gt_core::budget::CalibrationStep;

use super::tests::temp_dir;
use super::tests_budget::{
    budget_engine_with, laptop_draw, on_battery, on_mains, BudgetRig, START_MS, WHO,
};
use super::tests_budget_curve::drive_curve;
use crate::testing::{FakeBusy, FakeLoad, FakePowerPlan, BALANCED};

/// A whole curve on `rig`, shaped like the experiment's table: 26 W at the
/// floor, 152 W where the cap no longer binds.
fn cpu_minimum(rig: &BudgetRig) {
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    drive_curve(rig, 1, laptop_draw, None);
}

/// A whole reserve on `rig`: 24 W idle, 31 W with every core busy.
fn reserve(rig: &BudgetRig) {
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 0..=90 {
        let (rate, cpu) = if second < 45 { (-40_000, 16_000) } else { (-181_000, 150_000) };
        rig.pass(second, on_battery(Some(rate), Some(cpu), 80));
    }
}

/// The newest outcome's sentence, with nothing under way any more.
fn outcome(rig: &BudgetRig) -> (bool, String) {
    let state = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    let outcome = state.last_calibration.expect("an outcome");
    (outcome.stored, outcome.text)
}

#[test]
fn a_load_that_kept_half_the_processors_busy_stores_no_cpu_minimum() {
    let rig = BudgetRig::new("budget-load-weak-cpu");
    // Half of the processors, as Windows kept a service's load on the
    // efficient cores only.
    rig.busy.set(Some(50.0));
    cpu_minimum(&rig);
    let (stored, text) = outcome(&rig);
    assert!(!stored);
    assert_eq!(
        text,
        "the calibration of the CPU minimum stored nothing: the load reached only 50 % of the \
         logical processors' time (at least 90 % is needed), so the figure would be too low"
    );
    assert_eq!(rig.engine.budget_state().cpu_minimum, None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]), "the cap is cleared");
    assert!(!rig.load.running());
    rig.finish();
}

#[test]
fn the_reserve_checks_its_loaded_phase_only() {
    let rig = BudgetRig::new("budget-load-weak-reserve");
    // Idle, the processors are nearly idle: that is not checked.
    rig.busy.set(Some(3.0));
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 0..45 {
        rig.pass(second, on_battery(Some(-40_000), Some(16_000), 80));
    }
    assert_eq!(rig.busy.opens(), 0, "no meter is opened before the load runs");
    rig.busy.set(Some(60.0));
    for second in 45..=90 {
        rig.pass(second, on_battery(Some(-181_000), Some(150_000), 80));
    }
    assert_eq!(rig.busy.opens(), 1);
    let (stored, text) = outcome(&rig);
    assert!(!stored);
    assert!(text.contains("reached only 60 %") && text.contains("too low"), "{text}");
    assert_eq!(rig.engine.budget_state().reserve, None);
    rig.finish();

    // Busy enough while loaded: stored, and no word about the check.
    let rig = BudgetRig::new("budget-load-busy-reserve");
    rig.busy.set(Some(97.5));
    reserve(&rig);
    let (stored, text) = outcome(&rig);
    assert!(stored, "{text}");
    assert!(!text.contains("load"), "{text}");
    rig.finish();
}

#[test]
fn ninety_percent_is_enough_and_just_below_it_is_not() {
    let rig = BudgetRig::new("budget-load-ninety");
    rig.busy.set(Some(90.0));
    cpu_minimum(&rig);
    assert!(outcome(&rig).0);
    rig.finish();

    let rig = BudgetRig::new("budget-load-below");
    rig.busy.set(Some(89.96));
    cpu_minimum(&rig);
    // 89.96 % is 900 tenths after rounding: enough.
    assert!(outcome(&rig).0);
    rig.busy.set(Some(89.9));
    cpu_minimum(&rig);
    let (stored, text) = outcome(&rig);
    assert!(!stored && text.contains("reached only 89 %"), "{text}");
    rig.finish();
}

#[test]
fn a_load_that_cannot_be_checked_goes_on_and_its_outcome_says_so() {
    let dir = temp_dir("budget-load-unchecked");
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = std::sync::Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::unopenable("this machine has no processor counters");
    let engine = budget_engine_with(&dir, &plan, &load, &clock, &busy);
    let rig = BudgetRig::over(dir, plan, load, clock, busy, engine);
    cpu_minimum(&rig);
    let (stored, text) = outcome(&rig);
    assert!(stored, "{text}");
    assert!(text.starts_with("the CPU's curve is stored with 9 points"), "{text}");
    assert!(
        text.ends_with("; the load could not be checked: this machine has no processor counters"),
        "{text}"
    );
    rig.finish();

    // A meter that opens and never gives a reading.
    let rig = BudgetRig::new("budget-load-silent");
    rig.busy.set(None);
    reserve(&rig);
    let (stored, text) = outcome(&rig);
    assert!(stored, "{text}");
    assert!(text.ends_with("the load could not be checked: Windows gave no reading of how busy \
                            the processors were"), "{text}");
    rig.finish();
}

#[test]
fn no_reader_ever_sees_a_run_gone_without_its_outcome() {
    for (tag, by_cancel) in [("budget-end-seen-done", false), ("budget-end-seen-cancel", true)] {
        let rig = BudgetRig::new(tag);
        let done = AtomicBool::new(false);
        let mut seen_running = false;
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut reads = 0u64;
                let mut running = false;
                loop {
                    let finished = done.load(Ordering::SeqCst);
                    let state = rig.engine.budget_state();
                    reads += 1;
                    running |= state.calibration.is_some();
                    // This rig had no outcome before: once the run is gone,
                    // its outcome must be there in the same state.
                    if running && state.calibration.is_none() {
                        assert!(state.last_calibration.is_some(), "a state without either");
                        if by_cancel {
                            assert_eq!(state.cpu_minimum, None);
                        } else {
                            assert!(state.cpu_minimum.is_some(), "the number with its outcome");
                        }
                    }
                    if finished {
                        return (reads, running);
                    }
                }
            });
            rig.pass(0, on_mains(Some(16_000)));
            rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
            let last = if by_cancel { 8 } else { 400 };
            for second in 1..=last {
                rig.pass(second, on_mains(Some(laptop_draw(rig.cap()))));
                std::thread::yield_now();
                if !rig.engine.calibration_under_way() {
                    break;
                }
            }
            if by_cancel {
                rig.engine.cancel_calibration(WHO);
            }
            done.store(true, Ordering::SeqCst);
            let (reads, running) = reader.join().unwrap();
            assert!(reads > 1);
            seen_running = running;
        });
        assert!(seen_running, "the reader saw the run under way");
        // The end is one event: the first state published without the run
        // carries the outcome.
        let told = rig.told();
        let ended = told.iter().find(|state| state.calibration.is_none()).expect("the end");
        assert!(ended.last_calibration.is_some());
        rig.finish();
    }
}

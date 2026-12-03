//! A calibration nobody looked at for a while, through the engine: its
//! load's own deadline, told at the load's start, and a gap between two
//! looks longer than a run can explain (the machine slept, or the service
//! was held up). Each ends the run with its own sentence, the load stopped
//! and the cap put back, and nothing measured after it counted. Fakes
//! throughout: a power plan in memory, a load that makes none and counts
//! nothing down, a clock the test moves.

use std::time::Duration;

use gt_core::budget::CalibrationStep;

use super::tests_budget::{laptop_draw, on_battery, on_mains, BudgetRig, WHO};
use super::tests_budget_cap_left::plan_held;
use crate::testing::BALANCED;

/// Checks that the run is over with nothing stored, the load stopped and
/// no cap left, and returns the outcome's sentence.
fn ended(rig: &BudgetRig) -> String {
    let state = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    assert_eq!((state.cpu_minimum, state.cpu_curve.len(), state.reserve), (None, 0, None));
    assert!(!rig.load.running(), "the load is stopped");
    assert_eq!(rig.engine.cpu_cap_entry(), None, "no cap is left");
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    let outcome = state.last_calibration.expect("an outcome");
    assert!(!outcome.stored);
    outcome.text
}

/// A curve under way on a rig whose plan holds no cap, driven a pass a
/// second to `last`.
fn curve_to(name: &str, last: u64) -> BudgetRig {
    let rig = plan_held(name, [0; 3]);
    for second in 1..=last {
        rig.pass(second, on_mains(Some(laptop_draw(rig.cap()))));
    }
    assert!(rig.engine.calibration_under_way());
    rig
}

#[test]
fn the_curves_load_is_told_its_own_end_and_a_tick_after_it_ends_the_run() {
    let rig = curve_to("budget-load-deadline-tick", 20);
    // The run's limit, 242 s, and 10 s more.
    assert_eq!(rig.load.limit(), Some(Duration::from_secs(252)));
    // The watch stalls; its next look comes after the load's own end.
    rig.at(260);
    let lines = rig.engine.calibration_tick();
    assert!(lines.iter().any(|line| line.contains("stopped by itself")), "{lines:?}");
    let text = ended(&rig);
    assert_eq!(
        text,
        "the calibration of the CPU minimum ended after 260 s because its load stopped by itself \
         after 252 s, at its own limit, because the run was not being watched (the service's \
         checks of it did not come in time); nothing was stored. Start it again"
    );
    assert!(!text.contains("no reading came"), "one sentence, the load's");
    rig.finish();
}

#[test]
fn a_pass_after_the_loads_end_counts_nothing() {
    let rig = curve_to("budget-load-deadline-pass", 14);
    let run = rig.engine.budget_state().calibration.unwrap();
    assert_eq!(run.last_point.map(|point| point.cap_mhz), Some(1_500));
    // The next pass comes after the load's own end, with a reading.
    rig.pass(252, on_mains(Some(47_000)));
    let text = ended(&rig);
    assert!(text.contains("its load stopped by itself after 252 s"), "{text}");
    rig.finish();
}

#[test]
fn the_reserves_load_is_told_what_is_left_of_the_run() {
    let rig = BudgetRig::new("budget-load-deadline-reserve");
    let battery = || on_battery(Some(-40_000), Some(16_000), 80);
    rig.pass(0, battery());
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 1..=45 {
        rig.pass(second, battery());
    }
    assert!(rig.load.running());
    // The reserve's limit is 150 s; its load starts at 45 s: 115 s and 10.
    assert_eq!(rig.load.limit(), Some(Duration::from_secs(115)));
    rig.at(160);
    rig.engine.calibration_tick();
    let text = ended(&rig);
    assert!(text.contains("its load stopped by itself after 115 s"), "{text}");
    rig.finish();
}

#[test]
fn a_gap_the_run_cannot_explain_ends_it_and_puts_the_cap_back() {
    // The lid closes at 10 s, in the second point; the first pass after the
    // wake, at 15 s, carries a draw the meter averaged over the sleep.
    let rig = curve_to("budget-gap-pass", 10);
    let lines = rig.pass(15, on_mains(Some(9_000)));
    assert!(lines.iter().any(|line| line.contains("no reading came for 5 s")), "{lines:?}");
    let text = ended(&rig);
    assert_eq!(
        text,
        "the calibration of the CPU minimum ended after 15 s because no reading came for 5 s (the \
         machine may have slept, or the service was held up), so nothing it measured is used; \
         nothing was stored. Start it again"
    );
    rig.finish();

    // The look comes first after the wake: the same.
    let rig = curve_to("budget-gap-tick", 10);
    rig.at(20);
    rig.engine.calibration_tick();
    let text = ended(&rig);
    assert!(text.contains("no reading came for 10 s") && !text.contains("not read for ten seconds"), "{text}");
    rig.finish();

    // The reserve, too.
    let rig = BudgetRig::new("budget-gap-reserve");
    let battery = || on_battery(Some(-40_000), Some(16_000), 80);
    rig.pass(0, battery());
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 1..=30 {
        rig.pass(second, battery());
    }
    rig.pass(38, battery());
    let text = ended(&rig);
    assert!(text.contains("system reserve ended after 38 s because no reading came for 8 s"), "{text}");
    rig.finish();
}

#[test]
fn looks_between_passes_keep_a_run_watched() {
    // Passes stop at 10 s while the service goes on looking: the run ends
    // as a reading missing for ten seconds, not as a gap.
    let rig = curve_to("budget-gap-looked-at", 10);
    for second in 11..20 {
        rig.at(second);
        assert!(rig.engine.calibration_tick().is_empty(), "second {second}");
    }
    rig.at(20);
    rig.engine.calibration_tick();
    let text = ended(&rig);
    assert!(text.contains("CPU package's draw was not read for ten seconds"), "{text}");
    rig.finish();
}

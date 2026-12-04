//! A calibration of the reserve nobody looked at for a while, through the
//! engine: its load's own deadline, told at the load's start, and a gap
//! between two looks longer than a run can explain (the machine slept, or
//! the service was held up). Each ends the run with its own sentence, the
//! load stopped, and nothing measured after it counted. Fakes throughout: a
//! power plan in memory, a load that makes none and counts nothing down, a
//! clock the test moves.

use std::time::Duration;

use gt_core::budget::CalibrationStep;

use super::tests_budget::{on_battery, BudgetRig, WHO};

/// Checks that the run is over with nothing stored and the load stopped,
/// and returns the outcome's sentence.
fn ended(rig: &BudgetRig) -> String {
    let state = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    assert_eq!(state.reserve, None);
    assert!(!rig.load.running(), "the load is stopped");
    let outcome = state.last_calibration.expect("an outcome");
    assert!(!outcome.stored);
    outcome.text
}

fn battery() -> super::SystemSample {
    on_battery(Some(-40_000), Some(16_000), 80)
}

/// A reserve under way, driven a pass a second to `last`.
fn reserve_to(name: &str, last: u64) -> BudgetRig {
    let rig = BudgetRig::new(name);
    rig.pass(0, battery());
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 1..=last {
        rig.pass(second, battery());
    }
    assert!(rig.engine.calibration_under_way());
    rig
}

#[test]
fn the_reserves_load_is_told_what_is_left_of_the_run_and_a_tick_after_it_ends_the_run() {
    let rig = reserve_to("budget-load-deadline-reserve", 45);
    assert!(rig.load.running());
    // The reserve's limit is 150 s; its load starts at 45 s: 105 s and 10.
    assert_eq!(rig.load.limit(), Some(Duration::from_secs(115)));
    rig.at(160);
    let lines = rig.engine.calibration_tick();
    assert!(lines.iter().any(|line| line.contains("stopped by itself")), "{lines:?}");
    let text = ended(&rig);
    assert!(text.contains("its load stopped by itself after 115 s"), "{text}");
    assert!(!text.contains("no reading came"), "one sentence, the load's");
    rig.finish();
}

#[test]
fn a_pass_after_the_loads_end_counts_nothing() {
    let rig = reserve_to("budget-load-deadline-pass", 50);
    // The next pass comes after the load's own end, with a reading.
    rig.pass(161, battery());
    let text = ended(&rig);
    assert!(text.contains("its load stopped by itself after 115 s"), "{text}");
    rig.finish();
}

#[test]
fn a_gap_the_run_cannot_explain_ends_it() {
    // A pass after the gap.
    let rig = reserve_to("budget-gap-reserve", 30);
    rig.pass(38, battery());
    let text = ended(&rig);
    assert!(text.contains("system reserve ended after 38 s because no reading came for 8 s"), "{text}");
    rig.finish();

    // The look comes first after the wake: the same.
    let rig = reserve_to("budget-gap-tick", 10);
    rig.at(20);
    rig.engine.calibration_tick();
    let text = ended(&rig);
    assert!(text.contains("no reading came for 10 s") && !text.contains("not read for ten seconds"), "{text}");
    rig.finish();
}

#[test]
fn looks_between_passes_keep_a_run_watched() {
    // Passes stop at 10 s while the service goes on looking: the run ends
    // as a reading missing for ten seconds, not as a gap.
    let rig = reserve_to("budget-gap-looked-at", 10);
    for second in 11..20 {
        rig.at(second);
        assert!(rig.engine.calibration_tick().is_empty(), "second {second}");
    }
    rig.at(20);
    rig.engine.calibration_tick();
    let text = ended(&rig);
    assert!(text.contains("was not read for ten seconds"), "{text}");
    rig.finish();
}

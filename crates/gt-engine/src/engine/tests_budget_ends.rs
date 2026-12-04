//! Every way the reserve's calibration ends before its time is up, through
//! the engine, each with the load stopped and its sentence: the power
//! state, a missing reading, the cancel, the stop, a load that cannot be
//! started; and one at a time. Fakes throughout; no real power plan, no
//! real load.

use gt_core::budget::{BudgetState, CalibrationStep};

use super::tests_budget::{on_battery, on_mains, BudgetRig, WHO};
use crate::budget::BudgetError;

/// A rig with a reserve under way, still idle.
fn idle(name: &str) -> BudgetRig {
    let rig = BudgetRig::new(name);
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 0..=6 {
        rig.pass(second, on_battery(Some(-40_000), Some(16_000), 80));
    }
    rig
}

/// A rig with a reserve under way, past its idle phase, load running.
fn loaded(name: &str) -> BudgetRig {
    let rig = BudgetRig::new(name);
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 0..=46 {
        rig.pass(second, on_battery(Some(-40_000), Some(16_000), 80));
    }
    assert!(rig.load.running());
    rig
}

/// Checks that the run is over with nothing stored, the load stopped and
/// nothing written to the plan, and returns the outcome's sentence.
fn ended(rig: &BudgetRig) -> String {
    let state: BudgetState = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    assert_eq!(state.reserve, None);
    assert!(!rig.load.running(), "the load is stopped");
    assert!(rig.plan.writes().is_empty(), "the reserve writes no plan");
    let outcome = state.last_calibration.expect("an outcome");
    assert!(!outcome.stored);
    assert_eq!(rig.file().last_calibration, Some(outcome.clone()), "the outcome is on disk");
    assert_eq!(rig.file().under_way, None, "its stamp is cleared");
    assert_eq!(rig.told().last(), Some(&rig.engine.budget_state()), "the end is published");
    outcome.text
}

#[test]
fn plugging_in_ends_the_reserve() {
    let rig = loaded("budget-end-plugged");
    // The service looks at the run several times a second between passes.
    for second in 47..50 {
        rig.at(second);
        assert!(rig.engine.calibration_tick().is_empty());
    }
    let lines = rig.pass(50, on_mains(Some(150_000)));
    let text = ended(&rig);
    assert!(text.contains("after 50 s") && text.contains("plugged in"), "{text}");
    assert!(lines[0].contains(WHO) && lines[0].contains(&text), "{lines:?}");
    rig.finish();
}

#[test]
fn a_reading_missing_for_ten_seconds_ends_it_with_or_without_passes() {
    let rig = idle("budget-end-missing");
    for second in 7..16 {
        rig.pass(second, on_battery(Some(-40_000), None, 80));
        assert!(rig.engine.calibration_under_way(), "second {second}");
    }
    rig.pass(16, on_battery(Some(-40_000), None, 80));
    let text = ended(&rig);
    assert!(text.contains("CPU package's draw was not read for ten seconds"), "{text}");
    rig.finish();

    // No pass at all (the sampler stopped), while the service still looks
    // at the run: the look ends it.
    let rig = loaded("budget-end-silent");
    for second in 47..=55 {
        rig.at(second);
        assert!(rig.engine.calibration_tick().is_empty(), "second {second}");
    }
    rig.at(56);
    let lines = rig.engine.calibration_tick();
    assert!(!lines.is_empty());
    let text = ended(&rig);
    assert!(text.contains("battery's rate was not read for ten seconds"), "{text}");
    rig.finish();
}

#[test]
fn a_cancel_stops_the_load_and_stores_nothing() {
    let rig = loaded("budget-end-cancel");
    rig.at(47);
    let change = rig.engine.cancel_calibration("S-1-5-21-10-20-30-1002");
    assert!(change.lines[0].contains("S-1-5-21-10-20-30-1002"), "{:?}", change.lines);
    let text = ended(&rig);
    assert_eq!(text, "the calibration of the system reserve was cancelled after 47 s; nothing was stored");
    assert_eq!(change.state, rig.engine.budget_state());
    // A second cancel has nothing to end.
    assert!(rig.engine.cancel_calibration(WHO).lines.is_empty());
    rig.finish();
}

#[test]
fn a_stop_of_the_service_ends_it() {
    let rig = loaded("budget-end-stop");
    rig.at(48);
    rig.engine.end_calibration("for a stop of the service");
    let text = ended(&rig);
    assert_eq!(
        text,
        "the calibration of the system reserve ended after 48 s for a stop of the service; nothing was stored"
    );
    rig.finish();
}

#[test]
fn a_load_that_cannot_be_started_ends_it() {
    let rig = BudgetRig::new("budget-end-load");
    rig.load.refuse(Some("no threads"));
    // The reserve starts its load only after the idle phase.
    rig.pass(1, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 2..=46 {
        rig.pass(second, on_battery(Some(-40_000), Some(16_000), 80));
    }
    let text = ended(&rig);
    assert!(text.contains("load could not be started: no threads"), "{text}");
    rig.finish();
}

#[test]
fn one_calibration_at_a_time_and_no_reserve_entered_meanwhile() {
    let rig = loaded("budget-one-at-a-time");
    let error = rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::Underway(_)));
    assert_eq!(error.to_string(), "A calibration is under way. It ends in 44 s, or cancel it.");
    let error = rig.engine.set_system_reserve(Some(30_000), WHO).unwrap_err();
    assert!(matches!(error, BudgetError::Underway(_)));
    let error = rig.engine.set_budget_enabled(true, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::Underway(_) | BudgetError::NotAvailable(_)), "{error}");
    assert_eq!(rig.load.starts(), 1);
    // Ended, a new one may start.
    rig.engine.cancel_calibration(WHO);
    rig.pass(47, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    rig.engine.cancel_calibration(WHO);
    assert_eq!(rig.engine.budget_state().calibration, None);
    rig.finish();
}

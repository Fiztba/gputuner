//! Every way a calibration ends before its time is up, through the engine,
//! each with the load stopped, the cap cleared and its sentence: the power
//! state, a missing reading, the cancel, the stop, a cap taken away or set
//! by hand, a load or a cap that cannot be started or set; and one at a
//! time. Fakes throughout; no real power plan, no real load.

use gt_core::budget::{BudgetState, CalibrationStep};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::tests_budget::{on_battery, on_mains, BudgetRig, START_MS, WHO};
use crate::budget::BudgetError;
use crate::testing::{FakePlanWrite, BALANCED};

/// A rig with a curve under way, its cap at the floor from the start.
fn capped(name: &str) -> BudgetRig {
    let rig = BudgetRig::new(name);
    rig.pass(0, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    for second in 0..=6 {
        rig.pass(second, on_mains(Some(150_000)));
    }
    assert!(rig.engine.cpu_cap_entry().is_some());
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
/// no cap left, and returns the outcome's sentence.
fn ended(rig: &BudgetRig) -> String {
    let state: BudgetState = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    assert_eq!((state.reserve, state.cpu_minimum), (None, None));
    assert!(!rig.load.running(), "the load is stopped");
    assert_eq!(rig.engine.cpu_cap_entry(), None, "no cap is left");
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    let outcome = state.last_calibration.expect("an outcome");
    assert!(!outcome.stored);
    assert_eq!(rig.file().last_calibration, Some(outcome.clone()), "the outcome is on disk");
    assert_eq!(rig.told().last(), Some(&rig.engine.budget_state()), "the end is published");
    outcome.text
}

#[test]
fn plugging_in_ends_the_reserve_and_pulling_the_cable_ends_the_cpu_minimum() {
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

    let rig = capped("budget-end-pulled");
    rig.pass(8, on_battery(Some(-90_000), Some(150_000), 80));
    let text = ended(&rig);
    assert!(text.contains("after 8 s") && text.contains("unplugged"), "{text}");
    rig.finish();
}

#[test]
fn a_reading_missing_for_ten_seconds_ends_it_with_or_without_passes() {
    let rig = capped("budget-end-missing");
    for second in 7..16 {
        rig.pass(second, on_mains(None));
        assert!(rig.engine.calibration_under_way(), "second {second}");
    }
    rig.pass(16, on_mains(None));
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
fn a_cancel_stops_the_load_clears_the_cap_and_stores_nothing() {
    let rig = capped("budget-end-cancel");
    rig.at(9);
    let change = rig.engine.cancel_calibration("S-1-5-21-10-20-30-1002");
    assert!(change.lines[0].contains("cancelled by S-1-5-21-10-20-30-1002"), "{:?}", change.lines);
    let text = ended(&rig);
    assert_eq!(
        text,
        "the calibration of the CPU minimum was cancelled after 9 s; nothing was stored"
    );
    assert_eq!(change.state, rig.engine.budget_state());
    // A second cancel has nothing to end.
    assert!(rig.engine.cancel_calibration(WHO).lines.is_empty());
    rig.finish();
}

#[test]
fn a_stop_of_the_service_ends_it_before_the_caps_own_put_back() {
    let rig = capped("budget-end-stop");
    rig.at(12);
    let lines = rig.engine.end_calibration("for a stop of the service");
    let text = ended(&rig);
    assert_eq!(
        text,
        "the calibration of the CPU minimum ended after 12 s for a stop of the service; nothing \
         was stored"
    );
    // The cap was taken away by the calibration: the cap's own put-back
    // then finds nothing.
    assert!(lines.iter().any(|line| line.contains("put back")), "{lines:?}");
    let after = rig.engine.put_back_cpu_cap("for a stop of the service");
    assert!(after[0].contains("nothing is put back"), "{after:?}");
    rig.finish();
}

#[test]
fn a_cap_taken_away_or_set_by_hand_ends_it() {
    // Somebody else's value replaces the cap: the watch drops it, and the
    // next pass ends the run without writing over theirs.
    let rig = capped("budget-end-cap-gone");
    rig.plan.set_caps(BALANCED, [2_000; 3]);
    rig.engine.check_cpu_cap();
    rig.pass(7, on_mains(Some(30_000)));
    let state = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    let text = state.last_calibration.unwrap().text;
    assert!(text.contains("taken away or replaced"), "{text}");
    assert!(!rig.load.running());
    assert_eq!(rig.plan.caps(BALANCED), Some([2_000; 3]), "their value stays");
    rig.finish();

    // A cap set by hand while it runs replaces the one it set.
    let rig = BudgetRig::new("budget-end-by-hand");
    rig.pass(0, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    rig.pass(1, on_mains(Some(150_000)));
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.pass(5, on_mains(Some(150_000)));
    let state = rig.engine.budget_state();
    let text = state.last_calibration.unwrap().text;
    assert!(text.contains("taken away or replaced"), "{text}");
    assert!(!rig.load.running());
    // Theirs is left as it is.
    assert_eq!(rig.engine.cpu_cap_entry().map(|entry| entry.applied_mhz), Some(3_000));
    rig.engine.clear_cpu_cap(WHO).unwrap();
    rig.finish();
}

#[test]
fn a_load_or_a_cap_that_cannot_be_started_or_set_ends_it() {
    let rig = BudgetRig::new("budget-end-load");
    rig.load.refuse(Some("no threads"));
    rig.pass(0, on_mains(Some(150_000)));
    let error = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::NotAvailable(_)));
    assert!(error.to_string().contains("no threads"), "{error}");
    assert_eq!(rig.engine.budget_state().calibration, None);
    // The cap it set first is taken away again.
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    // The reserve starts its load only after the idle phase.
    rig.pass(1, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    for second in 2..=46 {
        rig.pass(second, on_battery(Some(-40_000), Some(16_000), 80));
    }
    let text = ended(&rig);
    assert!(text.contains("load could not be started: no threads"), "{text}");
    rig.finish();

    // The floor refused: nothing starts.
    let rig = BudgetRig::new("budget-end-cap-refused");
    rig.plan.script_writes(vec![FakePlanWrite::Refused("access denied".into())]);
    rig.pass(0, on_mains(Some(150_000)));
    let error = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::NotAvailable(_)));
    let text = error.to_string();
    assert!(text.contains("could not be set to its floor") && text.contains("access denied"), "{text}");
    assert_eq!(rig.load.starts(), 0);
    assert_eq!(rig.engine.budget_state().calibration, None);
    rig.finish();

    // A raise refused: the run ends, the load stopped and the cap cleared.
    let rig = BudgetRig::new("budget-end-raise-refused");
    let refused = FakePlanWrite::Refused("access denied".into());
    rig.plan.script_writes(vec![FakePlanWrite::Taken, refused]);
    rig.pass(0, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    for second in 1..=8 {
        rig.pass(second, on_mains(Some(26_000)));
    }
    let text = ended(&rig);
    assert!(text.contains("could not be set") && text.contains("access denied"), "{text}");
    rig.finish();
}

#[test]
fn one_calibration_at_a_time_and_no_reserve_entered_meanwhile() {
    let rig = loaded("budget-one-at-a-time");
    let error = rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::Underway(_)));
    assert!(error.to_string().contains("under way and ends in 44 s"), "{error}");
    let error = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap_err();
    assert!(matches!(error, BudgetError::Underway(_)));
    let error = rig.engine.set_system_reserve(Some(30_000), WHO).unwrap_err();
    assert!(matches!(error, BudgetError::Underway(_)));
    assert_eq!(rig.load.starts(), 1);
    // Ended, a new one may start.
    rig.engine.cancel_calibration(WHO);
    rig.pass(47, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    assert_eq!(rig.load.starts(), 2);
    rig.engine.cancel_calibration(WHO);
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.engine.budget_state().calibration, None);
    rig.finish();
}

#[test]
fn the_cap_the_calibration_set_is_the_engines_cap_like_any_other() {
    // A new engine over the same folder in another process would put it
    // back at start; in this process it takes it over, as built.
    let rig = capped("budget-cap-like-any");
    let state = rig.engine.cpu_cap_state();
    assert_eq!(state.applied_mhz, Some(CPU_CAP_FLOOR_MHZ));
    assert_eq!(state.before_mhz, Some([0; 3]));
    let at = START_MS / 1_000;
    assert!(state.applied_at_unix_s.is_some_and(|applied| applied >= at - 1));
    rig.engine.cancel_calibration(WHO);
    rig.finish();
}

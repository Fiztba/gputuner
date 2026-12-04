//! Switching the budget on and off, what is missing before it, and the
//! total draw limit, through the engine, with fakes throughout: a power
//! plan in memory, samples the test chooses, a clock the test moves. No
//! real power plan is read or written.

use std::fs;
use std::sync::atomic::AtomicU64;

use gt_core::budget::CalibrationStep;

use super::tests_budget::{budget_engine, on_battery, on_mains, refused, BudgetRig, START_MS, WHO};
use super::*;
use crate::testing::{FakeLoad, FakePowerPlan};

/// A rig with an adapter rating of 330 W, a reserve of 31 W entered and one
/// pass on mains read: everything there to switch on.
fn ready(name: &str) -> BudgetRig {
    let rig = BudgetRig::new(name);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.pass(0, on_mains(Some(20_000)));
    rig
}

#[test]
fn switching_on_is_refused_for_each_thing_missing_and_changes_nothing() {
    let rig = BudgetRig::new("budget-on-refusals");
    let on = || rig.engine.set_budget_enabled(true, WHO);
    let text = refused(on(), "not_available");
    assert_eq!(text, "No adapter rating. No system reserve. The battery has not been read yet.");
    assert_eq!(rig.engine.budget_state().missing.len(), 3);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    // A sample that finds no battery.
    rig.pass(0, SystemSample { battery_present: Some(false), ..on_mains(Some(20_000)) });
    assert_eq!(refused(on(), "not_available"), "No battery found.");
    rig.pass(1, on_mains(Some(20_000)));
    // A limit that leaves nothing once the reserve has grown past it.
    rig.engine.set_total_draw_limit(Some(40_000), WHO).unwrap();
    rig.engine.set_system_reserve(Some(45_000), WHO).unwrap();
    let text = refused(on(), "not_available");
    assert_eq!(text, "The limit of 40.0 W leaves nothing beside the reserve of 45.0 W.");
    rig.engine.set_total_draw_limit(None, WHO).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    // A calibration under way.
    rig.pass(2, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    assert_eq!(refused(on(), "underway"), "A calibration is under way. Wait for it to end.");
    rig.engine.cancel_calibration(WHO);
    // Nothing of it was stored, and the budget is still off.
    assert!(!rig.file().enabled);
    assert!(!rig.engine.budget_enabled());
    let state = rig.engine.budget_state();
    assert!(!state.enabled && state.missing.is_empty(), "{:?}", state.missing);
    // With everything there it goes on, and writes nothing to the plan.
    let change = on().unwrap();
    assert!(change.state.enabled && rig.file().enabled);
    assert_eq!(change.lines, [format!("budget: switched on by {WHO}: the drain guard watches")]);
    assert!(rig.plan.writes().is_empty() && rig.plan.class_writes().is_empty());
    // Asked again: nothing changes, and the line says so.
    let again = on().unwrap();
    assert_eq!(again.lines, [format!("budget: {WHO} asked for it on; it is on already")]);
    // Off.
    let off = rig.engine.set_budget_enabled(false, WHO).unwrap();
    assert!(!off.state.enabled && !rig.file().enabled);
    assert_eq!(off.lines, [format!("budget: switched off by {WHO}")]);
    rig.finish();
}

#[test]
fn the_total_draw_limit_is_judged_and_null_goes_back_to_the_rating() {
    let rig = BudgetRig::new("budget-limit");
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
    // Stored.
    let change = rig.engine.set_total_draw_limit(Some(300_000), WHO).unwrap();
    assert_eq!((change.state.total_draw_limit_mw, change.state.limit_in_use_mw), (Some(300_000), Some(300_000)));
    assert_eq!(change.lines, [format!("budget: the total draw limit is 300.0 W, set by {WHO} (it was the rating)")]);
    assert_eq!(rig.file().total_draw_limit_mw, Some(300_000));
    // `None`: the adapter's rating again.
    let change = rig.engine.set_total_draw_limit(None, WHO).unwrap();
    assert_eq!((change.state.total_draw_limit_mw, change.state.limit_in_use_mw), (None, Some(330_000)));
    assert_eq!(change.lines, [format!("budget: the total draw limit is the rating again, for {WHO} (it was 300.0 W)")]);
    assert_eq!(rig.file().total_draw_limit_mw, None);
    // Every change was published.
    let told = rig.told();
    assert!(told.iter().any(|state| state.total_draw_limit_mw == Some(300_000)));
    assert_eq!(told.last(), Some(&rig.engine.budget_state()));
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

#[test]
fn while_the_budget_is_on_a_cap_by_hand_and_the_reserve_are_allowed() {
    let rig = ready("budget-on-no-owner");
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    // The budget owns no cap: one by hand is set and cleared.
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.engine.clear_cpu_cap(WHO).unwrap();
    // The reserve runs on battery: allowed.
    rig.pass(1, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    rig.engine.cancel_calibration(WHO);
    rig.finish();
}

#[test]
fn a_new_engine_reads_the_budget_back_on_and_writes_nothing_at_its_start() {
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
    let mut again = budget_engine(&dir, &plan, &load, &clock);
    assert!(again.budget_enabled());
    let state = again.budget_state();
    assert!(state.enabled);
    assert_eq!(state.total_draw_limit_mw, Some(300_000));
    again.cpu_cap_at_start();
    let writes = plan.writes().len();
    assert_eq!(again.budget_at_start(), ["budget: on; the drain guard watches."]);
    assert_eq!(plan.writes().len(), writes, "the budget writes nothing at a start");
    again.shutdown();
    drop(again);
    let _ = fs::remove_dir_all(&dir);
}

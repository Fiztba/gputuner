//! The clamp through the engine, pass by pass, with fakes throughout: a
//! power plan in memory, samples the test chooses, a clock the test moves.
//! Here: the moves in the cap's journal with the budget's account, the log's
//! lines and the events, switching off, somebody else replacing the value,
//! battery, a reading that stops, and the floor's draw stored. No real power
//! plan is read or written.

use gt_core::budget::ClampStatus;
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;
use gt_core::TelemetrySample;

use super::tests_budget::{on_battery, on_mains, BudgetRig, WHO};
use super::tests_budget_switch::ready;
use super::*;
use crate::budget::BUDGET_ACCOUNT;
use crate::testing::BALANCED;

/// Hands the engine one GPU's sample: its draw and its limit in force.
fn gpu(rig: &BudgetRig, draw: Option<u32>, limit: Option<u32>) {
    let sample = TelemetrySample { power_mw: draw, power_limit_mw: limit, ..TelemetrySample::empty(0) };
    let event = SampleEvent::Gpu { gpu: gt_core::GpuId::new("g0"), sample };
    assert!(rig.engine.calibration_sample(&event).is_empty());
}

/// One pass at `second`: the GPU drawing `gpu_mw` under a limit of 175 W,
/// the package `cpu`, on mains.
fn pass(rig: &BudgetRig, second: u64, cpu: u32, gpu_mw: u32) -> Vec<String> {
    gpu(rig, Some(gpu_mw), Some(175_000));
    rig.pass(second, on_mains(Some(cpu)))
}

/// A rig with the budget switched on, its events read.
fn on(name: &str) -> BudgetRig {
    let rig = ready(name);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    rig.told();
    rig
}

#[test]
fn the_moves_go_through_the_caps_journal_with_the_budgets_account_and_are_logged() {
    let rig = on("budget-clamp-moves");
    let mut lines = Vec::new();
    for second in 0..2 {
        lines.extend(pass(&rig, second, 152_000, 172_000));
    }
    assert!(rig.plan.writes().is_empty(), "over for less than three seconds");
    lines.extend(pass(&rig, 2, 152_000, 172_000));
    // The first move: down from no cap to twice the nominal frequency.
    let entry = rig.engine.cpu_cap_entry().expect("the cap's journal entry");
    assert_eq!((entry.applied_mhz, entry.who.as_str()), (4_400, BUDGET_ACCOUNT));
    assert_eq!(rig.plan.caps(BALANCED), Some([4_400; 3]));
    let said = |part: &str| lines.iter().filter(|line| line.contains(part)).count();
    assert_eq!(said("budget: the draw is over the allowance of 299.0 W by 25.0 W"), 1, "{lines:?}");
    assert_eq!(said("CPU package 152.0 W, GPUs 172.0 W"), 1, "{lines:?}");
    assert_eq!(said("cap: 4400 MHz written to every class"), 1, "{lines:?}");
    assert_eq!(said("for the adapter budget"), 1, "{lines:?}");
    assert_eq!(said("budget: the clamp is now holding the CPU down with a cap of 4400 MHz"), 1);
    let state = rig.engine.budget_state();
    assert_eq!((state.clamp.status, state.clamp.cap_mhz), (ClampStatus::Holding, Some(4_400)));
    assert_eq!((state.clamp.cpu_mw, state.clamp.gpus_mw), (Some(152_000), Some(172_000)));
    assert_eq!(state.clamp.fitting_sustained_mw, Some(299_000 - 175_000));
    // The change was published, with the clamp in it.
    assert_eq!(rig.told().last().map(|told| told.clamp.cap_mhz), Some(Some(4_400)));
    // The cap does nothing above 3900 MHz: the search comes down again.
    let mut second = 3;
    while rig.engine.cpu_cap_entry().map(|entry| entry.applied_mhz) == Some(4_400) && second < 20 {
        lines.extend(pass(&rig, second, 152_000, 172_000));
        second += 1;
    }
    assert_eq!(rig.plan.caps(BALANCED), Some([3_400; 3]));
    // The journal keeps what was there before the first move: no cap.
    assert_eq!(rig.engine.cpu_cap_entry().unwrap().before_mhz, [0; 3]);
    // Switched off: the budget's cap is taken away, and the log says so.
    let change = rig.engine.set_budget_enabled(false, WHO).unwrap();
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(change.lines[0].contains("switched off by"), "{:?}", change.lines);
    assert!(change.lines.iter().any(|line| line.contains("was put back")), "{:?}", change.lines);
    assert_eq!(change.state.clamp, gt_core::budget::ClampState::off());
    assert!(!rig.file().enabled);
    // Passes with the budget off do nothing.
    for second in 30..40 {
        assert!(pass(&rig, second, 152_000, 172_000).is_empty());
    }
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    rig.finish();
}

#[test]
fn a_value_somebody_else_replaced_starts_the_clamp_again_and_a_second_time_it_lets_go() {
    let rig = on("budget-clamp-replaced");
    for second in 0..3 {
        pass(&rig, second, 152_000, 172_000);
    }
    assert_eq!(rig.plan.caps(BALANCED), Some([4_400; 3]));
    // Somebody else writes 2500 MHz; the cap's watch drops the budget's.
    rig.plan.set_caps(BALANCED, [2_500; 3]);
    let watched = rig.engine.check_cpu_cap();
    assert!(watched.iter().any(|line| line.contains("dropped")), "{watched:?}");
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    // The next pass sees it gone and starts again from no cap; its first
    // move stays at the cap the plan holds now, theirs, which only lowers.
    let mut lines = Vec::new();
    for second in 3..7 {
        lines.extend(pass(&rig, second, 152_000, 172_000));
    }
    assert!(lines.iter().any(|line| line.contains("somebody else") && line.contains("starts again")));
    assert!(lines.iter().any(|line| line.contains("already holds a cap of 2500 MHz")), "{lines:?}");
    let entry = rig.engine.cpu_cap_entry().expect("a new entry");
    assert_eq!((entry.applied_mhz, entry.before_mhz), (2_500, [2_500; 3]));
    // A second time within ten minutes: it lets go and does not fight.
    rig.plan.set_caps(BALANCED, [3_000; 3]);
    rig.engine.check_cpu_cap();
    let writes = rig.plan.writes().len();
    let mut lines = Vec::new();
    for second in 7..120 {
        lines.extend(pass(&rig, second, 152_000, 172_000));
    }
    assert_eq!(rig.plan.writes().len(), writes, "nothing written over theirs: {lines:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.clamp.status, ClampStatus::LetGo);
    assert!(state.clamp.reason.unwrap().contains("rather than fight"));
    // Switched off and on again, it steers again.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::Idle);
    rig.finish();
}

#[test]
fn on_battery_the_cap_stays_and_a_missing_package_draw_lets_go() {
    let rig = on("budget-clamp-battery");
    for second in 0..3 {
        pass(&rig, second, 152_000, 172_000);
    }
    assert_eq!(rig.plan.caps(BALANCED), Some([4_400; 3]));
    let writes = rig.plan.writes().len();
    let mut lines = Vec::new();
    for second in 3..30 {
        gpu(&rig, Some(172_000), Some(175_000));
        lines.extend(rig.pass(second, on_battery(Some(-60_000), Some(152_000), 80)));
    }
    assert_eq!(rig.plan.writes().len(), writes);
    assert_eq!(rig.engine.cpu_cap_entry().map(|entry| entry.applied_mhz), Some(4_400));
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::OnBattery);
    assert!(lines.iter().any(|line| line.contains("now on battery")), "{lines:?}");
    // Mains again, but the package's draw cannot be read: after ten
    // seconds the cap is taken away.
    let mut lines = Vec::new();
    for second in 30..41 {
        gpu(&rig, Some(172_000), Some(175_000));
        lines.extend(rig.pass(second, on_mains(None)));
    }
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.clamp.status, ClampStatus::LetGo);
    assert!(state.clamp.reason.unwrap().contains("CPU package's draw"));
    assert!(lines.iter().any(|line| line.contains("budget: the clamp lets go")), "{lines:?}");
    // Back: idle with no cap.
    pass(&rig, 41, 100_000, 150_000);
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::Idle);
    rig.finish();
}

#[test]
fn no_pass_at_all_for_ten_seconds_lets_go_on_the_tick() {
    let rig = on("budget-clamp-tick");
    for second in 0..3 {
        pass(&rig, second, 152_000, 172_000);
    }
    rig.at(11);
    assert!(rig.engine.calibration_tick().is_empty());
    rig.at(12);
    let lines = rig.engine.calibration_tick();
    assert!(lines.iter().any(|line| line.contains("no reading has come")), "{lines:?}");
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::LetGo);
    rig.finish();
}

#[test]
fn at_the_floor_the_highest_draw_seen_is_stored_and_read_back() {
    let rig = on("budget-clamp-floor");
    // The GPU nearly fills the allowance; the package draws 30 W at the
    // floor and 30 W per 1000 MHz above it.
    let draw = |rig: &BudgetRig| match rig.engine.cpu_cap_entry().map(|entry| entry.applied_mhz) {
        Some(cap) => 30_000 + (cap - CPU_CAP_FLOOR_MHZ) * 30,
        None => 150_000,
    };
    let mut lines = Vec::new();
    for second in 0..200 {
        let cpu = draw(&rig);
        lines.extend(pass(&rig, second, cpu, 285_000));
    }
    assert_eq!(rig.plan.caps(BALANCED), Some([CPU_CAP_FLOOR_MHZ; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.clamp.status, ClampStatus::AtFloor);
    assert_eq!(state.clamp.over_by_mw, Some(30_000 + 285_000 - 299_000));
    assert_eq!(state.floor_draw_seen_mw, Some(30_000));
    assert_eq!(rig.file().floor_draw_seen_mw, Some(30_000));
    assert!(lines.iter().any(|line| line.contains("is now at the floor") && line.contains("16.0 W")));
    // A busier load: the higher figure is stored once it is a watt above
    // the stored one; memory has every rise.
    for second in 200..210 {
        pass(&rig, second, 32_400, 285_000);
    }
    assert_eq!(rig.engine.budget_state().floor_draw_seen_mw, Some(32_400));
    let stored = rig.file().floor_draw_seen_mw.unwrap();
    assert!((31_000..32_400).contains(&stored), "{stored}");
    // Switching off stores what memory has.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    assert_eq!(rig.file().floor_draw_seen_mw, Some(32_400));
    rig.finish();
}

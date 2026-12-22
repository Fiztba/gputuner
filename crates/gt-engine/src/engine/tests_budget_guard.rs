//! The drain guard through the engine, pass by pass, with fakes throughout:
//! a power plan in memory with the development laptop's two groups of
//! cores (class 1 up to 5400 MHz, class 0 up to 4000 MHz), one GPU whose
//! highest limit is 175 W, samples the test chooses (with the battery's
//! voltage, Windows' flag and each class's speed) and a clock the test
//! moves. An adapter of 330 W and a reserve of 31 W. Here: with the budget
//! off nothing is read or written; on, nothing is written without a sign;
//! the hold steps down, stays and rises back; a reading on battery, a gap,
//! a sleep and switching off end it at once; a proof with every group at
//! its floor sets a raised limit aside; a wall clock set back or forward an
//! hour changes no length. No real power plan is read or written.

use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::cpu_cap::CoreGroupKind;
use gt_core::guard::{ClassHold, DrainSign, GuardStatus};

use super::tests_budget::{budget_engine_over, on_battery, wall_ms, BudgetRig, HOUR_MS, START_MS, WHO};
use super::*;
use crate::budget::BudgetFile;
use crate::testing::{laptop_groups, FakeBusy, FakeControls, FakeLoad, FakePowerPlan};

/// The battery's voltage at rest.
const REST: u32 = 16_185;
/// The package's draw beside the GPU's 170 W: 280 W for the pair, 311 W
/// with the reserve, near the limit of 330 W.
const CPU: u32 = 110_000;
const GPU: u32 = 170_000;
/// Each class's speed: class 0 at 3412 MHz, class 1 at 4387 MHz.
const SPEEDS: [Option<u32>; 3] = [Some(3_412), Some(4_387), None];
/// Both classes just above the floor: a hold begins at it.
const SLOW: [Option<u32>; 3] = [Some(1_100), Some(1_150), None];

/// A sample on mains with a battery at `percent`, at `voltage`, discharging
/// by Windows' flag when `discharging`, the package drawing `cpu`, each
/// class at `speeds`.
fn battery_at(cpu: u32, voltage: u32, discharging: bool, percent: u32, speeds: [Option<u32>; 3]) -> SystemSample {
    SystemSample {
        on_ac: Some(true),
        battery_present: Some(true),
        discharging: Some(discharging),
        battery_percent: Some(percent),
        battery_rate_mw: Some(0),
        cpu_package_power_mw: Some(cpu),
        battery_voltage_mv: Some(voltage),
        cpu_class_mhz: Some(speeds),
        ..SystemSample::empty(0)
    }
}

fn battery(cpu: u32, voltage: u32, discharging: bool, percent: u32) -> SystemSample {
    battery_at(cpu, voltage, discharging, percent, SPEEDS)
}

/// One pass at `second`: `g0` drawing `gpu`, the rest as [`battery`] says.
fn pass(rig: &BudgetRig, second: u64, cpu: u32, gpu: u32, voltage: u32, discharging: bool) -> Vec<String> {
    rig.gpu_at(Some(gpu));
    rig.pass(second, battery(cpu, voltage, discharging, 100))
}

/// Gives the rig's plan the laptop's groups and their tops.
fn laptop_plan(plan: &FakePowerPlan) {
    plan.set_groups(laptop_groups());
    plan.set_top(1, Some(5_400));
    plan.set_top(0, Some(4_000));
}

/// A rig with the rating and the reserve over `g0` and the laptop's groups,
/// the budget off, one pass read at second 0 (the battery is known); the
/// events so far read.
fn stored(name: &str) -> BudgetRig {
    let rig = BudgetRig::seeded(name, &BudgetFile::default(), true);
    laptop_plan(&rig.plan);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    pass(&rig, 0, CPU, GPU, REST, false);
    rig.told();
    rig
}

/// As [`stored`], switched on at second 0, its guard settled by a minute
/// at rest (seconds 1 to 61); its events read.
fn settled(name: &str) -> BudgetRig {
    let rig = stored(name);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    let first = pass(&rig, 1, CPU, GPU, REST, false);
    assert!(first.iter().any(|line| line == "budget: on mains: the drain guard settles for 60 s."), "{first:?}");
    for second in 2..=61 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Watching);
    rig.told();
    rig
}

/// Three passes discharging by the flag from `second`: the proof, on the
/// third. Returns the lines.
fn flagged(rig: &BudgetRig, second: u64) -> Vec<String> {
    (second..second + 3).flat_map(|s| pass(rig, s, CPU, GPU, REST, true)).collect()
}

/// The last value written to `class` in any plan; `None` without a write.
fn last_written(plan: &FakePowerPlan, class: usize) -> Option<u32> {
    plan.class_writes().iter().rev().find(|(_, written, _)| *written == class).map(|(_, _, mhz)| *mhz)
}

/// A hold on the rig's processor: class 1 its performance cores, class 0
/// its efficiency cores.
fn held(class: usize, mhz: u32) -> ClassHold {
    let kind = if class == 1 { CoreGroupKind::Performance } else { CoreGroupKind::Efficiency };
    ClassHold { class, mhz, kind: Some(kind) }
}

#[test]
fn the_guards_first_minute_on_mains_reads_as_settling_with_its_end() {
    let rig = stored("budget-guard-settling");
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    // Before its first reading nothing is known of a settling.
    assert_eq!(rig.engine.budget_state().guard.settling_until_unix_s, None);
    // The first reading on mains, at second 1, begins it: a minute.
    let start_s = START_MS / 1_000;
    pass(&rig, 1, CPU, GPU, REST, false);
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::Settling, Some(start_s + 61)));
    assert!(rig.told().iter().any(|state| state.guard.settling_until_unix_s == Some(start_s + 61)));
    for second in 2..=60 {
        pass(&rig, second, CPU, GPU, REST, false);
        assert_eq!(rig.engine.budget_state().guard.settling_until_unix_s, Some(start_s + 61), "{second}");
    }
    // From second 61 it judges, and the clients are told.
    rig.told();
    pass(&rig, 61, CPU, GPU, REST, false);
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::Watching, None));
    assert_eq!(rig.told().last().map(|state| state.guard.status), Some(GuardStatus::Watching));
    // On battery it cannot watch, and nothing settles.
    rig.pass(62, on_battery(Some(-20_000), Some(CPU), 90));
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::CannotWatch, None));
    assert_eq!(guard.reason.as_deref(), Some("The machine runs on battery."));
    // Back on mains: settling again, a minute from then.
    pass(&rig, 63, CPU, GPU, REST, false);
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::Settling, Some(start_s + 123)));
    rig.finish();
}

#[test]
fn with_the_budget_off_nothing_is_read_or_written_whatever_the_battery_shows() {
    let rig = stored("budget-guard-off");
    let reads = rig.plan.reads();
    let mut lines = Vec::new();
    // A minute at rest, a sag, the flag for a long while, on battery.
    for second in 1..=61 {
        lines.extend(pass(&rig, second, CPU, GPU, REST, false));
    }
    for second in 62..72 {
        lines.extend(pass(&rig, second, CPU, GPU, REST - 207, false));
    }
    for second in 72..150 {
        lines.extend(pass(&rig, second, CPU, GPU, REST, true));
    }
    lines.extend(rig.pass(150, on_battery(Some(-40_000), Some(CPU), 90)));
    assert!(lines.is_empty(), "{lines:#?}");
    assert!(rig.plan.writes().is_empty());
    assert_eq!(rig.plan.reads(), reads, "the plan is not read");
    assert!(rig.engine.calibration_tick().is_empty());
    assert!(rig.told().is_empty(), "nothing is published per pass with the budget off");
    let state = rig.engine.budget_state();
    assert_eq!(state.guard.status, GuardStatus::Off);
    assert_eq!(state.guard.last_drain, None);
    // The measured total is shown with the budget off, from the passes.
    let measured = state.measured.expect("a measured total");
    assert_eq!((measured.cpu_mw, measured.reserve_mw, measured.limit_mw), (Some(CPU), 31_000, 330_000));
    assert_eq!(rig.file().last_drain, None);
    rig.finish();
}

#[test]
fn switched_on_without_a_sign_nothing_is_written() {
    let rig = settled("budget-guard-quiet");
    let reads = rig.plan.reads();
    for second in 62..300 {
        let lines = pass(&rig, second, CPU, GPU, REST - 40, false);
        assert!(lines.is_empty(), "{second}: {lines:#?}");
    }
    assert!(rig.plan.writes().is_empty());
    assert_eq!(rig.plan.reads(), reads, "the groups are read only when a sign begins");
    assert_eq!(rig.engine.budget_state().guard.hold, None);
    rig.finish();
}

#[test]
fn a_flag_proof_steps_every_group_down_and_the_hold_stays_then_rises_back() {
    let rig = settled("budget-guard-hold");
    let lines = flagged(&rig, 62);
    let sign = "budget: drain sign: the battery discharging on mains. The guard steps the CPU down: performance cores \
                at 4100 MHz, efficiency cores at 3200 MHz.";
    assert!(lines.iter().any(|line| line == sign), "{lines:#?}");
    assert_eq!((last_written(&rig.plan, 1), last_written(&rig.plan, 0)), (Some(4_100), Some(3_200)));
    let state = rig.engine.budget_state();
    assert_eq!(state.guard.status, GuardStatus::SteppingDown);
    assert_eq!(state.guard.hold.as_ref().map(|hold| hold.classes.clone()), Some(vec![held(1, 4_100), held(0, 3_200)]));
    // The newest drain is in the state and the file at once: 280 W and the
    // reserve.
    let drain = rig.file().last_drain.expect("the newest drain");
    assert_eq!((drain.sign, drain.total_mw, drain.at_unix_s), (DrainSign::Discharging, Some(311_000), START_MS / 1_000 + 64));
    assert_eq!(state.guard.last_drain.as_ref(), Some(&drain));
    assert!(rig.told().iter().any(|told| told.guard.status == GuardStatus::SteppingDown));
    // Shown again: a step down.
    pass(&rig, 65, CPU, GPU, REST, true);
    assert_eq!((last_written(&rig.plan, 1), last_written(&rig.plan, 0)), (Some(3_900), Some(3_000)));
    // Clear in five readings: the sign has ended at 70, and the hold stays
    // 60 s.
    for second in 66..=70 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    let guard = rig.engine.budget_state().guard;
    assert_eq!(guard.status, GuardStatus::Holding);
    let hold = guard.hold.expect("a hold");
    assert_eq!((hold.stay_s, hold.rises_at_unix_s), (60, Some(START_MS / 1_000 + 130)));
    let writes = rig.plan.class_writes().len();
    for second in 71..130 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    assert_eq!(rig.plan.class_writes().len(), writes, "nothing written while it stays");
    // At 130 it rises, 100 MHz every 5 s.
    pass(&rig, 130, CPU, GPU, REST, false);
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Rising);
    assert_eq!((last_written(&rig.plan, 1), last_written(&rig.plan, 0)), (Some(4_000), Some(3_100)));
    // Class 0 reaches its top at 175, class 1 at 200: the hold ends, and
    // the plan holds no limit again.
    let mut ended = Vec::new();
    for second in 131..=200 {
        ended.extend(pass(&rig, second, CPU, GPU, REST, false));
    }
    assert!(ended.iter().any(|line| line == "budget: the hold has risen back to the user's limits and ends."), "{ended:#?}");
    assert_eq!((last_written(&rig.plan, 1), last_written(&rig.plan, 0)), (Some(0), Some(0)));
    let state = rig.engine.budget_state();
    assert_eq!((state.guard.status, state.guard.hold.clone()), (GuardStatus::Watching, None));
    // How low it went is kept with the drain.
    let drain = rig.file().last_drain.expect("the newest drain");
    assert_eq!(drain.lowest, [held(1, 3_900), held(0, 3_000)]);
    rig.finish();
}

#[test]
fn a_sag_begins_a_hold_too_and_is_the_newest_drain() {
    let rig = settled("budget-guard-sag");
    let mut lines = Vec::new();
    for second in 62..67 {
        lines.extend(pass(&rig, second, CPU, GPU, REST - 207, false));
    }
    let said = "budget: sag: the battery fell 0.207 V under 16.185 V for 5 s at 280.0 W (reserve 31.0 W, limit 330.0 W).";
    assert!(lines.iter().any(|line| line == said), "{lines:#?}");
    assert!(lines.iter().any(|line| line.starts_with("budget: drain sign: a sag. The guard steps the CPU down")), "{lines:#?}");
    let state = rig.engine.budget_state();
    assert_eq!(state.guard.status, GuardStatus::SteppingDown);
    let sag = state.guard.last_sag.expect("the sag");
    assert_eq!((sag.fall_mv, sag.draw_mw, sag.ended_at_unix_s), (207, 280_000, None));
    assert_eq!(rig.file().last_drain.map(|drain| drain.sign), Some(DrainSign::Sag));
    rig.finish();
}

#[test]
fn a_hold_whose_write_is_refused_ends_and_the_drain_is_still_kept() {
    let rig = settled("budget-guard-write-refused");
    rig.plan.script_writes(vec![crate::testing::FakePlanWrite::Refused("access is denied".into())]);
    let lines = flagged(&rig, 62);
    assert!(
        lines.iter().any(|line| line.starts_with("budget: the guard's hold could not be written: ")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|line| line == "budget: the guard's hold ends: its write failed."), "{lines:#?}");
    let state = rig.engine.budget_state();
    assert!(state.guard.hold.is_none(), "{:?}", state.guard);
    assert_eq!(rig.file().last_drain.map(|drain| drain.sign), Some(DrainSign::Discharging));
    rig.finish();
}

#[test]
fn a_class_somebody_else_changed_is_let_go_and_not_written_over() {
    let rig = settled("budget-guard-somebody-else");
    flagged(&rig, 62);
    let (plan, _, _) = rig.plan.class_writes().last().cloned().expect("the hold was written");
    let mut caps = rig.plan.caps(&plan).expect("the plan's caps");
    caps[1] = 2_600;
    rig.plan.set_caps(&plan, caps);
    rig.engine.check_cpu_cap();
    let writes = rig.plan.writes_of(1);
    let lines = pass(&rig, 65, CPU, GPU, REST, false);
    assert!(
        lines.iter().any(|line| line.starts_with("budget: the plan was changed by somebody else; the guard let go of class ")),
        "{lines:#?}"
    );
    assert_eq!(rig.plan.writes_of(1), writes, "nothing written over their value");
    assert_eq!(rig.plan.caps(&plan).map(|caps| caps[1]), Some(2_600));
    rig.finish();
}

#[test]
fn a_reading_on_battery_a_gap_and_switching_off_end_the_hold_at_once() {
    let rig = settled("budget-guard-end-battery");
    flagged(&rig, 62);
    let lines = rig.pass(65, on_battery(Some(-40_000), Some(CPU), 90));
    assert!(lines.iter().any(|line| line == "budget: the guard's hold ends: the machine runs on battery."), "{lines:#?}");
    assert_eq!((last_written(&rig.plan, 1), last_written(&rig.plan, 0)), (Some(0), Some(0)));
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::CannotWatch);
    rig.finish();

    // No reading for longer than the gap: the look ends it.
    let rig = settled("budget-guard-end-gap");
    flagged(&rig, 62);
    rig.at(84);
    assert!(rig.engine.calibration_tick().is_empty(), "20 s is no gap yet");
    rig.at(85);
    let lines = rig.engine.calibration_tick();
    assert!(lines.iter().any(|line| line == "budget: the guard's hold ends: no reading came."), "{lines:#?}");
    assert_eq!(last_written(&rig.plan, 1), Some(0));
    rig.finish();

    let rig = settled("budget-guard-end-off");
    flagged(&rig, 62);
    rig.at(65);
    let change = rig.engine.set_budget_enabled(false, WHO).unwrap();
    assert!(change.lines.iter().any(|line| line == "budget: the guard's hold ends: the budget was switched off."), "{:?}", change.lines);
    assert_eq!(last_written(&rig.plan, 1), Some(0));
    assert_eq!(change.state.guard.status, GuardStatus::Off);
    rig.finish();
}

#[test]
fn a_sleep_ends_the_hold_and_the_charge_after_it_proves_nothing() {
    let rig = settled("budget-guard-sleep");
    let at_80 = |second: u64, voltage: u32| {
        rig.gpu_at(Some(GPU));
        rig.pass(second, battery(CPU, voltage, false, 80))
    };
    for second in 62..67 {
        at_80(second, REST - 207);
    }
    for second in 67..72 {
        at_80(second, REST);
    }
    assert!(rig.engine.budget_state().guard.last_sag.is_some_and(|sag| sag.ended_at_unix_s.is_some()));
    for second in 72..80 {
        at_80(second, REST);
    }
    assert!(rig.engine.budget_state().guard.hold.is_some(), "the hold stays");
    // Three hours later, woken at 70 % on mains.
    let woke = 80 + 3 * 3_600;
    rig.gpu_at(Some(GPU));
    let lines = rig.pass(woke, battery(CPU, REST - 120, false, 70));
    assert!(!lines.iter().any(|line| line.contains("charge fell")), "{lines:#?}");
    let gap = "budget: no readings for 3 h 1 s (more than 20 s): the drain guard starts over.";
    assert_eq!(lines.iter().filter(|line| *line == gap).count(), 1, "{lines:#?}");
    assert!(lines.iter().any(|line| line == "budget: the guard's hold ends: a gap in the readings."), "{lines:#?}");
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::Settling, Some(START_MS / 1_000 + woke + 60)));
    let mut after = Vec::new();
    for second in woke + 1..woke + 200 {
        rig.gpu_at(Some(GPU));
        after.extend(rig.pass(second, battery(CPU, REST - 120, false, 70)));
    }
    assert!(!after.iter().any(|line| line.contains("charge fell") || line.contains("drain sign")), "{after:#?}");
    rig.finish();
}

#[test]
fn without_groups_the_drain_is_said_and_kept_and_nothing_is_written() {
    let rig = settled("budget-guard-no-groups");
    rig.plan.fail_groups("the processor's groups cannot be read here");
    let lines = flagged(&rig, 62);
    let sign = lines.iter().find(|line| line.starts_with("budget: drain sign: the battery discharging on mains.")).expect("said");
    assert!(sign.contains("The CPU limits cannot be set") || sign.contains("No group of cores to hold"), "{sign}");
    assert!(rig.plan.writes().is_empty());
    assert_eq!(rig.engine.budget_state().guard.hold, None);
    assert!(rig.file().last_drain.is_some());
    rig.finish();
}

#[test]
fn on_battery_without_a_battery_and_without_its_signs_the_guard_says_why_it_cannot_watch() {
    let rig = settled("budget-guard-not-watching");
    let reason = |rig: &BudgetRig| {
        let guard = rig.engine.budget_state().guard;
        assert_eq!(guard.status, GuardStatus::CannotWatch);
        guard.reason.unwrap()
    };
    rig.gpu_at(Some(GPU));
    rig.pass(62, on_battery(Some(-40_000), Some(CPU), 90));
    assert_eq!(reason(&rig), "The machine runs on battery.");
    rig.gpu_at(Some(GPU));
    rig.pass(63, SystemSample { battery_present: Some(false), battery_voltage_mv: None, ..battery(CPU, REST, false, 90) });
    assert_eq!(reason(&rig), "No battery found.");
    rig.gpu_at(Some(GPU));
    rig.pass(64, SystemSample { discharging: None, battery_voltage_mv: None, ..battery(CPU, REST, false, 90) });
    assert_eq!(reason(&rig), "The battery reports neither its discharge nor its voltage.");
    assert!(rig.told().iter().any(|told| told.guard.status == GuardStatus::CannotWatch));
    rig.finish();
}

/// The machine of the safeguard's tests with a raised limit applied, and an
/// engine over it with the budget switched on and settled: the rig and the
/// machine.
fn raised_rig(name: &str) -> (BudgetRig, super::tests_ceiling_path::Machine, String) {
    use std::sync::Arc;

    use super::tests::test_trust;
    use super::tests_ceiling::id;
    use super::tests_ceiling_path::Machine;
    use super::tests_override_after::THURSDAY;
    use super::tests_raised_start::kept_and_marked;
    use crate::ApplyLevel::Override;

    // A ceiling of 200 W on trial on a factory maximum of 175 W, and the
    // profile "Raised" (190 W), kept and marked, applied by hand; the
    // service starts again in the same run of Windows.
    let mut machine = Machine::new(name);
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));
    let whole = machine.whole();
    machine.restart_with(THURSDAY, vec![whole]);
    assert_eq!(machine.limit.current(), Some(190_000));
    // An engine over the same data folder and the same GPU that has what
    // the budget needs (a power plan, a meter, a clock).
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    laptop_plan(&plan);
    let clock = Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let mut engine = budget_engine_over(&machine.dir, &plan, &load, &clock, &busy, vec![machine.whole()]);
    engine.use_settings_dir(machine.dir.clone(), test_trust());
    engine.set_boot_session_source(Arc::new(|| Some(THURSDAY)));
    assert!(engine.holds_raised_limit(&id()));
    let rig = BudgetRig::over(machine.dir.clone(), plan, load, clock, busy, engine);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    slow(&rig, 0, false);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 1..=61 {
        let lines = slow(&rig, second, false);
        assert!(!lines.iter().any(|line| line.starts_with("safeguard")), "{lines:?}");
    }
    (rig, machine, raised.id)
}

/// One pass at `second` with both classes just above the floor: 200 W for
/// the pair, 231 W with the reserve, near the limit of 330 W.
fn slow(rig: &BudgetRig, second: u64, discharging: bool) -> Vec<String> {
    rig.gpu_at(Some(GPU));
    rig.pass(second, battery_at(30_000, REST, discharging, 100, SLOW))
}

fn safeguard(lines: &[String]) -> Vec<String> {
    lines.iter().filter(|line| line.starts_with("safeguard")).cloned().collect()
}

/// Why the safeguard set the limit aside, as it says it.
const SEEN: &str =
    "the drain guard had proof that the battery helps on mains (the discharging flag) with every group of cores held at its floor";

#[test]
fn a_proof_with_every_group_at_its_floor_sets_a_raised_limit_aside() {
    use gt_core::{IncidentKind, ProfileState};

    use super::tests_ceiling::id;

    let (rig, machine, raised) = raised_rig("aside-battery");
    assert_eq!(machine.limit.current(), Some(190_000), "nothing is set aside without a proof");
    // The battery discharges on mains near the limit: proof, and the hold
    // begins at the floor in both groups.
    let lines: Vec<String> = (62..62 + 200).flat_map(|s| slow(&rig, s, true)).collect();
    assert_eq!(last_written(&rig.plan, 1), Some(1_000));
    assert_eq!(last_written(&rig.plan, 0), Some(1_000));
    let floor = lines.iter().filter(|line| *line == "budget: every group is at its floor; a raised GPU limit is set aside.");
    assert_eq!(floor.count(), 1, "once for the hold: {lines:#?}");
    let aside = safeguard(&lines);
    assert_eq!(aside.len(), 1, "set aside once: {lines:#?}");
    for part in [
        "safeguard for g0: the power limit of 190.0 W, above its factory maximum of 175.0 W, was set aside: ",
        SEEN,
        "what was applied was put back at once",
    ] {
        assert!(aside[0].contains(part), "{part:?} missing from {}", aside[0]);
    }
    // The limit is back within the factory range, nothing raised is applied,
    // the profile is suspect and without its mark, and the incident says why.
    let limit = machine.limit.current().expect("a limit");
    assert!(limit <= 175_000, "{limit}");
    assert!(!rig.engine.holds_raised_limit(&id()));
    let profile = rig.engine.profiles().into_iter().find(|profile| profile.id == raised).expect("stored");
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Suspect, false));
    assert!(profile.state_detail.expect("a reason").contains(SEEN));
    let incident = rig.engine.tuning_state(&id()).last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SetAside);
    assert!(incident.detail.contains(SEEN), "{}", incident.detail);
    let aside = rig.engine.budget_state().guard.battery_aside.expect("the setting aside");
    assert_eq!((aside.gpus, aside.put_back), (vec![id()], true));
    rig.finish();
}

#[test]
fn at_the_floor_with_no_raised_limit_nothing_is_put_back_and_nothing_is_said() {
    let rig = stored("budget-guard-floor-nothing-raised");
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 1..=61 {
        slow(&rig, second, false);
    }
    let lines: Vec<String> = (62..100).flat_map(|s| slow(&rig, s, true)).collect();
    assert_eq!(last_written(&rig.plan, 1), Some(1_000));
    assert!(lines.iter().any(|line| line == "budget: every group is at its floor; a raised GPU limit is set aside."), "{lines:#?}");
    assert!(safeguard(&lines).is_empty(), "nothing raised: the safeguard says nothing: {lines:#?}");
    rig.finish();
}

#[test]
fn a_put_back_for_the_battery_that_fails_is_tried_again_at_every_pass_and_logged_once_per_cause() {
    use gt_core::{GpuError, IncidentKind, ProfileState};

    use super::tests_ceiling::id;

    let (rig, machine, raised) = raised_rig("aside-battery-again");
    // The driver refuses the limit's writes from now on.
    let first = GpuError::other("the driver refused the limit");
    machine.limit.fail_next_writes(1_000, first.clone());
    // The proof: the first try sets the limit aside, and its put-back fails.
    let mut second = 62;
    let said = loop {
        assert!(second < 262, "no proof came");
        let lines = safeguard(&slow(&rig, second, true));
        second += 1;
        if !lines.is_empty() {
            break lines;
        }
    };
    let [said] = &said[..] else { panic!("{said:#?}") };
    assert!(said.contains("was set aside") && said.contains("could not be put back"), "{said}");
    assert!(said.contains("tried again at every pass of the sampler"), "{said}");
    assert_eq!(machine.limit.current(), Some(190_000), "still in place");
    assert!(rig.engine.holds_raised_limit(&id()));
    let profile = rig.engine.profiles().into_iter().find(|profile| profile.id == raised).unwrap();
    assert_eq!(profile.state, ProfileState::Suspect, "suspect at the first try already");
    // The budget's state says it, for the budget page and `budget`.
    let aside = rig.engine.budget_state().guard.battery_aside.expect("the setting aside");
    assert_eq!((aside.gpus.clone(), aside.put_back), (vec![id()], false));
    assert_eq!(aside.at_unix_s, START_MS / 1_000 + second - 1);
    assert!(rig.told().iter().any(|state| state.guard.battery_aside.as_ref() == Some(&aside)));

    // Tried at every pass, with or without a proof: the same cause is not
    // said again.
    let writes = machine.limit.writes().len();
    for _ in 0..10 {
        let lines = safeguard(&slow(&rig, second, false));
        second += 1;
        assert!(lines.is_empty(), "the same cause is said once: {lines:#?}");
    }
    assert!(machine.limit.writes().len() >= writes + 10, "a try at every pass");
    assert_eq!(machine.limit.current(), Some(190_000));

    // Another cause is said once.
    machine.limit.fail_next_writes(1_000, GpuError::other("the device is busy"));
    let mut other = Vec::new();
    for _ in 0..5 {
        other.extend(safeguard(&slow(&rig, second, false)));
        second += 1;
    }
    let [other] = &other[..] else { panic!("{other:#?}") };
    assert!(other.contains("could still not be put back") && other.contains("the device is busy"), "{other}");
    // Switched off, the budget passes no longer judge anything, and the
    // owed setting aside is tried all the same.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    let writes = machine.limit.writes().len();
    slow(&rig, second, false);
    second += 1;
    assert!(machine.limit.writes().len() > writes, "tried with the budget off");

    // The driver takes the write again: the next pass puts the limit back,
    // says so once, and nothing is owed after it.
    machine.limit.fail_next_writes(0, first);
    let done = safeguard(&slow(&rig, second, false));
    second += 1;
    let [done] = &done[..] else { panic!("{done:#?}") };
    assert!(done.contains("put back at once") && done.contains("at a later try"), "{done}");
    let limit = machine.limit.current().expect("a limit");
    assert!(limit <= 175_000, "{limit}");
    assert!(!rig.engine.holds_raised_limit(&id()));
    let incident = rig.engine.tuning_state(&id()).last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SetAside);
    assert!(incident.detail.contains("at a later try"), "{}", incident.detail);
    let back = rig.engine.budget_state().guard.battery_aside.expect("the setting aside");
    assert_eq!((back.gpus, back.put_back, back.at_unix_s), (vec![id()], true, aside.at_unix_s));
    assert_eq!(rig.told().last().and_then(|state| state.guard.battery_aside.clone()).map(|a| a.put_back), Some(true));
    let writes = machine.limit.writes().len();
    for _ in 0..5 {
        assert!(safeguard(&slow(&rig, second, false)).is_empty());
        second += 1;
    }
    assert_eq!(machine.limit.writes().len(), writes, "nothing owed: nothing more is written");
    rig.finish();
}

#[test]
fn a_cause_that_changes_at_every_try_is_logged_a_few_times_only() {
    use gt_core::GpuError;

    use super::tests_ceiling::id;
    use crate::budget::MOST_CAUSES_SAID;

    let (rig, machine, _) = raised_rig("aside-battery-causes");
    // The proof: the first try sets the limit aside, and its put-back fails.
    machine.limit.fail_next_writes(1_000, GpuError::other("the driver refused the limit (try 0)"));
    let mut second = 62;
    loop {
        assert!(second < 262, "no proof came");
        let lines = safeguard(&slow(&rig, second, true));
        second += 1;
        if !lines.is_empty() {
            assert!(lines[0].contains("could not be put back") && lines[0].contains("(try 0)"), "{lines:#?}");
            break;
        }
    }
    // From now on the driver's answer carries a number that changes at
    // every try, as a figure read back or a code would.
    let mut said = Vec::new();
    for n in 1..=40u64 {
        let text = format!("the driver refused the limit (try {n})");
        machine.limit.fail_next_writes(1_000, GpuError::other(&text));
        said.extend(safeguard(&slow(&rig, second, false)));
        second += 1;
    }
    assert!(rig.engine.holds_raised_limit(&id()), "still tried, still failing");
    // The first try's cause and the next four are logged, the last of them
    // followed by the line that says no further cause is; nothing after.
    assert_eq!(said.len(), MOST_CAUSES_SAID, "{said:#?}");
    for (n, line) in said[..MOST_CAUSES_SAID - 1].iter().enumerate() {
        assert!(line.contains("could still not be put back") && line.contains(&format!("(try {})", n + 1)), "{line}");
    }
    let last = said.last().unwrap();
    assert!(last.contains("5 causes of a failed put-back have been logged"), "{last}");
    assert!(last.contains("further causes are not logged") && last.contains("tried again at every pass"), "{last}");
    // The note keeps no more causes than that.
    let owed = rig.engine.tuning.budget.battery_owed().expect("still owed");
    assert_eq!(owed.said.len(), MOST_CAUSES_SAID);
    assert!(owed.said[0].contains("(try 0)") && owed.said[4].contains("(try 4)"), "{:?}", owed.said);

    // Once the put-back works, it is said as before.
    machine.limit.fail_next_writes(0, GpuError::other("none"));
    let done = safeguard(&slow(&rig, second, false));
    let [done] = &done[..] else { panic!("{done:#?}") };
    assert!(done.contains("put back at once") && done.contains("at a later try"), "{done}");
    assert!(rig.engine.tuning.budget.battery_owed().is_none());
    rig.finish();
}

/// The guard's settling is counted by the clock that never goes back: a
/// wall clock set back an hour in the middle of it does not keep the guard
/// settling, and so blind, for an hour; one set forward does not end it,
/// and a flag in the rest of the minute proves nothing. Its end is shown as
/// Unix time now plus what is left of it, and the drain afterwards is
/// stamped with Unix time as the wall clock reads it.
#[test]
fn a_wall_clock_set_back_or_forward_neither_stretches_nor_ends_the_settling() {
    for (name, shift) in [("budget-guard-wall-settle-back", -HOUR_MS), ("budget-guard-wall-settle-forward", HOUR_MS)] {
        let mut rig = stored(name);
        rig.engine.set_budget_enabled(true, WHO).unwrap();
        let wall = rig.part_wall();
        // The wall clock is set by an hour at second 30.
        let step = |second: u64, discharging: bool| {
            wall.store(wall_ms(second, 30, shift), Ordering::SeqCst);
            pass(&rig, second, CPU, GPU, REST, discharging)
        };
        for second in 1..40 {
            step(second, false);
        }
        // Three flagged readings near the limit, still in the minute: no
        // proof. Its end is shown as the wall clock now plus what is left.
        for second in 40..43 {
            step(second, true);
        }
        let guard = rig.engine.budget_state().guard;
        assert_eq!((guard.status, guard.hold.clone()), (GuardStatus::Settling, None), "{name}");
        let start_s = START_MS / 1_000;
        let end_shown = start_s.checked_add_signed(61 + shift / 1_000).unwrap();
        assert_eq!(guard.settling_until_unix_s, Some(end_shown), "{name}");
        for second in 43..=60 {
            step(second, false);
        }
        assert_eq!(rig.engine.budget_state().guard.settling_until_unix_s, Some(end_shown), "{name}");
        // At second 61 the minute is over by the clock that never goes back.
        step(61, false);
        let guard = rig.engine.budget_state().guard;
        assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::Watching, None), "{name}");
        // The flag proves at once; the drain is stamped with the wall clock.
        let lines: Vec<String> = (62..65).flat_map(|second| step(second, true)).collect();
        let drain = rig.file().last_drain.unwrap_or_else(|| panic!("{name}: {lines:#?}"));
        assert_eq!(drain.at_unix_s, wall_ms(64, 30, shift) / 1_000, "{name}");
        rig.finish();
    }
}

/// The hold's stay after a sag is counted by the clock that never goes
/// back: a wall clock set back an hour during it does not hold the CPU down
/// for an hour more, and one set forward does not end the stay at once. The
/// sag's start and end are stamped with Unix time.
#[test]
fn a_wall_clock_set_back_or_forward_neither_stretches_nor_ends_the_stay_after_a_sag() {
    for (name, shift) in [("budget-guard-wall-hold-back", -HOUR_MS), ("budget-guard-wall-hold-forward", HOUR_MS)] {
        let mut rig = settled(name);
        let wall = rig.part_wall();
        // The wall clock is set by an hour at second 100, in the stay.
        let step = |second: u64, voltage: u32| {
            wall.store(wall_ms(second, 100, shift), Ordering::SeqCst);
            pass(&rig, second, CPU, GPU, voltage, false)
        };
        for second in 62..67 {
            step(second, REST - 207);
        }
        for second in 67..77 {
            step(second, REST - 207);
        }
        for second in 77..82 {
            step(second, REST);
        }
        // Recognised at 66, ended at 81: stamped as the wall clock read then.
        let sag = rig.engine.budget_state().guard.last_sag.unwrap();
        assert_eq!(sag.at_unix_s, wall_ms(66, 100, shift) / 1_000, "{name}");
        assert_eq!(sag.ended_at_unix_s, Some(wall_ms(81, 100, shift) / 1_000), "{name}");
        let writes = rig.plan.class_writes().len();
        for second in 82..141 {
            step(second, REST);
            assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Holding, "{name}, second {second}");
        }
        assert_eq!(rig.plan.class_writes().len(), writes, "{name}");
        // A minute after the end by the clock that never goes back: it rises.
        step(141, REST);
        assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Rising, "{name}");
        assert!(rig.plan.class_writes().len() > writes, "{name}");
        // The stamps did not move with the wall clock.
        let after = rig.engine.budget_state().guard.last_sag.unwrap();
        assert_eq!((after.at_unix_s, after.ended_at_unix_s), (sag.at_unix_s, sag.ended_at_unix_s), "{name}");
        rig.finish();
    }
}

#[test]
fn a_seeded_drain_is_shown_before_the_first_pass() {
    use gt_core::guard::Drain;

    let drain = Drain { at_unix_s: 1_762_791_900, sign: DrainSign::Sag, total_mw: Some(281_000), lowest: vec![held(1, 2_400)] };
    let file = BudgetFile { last_drain: Some(drain.clone()), ..BudgetFile::default() };
    let rig = BudgetRig::seeded_over("budget-guard-seeded-drain", &file, Some(&FakeControls::laptop()));
    assert_eq!(rig.engine.budget_state().guard.last_drain, Some(drain));
    rig.finish();
}

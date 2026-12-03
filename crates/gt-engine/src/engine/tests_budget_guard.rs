//! The drain guard through the engine, pass by pass, with fakes throughout:
//! a power plan in memory, one GPU whose highest limit is 175 W, the stored
//! curve shaped like the experiment's table, samples the test chooses (with
//! the battery's voltage and Windows' flag) and a clock the test moves. An
//! adapter of 330 W and a reserve of 31 W: an allowance of 299 W, a CPU
//! share of 124 W, a standing cap of 3200 MHz. Here: a learning lowers the
//! allowance and the standing cap at once and survives a restart;
//! forgetting puts them back; a new rating forgets; the trim of a sag and
//! the way back; the trim never lifts the cap above what the governor
//! holds; a store that fails learns nothing; a wall clock set back or
//! forward an hour neither stretches nor ends the settling or the hold
//! after a sag, and the stamps still carry Unix time. No real power plan is
//! read or written.

use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::budget::CalibrationStep;
use gt_core::guard::{GuardProof, GuardStatus};

use super::tests_budget::{
    budget_engine_over, curve_file, on_battery, wall_ms, BudgetRig, HOUR_MS, START_MS, WHO,
};
use super::tests_power::controls_gpu;
use super::*;
use crate::testing::{FakeBusy, FakeControls, FakeLoad};

/// The battery's voltage at rest.
const REST: u32 = 16_185;
/// The package's draw beside the GPU's 170 W: 280 W for the pair, under
/// the allowance by more than the band, near the limit.
const CPU: u32 = 110_000;
const GPU: u32 = 170_000;

/// A sample on mains with a battery at `percent`, at `voltage`, discharging
/// by Windows' flag when `discharging`, the package drawing `cpu`.
fn battery(cpu: u32, voltage: u32, discharging: bool, percent: u32) -> SystemSample {
    SystemSample {
        on_ac: Some(true),
        battery_present: Some(true),
        discharging: Some(discharging),
        battery_percent: Some(percent),
        battery_rate_mw: Some(0),
        cpu_package_power_mw: Some(cpu),
        battery_voltage_mv: Some(voltage),
        ..SystemSample::empty(0)
    }
}

/// One pass at `second`: `g0` drawing `gpu`, the rest as [`battery`] says.
fn pass(rig: &BudgetRig, second: u64, cpu: u32, gpu: u32, voltage: u32, discharging: bool) -> Vec<String> {
    rig.gpu_at(Some(gpu));
    rig.pass(second, battery(cpu, voltage, discharging, 100))
}

/// A rig with the curve, the rating and the reserve, switched on at second
/// 0, its guard settled by a minute at rest (seconds 1 to 61); its events
/// read.
fn settled(name: &str) -> BudgetRig {
    let rig = BudgetRig::seeded(name, &curve_file(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Watching);
    let first = pass(&rig, 1, CPU, GPU, REST, false);
    assert!(first.iter().any(|line| line.contains("judges nothing for 60 s")), "{first:?}");
    for second in 2..=61 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    assert_eq!(rig.cap(), Some(3_200));
    rig.told();
    rig
}

/// Three passes discharging by the flag from `second`: the proof. Returns
/// the lines.
fn flagged(rig: &BudgetRig, second: u64) -> Vec<String> {
    (second..second + 3).flat_map(|s| pass(rig, s, CPU, GPU, REST, true)).collect()
}

#[test]
fn the_guards_first_minute_on_mains_reads_as_settling_with_its_end() {
    let rig = BudgetRig::seeded("budget-guard-settling", &curve_file(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    // Before its first reading nothing is known of a settling.
    assert_eq!(rig.engine.budget_state().guard.settling_until_unix_s, None);
    // The first reading on mains, at second 1, begins it: a minute.
    let start_s = START_MS / 1_000;
    pass(&rig, 1, CPU, GPU, REST, false);
    let guard = rig.engine.budget_state().guard;
    assert_eq!(guard.status, GuardStatus::Watching, "an older client reads it as watching");
    assert_eq!(guard.settling_until_unix_s, Some(start_s + 61));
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
    assert_eq!(rig.told().last().map(|state| state.guard.settling_until_unix_s), Some(None));
    // On battery it does not watch, and nothing settles.
    rig.pass(62, on_battery(Some(-20_000), Some(CPU), 90));
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::NotWatching, None));
    // Back on mains: settling again, a minute from then.
    pass(&rig, 63, CPU, GPU, REST, false);
    assert_eq!(rig.engine.budget_state().guard.settling_until_unix_s, Some(start_s + 123));
    rig.finish();
}

#[test]
fn a_learning_lowers_the_allowance_and_the_standing_cap_at_once_and_survives_a_restart() {
    let rig = settled("budget-guard-learn");
    let lines = flagged(&rig, 62);
    // 280 W for the pair and 31 W of reserve, less one band of 330 W, 8.3
    // W: 302.7 W; in whole watts 302 W.
    assert!(lines.iter().any(|line| line.contains("learns a total draw limit of 302.0 W")), "{lines:#?}");
    assert!(lines.iter().any(|line| line.contains("302.0 W, proved by the battery discharging on mains, is stored")), "{lines:#?}");
    let state = rig.engine.budget_state();
    let learned = state.guard.learned.expect("the limit learned");
    assert_eq!((learned.mw, learned.draw_mw, learned.proof), (302_000, 280_000, GuardProof::Discharging));
    assert_eq!(state.limit_in_use_mw, Some(302_000));
    assert_eq!((state.clamp.allowance_mw, state.clamp.cpu_share_mw), (Some(271_000), Some(96_000)));
    // The standing cap followed in the same pass, through the cap's journal.
    let standing = state.clamp.standing_cap_mhz.unwrap();
    assert!(standing < 3_200, "{standing}");
    assert_eq!(rig.cap(), Some(standing));
    assert_eq!(rig.file().learned, Some(learned));
    // The clients were told.
    assert!(rig.told().iter().any(|told| told.guard.learned == Some(learned)));
    // A restart: the next engine over the same folder has it.
    let dir = rig.dir.clone();
    let mut old = rig;
    old.engine.shutdown();
    let BudgetRig { engine, plan, .. } = old;
    drop(engine);
    let (load, clock) = (FakeLoad::new(), std::sync::Arc::new(AtomicU64::new(START_MS)));
    let busy = FakeBusy::reading(Some(100.0));
    let gpus = vec![controls_gpu(&FakeControls::laptop())];
    let again = budget_engine_over(&dir, &plan, &load, &clock, &busy, gpus);
    let rig = BudgetRig::over(dir, plan, load, clock, busy, again);
    let state = rig.engine.budget_state();
    assert_eq!(state.guard.learned, Some(learned));
    assert_eq!((state.limit_in_use_mw, state.clamp.allowance_mw), (Some(302_000), Some(271_000)));
    // Off, it is shown all the same, and the would-hold figures use it.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    let state = rig.engine.budget_state();
    assert_eq!((state.guard.status, state.guard.learned), (GuardStatus::Off, Some(learned)));
    assert_eq!(state.clamp.allowance_mw, Some(271_000));
    rig.finish();
}

#[test]
fn forgetting_puts_the_limit_the_allowance_and_the_standing_cap_back() {
    let rig = settled("budget-guard-forget");
    flagged(&rig, 62);
    let lowered = rig.cap().unwrap();
    assert!(lowered < 3_200);
    let change = rig.engine.forget_learned_limit(WHO).unwrap();
    assert!(change.lines[0].contains("302.0 W") && change.lines[0].contains("was forgotten by"), "{:?}", change.lines);
    assert_eq!(change.state.guard.learned, None);
    assert_eq!((change.state.limit_in_use_mw, change.state.clamp.allowance_mw), (Some(330_000), Some(299_000)));
    assert_eq!(rig.file().learned, None);
    assert!(rig.told().iter().any(|told| told.guard.learned.is_none()));
    // The standing cap follows at the next pass.
    pass(&rig, 70, CPU, GPU, REST, false);
    assert_eq!(rig.cap(), Some(3_200));
    // The guard settles again: the flag is not counted for a minute.
    for second in 71..120 {
        pass(&rig, second, CPU, GPU, REST, true);
    }
    assert_eq!(rig.engine.budget_state().guard.learned, None);
    // With nothing learned it changes nothing.
    let change = rig.engine.forget_learned_limit(WHO).unwrap();
    assert!(change.lines[0].contains("none is learned"), "{:?}", change.lines);
    rig.finish();
}

#[test]
fn forgetting_is_refused_while_a_calibration_is_under_way() {
    let rig = BudgetRig::seeded("budget-guard-forget-calibration", &curve_file(), false);
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    let error = rig.engine.forget_learned_limit(WHO).unwrap_err();
    assert!(matches!(error, crate::BudgetError::Underway(_)), "{error}");
    assert!(error.to_string().contains("can be forgotten once it has ended"), "{error}");
    rig.engine.cancel_calibration(WHO);
    rig.finish();
}

#[test]
fn a_new_rating_forgets_and_the_same_rating_or_the_users_own_limit_does_not() {
    let rig = settled("budget-guard-rating");
    flagged(&rig, 62);
    assert!(rig.file().learned.is_some());
    let (_, lines) = rig.engine.store_adapter_rating(Some(330_000)).unwrap();
    assert!(lines.is_empty(), "{lines:?}");
    rig.engine.set_total_draw_limit(Some(320_000), WHO).unwrap();
    assert!(rig.file().learned.is_some());
    let (settings, lines) = rig.engine.store_adapter_rating(Some(300_000)).unwrap();
    assert_eq!(settings.adapter_rating_mw, Some(300_000));
    assert!(lines.iter().any(|line| line.contains("now 300.0 W (it was 330.0 W)") && line.contains("is forgotten")), "{lines:?}");
    assert_eq!(rig.file().learned, None);
    let state = rig.engine.budget_state();
    assert_eq!((state.guard.learned, state.limit_in_use_mw), (None, Some(300_000)));
    rig.finish();
}

#[test]
fn a_sag_trims_the_cap_for_as_long_as_it_lasts_and_a_minute_more_then_it_comes_back() {
    let rig = settled("budget-guard-sag");
    let mut lines = Vec::new();
    for second in 62..67 {
        lines.extend(pass(&rig, second, CPU, GPU, REST - 207, false));
    }
    assert!(lines.iter().any(|line| line.contains("fell by 0.207 V under its resting value of 16.185 V for 5 s while the CPU and the GPUs drew 280.0 W")), "{lines:#?}");
    assert!(lines.iter().any(|line| line.contains("lowers the cap to 3000 MHz, 2 step(s) under the standing cap of 3200 MHz")), "{lines:#?}");
    assert_eq!(rig.cap(), Some(3_000));
    let state = rig.engine.budget_state();
    assert_eq!(state.guard.status, GuardStatus::Trimming);
    let sag = state.guard.last_sag.unwrap();
    assert_eq!((sag.fall_mv, sag.draw_mw, sag.trimmed_to_mhz, sag.ended_at_unix_s), (207, 280_000, Some(3_000), None));
    assert!(rig.told().iter().any(|told| told.guard.last_sag.is_some_and(|sag| sag.trimmed_to_mhz == Some(3_000))));
    // While it lasts and for a minute after: held, whatever the draw.
    for second in 67..77 {
        pass(&rig, second, 40_000, 60_000, REST - 207, false);
    }
    for second in 77..82 {
        pass(&rig, second, 40_000, 60_000, REST, false);
    }
    let sag = rig.engine.budget_state().guard.last_sag.unwrap();
    assert!(sag.ended_at_unix_s.is_some());
    assert!(!rig.engine.budget_state().guard.learned.is_some());
    let mut lines = Vec::new();
    for second in 82..141 {
        lines.extend(pass(&rig, second, 40_000, 60_000, REST, false));
        assert_eq!(rig.cap(), Some(3_000), "second {second}");
    }
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Trimming);
    // The minute is over: the trim ends, and the cap comes back up a step
    // at a time, never above the standing cap.
    let lines = pass(&rig, 141, 40_000, 60_000, REST, false);
    assert!(lines.iter().any(|line| line.contains("trim ends")), "{lines:#?}");
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Watching);
    let mut caps = Vec::new();
    for second in 142..200 {
        pass(&rig, second, 40_000, 60_000, REST, false);
        caps.push(rig.cap().unwrap());
    }
    assert!(caps.iter().all(|&cap| (3_000..=3_200).contains(&cap)), "{caps:?}");
    assert_eq!(rig.cap(), Some(3_200));
    rig.finish();
}

#[test]
fn the_trim_never_lifts_the_cap_above_what_the_governor_holds_and_its_trims_go_on_beneath() {
    let rig = settled("budget-guard-beneath");
    for second in 62..67 {
        pass(&rig, second, CPU, GPU, REST - 207, false);
    }
    assert_eq!(rig.cap(), Some(3_000));
    // During the sag the pair goes over the allowance: the governor trims
    // beneath the guard's cap, and never comes back above it.
    let mut caps = Vec::new();
    for second in 67..75 {
        pass(&rig, second, 140_000, 175_000, REST - 207, false);
        caps.push(rig.cap().unwrap());
    }
    assert!(caps.iter().any(|&cap| cap < 3_000), "{caps:?}");
    for second in 75..130 {
        pass(&rig, second, 30_000, 60_000, REST - 207, false);
        caps.push(rig.cap().unwrap());
    }
    assert!(caps.iter().all(|&cap| cap <= 3_000), "{caps:?}");
    rig.finish();
}

#[test]
fn a_learning_that_cannot_be_stored_learns_nothing_and_the_guard_goes_on_watching() {
    let rig = settled("budget-guard-unstored");
    // The numbers' file cannot be written: a folder stands in its place.
    let path = rig.dir.join(crate::BUDGET_FILE);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let lines = flagged(&rig, 62);
    assert!(lines.iter().any(|line| line.contains("would learn could not be stored") && line.contains("nothing is learned")), "{lines:#?}");
    let state = rig.engine.budget_state();
    assert_eq!((state.guard.learned, state.limit_in_use_mw), (None, Some(330_000)));
    assert_eq!((state.clamp.allowance_mw, rig.cap()), (Some(299_000), Some(3_200)));
    // Watching on: a sag is recognised and trimmed.
    for second in 65..70 {
        pass(&rig, second, CPU, GPU, REST - 207, false);
    }
    assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Trimming);
    assert_eq!(rig.cap(), Some(3_000));
    std::fs::remove_dir(&path).unwrap();
    rig.finish();
}

#[test]
fn on_battery_without_a_battery_and_without_its_signs_the_guard_says_why_it_is_not_watching() {
    let rig = settled("budget-guard-not-watching");
    let reason = |rig: &BudgetRig| {
        let guard = rig.engine.budget_state().guard;
        assert_eq!(guard.status, GuardStatus::NotWatching);
        guard.reason.unwrap()
    };
    rig.gpu_at(Some(GPU));
    rig.pass(62, on_battery(Some(-40_000), Some(CPU), 90));
    assert!(reason(&rig).contains("runs on battery"));
    rig.gpu_at(Some(GPU));
    rig.pass(63, SystemSample { battery_present: Some(false), battery_voltage_mv: None, ..battery(CPU, REST, false, 90) });
    assert!(reason(&rig).contains("no battery"));
    rig.gpu_at(Some(GPU));
    rig.pass(64, SystemSample { discharging: None, battery_voltage_mv: None, ..battery(CPU, REST, false, 90) });
    assert!(reason(&rig).contains("neither"));
    assert!(rig.told().iter().any(|told| told.guard.status == GuardStatus::NotWatching));
    rig.finish();
}

#[test]
fn with_the_cap_at_its_floor_a_proof_learns_nothing_and_says_why() {
    // A limit of 236 W: an allowance of 205 W, a share of 30 W, which the
    // curve's floor draw (26 W, read 15 % higher) does not meet: the
    // standing cap is the floor.
    let rig = BudgetRig::seeded("budget-guard-floor", &curve_file(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(236_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 1..=61 {
        pass(&rig, second, 30_000, GPU, REST, false);
    }
    assert_eq!(rig.cap(), Some(1_000));
    // 200 W for the pair and the reserve are near the limit: the flag is
    // proof, three readings running and for a long while after.
    let lines: Vec<String> = (62..62 + 200).flat_map(|s| pass(&rig, s, 30_000, GPU, REST, true)).collect();
    let said: Vec<&String> = lines.iter().filter(|line| line.contains("is not learned")).collect();
    assert_eq!(said.len(), 1, "said once for the run: {lines:#?}");
    assert!(said[0].contains("at its floor of 1000 MHz already"), "{said:?}");
    assert!(said[0].contains("steers the CPU's cap only") && said[0].contains("the safeguard sets it aside"), "{said:?}");
    // No limit above a factory maximum is applied here: the safeguard has
    // nothing to set aside and says nothing.
    assert!(!lines.iter().any(|line| line.starts_with("safeguard")), "{lines:#?}");
    let state = rig.engine.budget_state();
    assert_eq!(state.guard.learned, None);
    assert_eq!(state.limit_in_use_mw, Some(236_000));
    assert_eq!(rig.file().learned, None);
    assert_eq!(rig.cap(), Some(1_000));
    rig.finish();
}

#[test]
fn a_proof_with_the_cap_at_its_floor_sets_a_raised_limit_aside() {
    use std::sync::Arc;

    use gt_core::{IncidentKind, ProfileState};

    use super::tests::test_trust;
    use super::tests_ceiling::id;
    use super::tests_ceiling_path::Machine;
    use super::tests_override_after::THURSDAY;
    use super::tests_raised_start::kept_and_marked;
    use crate::budget::file;
    use crate::testing::FakePowerPlan;
    use crate::ApplyLevel::Override;

    // The machine of the safeguard's tests: a ceiling of 200 W on trial on a
    // factory maximum of 175 W, and the profile "Raised" (190 W), kept and
    // marked, applied by hand.
    let mut machine = Machine::new("aside-battery");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));

    // The CPU's curve goes into the numbers' file, and the service starts
    // again in the same run of Windows, so that the file is read: engines
    // over one data folder share what they hold of it. The raised limit
    // stays on the hardware and in the journal.
    file::save(&machine.dir, &test_trust(), &curve_file()).unwrap();
    let whole = machine.whole();
    machine.restart_with(THURSDAY, vec![whole]);
    assert_eq!(machine.limit.current(), Some(190_000));
    // An engine over the same data folder and the same GPU that has what
    // the budget needs (a power plan, a meter, a clock), as the service's
    // one engine has both.
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let mut engine = budget_engine_over(&machine.dir, &plan, &load, &clock, &busy, vec![machine.whole()]);
    engine.use_settings_dir(machine.dir.clone(), test_trust());
    engine.set_boot_session_source(Arc::new(|| Some(THURSDAY)));
    assert!(engine.holds_raised_limit(&id()));
    let rig = BudgetRig::over(machine.dir.clone(), plan, load, clock, busy, engine);

    // A limit of 236 W leaves the CPU a share its floor draw does not meet:
    // the standing cap is the floor.
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(236_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 1..=61 {
        let lines = pass(&rig, second, 30_000, GPU, REST, false);
        assert!(!lines.iter().any(|line| line.starts_with("safeguard")), "{lines:?}");
    }
    assert_eq!(rig.cap(), Some(1_000));
    assert_eq!(machine.limit.current(), Some(190_000), "nothing is set aside without a proof");

    // The battery discharges on mains near the limit: proof, and nothing is
    // left for the CPU to give.
    let lines: Vec<String> = (62..62 + 200).flat_map(|s| pass(&rig, s, 30_000, GPU, REST, true)).collect();
    let aside: Vec<&String> = lines.iter().filter(|line| line.starts_with("safeguard")).collect();
    assert_eq!(aside.len(), 1, "set aside once: {lines:#?}");
    let seen = "the drain guard had proof that the battery helps on mains (the battery discharging on mains) \
                while the CPU and the GPUs drew 200.0 W, with the CPU's cap at its floor already";
    for part in [
        "safeguard for g0: the power limit of 190.0 W, above its factory maximum of 175.0 W, was set aside: ",
        seen,
        "what was applied was put back at once",
    ] {
        assert!(aside[0].contains(part), "{part:?} missing from {}", aside[0]);
    }

    // The limit is back within the factory range, nothing raised is applied,
    // the profile is suspect and without its mark, and the incident says why.
    let limit = machine.limit.current().expect("a limit");
    assert!(limit <= 175_000, "{limit}");
    assert!(!rig.engine.holds_raised_limit(&id()));
    let profile = rig.engine.profiles().into_iter().find(|profile| profile.id == raised.id).expect("stored");
    assert_eq!((profile.state, profile.apply_at_start), (ProfileState::Suspect, false));
    assert!(profile.state_detail.expect("a reason").contains(seen));
    let incident = rig.engine.tuning_state(&id()).last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SetAside);
    assert!(incident.detail.contains(seen), "{}", incident.detail);

    // Nothing was learned from it, and the cap stays where it was.
    assert_eq!(rig.engine.budget_state().guard.learned, None);
    assert_eq!(rig.cap(), Some(1_000));
    rig.finish();
}

#[test]
fn a_put_back_for_the_battery_that_fails_is_tried_again_at_every_pass_and_logged_once_per_cause() {
    use std::sync::Arc;

    use gt_core::{GpuError, IncidentKind, ProfileState};

    use super::tests::test_trust;
    use super::tests_ceiling::id;
    use super::tests_ceiling_path::Machine;
    use super::tests_override_after::THURSDAY;
    use super::tests_raised_start::kept_and_marked;
    use crate::budget::file;
    use crate::testing::FakePowerPlan;
    use crate::ApplyLevel::Override;

    // The machine and the budget of the test before.
    let mut machine = Machine::new("aside-battery-again");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    file::save(&machine.dir, &test_trust(), &curve_file()).unwrap();
    let whole = machine.whole();
    machine.restart_with(THURSDAY, vec![whole]);
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let mut engine = budget_engine_over(&machine.dir, &plan, &load, &clock, &busy, vec![machine.whole()]);
    engine.use_settings_dir(machine.dir.clone(), test_trust());
    engine.set_boot_session_source(Arc::new(|| Some(THURSDAY)));
    let rig = BudgetRig::over(machine.dir.clone(), plan, load, clock, busy, engine);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(236_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 1..=61 {
        pass(&rig, second, 30_000, GPU, REST, false);
    }
    assert_eq!(machine.limit.current(), Some(190_000));

    // The driver refuses the limit's writes from now on.
    let first = GpuError::other("the driver refused the limit");
    machine.limit.fail_next_writes(1_000, first.clone());
    let safeguard = |lines: &[String]| -> Vec<String> {
        lines.iter().filter(|line| line.starts_with("safeguard")).cloned().collect()
    };
    // The proof: the first try sets the limit aside, and its put-back fails.
    let mut second = 62;
    let said = loop {
        assert!(second < 262, "no proof came");
        let lines = safeguard(&pass(&rig, second, 30_000, GPU, REST, true));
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
    let profile = rig.engine.profiles().into_iter().find(|profile| profile.id == raised.id).unwrap();
    assert_eq!(profile.state, ProfileState::Suspect, "suspect at the first try already");
    // The budget's state says it, for the budget page and `budget show`.
    let aside = rig.engine.budget_state().guard.battery_aside.expect("the setting aside");
    assert_eq!((aside.gpus.clone(), aside.put_back), (vec![id()], false));
    assert_eq!(aside.at_unix_s, START_MS / 1_000 + second - 1);
    assert!(rig.told().iter().any(|state| state.guard.battery_aside.as_ref() == Some(&aside)));

    // Tried at every pass, with or without a proof: the same cause is not
    // said again.
    let writes = machine.limit.writes().len();
    for _ in 0..10 {
        let lines = safeguard(&pass(&rig, second, 30_000, GPU, REST, false));
        second += 1;
        assert!(lines.is_empty(), "the same cause is said once: {lines:#?}");
    }
    assert!(machine.limit.writes().len() >= writes + 10, "a try at every pass");
    assert_eq!(machine.limit.current(), Some(190_000));

    // Another cause is said once.
    machine.limit.fail_next_writes(1_000, GpuError::other("the device is busy"));
    let mut other = Vec::new();
    for _ in 0..5 {
        other.extend(safeguard(&pass(&rig, second, 30_000, GPU, REST, false)));
        second += 1;
    }
    let [other] = &other[..] else { panic!("{other:#?}") };
    assert!(other.contains("could still not be put back") && other.contains("the device is busy"), "{other}");
    // Switched off, the budget passes no longer judge anything, and the
    // owed setting aside is tried all the same.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    let writes = machine.limit.writes().len();
    pass(&rig, second, 30_000, GPU, REST, false);
    second += 1;
    assert!(machine.limit.writes().len() > writes, "tried with the budget off");

    // The driver takes the write again: the next pass puts the limit back,
    // says so once, and nothing is owed after it.
    machine.limit.fail_next_writes(0, first);
    let done = safeguard(&pass(&rig, second, 30_000, GPU, REST, false));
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
        assert!(safeguard(&pass(&rig, second, 30_000, GPU, REST, false)).is_empty());
        second += 1;
    }
    assert_eq!(machine.limit.writes().len(), writes, "nothing owed: nothing more is written");
    rig.finish();
}

#[test]
fn a_cause_that_changes_at_every_try_is_logged_a_few_times_only() {
    use std::sync::Arc;

    use gt_core::GpuError;

    use super::tests::test_trust;
    use super::tests_ceiling::id;
    use super::tests_ceiling_path::Machine;
    use super::tests_override_after::THURSDAY;
    use super::tests_raised_start::kept_and_marked;
    use crate::budget::{file, MOST_CAUSES_SAID};
    use crate::testing::FakePowerPlan;
    use crate::ApplyLevel::Override;

    // The machine and the budget of the test before.
    let mut machine = Machine::new("aside-battery-causes");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    file::save(&machine.dir, &test_trust(), &curve_file()).unwrap();
    let whole = machine.whole();
    machine.restart_with(THURSDAY, vec![whole]);
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let mut engine = budget_engine_over(&machine.dir, &plan, &load, &clock, &busy, vec![machine.whole()]);
    engine.use_settings_dir(machine.dir.clone(), test_trust());
    engine.set_boot_session_source(Arc::new(|| Some(THURSDAY)));
    let rig = BudgetRig::over(machine.dir.clone(), plan, load, clock, busy, engine);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(236_000), WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    for second in 1..=61 {
        pass(&rig, second, 30_000, GPU, REST, false);
    }
    let safeguard = |lines: &[String]| -> Vec<String> {
        lines.iter().filter(|line| line.starts_with("safeguard")).cloned().collect()
    };
    // The proof: the first try sets the limit aside, and its put-back fails.
    machine.limit.fail_next_writes(1_000, GpuError::other("the driver refused the limit (try 0)"));
    let mut second = 62;
    loop {
        assert!(second < 262, "no proof came");
        let lines = safeguard(&pass(&rig, second, 30_000, GPU, REST, true));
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
        said.extend(safeguard(&pass(&rig, second, 30_000, GPU, REST, false)));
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
    let done = safeguard(&pass(&rig, second, 30_000, GPU, REST, false));
    let [done] = &done[..] else { panic!("{done:#?}") };
    assert!(done.contains("put back at once") && done.contains("at a later try"), "{done}");
    assert!(rig.engine.tuning.budget.battery_owed().is_none());
    rig.finish();
}

/// The guard's settling is counted by the clock that never goes back: a
/// wall clock set back an hour in the middle of it does not keep the guard
/// settling, and so blind, for an hour; one set forward does not end it, and
/// a flag in the rest of the minute proves nothing. Its end is shown as Unix
/// time now plus what is left of it, and the limit learned afterwards is
/// stamped with Unix time as the wall clock reads it.
#[test]
fn a_wall_clock_set_back_or_forward_neither_stretches_nor_ends_the_settling() {
    for (name, shift) in [("budget-guard-wall-settle-back", -HOUR_MS), ("budget-guard-wall-settle-forward", HOUR_MS)] {
        let mut rig = BudgetRig::seeded(name, &curve_file(), true);
        rig.engine.set_adapter_rating(Some(330_000)).unwrap();
        rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
        rig.engine.set_budget_enabled(true, WHO).unwrap();
        let wall = rig.part_wall();
        // The wall clock is set by an hour at second 30.
        let step = |second: u64, discharging: bool| {
            wall.store(wall_ms(second, 30, shift), Ordering::SeqCst);
            pass(&rig, second, CPU, GPU, REST, discharging)
        };
        // The first reading on mains, at second 1, begins the minute.
        for second in 1..40 {
            step(second, false);
        }
        // Three flagged readings near the limit, still in the minute: no
        // proof. Its end is shown as the wall clock now plus what is left.
        for second in 40..43 {
            step(second, true);
        }
        let guard = rig.engine.budget_state().guard;
        assert_eq!(guard.learned, None, "{name}: a flag in the settling proves nothing");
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
        // The flag proves at once; the limit is stamped with the wall clock.
        let lines: Vec<String> = (62..65).flat_map(|second| step(second, true)).collect();
        let learned = rig.engine.budget_state().guard.learned.unwrap_or_else(|| panic!("{name}: {lines:#?}"));
        assert_eq!((learned.mw, learned.proof), (302_000, GuardProof::Discharging), "{name}");
        assert_eq!(learned.at_unix_s, wall_ms(64, 30, shift) / 1_000, "{name}");
        rig.finish();
    }
}

/// The minute a sag's trim is held after its end is counted by the clock
/// that never goes back: a wall clock set back an hour during it does not
/// hold the cap down for an hour more, and one set forward does not end the
/// hold at once. The sag's start and end are stamped with Unix time.
#[test]
fn a_wall_clock_set_back_or_forward_neither_stretches_nor_ends_the_hold_after_a_sag() {
    for (name, shift) in [("budget-guard-wall-hold-back", -HOUR_MS), ("budget-guard-wall-hold-forward", HOUR_MS)] {
        let mut rig = settled(name);
        let wall = rig.part_wall();
        // The wall clock is set by an hour at second 100, in the hold.
        let step = |second: u64, cpu: u32, gpu: u32, voltage: u32| {
            wall.store(wall_ms(second, 100, shift), Ordering::SeqCst);
            pass(&rig, second, cpu, gpu, voltage, false)
        };
        for second in 62..67 {
            step(second, CPU, GPU, REST - 207);
        }
        assert_eq!(rig.cap(), Some(3_000), "{name}");
        for second in 67..77 {
            step(second, 40_000, 60_000, REST - 207);
        }
        for second in 77..82 {
            step(second, 40_000, 60_000, REST);
        }
        // Recognised at 66, ended at 81: stamped as the wall clock read then.
        let sag = rig.engine.budget_state().guard.last_sag.unwrap();
        assert_eq!(sag.at_unix_s, wall_ms(66, 100, shift) / 1_000, "{name}");
        assert_eq!(sag.ended_at_unix_s, Some(wall_ms(81, 100, shift) / 1_000), "{name}");
        for second in 82..141 {
            step(second, 40_000, 60_000, REST);
            assert_eq!(rig.cap(), Some(3_000), "{name}, second {second}");
        }
        assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Trimming, "{name}");
        // A minute after the end by the clock that never goes back: over.
        let lines = step(141, 40_000, 60_000, REST);
        assert!(lines.iter().any(|line| line.contains("trim ends")), "{name}: {lines:#?}");
        assert_eq!(rig.engine.budget_state().guard.status, GuardStatus::Watching, "{name}");
        // The stamps did not move with the wall clock.
        let after = rig.engine.budget_state().guard.last_sag.unwrap();
        assert_eq!((after.at_unix_s, after.ended_at_unix_s), (sag.at_unix_s, sag.ended_at_unix_s), "{name}");
        rig.finish();
    }
}

/// A new adapter rating, with nothing learned yet, forgets a sag seen under
/// the adapter before: a sag after it is a first sag, not a second, and
/// proves nothing.
#[test]
fn a_new_rating_forgets_a_sag_seen_under_the_adapter_before_also_with_nothing_learned() {
    let rig = settled("budget-guard-rating-evidence");
    // A sag recognised at 66, back from 67: it ends at 71.
    for second in 62..67 {
        pass(&rig, second, CPU, GPU, REST - 207, false);
    }
    for second in 67..72 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    let state = rig.engine.budget_state();
    assert!(state.guard.last_sag.is_some_and(|sag| sag.ended_at_unix_s.is_some()));
    assert_eq!(state.guard.learned, None);
    // Another adapter, of 340 W, at second 100.
    rig.at(100);
    rig.engine.store_adapter_rating(Some(340_000)).unwrap();
    // The hold and the settling over, a sag of the same kind 99 s after the
    // first one's end, well within ten minutes.
    for second in 100..170 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    let mut lines = Vec::new();
    for second in 170..175 {
        lines.extend(pass(&rig, second, CPU, GPU, REST - 207, false));
    }
    assert!(lines.iter().any(|line| line.contains("fell by 0.207 V")), "a sag is recognised: {lines:#?}");
    assert_eq!(rig.engine.budget_state().guard.learned, None, "{lines:#?}");
    assert_eq!(rig.file().learned, None);
    assert!(!lines.iter().any(|line| line.contains("second sag")), "{lines:#?}");
    rig.finish();
}

/// The reviewer's case through the engine (brief P48-G): a sag ends at 80 %,
/// the machine sleeps three hours within the two minutes of the watch on the
/// charge (the clock that never goes back counts a suspend on Windows), and
/// the first pass after it reads 70 % on mains. Nothing is learned or
/// stored; the log says why; the guard settles. A limit stored before the
/// gap is left as it was.
#[test]
fn a_charge_lower_after_hours_of_sleep_stores_no_limit_and_a_stored_one_stays() {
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
    // Three hours later, woken at 70 % on mains.
    let woke = 80 + 3 * 3_600;
    rig.gpu_at(Some(GPU));
    let lines = rig.pass(woke, battery(CPU, REST - 120, false, 70));
    assert!(!lines.iter().any(|line| line.contains("charge fell")), "{lines:#?}");
    // The log says why, once, and that the hold's trim ends with it; the
    // state shows the guard settling from the pass after the gap.
    let gap = "budget: no readings came for 3 h 1 s (more than 20 s: the machine slept, the service was held \
               up, or a calibration ran), so what the drain guard watched before is not counted: the trim after the sag before ends;";
    assert_eq!(lines.iter().filter(|line| line.starts_with(gap)).count(), 1, "{lines:#?}");
    assert!(lines.iter().any(|line| line.starts_with("budget: with that gap in its readings the drain guard's trim ends")), "{lines:#?}");
    let guard = rig.engine.budget_state().guard;
    assert_eq!((guard.status, guard.settling_until_unix_s), (GuardStatus::Watching, Some(START_MS / 1_000 + woke + 60)));
    let mut after = Vec::new();
    for second in woke + 1..woke + 200 {
        rig.gpu_at(Some(GPU));
        after.extend(rig.pass(second, battery(CPU, REST - 120, false, 70)));
    }
    assert!(!after.iter().any(|line| line.contains("charge fell")), "{after:#?}");
    assert_eq!(rig.engine.budget_state().guard.learned, None, "{lines:#?}");
    assert_eq!(rig.file().learned, None);
    // A limit learned and stored, then another sleep: it stays, in the
    // state and in the file.
    flagged(&rig, woke + 200);
    let learned = rig.file().learned.expect("learned from the flag");
    let again = woke + 203 + 2 * 3_600;
    let lines = pass(&rig, again, CPU, GPU, REST, false);
    assert_eq!(rig.engine.budget_state().guard.learned, Some(learned), "{lines:#?}");
    assert_eq!(rig.engine.budget_state().limit_in_use_mw, Some(learned.mw));
    assert_eq!(rig.file().learned, Some(learned));
    rig.finish();
}

/// "Forget what was learned" forgets the watch on the charge of a sag under
/// way: the charge falling after it proves nothing.
#[test]
fn forgetting_forgets_the_watch_on_the_charge_of_a_sag_under_way() {
    let rig = settled("budget-guard-forget-charge");
    flagged(&rig, 62);
    assert!(rig.engine.budget_state().guard.learned.is_some());
    // The settling after the learning over (at 124), a sag recognised at
    // 134, near the learned limit of 302 W.
    for second in 65..130 {
        pass(&rig, second, CPU, GPU, REST, false);
    }
    let mut lines = Vec::new();
    for second in 130..135 {
        lines.extend(pass(&rig, second, CPU, GPU, REST - 207, false));
    }
    assert!(lines.iter().any(|line| line.contains("fell by 0.207 V")), "{lines:#?}");
    // Forgotten while the sag lasts.
    rig.at(135);
    rig.engine.forget_learned_limit(WHO).unwrap();
    assert_eq!(rig.file().learned, None);
    // The sag ends, and within two minutes of its end the charge falls by
    // a percent.
    let mut lines = Vec::new();
    for second in 135..140 {
        lines.extend(pass(&rig, second, CPU, GPU, REST, false));
    }
    for second in 140..150 {
        rig.gpu_at(Some(GPU));
        lines.extend(rig.pass(second, battery(CPU, REST, false, 99)));
    }
    // Nothing proved: neither learned nor said (the standing cap may be at
    // its floor by the draws seen, where a proof is said, not learned).
    assert!(!lines.iter().any(|line| line.contains("charge fell from")), "{lines:#?}");
    assert_eq!(rig.engine.budget_state().guard.learned, None, "{lines:#?}");
    assert_eq!(rig.file().learned, None);
    rig.finish();
}

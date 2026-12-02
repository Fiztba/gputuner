//! The clamp through the engine, pass by pass, with fakes throughout: a
//! power plan in memory, one GPU whose highest limit is 175 W, a stored
//! curve shaped like the experiment's table, samples the test chooses and a
//! clock the test moves. An adapter of 330 W and a reserve of 31 W: an
//! allowance of 299 W, a CPU share of 124 W, a standing cap of 3200 MHz
//! (100 W on the curve, read as 115 W with the margin of 15 %).
//! Here: the standing cap at switching on, at a start and at each change of
//! the share; a trim and the draw seen; battery and a sample without a power
//! state; somebody else replacing the value; readings that stop; the floor;
//! no share; no cap needed; a wall clock set back or forward an hour, which
//! neither stretches nor ends a wait of the governor or the clamp. No real
//! power plan is read or written.

use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::budget::{ClampStatus, CurvePoint};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::tests_budget::{
    budget_engine_over, curve_file, on_battery, on_mains, wall_ms, BudgetRig, HOUR_MS, START_MS, WHO,
};
use super::tests_power::controls_gpu;
use super::*;
use crate::budget::BUDGET_ACCOUNT;
use crate::testing::{FakeBusy, FakeControls, FakeLimit, FakeLoad, BALANCED};

/// One pass at `second`: `g0` drawing `gpu_mw`, the package `cpu`, on
/// mains.
fn pass(rig: &BudgetRig, second: u64, cpu: u32, gpu_mw: u32) -> Vec<String> {
    rig.gpu_at(Some(gpu_mw));
    rig.pass(second, on_mains(Some(cpu)))
}

/// A rig with the curve stored, a rating and a reserve, beside `g0` when
/// `gpu`; the budget still off.
fn ready(name: &str, gpu: bool) -> BudgetRig {
    let rig = BudgetRig::seeded(name, &curve_file(), gpu);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.told();
    rig
}

/// [`ready`] beside `g0`, switched on, its events read.
fn on(name: &str) -> BudgetRig {
    let rig = ready(name, true);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    rig.told();
    rig
}

#[test]
fn switching_on_sets_the_standing_cap_at_once_through_the_caps_journal_and_says_why() {
    let rig = ready("budget-clamp-on", true);
    let change = rig.engine.set_budget_enabled(true, WHO).unwrap();
    let entry = rig.engine.cpu_cap_entry().expect("the journal entry of the cap");
    assert_eq!((entry.applied_mhz, entry.who.as_str()), (3_200, BUDGET_ACCOUNT));
    assert_eq!(entry.before_mhz, [0; 3]);
    assert_eq!(rig.plan.caps(BALANCED), Some([3_200; 3]));
    let said = |part: &str| change.lines.iter().any(|line| line.contains(part));
    assert!(said("switched on by") && said("299.0 W"), "{:?}", change.lines);
    assert!(said("the CPU's share is 124.0 W") && said("175.0 W"), "{:?}", change.lines);
    assert!(said("the standing cap is 3200 MHz, where the curve gives 100.0 W, read as 115.0 W with the margin of 15 %"), "{:?}", change.lines);
    assert!(said("3200 MHz written") && said("for the adapter budget"), "{:?}", change.lines);
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!((clamp.status, clamp.cap_mhz), (ClampStatus::Holding, Some(3_200)));
    assert_eq!((clamp.gpu_limits_mw, clamp.cpu_share_mw), (Some(175_000), Some(124_000)));
    assert_eq!((clamp.standing_cap_mhz, clamp.allowance_mw), (Some(3_200), Some(299_000)));
    assert!(rig.told().iter().any(|state| state.clamp.standing_cap_mhz == Some(3_200)));
    // Within the allowance: nothing more is written, second after second.
    let writes = rig.plan.writes().len();
    for second in 0..60 {
        pass(&rig, second, 119_000, 174_000);
    }
    assert_eq!(rig.plan.writes().len(), writes);
    // Switched off: the cap is taken away.
    let change = rig.engine.set_budget_enabled(false, WHO).unwrap();
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(change.lines.iter().any(|line| line.contains("was put back")), "{:?}", change.lines);
    // Off, the clamp says what would hold if it were switched on again; it
    // holds no cap and reads no draw.
    let clamp = change.state.clamp;
    assert_eq!((clamp.status, clamp.cap_mhz, clamp.cpu_mw, clamp.gpus_mw), (ClampStatus::Off, None, None, None));
    assert_eq!((clamp.allowance_mw, clamp.cpu_share_mw, clamp.standing_cap_mhz), (Some(299_000), Some(124_000), Some(3_200)));
    for second in 60..70 {
        assert!(pass(&rig, second, 152_000, 174_000).is_empty());
    }
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    rig.finish();
}

#[test]
fn over_on_two_readings_trims_keeps_the_draw_seen_and_lowers_the_standing_cap() {
    let rig = on("budget-clamp-trim");
    // The settling seconds after the standing cap was set, then a load that
    // draws 126 W at 3200 MHz beside 175 W: 2 W over, beyond the margin.
    let mut lines = Vec::new();
    for second in 1..5 {
        lines.extend(pass(&rig, second, 126_000, 175_000));
    }
    assert_eq!(rig.cap(), Some(3_100), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("trimmed from 3200 MHz to 3100 MHz")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("drew 126.0 W at 3200 MHz")), "{lines:?}");
    // Stored as really seen, without the margin.
    assert_eq!(rig.file().curve_draw_seen_mw, [CurvePoint { cap_mhz: 3_200, mw: 126_000 }]);
    // Afterwards the standing cap is worked out with it: 3200 MHz reads as
    // 144.9 W, 3100 MHz (106.5 W) as 122.5 W, over the target of 120 W;
    // 3000 MHz (87 W) as 100.1 W. The standing cap, 3000 MHz, is below the
    // trimmed cap, and the cap goes there.
    for second in 5..20 {
        pass(&rig, second, 90_000, 175_000);
    }
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!((clamp.standing_cap_mhz, clamp.cap_mhz), (Some(3_000), Some(3_000)));
    // Never above the standing cap: an hour under the band brings nothing.
    let writes = rig.plan.writes().len();
    for second in 20..200 {
        pass(&rig, second, 40_000, 100_000);
    }
    assert_eq!(rig.plan.writes().len(), writes);
    rig.finish();
}

#[test]
fn a_change_of_the_share_sets_the_standing_cap_again_and_no_share_holds_the_floor() {
    let rig = on("budget-clamp-share");
    // A lower limit: an allowance of 239 W, a share of 64 W, a target of 60
    // W: 2100 MHz gives 51 W, read as 58.65 W; 2200 MHz 55 W, read as 63.25.
    rig.engine.set_total_draw_limit(Some(270_000), WHO).unwrap();
    let lines = pass(&rig, 5, 30_000, 40_000);
    assert_eq!(rig.cap(), Some(2_100), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("share is 64.0 W")), "{lines:?}");
    // A limit that leaves nothing for the CPU: the floor, by how much.
    rig.engine.set_total_draw_limit(Some(200_000), WHO).unwrap();
    let lines = pass(&rig, 10, 30_000, 40_000);
    assert_eq!(rig.cap(), Some(CPU_CAP_FLOOR_MHZ), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("nothing is left for the CPU")), "{lines:?}");
    let clamp = rig.engine.budget_state().clamp;
    // The floor's 26 W read as 29.9 W, and the GPU's 175 W, over an
    // allowance of 169 W.
    assert_eq!((clamp.status, clamp.over_by_mw, clamp.cpu_share_mw), (ClampStatus::AtFloor, Some(35_900), None));
    // The highest draw seen at the floor is stored.
    for second in 14..30 {
        pass(&rig, second, 30_000, 40_000);
    }
    assert_eq!(rig.file().floor_draw_seen_mw, Some(30_000));
    rig.finish();
}

#[test]
fn a_share_above_the_curve_stands_at_its_last_rise_through_the_caps_journal() {
    // No GPU: the whole allowance of 299 W is the share, above all the curve
    // reaches. The cap stands where the curve stops rising all the same.
    let rig = ready("budget-clamp-rise-end", false);
    let change = rig.engine.set_budget_enabled(true, WHO).unwrap();
    let said = |part: &str| change.lines.iter().any(|line| line.contains(part));
    assert!(said("4000 MHz, where the curve stops rising") && said("stands all the same"), "{:?}", change.lines);
    let entry = rig.engine.cpu_cap_entry().expect("the journal entry of the cap");
    assert_eq!((entry.applied_mhz, entry.who.as_str()), (4_000, BUDGET_ACCOUNT));
    assert_eq!(rig.plan.caps(BALANCED), Some([4_000; 3]));
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!((clamp.status, clamp.standing_cap_mhz, clamp.cap_mhz), (ClampStatus::Holding, Some(4_000), Some(4_000)));
    assert_eq!(clamp.cpu_share_mw, Some(299_000));
    rig.finish();
}

/// The test that would have caught the fault of the first live run: with
/// the budget on and the cap standing, samples that say battery, and
/// samples that say nothing about the power state, beside draws far under
/// the allowance and moving: `on_battery` at once, and nothing written.
#[test]
fn on_battery_or_without_a_power_state_nothing_is_written_and_the_state_says_so() {
    let rig = on("budget-clamp-battery");
    let writes = rig.plan.writes().len();
    let mut lines = Vec::new();
    for second in 1..100u32 {
        rig.gpu_at(Some(56_000));
        let cpu = Some(31_000 + second * 900);
        let sample = if second % 3 == 0 {
            on_battery(Some(-80_000), cpu, 60)
        } else {
            SystemSample { on_ac: None, ..on_mains(cpu) }
        };
        lines.extend(rig.pass(u64::from(second), sample));
        assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::OnBattery, "second {second}");
    }
    assert_eq!(rig.plan.writes().len(), writes, "{lines:?}");
    assert_eq!(rig.cap(), Some(3_200), "the standing cap stays in the mains value");
    assert!(lines.iter().any(|line| line.contains("now on battery")), "{lines:?}");
    rig.finish();
}

#[test]
fn at_a_start_with_the_budget_on_the_standing_cap_waits_for_the_first_sample_on_mains() {
    let rig = on("budget-clamp-start");
    let dir = rig.dir.clone();
    // The process ends without winding down: its cap stays in the plan,
    // and the next start puts it back.
    let mut old = rig;
    old.engine.shutdown();
    let BudgetRig { engine, plan, .. } = old;
    drop(engine);
    let (load, clock) = (FakeLoad::new(), std::sync::Arc::new(AtomicU64::new(START_MS)));
    let busy = FakeBusy::reading(Some(100.0));
    let gpus = vec![controls_gpu(&FakeControls::laptop())];
    let again = budget_engine_over(&dir, &plan, &load, &clock, &busy, gpus);
    let rig = BudgetRig::over(dir, plan, load, clock, busy, again);
    rig.engine.cpu_cap_at_start();
    let lines = rig.engine.budget_at_start();
    assert!(lines[0].contains("standing cap is 3200 MHz") && lines[0].contains("first sample on mains"), "{lines:?}");
    let writes = rig.plan.writes().len();
    for second in 0..10 {
        rig.gpu_at(Some(30_000));
        rig.pass(second, on_battery(Some(-20_000), Some(20_000), 80));
    }
    assert_eq!(rig.plan.writes().len(), writes, "nothing on battery");
    pass(&rig, 10, 20_000, 30_000);
    assert_eq!(rig.cap(), Some(3_200));
    rig.finish();
}

#[test]
fn a_value_somebody_else_replaced_is_set_again_and_a_second_time_it_lets_go() {
    let rig = on("budget-clamp-replaced");
    // Somebody else writes 2500 MHz; the watch of the cap drops the budget's.
    rig.plan.set_caps(BALANCED, [2_500; 3]);
    let watched = rig.engine.check_cpu_cap();
    assert!(watched.iter().any(|line| line.contains("dropped")), "{watched:?}");
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    // The next pass sets the standing cap again, held to theirs, which only
    // lowers.
    let lines = pass(&rig, 5, 100_000, 150_000);
    assert!(lines.iter().any(|line| line.contains("somebody else") && line.contains("again")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("already holds a cap of 2500 MHz")), "{lines:?}");
    let entry = rig.engine.cpu_cap_entry().expect("a new entry");
    assert_eq!((entry.applied_mhz, entry.before_mhz), (2_500, [2_500; 3]));
    // A second time within ten minutes: it lets go and does not fight.
    rig.plan.set_caps(BALANCED, [3_000; 3]);
    rig.engine.check_cpu_cap();
    let writes = rig.plan.writes().len();
    for second in 6..120 {
        pass(&rig, second, 152_000, 172_000);
    }
    assert_eq!(rig.plan.writes().len(), writes);
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.clamp.status, ClampStatus::LetGo);
    assert!(state.clamp.reason.unwrap().contains("rather than fight"));
    // Switched off and on again, it stands again.
    rig.engine.set_budget_enabled(false, WHO).unwrap();
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::Holding);
    rig.finish();
}

#[test]
fn readings_that_stop_let_go_and_leave_the_standing_cap_where_it_is() {
    let rig = on("budget-clamp-missing");
    let writes = rig.plan.writes().len();
    let mut lines = Vec::new();
    for second in 1..13 {
        rig.gpu_at(Some(172_000));
        lines.extend(rig.pass(second, on_mains(None)));
    }
    let state = rig.engine.budget_state();
    assert_eq!(state.clamp.status, ClampStatus::LetGo);
    assert!(state.clamp.reason.unwrap().contains("CPU package's draw"));
    assert!(lines.iter().any(|line| line.contains("the cap stays where it is (3200 MHz)")), "{lines:?}");
    assert_eq!((rig.plan.writes().len(), rig.cap()), (writes, Some(3_200)));
    // Back: steered again.
    pass(&rig, 13, 100_000, 150_000);
    assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::Holding);
    // No pass at all for ten seconds: let go on the tick, nothing written.
    rig.at(22);
    assert!(rig.engine.calibration_tick().is_empty());
    rig.at(23);
    let lines = rig.engine.calibration_tick();
    assert!(lines.iter().any(|line| line.contains("no reading has come")), "{lines:?}");
    assert_eq!((rig.plan.writes().len(), rig.cap()), (writes, Some(3_200)));
    rig.finish();
}

/// The first live curve (2026-11-25), measured while the machine held the
/// CPU to about 100 W itself: it stops rising at 3500 MHz at 93.3 W, read
/// as 107.3 W with the margin. With an allowance of 302.2 W beside a GPU
/// whose highest limit is 175 W, the share is 127.2 W (a target of 123.2
/// W), above anything the curve reaches, and the cap stands at 3500 MHz all
/// the same. A draw of 150 W seen there later, with the
/// machine in its stronger state, lowers the standing cap afterwards.
#[test]
fn the_first_live_curve_stands_where_it_stops_rising_and_a_higher_draw_seen_lowers_it() {
    let curve = [
        (1_000, 22_900),
        (1_500, 28_100),
        (2_000, 37_800),
        (2_500, 50_400),
        (3_000, 69_900),
        (3_500, 93_300),
        (4_000, 95_800),
        (4_500, 93_200),
    ]
    .into_iter()
    .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
    .collect();
    let numbers = crate::budget::BudgetFile { cpu_curve: curve, ..crate::budget::BudgetFile::default() };
    let rig = BudgetRig::seeded("budget-clamp-live-curve", &numbers, true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(27_800), WHO).unwrap();
    let change = rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(rig.cap(), Some(3_500));
    assert_eq!(rig.engine.cpu_cap_entry().unwrap().who, BUDGET_ACCOUNT);
    assert_eq!(rig.plan.caps(BALANCED), Some([3_500; 3]));
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!((clamp.allowance_mw, clamp.cpu_share_mw), (Some(302_200), Some(127_200)));
    assert_eq!(clamp.standing_cap_mhz, Some(3_500));
    let line = change.lines.iter().find(|line| line.contains("standing cap is 3500 MHz")).expect("the line");
    assert!(line.contains("where the curve stops rising, at 93.3 W, read as 107.3 W with the margin of 15 %, within the share"), "{line}");
    assert!(line.contains("it stands all the same"), "{line}");
    // The stronger state: 150 W at 3500 MHz beside the GPU at its limit.
    let mut lines = Vec::new();
    for second in 3..5 {
        lines.extend(pass(&rig, second, 150_000, 175_000));
    }
    assert!(lines.iter().any(|line| line.contains("drew 150.0 W at 3500 MHz")), "{lines:?}");
    assert_eq!(rig.file().curve_draw_seen_mw, [CurvePoint { cap_mhz: 3_500, mw: 150_000 }]);
    pass(&rig, 5, 60_000, 175_000);
    // With 150 W kept as seen at 3500 MHz the curve gives 101.9 W at 3200
    // MHz, read as 117.2 W, and 118.0 W at 3300 MHz, read as 135.7 W, over
    // the target: the standing cap is 3200 MHz, and the cap is at or below
    // it (the trim took it to 3000 MHz).
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!(clamp.standing_cap_mhz, Some(3_200));
    assert!(rig.cap().is_some_and(|cap| cap <= 3_200), "{:?}", rig.cap());
    rig.finish();
}

/// The third live curve of the day (2026-11-26), with the load as integer
/// work: it rises to 149.3 W at 4000 MHz and then falls a little, so its
/// last rise is 4000 MHz. With an allowance of 302.2 W beside a GPU whose
/// highest limit is 175 W the share is 127.2 W, a target of 123.2 W: 3300
/// MHz gives 103.1 W, read as 118.6 W with the margin of 15 %; 3400 MHz
/// gives 111.0 W, read as 127.7 W, over it. The cap stands at 3300 MHz.
#[test]
fn the_third_live_curve_stands_at_3300_mhz_with_the_margin() {
    let curve: Vec<CurvePoint> = [
        (1_000, 24_600),
        (1_500, 31_400),
        (2_000, 41_300),
        (2_500, 57_400),
        (3_000, 79_400),
        (3_500, 118_900),
        (4_000, 149_300),
        (4_500, 147_600),
        (5_000, 140_400),
    ]
    .into_iter()
    .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
    .collect();
    assert_eq!(gt_core::budget::curve_rise_end_mhz(&curve), Some(4_000));
    let numbers = crate::budget::BudgetFile { cpu_curve: curve, ..crate::budget::BudgetFile::default() };
    let rig = BudgetRig::seeded("budget-clamp-third-curve", &numbers, true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(27_800), WHO).unwrap();
    let change = rig.engine.set_budget_enabled(true, WHO).unwrap();
    let entry = rig.engine.cpu_cap_entry().expect("the journal entry of the cap");
    assert_eq!((entry.applied_mhz, entry.who.as_str()), (3_300, BUDGET_ACCOUNT));
    assert_eq!(rig.plan.caps(BALANCED), Some([3_300; 3]));
    let clamp = rig.engine.budget_state().clamp;
    assert_eq!((clamp.status, clamp.cap_mhz), (ClampStatus::Holding, Some(3_300)));
    assert_eq!((clamp.allowance_mw, clamp.gpu_limits_mw), (Some(302_200), Some(175_000)));
    assert_eq!((clamp.cpu_share_mw, clamp.standing_cap_mhz), (Some(127_200), Some(3_300)));
    let line = change.lines.iter().find(|line| line.contains("standing cap is 3300 MHz")).expect("the line");
    assert!(line.contains("the CPU's share is 127.2 W"), "{line}");
    assert!(line.contains("where the curve gives 103.1 W, read as 118.6 W with the margin of 15 %"), "{line}");
    rig.finish();
}

/// The governor counts the seconds a reading is missing by the clock that
/// never goes back: a wall clock set back an hour does not keep it steering
/// without readings for an hour, and one set forward an hour does not make
/// it let go at once. The tick without a pass counts the same way.
#[test]
fn a_wall_clock_set_back_or_forward_neither_stretches_nor_ends_the_wait_for_a_missing_reading() {
    for (name, shift) in [("budget-clamp-wall-missing-back", -HOUR_MS), ("budget-clamp-wall-missing-forward", HOUR_MS)] {
        let mut rig = on(name);
        let wall = rig.part_wall();
        let writes = rig.plan.writes().len();
        // A complete reading at second 1; then none of the package's draw,
        // the wall clock set by an hour at second 4.
        pass(&rig, 1, 100_000, 150_000);
        for second in 2..=12 {
            wall.store(wall_ms(second, 4, shift), Ordering::SeqCst);
            rig.gpu_at(Some(150_000));
            rig.pass(second, on_mains(None));
            let status = rig.engine.budget_state().clamp.status;
            // Ten seconds after the last complete reading, at 11, and not before.
            assert_eq!(status == ClampStatus::LetGo, second >= 11, "{name}, second {second}: {status:?}");
        }
        // Back at 13: steered again. Then no pass at all, the wall clock set
        // by another hour the same way: let go on the tick at 23, not before.
        wall.store(wall_ms(13, 4, shift), Ordering::SeqCst);
        pass(&rig, 13, 100_000, 150_000);
        assert_eq!(rig.engine.budget_state().clamp.status, ClampStatus::Holding, "{name}");
        wall.store(wall_ms(22, 0, 2 * shift), Ordering::SeqCst);
        rig.at(22);
        assert!(rig.engine.calibration_tick().is_empty(), "{name}");
        wall.store(wall_ms(23, 0, 2 * shift), Ordering::SeqCst);
        rig.at(23);
        let lines = rig.engine.calibration_tick();
        assert!(lines.iter().any(|line| line.contains("no reading has come")), "{name}: {lines:?}");
        assert_eq!((rig.plan.writes().len(), rig.cap()), (writes, Some(3_200)), "{name}");
        rig.finish();
    }
}

/// The ten minutes within which a second loss of the cap stops the clamp
/// are counted by the clock that never goes back: a wall clock set forward
/// an hour between the two losses does not end them.
#[test]
fn a_wall_clock_set_forward_does_not_end_the_ten_minutes_within_which_a_second_loss_stops_the_clamp() {
    let mut rig = on("budget-clamp-wall-fight");
    let wall = rig.part_wall();
    rig.plan.set_caps(BALANCED, [2_500; 3]);
    rig.engine.check_cpu_cap();
    let lines = pass(&rig, 5, 100_000, 150_000);
    assert!(lines.iter().any(|line| line.contains("somebody else") && line.contains("again")), "{lines:?}");
    // An hour later by the wall clock, a second later by the clock that
    // never goes back: the second loss.
    wall.store(wall_ms(6, 6, HOUR_MS), Ordering::SeqCst);
    rig.plan.set_caps(BALANCED, [3_000; 3]);
    rig.engine.check_cpu_cap();
    let writes = rig.plan.writes().len();
    for second in 6..60 {
        wall.store(wall_ms(second, 6, HOUR_MS), Ordering::SeqCst);
        pass(&rig, second, 152_000, 172_000);
    }
    assert_eq!(rig.plan.writes().len(), writes);
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.clamp.status, ClampStatus::LetGo);
    assert!(state.clamp.reason.unwrap().contains("rather than fight"));
    rig.finish();
}

/// The GPUs' highest limits are read afresh every ten seconds of the clock
/// that never goes back: a wall clock set back an hour does not stop the
/// reads for an hour, and one set forward does not make every pass read.
#[test]
fn the_gpus_limits_are_read_afresh_by_the_clock_that_never_goes_back() {
    let mut reads = Vec::new();
    for (name, shift) in [
        ("budget-clamp-wall-limits", 0),
        ("budget-clamp-wall-limits-back", -HOUR_MS),
        ("budget-clamp-wall-limits-forward", HOUR_MS),
    ] {
        let power = FakeLimit::laptop_power();
        let controls = FakeControls::laptop().with(power.clone());
        let mut rig = BudgetRig::seeded_over(name, &curve_file(), Some(&controls));
        rig.engine.set_adapter_rating(Some(330_000)).unwrap();
        rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
        rig.engine.set_budget_enabled(true, WHO).unwrap();
        let wall = rig.part_wall();
        // The seconds at which the passes read the limits.
        let mut read_at = Vec::new();
        for second in 1..=60 {
            wall.store(wall_ms(second, 15, shift), Ordering::SeqCst);
            let before = power.reads();
            pass(&rig, second, 100_000, 150_000);
            if power.reads() > before {
                read_at.push(second);
            }
        }
        reads.push(read_at);
        rig.finish();
    }
    // Read at switching on, then every ten seconds from it: at 10, 20, ...
    // 60, whatever the wall clock did at 15.
    let every_ten = vec![10, 20, 30, 40, 50, 60];
    assert_eq!(reads, vec![every_ten.clone(), every_ten.clone(), every_ten]);
}

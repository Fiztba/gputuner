//! A search for less power, on a simulated GPU whose speed and power follow
//! its curve, its voltage limit and its power limit.

use gt_core::GpuState;

use super::*;
use crate::testing::{switched_off, FakeWindows};

fn rig(name: &str, free_w: u32) -> Rig {
    let mut rig = Rig::new(name);
    (rig.goal, rig.free_w) = (SearchGoal::Quieter, Some(free_w));
    rig
}

/// The speed at the GPU's own settings and with what is applied, and the
/// power of both in watts.
fn measured(rig: &Rig) -> ((u32, u32), (u32, u32)) {
    let free_w = rig.free_w.unwrap();
    let watts = |(khz, mw): (u32, u32)| (khz, mw / 1000);
    let tuned = watts(rig.hw.works_at(free_w));
    rig.engine.revert(&id()).unwrap();
    (watts(rig.hw.works_at(free_w)), tuned)
}

#[test]
fn a_gpu_held_by_its_power_does_the_same_with_less_of_it() {
    let mut rig = rig("quiet-power", 250);
    let result = rig.search(&limited(180, 20, Does::Resets));
    assert_eq!(result.outcome, SearchOutcome::Found, "{}", result.detail);
    assert_eq!((result.goal, result.offset_khz), (SearchGoal::Quieter, Some(120 * MHZ)));
    // Raised by 120, the curve reaches the GPU's own 2400 MHz here.
    assert_eq!(result.limit_uv, Some(1_160_000));
    let limit = result.power_limit_mw.expect("a power limit");
    let comparisons = rig.tried(TestKind::Comparison);
    assert!((2..=3).contains(&comparisons.len()) && comparisons.iter().all(|&o| o == 120), "{comparisons:?}");
    assert_eq!(rig.tried(TestKind::Stability), [120]);
    assert_eq!(rig.steps.last(), Some(&(TestKind::Stability, 120)), "nothing after the proof");
    let watts = limit / 1000;
    let says = format!(
        "+120 MHz with a voltage limit of 1160 mV and a power limit of {watts} W held for 20 min; at full \
         load it draws {watts} W instead of 175 W and is "
    );
    assert!(result.detail.starts_with(&says), "{}", result.detail);

    let quiet = rig.profile("Auto-tuned quiet");
    assert_eq!((result.profile.as_ref(), quiet.state), (Some(&quiet.id), ProfileState::OnTrial));
    let shape = VfShapeSetting { offset_khz: 120 * MHZ, limit_uv: Some(1_160_000) };
    let values = TuningValues { vf_curve: Some(shape.into()), power_limit_mw: Some(limit), ..TuningValues::default() };
    assert_eq!(quiet.values, values);
    assert_eq!(quiet.tests.stability.clone().unwrap().outcome, TestOutcome::Passed);
    let compared = quiet.tests.comparison.clone().unwrap().comparison.unwrap();
    assert_eq!(compared.power_tune_mw, Some(limit), "the one with just these values");
    assert_eq!(rig.hw.holds(), (120, i64::from(watts)));

    let ((own_khz, own_w), (khz, w)) = measured(&rig);
    assert_eq!((own_w, w), (175, watts));
    // Five percent of clock are about four of voltage, and seven of power.
    assert!((162..=165).contains(&w), "{w} W");
    assert!(khz.abs_diff(own_khz) * 200 <= own_khz, "{khz} is half a percent of {own_khz} at most");
    rig.finish();
}

#[test]
fn a_gpu_held_back_by_heat_is_not_compared_with_itself_when_it_is_cooler() {
    let mut rig = rig("quiet-heat", 250);
    rig.heats = true;
    let result = rig.search(&limited(180, 20, Does::Resets));
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(120 * MHZ)), "{}", result.detail);
    let watts = result.power_limit_mw.expect("a power limit") / 1000;
    assert!((160..=168).contains(&watts), "{watts} W");
    // Not the 192 W its own settings drew beside it.
    assert!(result.detail.contains(&format!("draws {watts} W instead of 175 W")), "{}", result.detail);
    let quiet = rig.profile("Auto-tuned quiet");
    let compared = quiet.tests.comparison.clone().unwrap();
    let found = compared.comparison.unwrap();
    assert_eq!((found.power_own_mw, found.power_tune_mw), (Some(175_000), Some(watts * 1000)));
    assert!(found.full.hundredths.abs() <= 50 && !compared.detail.is_empty(), "{found:?}");
    rig.finish();
}

#[test]
fn a_gpu_held_by_its_clock_gets_a_voltage_limit_alone() {
    // 120 W at its highest clock, far below its power limit.
    let mut rig = rig("quiet-clock", 120);
    let result = rig.search(&limited(180, 20, Does::Wrong));
    assert_eq!(result.outcome, SearchOutcome::Found, "{}", result.detail);
    assert_eq!((result.limit_uv, result.power_limit_mw), (Some(1_160_000), None));
    assert_eq!(rig.tried(TestKind::Comparison), [120], "one says it all");
    assert_eq!(rig.profile("Auto-tuned quiet").values.power_limit_mw, None);
    let ((own_khz, own_w), (khz, w)) = measured(&rig);
    assert_eq!((own_khz, khz, own_w, w), (2_400_000, 2_400_000, 120, 114));
    rig.finish();
}

#[test]
fn a_power_limit_that_is_applied_is_searched_anew_and_the_rest_stays() {
    let mut rig = rig("quiet-beside", 250);
    let mine = rig.with_a_profile();
    let result = rig.search(&limited(180, 20, Does::Resets));
    assert_eq!(result.outcome, SearchOutcome::Found, "{}", result.detail);
    // Against the GPU's own 175 W, not the 150 W that were applied.
    assert!(result.detail.contains("instead of 175 W"), "{}", result.detail);
    let quiet = rig.profile("Auto-tuned quiet").values;
    assert_eq!((quiet.fans, quiet.power_limit_mw), (mine.values.fans, result.power_limit_mw));
    assert_ne!(quiet.power_limit_mw, Some(150_000));
    assert_eq!(rig.profile("Mine").state, ProfileState::Kept);
    rig.engine.revert(&id()).unwrap();

    // Stopped on the way, it comes back.
    rig.engine.apply_profile(&id(), &mine.id, ApplyLevel::Tune).unwrap();
    let stopped = rig.search(&|kind, _, at| {
        if kind == TestKind::Stability && at == 30 { Does::IsStopped } else { Does::Works }
    });
    assert_eq!((stopped.outcome, rig.hw.holds()), (SearchOutcome::Stopped, (45, 150)));
    rig.finish();
}

#[test]
fn a_failure_on_the_way_has_a_lower_curve_fitted_anew() {
    // A reset while it is fitted at 240, and one late in the proof at 180.
    let mut rig = rig("quiet-failures", 250);
    let result = rig.search(&|kind, offset, at| match (kind, offset) {
        (TestKind::Check, 300..) if at == 20 => Does::Resets,
        (TestKind::Comparison, 240) if at > 100 => Does::Resets,
        (TestKind::Stability, 180) if at == 700 => Does::Resets,
        _ => Does::Works,
    });
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(150 * MHZ)), "{}", result.detail);
    let stages: Vec<_> = result.failures.iter().map(|one| (one.offset_khz / MHZ, one.stage)).collect();
    assert_eq!(stages, [(300, SearchStage::Climbing), (240, SearchStage::Fitting), (180, SearchStage::Proving)]);
    // Each is kept with the limits it failed with.
    let limits: Vec<_> = result.failures.iter().map(|one| (one.limit_uv, one.power_limit_mw.is_some())).collect();
    assert_eq!(limits, [(None, false), (Some(1_130_000), false), (Some(1_145_000), true)]);
    // Every reset lowered the limit the GPU has of its own; it is back.
    let ((own_khz, own_w), (khz, w)) = measured(&rig);
    assert_eq!((own_w, Some(w * 1000)), (175, result.power_limit_mw));
    assert!(khz.abs_diff(own_khz) * 200 <= own_khz && w * 100 <= own_w * 97, "{khz} of {own_khz}, {w} W");
    rig.finish();
}

#[test]
fn what_would_save_nothing_is_not_proved() {
    // The same power and the same speed whatever is applied.
    let mut rig = Rig::new("quiet-nothing");
    (rig.goal, rig.speed) = (SearchGoal::Quieter, 1_000);
    let result = rig.search(&limited(180, 20, Does::Wrong));
    assert_eq!(result.outcome, SearchOutcome::Nothing);
    assert_eq!(result.detail, "no setting with +120 MHz was as fast for less power");
    assert!(rig.tried(TestKind::Stability).is_empty());
    assert_eq!((rig.hw.holds(), rig.engine.profiles().len()), ((0, 175), 0));
    rig.finish();
}

#[test]
fn a_gpu_that_goes_no_faster_still_climbs_for_a_lower_voltage() {
    // Its clock never rises above its own.
    let mut rig = rig("quiet-flat", 120);
    rig.most_khz = 2_400_000;
    let result = rig.search(&limited(180, 20, Does::Wrong));
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(120 * MHZ)));
    rig.finish();
}

#[test]
fn one_the_machine_went_down_under_is_gone_on_with_as_what_it_was() {
    let mut rig = rig("quiet-down", 250);
    let search = rig.begin();
    let came = rig.run(search, &|kind, offset, at| match kind {
        TestKind::Check if offset == 240 && at == 20 => Does::Resets,
        TestKind::Stability if at == 900 => Does::EndsHere,
        _ => Does::Works,
    });
    assert!(matches!(came, Came::Away));
    let (mut rig, _) = rig.restarted(TUESDAY);
    let left = rig.engine.search_state().left.expect("it can be gone on with");
    assert_eq!((left.goal, left.offset_khz), (SearchGoal::Quieter, 180 * MHZ));
    // Not as another one.
    rig.goal = SearchGoal::Faster;
    assert!(rig.try_begin(true).unwrap_err().to_string().contains("no search to go on with"));
    rig.goal = SearchGoal::Quieter;
    let (search, _) = rig.try_begin(true).unwrap();
    let result = rig.went(search, &|_, _, _| Does::Works);
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(120 * MHZ)), "{}", result.detail);
    assert!(result.power_limit_mw.is_some());
    rig.finish();
}

#[test]
fn a_gpu_whose_power_cannot_be_read_is_refused_at_the_start() {
    let rig = rig("quiet-unread", 250);
    rig.hw.reads.store(false, Ordering::SeqCst);
    let unread = |rig: &Rig| {
        let newest = rig.engine.history(&id(), None, 10);
        newest.len() == 10 && newest.iter().all(|sample| sample.power_mw.is_none())
    };
    for _ in 0..200 {
        if unread(&rig) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(unread(&rig));
    match rig.try_begin(false) {
        Err(SearchError::NotAvailable(why)) => assert!(why.contains("how much power"), "{why}"),
        other => panic!("{:?}", other.map(|(id, _)| id)),
    }
    rig.finish();
}

#[test]
fn a_gpu_that_is_switched_off_is_not_refused_for_its_missing_readings() {
    let mut rig = rig("quiet-asleep", 250);
    let windows = FakeWindows::shared();
    windows.set("g0", switched_off());
    rig.engine.use_windows_facts(windows);
    let asleep = |rig: &Rig| {
        let newest = rig.engine.history(&id(), None, 10);
        newest.len() == 10 && newest.iter().all(|sample| sample.state == GpuState::PoweredDown)
    };
    for _ in 0..200 {
        if asleep(&rig) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(asleep(&rig));
    assert!(rig.engine.history(&id(), None, 10).iter().all(|sample| sample.power_mw.is_none()));
    rig.try_begin(false).unwrap();
    rig.finish();
}

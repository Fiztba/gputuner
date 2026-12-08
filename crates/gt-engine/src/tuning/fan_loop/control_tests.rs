//! The loop's wants, sample by sample: the curve and its late fall, the
//! guard in every mode, the target controller's rules. Pure.

use gt_core::{FanCurve, FanPoint, FanSetting};

use super::*;

const LIMIT: i64 = 87_000;

fn curve() -> FanSetting {
    let points = [
        FanPoint { temp_mc: 40_000, percent: 30 },
        FanPoint { temp_mc: 60_000, percent: 55 },
        FanPoint { temp_mc: 80_000, percent: 100 },
    ];
    FanSetting::Curve { points: FanCurve::new(&points).unwrap() }
}

fn target(floor: Option<u32>) -> FanSetting {
    FanSetting::Target { temp_mc: 70_000, floor_percent: floor }
}

/// Round numbers for the target's rules: 3 % a degree of change, 0.1 % a
/// second a degree (the contract's starting values). The numbers the loop
/// runs on ([`GAINS`]) are judged by `family_tests.rs`.
const ROUND: Gains = Gains { kp_mp: 3_000, ki_mp: 100, fall_mp: 2_000, deadband_c: 1, max_dt_s: 5 };

/// A loop over a card of 30 to 100 %, first at `first` % at 50 C.
fn core(setting: FanSetting, first: u32) -> Core {
    Core::with_gains(setting, (30, 100), LIMIT, first, Some(50_000), ROUND)
}

#[test]
fn the_numbers_the_loop_runs_on_keep_the_contracts_shape() {
    // Still within a degree, never falling faster than 2 % a second, and
    // never counting more than five seconds; the two gains were settled
    // against the simulated family.
    assert_eq!((GAINS.deadband_c, GAINS.fall_mp, GAINS.max_dt_s), (1, 2_000, 5));
    assert_eq!(Core::new(target(None), (30, 100), LIMIT, 50, None).gains, GAINS);
}

/// Steps through `temps` (whole degrees), a second apart from `at`;
/// returns the speeds wanted.
fn steps(core: &mut Core, at: &mut u64, temps: &[i64]) -> Vec<u32> {
    temps
        .iter()
        .map(|c| {
            *at += 1_000;
            core.step(c * 1_000, *at).percent
        })
        .collect()
}

#[test]
fn a_curve_is_read_at_and_between_its_points_and_level_outside_them() {
    let mut loop_ = Core::with_gains(curve(), (30, 100), LIMIT, 30, Some(40_000), ROUND);
    let mut at = 0;
    assert_eq!(steps(&mut loop_, &mut at, &[40, 50, 60, 70, 80, 90]), [30, 43, 55, 78, 100, 100]);
    // The apply's sample counts as the temperature before the first step:
    // from 50 C, 40 C is read at 43 C.
    let mut from_50 = core(curve(), 43);
    assert_eq!(steps(&mut from_50, &mut at, &[40]), [34]);
    let mut cold = core(curve(), 30);
    assert_eq!(steps(&mut cold, &mut at, &[10]), [30], "level below the first point");
}

#[test]
fn a_curve_rises_at_once_and_falls_late_by_three_degrees() {
    let mut loop_ = core(curve(), 43);
    let mut at = 0;
    // Up at once.
    assert_eq!(steps(&mut loop_, &mut at, &[50, 60]), [43, 55]);
    // Down: read at most 3 C above the measured temperature.
    assert_eq!(steps(&mut loop_, &mut at, &[59, 58, 57]), [55, 55, 55], "held at 60 C");
    assert_eq!(steps(&mut loop_, &mut at, &[56]), [54], "read at 59 C");
    assert_eq!(steps(&mut loop_, &mut at, &[50]), [46], "read at 53 C");
}

#[test]
fn a_temperature_that_flickers_by_a_degree_moves_neither_a_curve_nor_a_target() {
    let mut at = 0;
    let mut loop_ = core(curve(), 55);
    steps(&mut loop_, &mut at, &[60]);
    let flicker = [59, 60, 59, 60, 61, 60, 61, 60];
    let speeds = steps(&mut loop_, &mut at, &flicker);
    // 61 C rises at once by one point of the curve (57 %) and the flicker
    // around it holds it: one change in all.
    let changes = speeds.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(changes <= 1, "{speeds:?}");
    let mut held = core(curve(), 55);
    steps(&mut held, &mut at, &[60]);
    assert!(steps(&mut held, &mut at, &[59, 60, 59, 60, 59]).iter().all(|s| *s == 55));

    // A target within one degree of the temperature holds still.
    let mut tgt = core(target(None), 50);
    assert!(steps(&mut tgt, &mut at, &[70, 71, 69, 70, 71, 70, 69]).iter().all(|s| *s == 50));
}

#[test]
fn a_target_rises_with_the_error_falls_at_most_two_percent_a_second_and_stays_in_its_range() {
    let mut at = 0;
    let mut tgt = core(target(Some(40)), 50);
    // 5 C over: the integral alone at first (no error before), 0.5 % a
    // second.
    assert_eq!(steps(&mut tgt, &mut at, &[75]), [51]);
    // The error grows by 3 C: 9 % for the change and 0.8 % for the error.
    assert_eq!(steps(&mut tgt, &mut at, &[78]), [60]);
    // Far under the target: down by 2 % a second, never more.
    let down = steps(&mut tgt, &mut at, &[50, 50, 50]);
    assert_eq!(down, [58, 56, 54]);
    // Down to the floor and no further.
    let speeds = steps(&mut tgt, &mut at, &[50; 20]);
    assert_eq!(*speeds.last().unwrap(), 40);
    // Up to the card's maximum and no further.
    let mut hot = core(target(None), 95);
    assert_eq!(*steps(&mut hot, &mut at, &[80; 60]).last().unwrap(), 100);
    // A floor outside the range is kept inside it.
    let mut low = Core::with_gains(target(Some(10)), (30, 100), LIMIT, 30, None, ROUND);
    assert_eq!(steps(&mut low, &mut at, &[40, 40]), [30, 30]);
}

#[test]
fn a_target_counts_whole_seconds_between_samples_at_most_five_and_forgets_after_a_gap() {
    let mut tgt = core(target(None), 50);
    // The first step counts one second.
    assert_eq!(tgt.step(80_000, 10_000).percent, 51);
    // Three seconds later: 3 s of a 10 C error, and no change of error.
    assert_eq!(tgt.step(80_000, 13_000).percent, 54);
    // A gap of a minute counts five seconds, and the error before is
    // forgotten: no proportional part for the 5 C it fell.
    assert_eq!(tgt.step(75_000, 73_000).percent, 57);
    // Less than a second counts one: 0.5 %, from 56.5 % to 57 %.
    assert_eq!(tgt.step(75_000, 73_400).percent, 57);
    assert_eq!(tgt.step(75_000, 74_400).percent, 58);
}

#[test]
fn the_guard_takes_hold_at_the_degree_holds_and_lets_go_after_ten_cool_samples() {
    let mut at = 0;
    let mut fixed = core(FanSetting::Fixed { percent: 40 }, 40);
    assert_eq!(steps(&mut fixed, &mut at, &[81]), [40], "81 C is under 82 C");
    at += 1_000;
    let took = fixed.step(82_000, at);
    assert_eq!(took, Wanted { percent: 100, guard: Some(GuardEvent::TookHold { temp_mc: 82_000, limit_mc: LIMIT }) });
    // Holding: between the two marks, and once at or below 77 C, for nine
    // samples.
    assert_eq!(steps(&mut fixed, &mut at, &[80, 78, 77, 76, 77, 75, 70, 70, 70, 70]), [100; 10]);
    // A sample above 77 C starts the count again.
    assert_eq!(steps(&mut fixed, &mut at, &[78]), [100]);
    assert_eq!(steps(&mut fixed, &mut at, &[77; 9]), [100; 9]);
    at += 1_000;
    let let_go = fixed.step(77_000, at);
    assert_eq!(let_go, Wanted { percent: 40, guard: Some(GuardEvent::LetGo { temp_mc: 77_000, limit_mc: LIMIT }) });
    assert_eq!(fixed.guard.times, 1);
    // A sample without a temperature counts nothing towards letting go.
    steps(&mut fixed, &mut at, &[85]);
    steps(&mut fixed, &mut at, &[70; 9]);
    fixed.missed();
    assert_eq!(steps(&mut fixed, &mut at, &[70]), [100], "the count began again");
    assert_eq!(fixed.guard.times, 2);
}

#[test]
fn after_the_guard_each_mode_goes_on_as_the_contract_says() {
    let mut at = 0;
    // A curve is read at the measured temperature, not at the held one.
    let mut c = core(curve(), 55);
    steps(&mut c, &mut at, &[82]);
    let back = steps(&mut c, &mut at, &[60; 10]);
    assert_eq!(*back.last().unwrap(), 55);
    // A target goes on from maximum, falling slowly.
    let mut t = core(target(None), 50);
    steps(&mut t, &mut at, &[83]);
    let back = steps(&mut t, &mut at, &[60; 10]);
    assert_eq!(*back.last().unwrap(), 100, "let go at maximum");
    // 10 C under: 1 % a second at first (no error before), then 1 % again.
    assert_eq!(steps(&mut t, &mut at, &[60, 60]), [99, 98]);
}

#[test]
fn a_limit_that_changes_moves_the_guard_with_it() {
    let mut at = 0;
    let mut fixed = core(FanSetting::Fixed { percent: 40 }, 40);
    assert_eq!(steps(&mut fixed, &mut at, &[78]), [40]);
    fixed.set_limit(83_000);
    assert_eq!(fixed.limit_mc(), 83_000);
    assert_eq!(steps(&mut fixed, &mut at, &[78]), [100], "within 5 C of the new limit");
    // It lets go at 73 C now.
    assert_eq!(steps(&mut fixed, &mut at, &[74; 10]), [100; 10]);
    assert_eq!(*steps(&mut fixed, &mut at, &[73; 10]).last().unwrap(), 40);
}

#[test]
fn a_fixed_speed_that_trips_the_guard_again_and_again_is_counted_each_time() {
    let mut at = 0;
    let mut fixed = core(FanSetting::Fixed { percent: 35 }, 35);
    let mut events = Vec::new();
    for _ in 0..3 {
        for c in std::iter::once(84).chain(std::iter::repeat_n(70, 10)) {
            at += 1_000;
            events.extend(fixed.step(c * 1_000, at).guard);
        }
    }
    assert_eq!(fixed.guard.times, 3);
    let took = events.iter().filter(|e| matches!(e, GuardEvent::TookHold { .. })).count();
    let let_go = events.iter().filter(|e| matches!(e, GuardEvent::LetGo { .. })).count();
    assert_eq!((took, let_go), (3, 3), "each once: {events:?}");
}

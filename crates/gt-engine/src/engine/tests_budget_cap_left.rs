//! A curve's calibration whose raise of the cap is refused before anything
//! is written (the plan's own lower cap, a plan that cannot be read): the
//! cap the calibration set must not be left in the power plan or in the
//! cap's journal, or the outcome says so with what puts it back. Fakes
//! throughout: a power plan in memory, a load that makes none, a clock the
//! test moves. No real power plan is read or written.

use gt_core::budget::{CalibrationStep, CurvePoint};
use gt_core::cpu_cap::ClassCaps;

use super::tests_budget::{laptop_draw, on_mains, BudgetRig, WHO};
use super::tests_budget_curve::drive_curve;
use crate::testing::BALANCED;

/// Drives a curve on `rig` from `from` until it is over, a pass a second as
/// [`drive_curve`] does, and calls `before` with each second before its
/// pass. Returns the second the run ended.
pub(super) fn drive_with(rig: &BudgetRig, from: u64, before: impl Fn(u64)) -> u64 {
    for second in from..400 {
        before(second);
        rig.pass(second, on_mains(Some(laptop_draw(rig.cap()))));
        if !rig.engine.calibration_under_way() {
            return second;
        }
    }
    panic!("the calibration never ended")
}

/// A rig whose plan holds `before` on mains when the curve's calibration
/// starts (the user's own "Maximum processor frequency"), with the run
/// started at second 0.
pub(super) fn plan_held(name: &str, before: ClassCaps) -> BudgetRig {
    let rig = BudgetRig::new(name);
    rig.plan.set_caps(BALANCED, before);
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    rig
}

#[test]
fn a_raise_above_the_plans_own_cap_ends_the_curve_there_and_leaves_the_plan_as_it_was() {
    // Every class at 3000 MHz; and a class with no cap beside two at 3000.
    for before in [[3_000; 3], [3_000, 0, 3_000]] {
        let rig = plan_held("budget-cap-left-plan", before);
        let writes = rig.watch_writes();
        let (lines, second) = drive_curve(&rig, 1, laptop_draw, None);
        // Five points (1000 to 3000 MHz); the raise to 3500 MHz is refused
        // before it is written, at the end of the fifth.
        assert_eq!(second, 8 + 4 * 6, "{lines:?}");
        // The raises, and a put-back only where a class held no cap before
        // (a plan at 3000 MHz everywhere already holds what it held).
        let caps: Vec<u32> = writes.lock().unwrap().iter().map(|(cap, _)| *cap).collect();
        let put_back = if before == [3_000; 3] { 0 } else { 1 };
        assert_eq!(caps.len(), 4 + put_back, "{caps:?}");
        assert_eq!(caps[..4], [1_500, 2_000, 2_500, 3_000]);
        // No entry of the calibration's, and the plan exactly as before.
        assert_eq!(rig.engine.cpu_cap_entry(), None, "{before:?}");
        assert_eq!(rig.plan.caps(BALANCED), Some(before));
        assert!(!rig.load.running());
        // The curve ends well there, with what was measured, and says why.
        let state = rig.engine.budget_state();
        assert_eq!(state.calibration, None);
        assert_eq!(state.cpu_curve.len(), 5);
        assert_eq!(state.cpu_curve.last(), Some(&CurvePoint { cap_mhz: 3_000, mw: 87_000 }));
        let outcome = state.last_calibration.unwrap();
        assert!(outcome.stored, "{}", outcome.text);
        assert!(
            outcome.text.contains(
                "the power plan's own maximum processor frequency, 3000 MHz, is below the next \
                 point's 3500 MHz"
            ),
            "{}",
            outcome.text
        );
        // Nothing stands in the way of the next calibration.
        rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
        rig.engine.cancel_calibration(WHO);
        assert_eq!(rig.plan.caps(BALANCED), Some(before));
        assert_eq!(rig.engine.cpu_cap_entry(), None);
        rig.finish();
    }
}

#[test]
fn a_plans_own_cap_below_three_points_stores_nothing_and_says_why() {
    // 1800 MHz: the raise to 2000 MHz is refused after two points.
    let rig = plan_held("budget-cap-left-short", [1_800; 3]);
    drive_curve(&rig, 1, laptop_draw, None);
    let state = rig.engine.budget_state();
    let outcome = state.last_calibration.unwrap();
    assert!(!outcome.stored);
    assert!(
        outcome.text.contains("1800 MHz") && outcome.text.contains("at least three are needed"),
        "{}",
        outcome.text
    );
    assert_eq!(state.cpu_curve.len(), 0);
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([1_800; 3]));
    rig.finish();
}

#[test]
fn a_raise_refused_before_its_write_for_another_reason_still_puts_the_cap_back() {
    // The active plan cannot be read when the cap is to go from 1500 to
    // 2000 MHz (second 14): refused before anything is written.
    let rig = plan_held("budget-cap-left-active", [0; 3]);
    let second = drive_with(&rig, 1, |second| {
        if second == 14 {
            rig.plan.fail_active(Some("the call failed"));
        }
    });
    assert_eq!(second, 14);
    let outcome = rig.engine.budget_state().last_calibration.unwrap();
    assert!(
        !outcome.stored && outcome.text.contains("active power plan cannot be read"),
        "{}",
        outcome.text
    );
    assert_eq!(rig.engine.cpu_cap_entry(), None, "no entry of the calibration's is left");
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]), "no cap of 1500 MHz is left");
    assert!(!rig.load.running());
    rig.plan.fail_active(None);
    rig.finish();
}

#[test]
fn a_cap_that_cannot_be_put_back_at_the_end_is_said_with_what_puts_it_back() {
    // The plan's caps cannot be read from the raise to 2000 MHz on: the
    // raise is refused, and so is the put-back.
    let rig = plan_held("budget-cap-left-unread", [0; 3]);
    drive_with(&rig, 1, |second| {
        if second == 14 {
            rig.plan.fail_reads(Some("the call failed"));
        }
    });
    let outcome = rig.engine.budget_state().last_calibration.unwrap();
    let text = &outcome.text;
    assert!(!outcome.stored);
    assert!(
        text.contains("the cap of 1500 MHz it set on the processor's frequency could not be put back")
            && text.contains("clear the cap on the processor's frequency")
            && text.contains("the stop of the service and its next start put it back"),
        "{text}"
    );
    assert!(!rig.load.running());
    // Its entry stays, under the calibration's account, and the next start
    // says whose it is and what to do.
    let entry = rig.engine.cpu_cap_entry().expect("the entry stays");
    let account = format!("the calibration of the CPU minimum, for {WHO}");
    assert_eq!((entry.applied_mhz, entry.who), (1_500, account));
    rig.plan.fail_reads(None);
    rig.pass(30, on_mains(Some(16_000)));
    let error = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap_err();
    let said = error.to_string();
    assert!(said.contains("an earlier calibration set") && said.contains("1500 MHz"), "{said}");
    // Clearing it puts back what the plan held.
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    rig.finish();
}

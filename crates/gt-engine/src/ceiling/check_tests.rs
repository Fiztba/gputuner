//! The verdict of the check after the driver loaded, from snapshots and
//! reads made up in memory. Nothing is read or written.

use gt_core::{MapFieldKind, PlannedValue, PowerPolicyRole, TouchedField};

use super::*;
use crate::testing::fake_policies;

/// The snapshot of [`fake_policies`]: board power 5, 150 and 175 W (policy
/// 0), core rail 1 mA, 189 A and 189 A (policy 1).
fn before() -> Vec<PowerPolicyEntry> {
    fake_policies().policies
}

/// A value written to the maximum of `policy`, from `factory` to `value`.
fn written(policy: u32, unit: PowerPolicyUnit, factory: u32, value: u32) -> PlannedValue {
    let role =
        if policy == 0 { PowerPolicyRole::TotalBoardPower } else { PowerPolicyRole::CoreRail };
    PlannedValue {
        name: format!("romOverride0{policy}"),
        data_hex: "00".into(),
        touches: TouchedField { policy, role, unit, field: MapFieldKind::Maximum, factory },
        value,
    }
}

fn the_proof() -> Vec<PlannedValue> {
    vec![written(0, PowerPolicyUnit::Milliwatt, 175_000, 174_000)]
}

/// The snapshot with the maximum of `policy` read as `max`.
fn with_max(policy: usize, max: u32) -> Vec<PowerPolicyEntry> {
    let mut now = before();
    now[policy].max_raw = Some(max);
    now
}

#[test]
fn exactly_the_planned_change_passes_and_says_its_numbers() {
    let found = judge_check(&before(), &the_proof(), &with_max(0, 174_000));
    assert_eq!(found.verdict, Verdict::Passed, "{}", found.text);
    assert_eq!(
        found.text,
        "The check after the driver loaded passed: the maximum of policy 0 (total board power) \
         reads 174.0 W, as written (175.0 W in the firmware); every other minimum, default and \
         maximum of the 2 policies reads as before, and no policy appeared or went."
    );
}

#[test]
fn a_maximum_that_did_not_move_is_ineffective() {
    let found = judge_check(&before(), &the_proof(), &before());
    assert_eq!(found.verdict, Verdict::NotMoved);
    assert!(found.text.contains("the maximum of policy 0 (total board power) still reads 175.0 W, where 174.0 W was written"), "{}", found.text);
    assert!(found.text.ends_with("Nothing else moved."), "{}", found.text);
}

#[test]
fn a_third_value_is_unexpected() {
    let found = judge_check(&before(), &the_proof(), &with_max(0, 170_000));
    assert_eq!(found.verdict, Verdict::Unexpected);
    assert!(found.text.contains("the maximum of policy 0 (total board power) reads 170.0 W, where 174.0 W was written and 175.0 W was there before"), "{}", found.text);
}

#[test]
fn another_field_that_moved_is_unexpected() {
    let mut now = with_max(0, 174_000);
    now[0].default_raw = Some(149_000);
    let found = judge_check(&before(), &the_proof(), &now);
    assert_eq!(found.verdict, Verdict::Unexpected);
    assert!(found.text.contains("the default of policy 0 (total board power) reads 149.0 W, where it read 150.0 W before"), "{}", found.text);
    assert!(found.text.contains("Also: the maximum of policy 0 (total board power) reads 174.0 W, as written"), "{}", found.text);
    // A field of another policy, in its own unit.
    let mut now = with_max(0, 174_000);
    now[1].min_raw = Some(2);
    let found = judge_check(&before(), &the_proof(), &now);
    assert_eq!(found.verdict, Verdict::Unexpected);
    assert!(found.text.contains("the minimum of policy 1 (core rail) reads 0.002 A, where it read 0.001 A before"), "{}", found.text);
}

#[test]
fn a_policy_that_went_or_appeared_is_unexpected() {
    let mut now = with_max(0, 174_000);
    now.pop();
    let found = judge_check(&before(), &the_proof(), &now);
    assert_eq!(found.verdict, Verdict::Unexpected);
    assert!(found.text.contains("policy 1 (core rail) is no longer reported"), "{}", found.text);
    let mut now = with_max(0, 174_000);
    let mut extra = now[1];
    extra.index = 7;
    extra.role = PowerPolicyRole::Other;
    now.push(extra);
    let found = judge_check(&before(), &the_proof(), &now);
    assert_eq!(found.verdict, Verdict::Unexpected);
    assert!(found.text.contains("policy 7 is reported, which was not there before"), "{}", found.text);
}

#[test]
fn several_touched_fields_with_one_not_moved_are_ineffective() {
    let values = vec![
        written(0, PowerPolicyUnit::Milliwatt, 175_000, 250_000),
        written(1, PowerPolicyUnit::Milliampere, 189_000, 270_000),
    ];
    let both = {
        let mut now = with_max(0, 250_000);
        now[1].max_raw = Some(270_000);
        now
    };
    assert_eq!(judge_check(&before(), &values, &both).verdict, Verdict::Passed);
    let found = judge_check(&before(), &values, &with_max(0, 250_000));
    assert_eq!(found.verdict, Verdict::NotMoved);
    assert!(found.text.contains("the maximum of policy 1 (core rail) still reads 189.0 A, where 270.0 A was written"), "{}", found.text);
    assert!(found.text.contains("Moved as written: the maximum of policy 0 (total board power) reads 250.0 W"), "{}", found.text);
}

#[test]
fn a_policys_own_limit_is_no_difference() {
    let mut now = with_max(0, 174_000);
    now[0].current_raw = Some(120_000);
    now[1].current_raw = None;
    assert_eq!(judge_check(&before(), &the_proof(), &now).verdict, Verdict::Passed);
}

#[test]
fn the_platform_controller_is_said_before_and_after() {
    let reading = |target| PlatformPowerReading {
        envelope_mw: Some(305_000),
        target_mw: Some(target),
        target_low_mw: Some(150_000),
        target_high_mw: Some(target),
    };
    let text = platform_words(Some(&reading(175_000)), Some(&reading(174_000)), Some(174_000));
    assert_eq!(
        text,
        "The platform power controller's values were envelope 305.0 W, GPU target 175.0 W, lower \
         value 150.0 W, upper value 175.0 W when the override was written, and are envelope \
         305.0 W, GPU target 174.0 W, lower value 150.0 W, upper value 174.0 W now. The enforced \
         limit is 174.0 W now."
    );
    let same = platform_words(Some(&reading(175_000)), Some(&reading(175_000)), None);
    assert!(same.starts_with("The platform power controller's values are as they were"), "{same}");
    assert!(same.ends_with("The enforced limit could not be read now."), "{same}");
    let none = platform_words(None, None, Some(1_000));
    assert_eq!(none, "No platform power controller was read, then or now. The enforced limit is 1.0 W now.");
}

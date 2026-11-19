//! The decisions about the platform controller's GPU target, by themselves.
//! Nothing is read or written.

use super::*;

const F: u32 = 175_000;

#[test]
fn above_the_factory_maximum_with_nothing_recorded_the_target_is_raised_and_recorded() {
    let plan = plan_for_limit(180_000, F, None, Some(175_000));
    assert_eq!(plan, TargetPlan { write: Some(180_000), before: Some(175_000) });
    // One milliwatt above is above.
    let plan = plan_for_limit(F + 1, F, None, Some(175_000));
    assert_eq!(plan, TargetPlan { write: Some(F + 1), before: Some(175_000) });
    // A target that reads the limit already is recorded and not written.
    let plan = plan_for_limit(180_000, F, None, Some(180_000));
    assert_eq!(plan, TargetPlan { write: None, before: Some(180_000) });
}

#[test]
fn at_or_below_the_factory_maximum_with_nothing_recorded_nothing_is_done() {
    for limit in [F, 150_000, 5_000] {
        let plan = plan_for_limit(limit, F, None, Some(175_000));
        assert_eq!(plan, TargetPlan { write: None, before: None }, "{limit}");
        // Not even when the target reads above it: that is the hold's.
        let plan = plan_for_limit(limit, F, None, Some(190_000));
        assert_eq!(plan, TargetPlan { write: None, before: None }, "{limit}");
    }
}

#[test]
fn with_a_target_recorded_it_stays_and_the_target_follows_the_limit_or_goes_back() {
    let recorded = Some(175_000);
    // Higher, and lower but above the factory maximum: the new limit.
    let plan = plan_for_limit(190_000, F, recorded, Some(180_000));
    assert_eq!(plan, TargetPlan { write: Some(190_000), before: recorded });
    let plan = plan_for_limit(178_000, F, recorded, Some(180_000));
    assert_eq!(plan, TargetPlan { write: Some(178_000), before: recorded });
    // The same limit again: the target reads it, and is not written.
    let plan = plan_for_limit(180_000, F, recorded, Some(180_000));
    assert_eq!(plan, TargetPlan { write: None, before: recorded });
    // At or below the factory maximum: back to the recorded value.
    for limit in [F, 160_000] {
        let plan = plan_for_limit(limit, F, recorded, Some(180_000));
        assert_eq!(plan, TargetPlan { write: Some(175_000), before: recorded }, "{limit}");
        let plan = plan_for_limit(limit, F, recorded, Some(175_000));
        assert_eq!(plan, TargetPlan { write: None, before: recorded }, "already back: {limit}");
    }
    // A target that cannot be read now is written all the same: its
    // read-back then says what is wrong.
    let plan = plan_for_limit(190_000, F, recorded, None);
    assert_eq!(plan, TargetPlan { write: Some(190_000), before: recorded });
    let plan = plan_for_limit(160_000, F, recorded, None);
    assert_eq!(plan, TargetPlan { write: Some(175_000), before: recorded });
}

#[test]
fn on_a_machine_without_a_controller_nothing_is_ever_done() {
    for limit in [190_000, F, 160_000] {
        let plan = plan_for_limit(limit, F, None, None);
        assert_eq!(plan, TargetPlan { write: None, before: None }, "{limit}");
    }
    assert_eq!(plan_for_put_back(None, None), None);
}

#[test]
fn a_put_back_writes_the_recorded_target_unless_it_reads_it_already() {
    assert_eq!(plan_for_put_back(Some(175_000), Some(190_000)), Some(175_000));
    assert_eq!(plan_for_put_back(Some(175_000), None), Some(175_000), "not readable: written");
    assert_eq!(plan_for_put_back(Some(175_000), Some(175_000)), None);
    assert_eq!(plan_for_put_back(None, Some(190_000)), None, "nothing recorded: left alone");
}

#[test]
fn a_raise_is_never_above_the_platform_budget_or_the_reported_maximum() {
    assert_eq!(raise_refused(180_000, Some(305_000), Some(185_000)), None);
    assert_eq!(raise_refused(185_000, Some(185_000), Some(185_000)), None, "equal is allowed");
    assert_eq!(
        raise_refused(190_000, Some(185_000), Some(200_000)).as_deref(),
        Some(
            "nothing was applied: the power limit of 190.0 W needs the platform controller's GPU \
             target raised to it, and that lies above the platform power budget of 185.0 W, which \
             the target is never written above"
        )
    );
    assert_eq!(
        raise_refused(190_000, Some(305_000), Some(185_000)).as_deref(),
        Some(
            "nothing was applied: the power limit of 190.0 W lies above the maximum of 185.0 W the \
             driver reports for it now, and the platform controller's GPU target is never written \
             above that"
        )
    );
    assert!(raise_refused(180_000, None, Some(185_000)).unwrap().contains("could not be read"));
    assert!(raise_refused(180_000, Some(305_000), None).unwrap().contains("could not be read"));
}

#[test]
fn a_target_fault_names_the_target_and_both_numbers() {
    let fault = TargetFault::Mismatch { wanted: 180_000, found: Ok(175_000) };
    assert_eq!(
        fault.to_string(),
        "the platform controller's GPU target was written as 180.0 W but reads back as 175.0 W"
    );
    let fault = TargetFault::Call {
        wanted: 180_000,
        error: GpuError::other("refused"),
        found: Ok(175_000),
    };
    assert_eq!(
        fault.to_string(),
        "the platform controller's GPU target could not be set to 180.0 W (the driver did not \
         accept the write: refused), and it reads 175.0 W"
    );
}

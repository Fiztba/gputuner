//! Which values of the power limit and the platform power budget an apply
//! accepts: each in its own range and on its step, and nothing across the
//! two. A refusal writes nothing. On fake controls; no hardware is touched.

use gt_core::{TuningState, TuningValues};

use super::tests_power::{both, power, power_rig, power_rig_over, BUDGET, LIMIT};
use super::tests_tuning::{id, tuning_events};
use super::*;
use crate::testing::{FakeControls, FakeLimit};
use crate::tuning::store::JOURNAL_FILE;
use crate::tuning::TuningError;

#[test]
fn a_power_value_is_accepted_on_the_grid_or_when_the_hardware_reports_it() {
    let rig = power_rig("power-values");
    let events = rig.engine.subscribe_events();
    let refused = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    let limit = |mw: u32| power(Some(mw), None);
    let budget = |mw: u32| power(None, Some(mw));
    // The power limit: below the minimum, above the factory maximum, and
    // not a whole watt.
    refused(limit(4_000), "4.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit");
    refused(limit(176_000), "176.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit");
    refused(limit(150_500), "150.5 W is not a whole multiple of 1.0 W, the step of the power limit");
    refused(limit(0), "0.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit");
    // The budget: above what was there, and not a whole watt.
    refused(
        budget(306_000),
        "306.0 W is outside the 175.0 W to 305.0 W this GPU allows for the platform power budget",
    );
    refused(
        budget(200_500),
        "200.5 W is not a whole multiple of 1.0 W, the step of the platform power budget",
    );
    // Nothing was written, no journal was started, and nobody was told.
    assert!(rig.controls.writes().is_empty());
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert_eq!(rig.state(), TuningState::none(id()));
    assert!(tuning_events(&events).is_empty());
    assert_eq!(rig.control(LIMIT).state, CapabilityState::Unverified, "a refusal is not a failed write");

    // The ends of the range, and whole watts between them, are applied.
    for mw in [5_000, 6_000, 174_000, 175_000] {
        assert_eq!(rig.apply(limit(mw)).unwrap().state.applied, Some(limit(mw)), "{mw}");
    }
    rig.engine.revert(&id()).unwrap();
    rig.finish();

    // What the hardware itself reports for the power limit is accepted off
    // the grid: its minimum, its default and its maximum.
    let odd = FakeLimit::power(5_500, 150_500, 174_500, 174_500);
    let rig = power_rig_over("power-values-odd", FakeControls::laptop().with(odd));
    assert_eq!(rig.control(LIMIT).max, Some(174_500));
    for mw in [5_500, 150_500, 174_500] {
        rig.apply(limit(mw)).unwrap();
    }
    let error = rig.apply(limit(6_500)).unwrap_err();
    assert_eq!(error.to_string(), "6.5 W is not a whole multiple of 1.0 W, the step of the power limit");
    rig.engine.revert(&id()).unwrap();
    // The highest budget is what was there, whatever the grid.
    rig.controls.budget().set_current(304_500);
    rig.apply(budget(250_000)).unwrap();
    assert_eq!(rig.control(BUDGET).max, Some(304_500), "what the journal recorded as before");
    rig.apply(budget(304_500)).unwrap();
    let error = rig.apply(budget(303_500)).unwrap_err();
    assert!(error.to_string().starts_with("303.5 W is not a whole multiple"), "{error}");
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, budget(304_500));
    rig.finish();
}

#[test]
fn the_budget_goes_down_to_the_minimum_the_backend_reports_for_it_and_no_further() {
    let rig = power_rig("power-budget-floor");
    let refused = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    // The range comes from the budget's own reading: the controller's GPU
    // target, 175 W, up to what was there.
    let budget = rig.control(BUDGET);
    assert_eq!((budget.min, budget.max, budget.step), (Some(175_000), Some(305_000), Some(1_000)));
    // Below it: refused before anything is written, with both numbers.
    refused(
        power(None, Some(174_000)),
        "174.0 W is outside the 175.0 W to 305.0 W this GPU allows for the platform power budget",
    );
    // Named with a power limit that is fine: the budget is still judged on
    // its own, and the whole request is refused.
    refused(
        both(100_000, 150_000),
        "150.0 W is outside the 175.0 W to 305.0 W this GPU allows for the platform power budget",
    );
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    // The minimum itself is accepted.
    rig.apply(power(None, Some(175_000))).unwrap();
    assert_eq!(rig.held(), (Some(175_000), Some(175_000)));
    rig.engine.revert(&id()).unwrap();
    rig.finish();

    // A minimum off the whole-watt grid is accepted as it is; the grid
    // holds above it.
    let odd = FakeLimit::budget_over(174_500, 305_000);
    let rig = power_rig_over("power-budget-floor-odd", FakeControls::laptop().with(odd));
    assert_eq!(rig.control(BUDGET).min, Some(174_500));
    rig.apply(power(None, Some(174_500))).unwrap();
    assert_eq!(rig.held().1, Some(174_500));
    let error = rig.apply(power(None, Some(175_500))).unwrap_err();
    assert_eq!(
        error.to_string(),
        "175.5 W is not a whole multiple of 1.0 W, the step of the platform power budget"
    );
    let error = rig.apply(power(None, Some(174_000))).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(None, Some(305_000)));
    rig.finish();
}

#[test]
fn a_power_limit_above_the_budget_in_force_is_accepted_alone_and_with_a_budget() {
    // A controller whose GPU target is 100 W, with an envelope of 150 W in
    // force: below the power limit's own range.
    let controls = FakeControls::laptop().with(FakeLimit::budget_over(100_000, 150_000));
    controls.power_limit().set_current(120_000);
    let rig = power_rig_over("power-above-budget", controls);
    // The power limit's range is its own: up to its factory maximum,
    // whatever the budget holds.
    let limit = rig.control(LIMIT);
    assert_eq!((limit.min, limit.max), (Some(5_000), Some(175_000)), "not capped by the budget");
    // Alone, above the budget in force: accepted.
    rig.apply(power(Some(170_000), None)).unwrap();
    assert_eq!(rig.held(), (Some(170_000), Some(150_000)));
    // Together with a budget lower still, in one request: each in its own
    // range, and both are applied in the fixed order.
    rig.controls.forget_writes();
    let applied = rig.apply(both(175_000, 120_000)).unwrap();
    assert_eq!(applied.state.applied, Some(both(175_000, 120_000)));
    assert_eq!(rig.controls.writes(), [(LIMIT, 175_000), (BUDGET, 120_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(120_000)));
    // What clients are shown is each control's own range.
    let (limit, budget) = (rig.control(LIMIT), rig.control(BUDGET));
    assert_eq!((limit.min, limit.max), (Some(5_000), Some(175_000)));
    assert_eq!((budget.min, budget.max), (Some(100_000), Some(150_000)), "back up to what was there");
    // The power limit's own maximum still holds.
    let error = rig.apply(both(176_000, 120_000)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "176.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit"
    );
    // Put back in the fixed order too.
    rig.controls.forget_writes();
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, both(120_000, 150_000));
    assert_eq!(rig.controls.writes(), [(LIMIT, 120_000), (BUDGET, 150_000)]);
    assert_eq!(rig.held(), (Some(120_000), Some(150_000)));
    rig.finish();
}

#[test]
fn a_budget_that_reads_back_as_the_controllers_floor_is_put_back_with_both_numbers() {
    // The backend reports a lower minimum than the controller keeps: the
    // engine lets 170 W through, and the controller answers with success
    // and holds its floor of 175 W.
    let controls = FakeControls::laptop().with(FakeLimit::budget_over(150_000, 305_000));
    controls.keep_budget_floor(Some(175_000));
    let rig = power_rig_over("power-budget-floor-readback", controls);
    let events = rig.engine.subscribe_events();
    let error = rig.apply(power(None, Some(170_000))).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let text = "the platform power budget was written as 170.0 W but reads back as 175.0 W; it was \
                put back and nothing stays applied";
    assert_eq!(error.to_string(), text);
    assert_eq!(rig.controls.writes(), [(BUDGET, 170_000), (BUDGET, 305_000)], "written back");
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    let state = rig.state();
    assert_eq!(state.status, gt_core::TuningStatus::None);
    assert_eq!(state.last_incident.as_ref().map(|incident| incident.detail.as_str()), Some(text));
    assert_eq!(tuning_events(&events), [state]);
    assert!(rig.journal().entries.is_empty());
    // The budget is read-only for the rest of this run; the power limit is
    // not held back by it.
    let budget = rig.control(BUDGET);
    assert_eq!(budget.state, CapabilityState::ReadOnly);
    assert!(budget.note.unwrap().contains(text));
    rig.apply(power(Some(150_000), None)).unwrap();
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_budget_whose_minimum_is_not_reported_is_read_only_and_says_why() {
    let controls = FakeControls::laptop().with(FakeLimit::budget(305_000));
    let rig = power_rig_over("power-budget-no-floor", controls);
    let budget = rig.control(BUDGET);
    let reason = "the lowest platform power budget the platform controller takes is not known, \
                  so it is not changed here";
    assert_eq!(budget.state, CapabilityState::ReadOnly);
    assert_eq!(budget.note.as_deref(), Some(reason));
    assert_eq!((budget.min, budget.max, budget.step), (None, Some(305_000), None));
    assert_eq!(budget.current, Some(305_000), "it can still be read");
    let error = rig.apply(power(None, Some(250_000))).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert_eq!(error.to_string(), format!("the platform power budget cannot be changed here: {reason}"));
    // With it, the power limit is not applied either; alone it is.
    assert!(matches!(rig.apply(both(150_000, 250_000)), Err(TuningError::NotAvailable(_))));
    assert!(rig.controls.writes().is_empty());
    rig.apply(power(Some(150_000), None)).unwrap();
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_control_that_cannot_be_written_or_read_refuses_the_whole_request() {
    let rig = power_rig("power-not-writable");
    let not_available = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    // No way to write the power limit on this machine.
    rig.controls.power_limit().set_writable(false);
    assert_eq!(rig.control(LIMIT).state, CapabilityState::ReadOnly);
    let no_way = "the power limit cannot be changed here: this build has no way to set it on \
                  this machine";
    not_available(power(Some(150_000), None), no_way);
    // The budget is not written either when it is asked for with it.
    not_available(both(150_000, 250_000), no_way);
    rig.controls.power_limit().set_writable(true);
    // The power limit cannot be read. The budget does not depend on it,
    // and is checked on its own.
    rig.controls.power_limit().fail_reads(Some(GpuError::DeviceNotFound));
    not_available(
        power(Some(150_000), None),
        "the power limit cannot be changed here: its current value could not be read: GPU not \
         found",
    );
    let budget = rig.control(BUDGET);
    assert_eq!((budget.state, budget.min), (CapabilityState::Unverified, Some(175_000)));
    rig.controls.power_limit().fail_reads(None);
    // A range the driver does not report.
    rig.controls.power_limit().set_range(None, None, None);
    not_available(
        power(Some(150_000), None),
        "the power limit cannot be changed here: the driver does not report its range",
    );
    rig.controls.power_limit().set_range(Some(5_000), Some(150_000), Some(175_000));
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    // And after all that both still work.
    rig.apply(both(150_000, 250_000)).unwrap();
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

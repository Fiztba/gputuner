//! The power limit and the platform power budget when a write goes wrong:
//! what was written is put back in the fixed order, and the journal says
//! what the hardware holds when not everything could be put back. On fake
//! controls; no hardware is touched.

use gt_core::{IncidentKind, TuningState, TuningStatus};

use super::tests_power::{both, power, power_rig, PowerRig, BUDGET, LIMIT};
use super::tests_tuning::id;
use super::*;
use crate::tuning::TuningError;

fn refused_by_driver() -> GpuError {
    GpuError::vendor_call("NVAPI", -5)
}

const REFUSED: &str = "the driver did not accept the write (NVAPI failed with vendor status -5)";

/// Checks that nothing is claimed as applied after a failed apply, and that
/// `kind` with `detail` is the newest incident, in memory and on disk.
fn nothing_is_claimed(rig: &PowerRig, kind: IncidentKind, detail: &str) {
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    assert!(state.applied.is_none() && state.before.is_none());
    let incident = state.last_incident.expect("the failure is recorded");
    assert_eq!((incident.kind, incident.detail.as_str()), (kind, detail));
    let journal = rig.journal();
    assert!(journal.entries.is_empty(), "the journal is closed: {journal:?}");
    assert_eq!(journal.incident(&id()), Some(&incident));
}

#[test]
fn when_the_second_write_is_refused_the_first_is_put_back() {
    let rig = power_rig("power-refused-second");
    rig.controls.budget().fail_next_writes(1, refused_by_driver());
    let error = rig.apply(both(100_000, 200_000)).unwrap_err();
    assert!(matches!(&error, TuningError::Backend(e) if *e == refused_by_driver()), "{error:?}");
    // The limit is written first; the budget never moved, so only the limit
    // is written back.
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (BUDGET, 200_000), (LIMIT, 175_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    let detail = format!(
        "the platform power budget could not be set to 200.0 W: {REFUSED}; what was there before \
         was put back and nothing stays applied"
    );
    nothing_is_claimed(&rig, IncidentKind::ApplyFailed, &detail);
    // The control that failed is read-only for this run. The other one read
    // back, but an apply that failed confirms nothing.
    assert_eq!(rig.control(BUDGET).state, CapabilityState::ReadOnly);
    assert_eq!(rig.control(LIMIT).state, CapabilityState::Unverified);
    assert!(rig.confirmed().writes.is_empty());
    // The power limit can still be set by itself.
    rig.apply(power(Some(150_000), None)).unwrap();
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn when_the_first_write_is_refused_nothing_was_changed() {
    let rig = power_rig("power-refused-first");
    rig.controls.power_limit().fail_next_writes(1, refused_by_driver());
    let error = rig.apply(both(100_000, 200_000)).unwrap_err();
    assert!(matches!(error, TuningError::Backend(_)), "{error:?}");
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000)], "the budget was never written");
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    let detail = format!(
        "the power limit could not be set to 100.0 W: {REFUSED}; nothing was changed and nothing \
         stays applied"
    );
    nothing_is_claimed(&rig, IncidentKind::ApplyFailed, &detail);
    rig.finish();
}

#[test]
fn a_budget_that_lands_on_another_value_is_put_back_after_the_power_limit() {
    let rig = power_rig("power-misplaced-budget");
    rig.controls.budget().next_write_lands_on(190_000);
    let error = rig.apply(both(100_000, 200_000)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let text = "the platform power budget was written as 200.0 W but reads back as 190.0 W; it \
                was put back and nothing stays applied";
    assert_eq!(error.to_string(), text);
    // Both had moved. They go back in the fixed order as well.
    assert_eq!(
        rig.controls.writes(),
        [(LIMIT, 100_000), (BUDGET, 200_000), (LIMIT, 175_000), (BUDGET, 305_000)]
    );
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    nothing_is_claimed(&rig, IncidentKind::ApplyFailed, text);
    rig.finish();
}

#[test]
fn a_failure_on_top_of_an_apply_goes_back_to_the_first_before_of_every_control() {
    let rig = power_rig("power-fail-on-top");
    rig.apply(both(100_000, 200_000)).unwrap();
    rig.written();
    // A later apply names the power limit only, and does not read back.
    rig.controls.power_limit().next_write_lands_on(110_000);
    let error = rig.apply(power(Some(120_000), None)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    // Nothing stays applied: not the 100 W and 200 W of the earlier apply
    // either. The limit goes back first, then the budget.
    assert_eq!(rig.written(), [(LIMIT, 120_000), (LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    let text = "the power limit was written as 120.0 W but reads back as 110.0 W; it was put back \
                and nothing stays applied";
    nothing_is_claimed(&rig, IncidentKind::ApplyFailed, text);
    rig.finish();
}

#[test]
fn when_the_way_back_fails_too_the_sentence_names_the_control_that_is_stuck() {
    // The budget's write is refused, and so is the write that would put the
    // power limit back.
    let rig = power_rig("power-stuck");
    rig.controls.budget().fail_next_writes(1, refused_by_driver());
    let limit = rig.controls.power_limit();
    rig.controls.budget().on_write(move |_| limit.fail_next_writes(1, refused_by_driver()));
    let error = rig.apply(both(100_000, 200_000)).unwrap_err();
    // Not the driver's refusal alone: what stays applied is the answer.
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (BUDGET, 200_000), (LIMIT, 175_000)]);
    assert_eq!(rig.held(), (Some(100_000), Some(305_000)), "the power limit is stuck where it was put");
    let detail = format!(
        "the platform power budget could not be set to 200.0 W: {REFUSED}; the power limit could \
         not be put back to 175.0 W: {REFUSED}; what was applied may still be in place (the \
         power limit of 100.0 W): it stays applied in part, is watched, and putting back what was \
         there before (a revert) can be tried again"
    );
    assert_eq!(error.to_string(), detail);
    // The entry stays for the power limit, which is not back; the budget,
    // which never moved, is no longer named.
    applied_in_part(&rig, IncidentKind::PutBackFailed, &detail, power(Some(100_000), None), power(Some(175_000), None));
    rig.controls.budget().on_write(|_| {});
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(Some(175_000), None));
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert!(rig.journal().entries.is_empty());
    rig.finish();

    // On top of an earlier apply: the power limit does not read back, and
    // the budget, which goes back after it, is refused. The power limit is
    // back all the same; the sentence names the budget only.
    let rig = power_rig("power-stuck-on-top");
    rig.apply(both(100_000, 200_000)).unwrap();
    rig.written();
    rig.controls.power_limit().next_write_lands_on(110_000);
    rig.controls.budget().fail_next_writes(1, refused_by_driver());
    let error = rig.apply(power(Some(120_000), None)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(rig.written(), [(LIMIT, 120_000), (LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(200_000)));
    let detail = format!(
        "the power limit was written as 120.0 W but reads back as 110.0 W; the platform power \
         budget could not be put back to 305.0 W: {REFUSED}; what was applied may still be in \
         place (the platform power budget of 200.0 W): it stays applied in part, is watched, and \
         putting back what was there before (a revert) can be tried again"
    );
    assert_eq!(error.to_string(), detail, "the client's answer says it too");
    // The entry stays for the budget of the earlier apply; the power limit
    // is back and no longer named.
    applied_in_part(&rig, IncidentKind::PutBackFailed, &detail, power(None, Some(200_000)), power(None, Some(305_000)));
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(None, Some(305_000)));
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    rig.finish();
}

/// Checks that after a failed apply whose put-back failed too, the entry
/// stays for what is not back (`applied`, over `before`), in memory and on
/// disk, with `kind` and `detail` as the newest incident; and that the watch
/// finds it in place and leaves it.
fn applied_in_part(
    rig: &PowerRig,
    kind: IncidentKind,
    detail: &str,
    applied: gt_core::TuningValues,
    before: gt_core::TuningValues,
) {
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(applied), Some(before)));
    let incident = state.last_incident.clone().expect("the failure is recorded");
    assert_eq!((incident.kind, incident.detail.as_str()), (kind, detail));
    let journal = rig.journal();
    let entry = journal.entry(&id()).expect("the entry stays");
    assert_eq!((entry.applied, entry.before), (applied, before));
    assert_eq!(journal.incident(&id()), Some(&incident));
    assert!(rig.engine.check_applied().is_empty(), "in place, and watched");
    assert_eq!(rig.state(), state);
}

#[test]
fn a_revert_that_gets_part_of_the_way_keeps_the_entry_for_what_is_left() {
    let rig = power_rig("power-revert-partly");
    rig.apply(both(100_000, 200_000)).unwrap();
    rig.written();
    let events = rig.engine.subscribe_events();
    // The power limit goes back; the budget's write is refused.
    rig.controls.budget().fail_next_writes(1, refused_by_driver());
    let error = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(&error, TuningError::Backend(e) if *e == refused_by_driver()), "{error:?}");
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(200_000)));

    // The entry stays for the budget, and no longer names the power limit:
    // that one is back, and is not applied any more.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.applied, Some(power(None, Some(200_000))));
    assert_eq!(state.before, Some(power(None, Some(305_000))));
    let incident = state.last_incident.clone().expect("the failure is recorded");
    assert_eq!(incident.kind, IncidentKind::PutBackFailed);
    assert_eq!(
        incident.detail,
        format!(
            "the platform power budget could not be put back to 305.0 W: {REFUSED}; what was \
             applied may still be in place"
        )
    );
    let journal = rig.journal();
    let entry = journal.entry(&id()).expect("the entry stays");
    assert_eq!((entry.applied, entry.before), (power(None, Some(200_000)), power(None, Some(305_000))));
    assert_eq!(super::tests_tuning::tuning_events(&events), [state.clone()]);
    let (limit, budget) = (rig.control(LIMIT), rig.control(BUDGET));
    assert_eq!((budget.state, budget.applied), (CapabilityState::ReadOnly, Some(200_000)));
    assert_eq!((limit.applied, limit.current), (None, Some(175_000)));

    // The watch reads what is still applied, and does not take the power
    // limit that was put back for a value that was dropped.
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.state(), state);
    // The revert can be tried again, and finishes the job.
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, power(None, Some(305_000)));
    assert_eq!(rig.written(), [(BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_revert_whose_first_write_fails_leaves_the_entry_as_it_was() {
    let rig = power_rig("power-revert-stuck");
    let applied = rig.apply(both(100_000, 200_000)).unwrap().state;
    rig.written();
    rig.controls.power_limit().fail_next_writes(1, refused_by_driver());
    let error = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(error, TuningError::Backend(_)), "{error:?}");
    // The power limit goes first and is refused: the budget is not tried.
    assert_eq!(rig.written(), [(LIMIT, 175_000)]);
    assert_eq!(rig.held(), (Some(100_000), Some(200_000)));
    let state = rig.state();
    assert_eq!((state.status, state.applied, state.before), (applied.status, applied.applied, applied.before));
    assert_eq!(
        state.last_incident.unwrap().detail,
        format!(
            "the power limit could not be put back to 175.0 W: {REFUSED}; what was applied may \
             still be in place; the platform power budget was not put back either"
        )
    );
    assert_eq!(rig.journal().entry(&id()).unwrap().applied, both(100_000, 200_000));
    assert!(rig.engine.check_applied().is_empty(), "both are still applied, and watched");
    // A revert is never refused for a control's state.
    assert_eq!(rig.control(LIMIT).state, CapabilityState::ReadOnly);
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, both(175_000, 305_000));
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.state(), TuningState { last_incident: rig.state().last_incident, ..TuningState::none(id()) });
    rig.finish();
}

#[test]
fn a_put_back_writes_only_what_is_not_back_already() {
    let rig = power_rig("power-partly-back");
    rig.apply(both(100_000, 200_000)).unwrap();
    rig.written();
    // The platform has put its own budget back in the meantime.
    rig.controls.budget().set_current(305_000);
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, both(175_000, 305_000));
    assert_eq!(rig.written(), [(LIMIT, 175_000)], "the budget needed no write");
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    // Everything already back: nothing is written at all.
    rig.apply(both(100_000, 200_000)).unwrap();
    rig.written();
    rig.controls.power_limit().set_current(175_000);
    rig.controls.budget().set_current(305_000);
    rig.engine.revert(&id()).unwrap();
    assert!(rig.written().is_empty());
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_power_limit_outside_the_range_the_gpu_reports_now_is_not_written_even_to_put_it_back() {
    let rig = power_rig("power-range-moved");
    rig.apply(both(100_000, 200_000)).unwrap();
    rig.written();
    // The range the driver reports no longer holds what was there before.
    rig.controls.power_limit().set_range(Some(5_000), Some(150_000), Some(150_000));
    let error = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the power limit could not be put back to 175.0 W: 175.0 W is outside the 5.0 W to \
         150.0 W the GPU reports now, so it was not written; what was applied may still be in \
         place; the platform power budget was not put back either"
    );
    // Nothing was sent to the driver, for either control.
    assert!(rig.written().is_empty());
    assert_eq!(rig.state().applied, Some(both(100_000, 200_000)), "the entry stays");
    // With the range back, the revert goes through.
    rig.controls.power_limit().set_range(Some(5_000), Some(150_000), Some(175_000));
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, both(175_000, 305_000));
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    rig.finish();
}

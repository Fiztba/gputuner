//! The hold through the engine: at start before the check, on a tick after
//! a driver reset, nothing when nothing is needed, beside an apply and a
//! revert, and three failures in a row. On the fake backend (see
//! `tests_ceiling_path`): no registry value is created, changed or deleted
//! anywhere, and no hardware is touched.

use gt_core::{CapabilityState, ControlId, GpuError, MapError, OverrideStatus, TuningStatus, TuningValues};

use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY};
use super::tests_override_after::THURSDAY;
use crate::ceiling::journal::Closing;

fn power_limit(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

#[test]
fn at_start_the_power_limit_is_held_before_the_check_and_nothing_is_applied() {
    let mut machine = Machine::new("hold-start");
    machine.ceiling_written();
    let lines = machine.boot(THURSDAY, 200_000);
    let first = lines.iter().position(|line| line.contains("this is the first run of Windows")).expect("the decision");
    let held = lines.iter().position(|line| line.contains("it was written at 175.0 W and reads back so")).expect("the hold");
    assert!(first < held, "the decisions first, then the hold: {lines:?}");
    assert!(machine.journal().check.is_none() && machine.journal().first_run_in_progress());
    assert_eq!(machine.limit.writes(), [175_000]);
    assert_eq!(machine.limit.current(), Some(175_000));
    // Not an apply: nothing applied, nothing journalled, nothing confirmed
    // or made read-only.
    let state = machine.engine().tuning_state(&id());
    assert_eq!((state.status, state.applied), (TuningStatus::None, None));
    let journal = crate::tuning::store::load_journal(&machine.dir, &super::tests::test_trust()).unwrap();
    assert!(journal.entry(&id()).is_none(), "nothing in the tuning journal");
    let controls = machine.engine().controls(&id()).unwrap();
    let limit = controls.iter().find(|control| control.id == ControlId::PowerLimit).unwrap();
    assert_eq!(limit.state, CapabilityState::Unverified, "{limit:?}");
    assert_eq!((limit.current, limit.applied, limit.max), (Some(175_000), None, Some(175_000)));
}

#[test]
fn a_tick_after_a_driver_reset_holds_again_and_a_tick_with_nothing_to_do_does_nothing() {
    let mut machine = Machine::new("hold-reset");
    machine.ceiling_on_trial();
    let writes = machine.limit.writes().len();
    // Nothing needed: nothing written, nothing logged.
    for _ in 0..3 {
        assert!(machine.hold().is_empty());
    }
    assert_eq!(machine.limit.writes().len(), writes);
    // A driver reset drops the policy's own limit: it reads the raised
    // maximum again, and the next tick holds it.
    machine.limit.drop_own_limit();
    assert_eq!(machine.limit.current(), Some(200_000));
    let lines = machine.hold();
    assert_eq!(lines, ["override on GPU g0: the power limit read 200.0 W, above the factory maximum of 175.0 W, while a power ceiling of GPUTuner's is in force and no power limit is applied; it was written at 175.0 W and reads back so"]);
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.hold().is_empty());
}

/// The key cannot be read (the backend's read fails) while the override
/// is on trial and the driver reports the maximum this app wrote. Until
/// 2026-12-02 the status was then `unknown` and nothing was held for as
/// long as the key could not be read.
#[test]
fn a_key_that_cannot_be_read_does_not_stop_the_hold_of_the_written_maximum() {
    let mut machine = Machine::new("hold-key-unread");
    machine.ceiling_on_trial();
    let deletes = machine.ceiling.deletes().len();
    machine.ceiling.fail_key(GpuError::other("the key cannot be opened"));
    assert_eq!(machine.state().status, OverrideStatus::Unknown);
    machine.limit.drop_own_limit();
    let lines = machine.hold();
    assert!(has(&lines, "it was written at 175.0 W and reads back so"), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.hold().is_empty());
    // A hold that keeps failing deletes nothing from a key it cannot
    // read, and leaves the journal as it is.
    machine.limit.drop_own_limit();
    machine.limit.fail_next_writes(3, GpuError::other("refused"));
    let mut last = Vec::new();
    for _ in 0..3 {
        last = machine.hold();
    }
    assert!(has(&last, "the driver key cannot be read, so it is not known whether the values GPUTuner wrote are still in it"), "{last:?}");
    assert_eq!(machine.ceiling.deletes().len(), deletes, "nothing more is deleted");
    assert!(machine.journal().is_written() && machine.journal().owed.is_none());
}

#[test]
fn an_apply_finds_the_factory_maximum_and_a_revert_puts_it_back() {
    let mut machine = Machine::new("hold-apply");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    let applied = engine.apply(&id(), &power_limit(160_000), crate::ApplyLevel::Tune).unwrap();
    assert_eq!(applied.state.before.and_then(|before| before.power_limit_mw), Some(175_000));
    // While a power limit is applied the hold leaves it alone.
    let writes = machine.limit.writes().len();
    assert!(machine.hold().is_empty());
    assert_eq!(machine.limit.writes().len(), writes, "the applied limit is not touched");
    assert_eq!(machine.limit.current(), Some(160_000));
    // The revert puts back the factory maximum, and the hold has nothing
    // to do.
    let reverted = engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored.power_limit_mw, Some(175_000));
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(machine.hold().is_empty());
    // A driver reset while a limit is applied: the watch finds it gone and
    // closes the entry; then the hold holds.
    engine.apply(&id(), &power_limit(160_000), crate::ApplyLevel::Tune).unwrap();
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty(), "applied: left to the apply's watch");
    assert_eq!(engine.check_applied().len(), 1, "dropped");
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
}

#[test]
fn three_failures_in_a_row_remove_the_override_and_a_success_resets_the_count() {
    let mut machine = Machine::new("hold-fails");
    machine.ceiling_on_trial();
    machine.keep().unwrap();
    let refused = GpuError::other("the driver refused the limit");
    // Two failures, then a success: the count starts again.
    machine.limit.drop_own_limit();
    machine.limit.fail_next_writes(2, refused.clone());
    let lines = machine.hold();
    assert_eq!(lines, ["override on GPU g0: the power limit read 200.0 W, above the factory maximum of 175.0 W, and could not be held there: the driver did not accept the write (the driver refused the limit); it is tried again at the next tick (failure 1 of 3 in a row)"]);
    assert!(machine.hold()[0].ends_with("(failure 2 of 3 in a row)"));
    assert!(has(&machine.hold(), "reads back so"));
    // A write that reads back differently is a failure too.
    machine.limit.drop_own_limit();
    machine.limit.next_write_lands_on(180_000);
    let lines = machine.hold();
    assert!(has(&lines, "could not be held there: it reads 180.0 W after the write; it is tried again at the next tick (failure 1 of 3 in a row)"), "{lines:?}");
    // Two more failures make three in a row: the override goes, kept or not.
    machine.limit.fail_next_writes(2, refused);
    assert!(machine.hold()[0].ends_with("(failure 2 of 3 in a row)"));
    let lines = machine.hold();
    assert!(lines[0].ends_with("could not be held there: the driver did not accept the write (the driver refused the limit) (failure 3 of 3 in a row)"), "{lines:?}");
    assert!(has(&lines, "override on GPU g0: the power limit could not be held at the factory maximum 3 times in a row (the last time: the driver did not accept the write (the driver refused the limit)), and a ceiling GPUTuner cannot hold down is not left in force, so the values GPUTuner wrote (romOverride00) are deleted and the override journal is closed as unexpected"), "{lines:?}");
    assert!(has(&lines, "override on GPU g0: deleted romOverride00 = "), "{lines:?}");
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(machine.closed_how(), Some(Closing::Unexpected));
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    // The driver still holds the raise until it next loads, so the hold
    // goes on (brief P18-S, part D, which replaces "nothing is held").
    assert!(has(&machine.hold(), "reads back so"), "the hold goes on");
    machine.boot(FRIDAY, 175_000);
    assert_eq!(machine.state().status, OverrideStatus::Unexpected);
}

#[test]
fn without_a_map_the_hold_holds_at_the_factory_maximum_the_journal_recorded() {
    // Brief P38, O4: before, a missing map was a failure and the override
    // went on the third tick.
    let mut machine = Machine::new("hold-no-map");
    machine.ceiling_on_trial();
    let image = machine.ceiling.handed().last().cloned().unwrap();
    machine.ceiling.set_map(&image, Err(MapError::DoesNotReconcile("the driver reports another maximum".into())));
    for _ in 0..3 {
        machine.limit.drop_own_limit();
        assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
    }
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing removed");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert_eq!(machine.limit.writes().iter().filter(|&&mw| mw != 175_000).count(), 0, "nothing but the factory maximum was ever written");
}

#[test]
fn a_map_whose_maximum_is_not_confirmed_and_raised_does_not_stop_the_hold() {
    // Brief P38, O4: an image whose bytes already hold the raised 200 W,
    // which only the image vouches for.
    let mut machine = Machine::new("hold-unconfirmed");
    machine.ceiling_on_trial();
    let image = machine.ceiling.handed().last().cloned().unwrap();
    let mut raised = crate::testing::fake_map();
    raised.policies[0].max.factory = 200_000;
    raised.policies[0].max.confirmed = false;
    machine.ceiling.set_map(&image, Ok(raised));
    machine.limit.drop_own_limit();
    assert_eq!(machine.limit.current(), Some(200_000));
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"));
    assert_eq!(machine.limit.current(), Some(175_000));
}

#[test]
fn a_gpu_that_does_not_answer_is_not_counted_and_the_proof_is_never_held() {
    let mut machine = Machine::new("hold-silent");
    machine.ceiling_on_trial();
    machine.limit.drop_own_limit();
    machine.limit.fail_reads(Some(GpuError::other("the driver did not answer")));
    for _ in 0..5 {
        assert!(machine.hold().is_empty());
    }
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing was removed");
    machine.limit.fail_reads(None);
    assert!(has(&machine.hold(), "reads back so"));

    // The proof, on trial: never held, whatever the power limit reads.
    let mut machine = Machine::new("hold-proof");
    machine.proof_on_trial();
    machine.ceiling.set_power(Some(super::tests_override_after::driver_with_max(200_000)));
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty());
    assert!(machine.limit.writes().is_empty());
}

//! The platform controller's GPU target in a raised power limit, through the
//! engine: the apply above the factory maximum (target first, then the
//! policy), a later apply over it, every put-back, the hold's new case, and
//! the machines on which nothing changes. On the machine of
//! `tests_ceiling_path` with a fake platform controller beside it: its
//! target lives in memory, and a write of it clears the fake power limit's
//! own limit, as the real controller does. The data folder is a fresh
//! folder under the system temp directory. No hardware is touched, and no
//! registry value is created, changed or deleted anywhere.

use std::sync::{Arc, Mutex};

use gt_core::{GpuError, OverrideStatus, TuningStatus, TuningValues};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine};
use super::tests_override::WHO;
use super::tests_override_after::THURSDAY;
use crate::ceiling::journal::Closing;
use crate::testing::FakePlatform;
use crate::testing::FakeWrite::{Policy, Target};
use crate::tuning::store::{load_journal, JournalEntry};
use crate::tuning::TuningError;
use crate::ApplyLevel::{Override, Tune};

pub(super) fn power_limit(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

/// A laptop whose controller's target reads 175 W, the factory maximum,
/// with a ceiling of 200 W on trial and the hold at 175 W; nothing written
/// to the controller so far is remembered.
pub(super) fn laptop(tag: &str) -> (Machine, FakePlatform) {
    let mut machine = Machine::with_controller(tag, 175_000);
    machine.ceiling_on_trial();
    let platform = machine.platform.clone().expect("a controller");
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    assert!(platform.writes().is_empty(), "the hold never wrote the target");
    platform.forget_writes();
    (machine, platform)
}

/// The tuning journal's entry of `g0` as it is on disk.
fn entry_on_disk(machine: &Machine) -> Option<JournalEntry> {
    load_journal(&machine.dir, &test_trust()).unwrap().entry(&id()).cloned()
}

#[test]
fn an_apply_above_the_factory_maximum_raises_the_target_first_with_the_journal_on_disk() {
    let (machine, platform) = laptop("target-apply");
    let engine = machine.engine();
    // At the target's write, the journal on disk already says what it was.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (dir, record) = (machine.dir.clone(), Arc::clone(&seen));
    platform.on_write(move |mw| {
        let journal = load_journal(&dir, &test_trust()).unwrap();
        let entry = journal.entry(&id()).cloned();
        record.lock().unwrap().push((mw, entry.and_then(|e| e.platform_target_before_mw)));
    });
    let applied = engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    assert_eq!(applied.state.status, TuningStatus::Applied);
    assert_eq!(*seen.lock().unwrap(), [(190_000, Some(175_000))]);
    assert_eq!(platform.order(), [Target(190_000), Policy(190_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(190_000), Some(190_000)));
    let entry = entry_on_disk(&machine).unwrap();
    assert_eq!(entry.platform_target_before_mw, Some(175_000));
    assert_eq!(entry.before.power_limit_mw, Some(175_000));
    assert_eq!(engine.platform_target_before(&id()), Some(175_000));
    // The watch watches the policy's limit, not the target.
    platform.set_target(185_000);
    assert!(engine.check_applied().is_empty(), "the target is not watched");
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::Applied);
    platform.set_target(190_000);
    // The revert: the target back first, then the policy's limit.
    platform.forget_writes();
    let reverted = engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, power_limit(175_000));
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    assert!(entry_on_disk(&machine).is_none());
    assert_eq!(engine.platform_target_before(&id()), None);
}

#[test]
fn a_target_write_that_fails_writes_no_policy_and_leaves_nothing_applied() {
    let (machine, platform) = laptop("target-fails");
    let engine = machine.engine();
    platform.fail_next_writes(1, GpuError::other("the controller refused the target"));
    let error = engine.apply(&id(), &power_limit(190_000), Override).unwrap_err();
    let TuningError::ReadbackMismatch(text) = &error else { panic!("{error:?}") };
    assert_eq!(
        text,
        "the platform controller's GPU target could not be set to 190.0 W (the driver did not \
         accept the write: the controller refused the target), and it reads 175.0 W; nothing was \
         changed and nothing stays applied"
    );
    assert_eq!(platform.order(), [Target(190_000)], "the policy was never written");
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::None);
    assert!(entry_on_disk(&machine).is_none());
}

#[test]
fn a_target_that_reads_back_differently_is_put_back_and_the_apply_fails() {
    // A raise the controller ignores, as it ignores a target below its
    // floor: the target reads what it read.
    let (machine, platform) = laptop("target-ignored");
    platform.ignore_below(Some(195_000));
    let error = machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap_err();
    let TuningError::ReadbackMismatch(text) = &error else { panic!("{error:?}") };
    assert_eq!(
        text,
        "the platform controller's GPU target was written as 190.0 W but reads back as 175.0 W; \
         it was put back and nothing stays applied"
    );
    assert_eq!(platform.order(), [Target(190_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    drop(machine);

    // A target that lands on another value: it was taken, and cleared the
    // policy, so it is written back first and the policy after it.
    let (machine, platform) = laptop("target-lands");
    platform.next_write_lands_on(185_000);
    let error = machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the platform controller's GPU target was written as 190.0 W but reads back as 185.0 W; \
         it was put back and nothing stays applied"
    );
    assert_eq!(platform.order(), [Target(190_000), Target(175_000), Policy(175_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::None);
}

#[test]
fn a_policy_write_that_fails_after_the_target_was_raised_puts_the_target_back_first() {
    let (machine, platform) = laptop("target-policy-fails");
    machine.limit.fail_next_writes(1, GpuError::other("the driver refused the limit"));
    let error = machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap_err();
    assert!(matches!(&error, TuningError::Backend(_)), "{error:?}");
    assert_eq!(
        platform.order(),
        [Target(190_000), Policy(190_000), Target(175_000), Policy(175_000)]
    );
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    let state = machine.engine().tuning_state(&id());
    assert_eq!(state.status, TuningStatus::None);
    let detail = state.last_incident.unwrap().detail;
    assert_eq!(
        detail,
        "the power limit could not be set to 190.0 W: the driver did not accept the write (the \
         driver refused the limit); what was there before was put back and nothing stays applied"
    );
}

#[test]
fn a_later_apply_makes_the_target_right_first_and_keeps_the_first_target_recorded() {
    let (machine, platform) = laptop("target-later");
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    let steps: [(u32, crate::ApplyLevel, &[crate::testing::FakeWrite]); 5] = [
        // Higher.
        (195_000, Override, &[Target(195_000), Policy(195_000)]),
        // Lower, still above the factory maximum.
        (180_000, Override, &[Target(180_000), Policy(180_000)]),
        // The same again: the target reads it already.
        (180_000, Override, &[Policy(180_000)]),
        // At or below the factory maximum: the target goes back first.
        (170_000, Tune, &[Target(175_000), Policy(170_000)]),
        (160_000, Tune, &[Policy(160_000)]),
    ];
    for (mw, level, writes) in steps {
        platform.forget_writes();
        engine.apply(&id(), &power_limit(mw), level).unwrap();
        assert_eq!(platform.order(), writes, "{mw}");
        assert_eq!(machine.limit.current(), Some(i64::from(mw)));
        let entry = entry_on_disk(&machine).unwrap();
        assert_eq!(entry.platform_target_before_mw, Some(175_000), "the first stays: {mw}");
        assert_eq!(entry.before.power_limit_mw, Some(175_000), "{mw}");
    }
    assert_eq!(platform.target(), Some(175_000));
    // The target reads its value from before already: only the policy.
    platform.forget_writes();
    engine.revert(&id()).unwrap();
    assert_eq!(platform.order(), [Policy(175_000)]);
    assert_eq!(machine.limit.current(), Some(175_000));
}

#[test]
fn an_apply_at_or_below_the_factory_maximum_writes_no_target() {
    let (machine, platform) = laptop("target-within");
    let engine = machine.engine();
    for mw in [175_000, 160_000] {
        engine.apply(&id(), &power_limit(mw), Tune).unwrap();
        assert_eq!(entry_on_disk(&machine).unwrap().platform_target_before_mw, None);
        engine.revert(&id()).unwrap();
    }
    assert!(platform.writes().is_empty(), "{:?}", platform.order());
    assert_eq!(platform.target(), Some(175_000));
}

#[test]
fn a_machine_without_a_controller_writes_the_policy_only_as_before() {
    let mut machine = Machine::new("target-none");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));
    assert_eq!(entry_on_disk(&machine).unwrap().platform_target_before_mw, None);
    assert_eq!(engine.platform_target_before(&id()), None);
    assert_eq!(engine.revert(&id()).unwrap().restored, power_limit(175_000));
    assert_eq!(machine.limit.current(), Some(175_000));
}

#[test]
fn a_raise_above_the_platform_budget_is_refused_before_anything_is_written() {
    let (machine, platform) = laptop("target-envelope");
    let writes = machine.limit.writes();
    platform.set_envelope(Some(185_000));
    let error = machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap_err();
    assert!(matches!(&error, TuningError::OutOfRange(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "nothing was applied: the power limit of 190.0 W needs the platform controller's GPU \
         target raised to it, and that lies above the platform power budget of 185.0 W, which the \
         target is never written above"
    );
    platform.set_envelope(None);
    let error = machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap_err();
    assert!(error.to_string().contains("could not be read"), "{error}");
    assert!(platform.writes().is_empty());
    assert_eq!(machine.limit.writes(), writes);
    assert!(entry_on_disk(&machine).is_none(), "not even journalled");
    // Up to the budget it is taken.
    platform.set_envelope(Some(190_000));
    machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap();
    assert_eq!(platform.target(), Some(190_000));
}

#[test]
fn a_target_put_back_that_fails_is_reported_with_both_numbers_and_the_entry_stays() {
    let (machine, platform) = laptop("target-revert-fails");
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    platform.forget_writes();
    platform.fail_next_writes(1, GpuError::other("the controller refused the target"));
    let error = engine.revert(&id()).unwrap_err();
    let TuningError::ReadbackMismatch(text) = &error else { panic!("{error:?}") };
    assert_eq!(
        text,
        "the power limit could not be put back to 175.0 W: the platform controller's GPU target \
         could not be set to 175.0 W (the driver did not accept the write: the controller refused \
         the target), and it reads 190.0 W; what was applied may still be in place"
    );
    assert_eq!(platform.order(), [Target(175_000)], "the policy is not written after it");
    let entry = entry_on_disk(&machine).unwrap();
    assert_eq!((entry.applied, entry.platform_target_before_mw), (power_limit(190_000), Some(175_000)));
    // One that reads back differently: the floor of the controller.
    platform.ignore_below(Some(180_000));
    let error = engine.revert(&id()).unwrap_err();
    assert!(
        error.to_string().contains(
            "the platform controller's GPU target was written as 175.0 W but reads back as 190.0 W"
        ),
        "{error}"
    );
    // Tried again once the controller takes it: target first, then policy.
    platform.ignore_below(None);
    platform.forget_writes();
    engine.revert(&id()).unwrap();
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert!(entry_on_disk(&machine).is_none());
}

#[test]
fn recovery_at_start_in_a_new_engine_puts_the_target_back_first() {
    let (mut machine, platform) = laptop("target-recovery");
    machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap();
    // The service restarts in the same run of Windows: the values are still
    // there, with nobody watching them.
    machine.restart_with(THURSDAY, vec![machine.whole()]);
    platform.forget_writes();
    let lines = machine.engine().recover_tuning_at_start();
    assert!(has(&lines, "was still applied when the service started"), "{lines:?}");
    assert!(has(&lines, "it was put back to 175.0 W"), "{lines:?}");
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    assert!(entry_on_disk(&machine).is_none());
}

#[test]
fn a_recovery_whose_target_put_back_fails_keeps_the_entry_and_the_target_recorded() {
    let (mut machine, platform) = laptop("target-recovery-fails");
    machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap();
    machine.restart_with(THURSDAY, vec![machine.whole()]);
    platform.forget_writes();
    platform.fail_next_writes(1, GpuError::other("the controller refused the target"));
    let lines = machine.engine().recover_tuning_at_start();
    assert!(
        has(&lines, "could not be put back to 175.0 W: the platform controller's GPU target could not be set to 175.0 W"),
        "{lines:?}"
    );
    assert_eq!(platform.order(), [Target(175_000)]);
    let entry = entry_on_disk(&machine).unwrap();
    assert_eq!(entry.platform_target_before_mw, Some(175_000));
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::Applied);
}

/// A service that died between the target's write and the power limit's,
/// as recovery at the next start finds it: the target raised to 190 W, the
/// limit reading `limit_mw`, which is not the 190 W applied.
fn died_between_the_two_writes(tag: &str, limit_mw: i64) -> (Machine, FakePlatform) {
    let (mut machine, platform) = laptop(tag);
    machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap();
    machine.limit.set_current(limit_mw);
    machine.restart_with(THURSDAY, vec![machine.whole()]);
    platform.forget_writes();
    assert_eq!(platform.target(), Some(190_000));
    (machine, platform)
}

#[test]
fn recovery_writes_the_target_back_whatever_the_limit_reads() {
    // The limit reads neither what was applied nor what was there before.
    let (machine, platform) = died_between_the_two_writes("target-recovery-other", 180_000);
    let lines = machine.engine().recover_tuning_at_start();
    assert!(has(&lines, "could not be accounted for at start: the power limit reads 180.0 W"), "{lines:?}");
    assert!(has(&lines, "the platform controller's GPU target, which it had raised, was written back to its value from before (175.0 W) and the journal entry was closed"), "{lines:?}");
    assert_eq!(platform.order(), [Target(175_000)]);
    assert_eq!(platform.target(), Some(175_000));
    assert!(entry_on_disk(&machine).is_none());
    drop(machine);

    // The limit reads what was there before: gone, and the target too.
    let (machine, platform) = died_between_the_two_writes("target-recovery-gone", 175_000);
    let lines = machine.engine().recover_tuning_at_start();
    assert!(has(&lines, "is gone (the power limit reads 175.0 W)"), "{lines:?}");
    assert!(has(&lines, "the journal entry was closed as lost and the platform controller's GPU target, which it had raised, was written back to its value from before (175.0 W)"), "{lines:?}");
    assert_eq!(platform.order(), [Target(175_000)]);
    assert!(entry_on_disk(&machine).is_none());
    drop(machine);

    // A target that reads its value from before already is not written.
    let (machine, platform) = died_between_the_two_writes("target-recovery-back", 175_000);
    platform.set_target(175_000);
    let lines = machine.engine().recover_tuning_at_start();
    assert!(has(&lines, "closed as lost and nothing was written"), "{lines:?}");
    assert!(platform.writes().is_empty());
    assert!(entry_on_disk(&machine).is_none());
}

#[test]
fn a_recovery_that_cannot_write_the_target_back_keeps_the_entry() {
    let (machine, platform) = died_between_the_two_writes("target-recovery-stuck", 180_000);
    platform.fail_next_writes(1, GpuError::other("the controller refused the target"));
    let lines = machine.engine().recover_tuning_at_start();
    assert!(
        has(&lines, "the platform controller's GPU target it had raised could not be put back to 175.0 W: the platform controller's GPU target could not be set to 175.0 W"),
        "{lines:?}"
    );
    assert!(has(&lines, "the journal entry is kept, what was applied may still be in place, and a revert can be tried again"), "{lines:?}");
    assert_eq!(platform.target(), Some(190_000));
    let entry = entry_on_disk(&machine).expect("the entry stays");
    assert_eq!((entry.applied, entry.platform_target_before_mw), (power_limit(190_000), Some(175_000)));
    let engine = machine.engine();
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::Applied);
    // A revert tries again: the target first, then the policy.
    platform.forget_writes();
    assert_eq!(engine.revert(&id()).unwrap().restored, power_limit(175_000));
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert!(entry_on_disk(&machine).is_none());
}

#[test]
fn removing_the_override_puts_the_target_back_before_the_policy_and_the_deletion() {
    let (machine, platform) = laptop("target-remove");
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    platform.forget_writes();
    let (limit, controller) = (machine.limit.clone(), platform.clone());
    machine.ceiling.check_before_change(Arc::new(move || {
        limit.current() == Some(175_000) && controller.target() == Some(175_000)
    }));
    let (removed, lines) = engine.remove_override_logged(&id(), WHO);
    assert_eq!(removed.unwrap().0.status, OverrideStatus::RemovalPending);
    assert_eq!(machine.ceiling.checks(), [true], "both back before the deletion");
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert!(has(&lines, "so what is applied is put back first: the power limit of 175.0 W"), "{lines:?}");
}

#[test]
fn the_hold_writes_a_target_left_above_the_factory_maximum_back_and_then_holds_the_policy() {
    let (machine, platform) = laptop("target-hold");
    // Left above with nothing applied (a put-back that did not finish, the
    // controller itself): written back, and the policy after it.
    platform.set_target(185_000);
    let lines = machine.hold();
    assert_eq!(
        lines,
        [
            "override on GPU g0: the platform controller's GPU target read 185.0 W, above the \
             factory maximum of 175.0 W, while a power ceiling of GPUTuner's is in force and no \
             power limit is applied; it was written at 175.0 W and reads back so",
            "override on GPU g0: the power limit read 200.0 W, above the factory maximum of \
             175.0 W, while a power ceiling of GPUTuner's is in force and no power limit is \
             applied; it was written at 175.0 W and reads back so",
        ]
    );
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
    // At or below the factory maximum nothing is written: never raised.
    for mw in [175_000, 170_000] {
        platform.set_target(mw);
        platform.forget_writes();
        assert!(machine.hold().is_empty());
        assert!(platform.order().is_empty(), "{mw}");
    }
    // Never while a limit is applied.
    machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap();
    platform.forget_writes();
    assert!(machine.hold().is_empty());
    assert!(platform.order().is_empty());
    assert_eq!(platform.target(), Some(190_000));
}

#[test]
fn a_target_the_hold_cannot_write_counts_and_three_remove_the_override() {
    let (machine, platform) = laptop("target-hold-fails");
    platform.set_target(185_000);
    platform.fail_next_writes(3, GpuError::other("the controller refused the target"));
    for count in 1..=2 {
        let lines = machine.hold();
        let [line] = &lines[..] else { panic!("{lines:?}") };
        assert_eq!(
            line,
            &format!(
                "override on GPU g0: the platform controller's GPU target read 185.0 W, above the \
                 factory maximum of 175.0 W, and could not be written back to it: the platform \
                 controller's GPU target could not be set to 175.0 W (the driver did not accept \
                 the write: the controller refused the target), and it reads 185.0 W; it is tried \
                 again at the next tick (failure {count} of 3 in a row)"
            )
        );
    }
    let lines = machine.hold();
    assert!(has(&lines, "(failure 3 of 3 in a row)"), "{lines:?}");
    assert_eq!(machine.closed_how(), Some(Closing::Unexpected), "{lines:?}");
    assert_eq!(platform.order(), [Target(175_000); 3], "the policy was not written");
}

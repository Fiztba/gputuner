//! What the override journal and the key come to, from journals and keys
//! made up in memory. Nothing is read or written.

use gt_core::{ExternalModification, GpuError, KeyValue, ModificationKind, OverrideStatus, Partial};

use super::*;
use crate::ceiling::journal::tests::proof_journal;
use crate::ceiling::journal::{Closing, JournalStatus};
use crate::testing::fake_key_value;

const OURS: &str = "01000000000a10000004b0a70200";

fn ours() -> OverrideValue {
    OverrideValue { name: "romOverride00".into(), data_hex: OURS.into(), record: None }
}

fn status(journal: Result<Option<OverrideJournal>, String>, key: Result<Vec<OverrideValue>, String>, now: Option<u64>) -> OverrideStatus {
    judge(&journal, &key, now).status
}

#[test]
fn no_journal_and_a_closed_one_are_none() {
    assert_eq!(status(Ok(None), Ok(vec![ours()]), Some(7)), OverrideStatus::None);
    for how in [Closing::Removed, Closing::NotWritten, Closing::RemovedExternally, Closing::ForeignRemoved] {
        let mut journal = proof_journal("g0");
        journal.status = JournalStatus::Closed { closed_at_unix_s: 1, how, detail: "x".into() };
        // Closed as removed externally, a value of it still in the key byte
        // for byte is its own (brief P36-O, item 1): `remove_override`
        // deletes it.
        let still = match how {
            Closing::RemovedExternally => OverrideStatus::RemovedExternally,
            _ => OverrideStatus::None,
        };
        let judged = judge(&Ok(Some(journal.clone())), &Ok(vec![ours()]), Some(7));
        assert_eq!((judged.status, judged.own), (still, None), "{how:?}");
        let judged = judge(&Ok(Some(journal.clone())), &Ok(Vec::new()), Some(7));
        assert_eq!(judged.status, OverrideStatus::None, "{how:?}: nothing of it in the key");
        let unread = judge(&Ok(Some(journal)), &Err("no key".into()), Some(7));
        assert_eq!(unread.status, OverrideStatus::None, "{how:?}: a key that cannot be read");
    }
}

#[test]
fn a_deletion_after_the_driver_may_have_loaded_reads_pending_whatever_the_closing() {
    for how in [Closing::Removed, Closing::RemovedExternally, Closing::ForeignRemoved, Closing::Unexpected] {
        let mut journal = proof_journal("g0");
        journal.status = JournalStatus::Closed { closed_at_unix_s: 1, how, detail: "x".into() };
        journal.deleted_after_load = Some(crate::ceiling::journal::DeletedAfterLoad { in_session: Some(7) });
        assert_eq!(status(Ok(Some(journal.clone())), Ok(Vec::new()), Some(7)), OverrideStatus::RemovalPending, "{how:?}");
        // From the next run of Windows on, the closing shows.
        let shown = how.shown_status().unwrap_or(OverrideStatus::None);
        assert_eq!(status(Ok(Some(journal)), Ok(Vec::new()), Some(8)), shown, "{how:?}");
    }
    // A reload that failed keeps its status meanwhile, as before.
    let mut failed = proof_journal("g0");
    failed.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::ReloadFailed, detail: "x".into() };
    failed.deleted_after_load = Some(crate::ceiling::journal::DeletedAfterLoad { in_session: Some(7) });
    assert_eq!(status(Ok(Some(failed)), Ok(Vec::new()), Some(7)), OverrideStatus::ReloadFailed);
}

#[test]
fn the_values_left_of_a_journal_closed_as_removed_externally_are_own() {
    let mut closed = proof_journal("g0");
    closed.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::RemovedExternally, detail: "x".into() };
    let theirs = fake_key_value("romOverride01", 0x7000, 1);
    let mut values: Vec<KeyValue> = [ours(), theirs.clone()].into_iter().map(|v| KeyValue::explain(v, None)).collect();
    mark_own(&mut values, Some(&closed));
    assert_eq!(values.iter().map(|v| v.own).collect::<Vec<_>>(), [true, false]);
    // Reports and baselines too (brief P45-O, item 5).
    assert_eq!(foreign(&[ours(), theirs.clone()], Some(&closed)), [&theirs]);
}

/// The proof's journal closed as removed externally: its value, where it is
/// still in the key byte for byte, is left of a partly removed override.
fn partly_removed() -> OverrideJournal {
    let mut closed = proof_journal("g0");
    closed.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::RemovedExternally, detail: "x".into() };
    closed
}

#[test]
fn a_report_tells_the_values_left_of_a_partly_removed_override_as_the_apps_own() {
    // Brief P45-O, item 5.
    let closed = partly_removed();
    let left = without_own(found_values("1 value(s): romOverride00"), Some(&closed), || Ok(vec![ours()]));
    assert_eq!(left.value.len(), 1, "{left:?}");
    assert_eq!(left.value[0].kind, ModificationKind::Other);
    assert_eq!(left.value[0].description, LEFT_OF_PARTLY_REMOVED);
    assert_eq!(left.value[0].evidence, "1 value(s): romOverride00");
    // Beside somebody else's: theirs is somebody else's, ours is ours.
    let theirs = fake_key_value("romOverride01", 0x7000, 1);
    let found = found_values("2 value(s): romOverride00, romOverride01");
    let left = without_own(found, Some(&closed), || Ok(vec![ours(), theirs]));
    let told: Vec<(ModificationKind, &str)> = left.value.iter().map(|m| (m.kind, m.evidence.as_str())).collect();
    assert_eq!(told, [(ModificationKind::RomOverridePresent, "1 value(s): romOverride01"), (ModificationKind::Other, "1 value(s): romOverride00")]);
    // Nothing of it left in the key: as it was found.
    let found = found_values("1 value(s): romOverride01");
    assert_eq!(without_own(found.clone(), Some(&closed), || Ok(vec![fake_key_value("romOverride01", 0x7000, 1)])), found);
    // Another closing names nothing as the app's own.
    let mut removed = proof_journal("g0");
    removed.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::Removed, detail: "x".into() };
    let found = found_values("1 value(s): romOverride00");
    assert_eq!(without_own(found.clone(), Some(&removed), || Ok(vec![ours()])), found);
}

#[test]
fn a_baseline_under_the_values_left_of_a_partly_removed_override_is_judged_as_under_the_apps_own() {
    // Brief P45-O, item 5: as `a_baseline_is_told_when_the_driver_may_hold_the_apps_own_values`.
    let closed = partly_removed();
    let built = |now| for_baseline(found_values("1 value(s): romOverride00"), Some(&closed), now, || Ok(vec![ours()]));
    assert!(built(Some(7)).value.is_empty(), "the run of the write, nothing loaded: trusted");
    for now in [Some(8), None] {
        let found = built(now).value;
        assert_eq!(found.len(), 1, "{now:?}: {found:?}");
        assert_eq!(found[0].kind, ModificationKind::Other);
        assert_eq!(found[0].description, OWN_MAY_BE_IN_EFFECT);
        assert_eq!(found[0].evidence, "1 value(s): romOverride00");
    }
    // Nothing of it left in the key: nothing of the app's may be in effect.
    let found = for_baseline(Partial::complete(Vec::new()), Some(&closed), Some(8), || Ok(Vec::new()));
    assert!(found.value.is_empty(), "{found:?}");
    // A key that cannot be read: what was found stays (fail closed).
    let failed = || Err(GpuError::other("access denied"));
    let found = for_baseline(found_values("1 value(s): romOverride00"), Some(&closed), Some(8), failed);
    assert_eq!(found.value[0].kind, ModificationKind::RomOverridePresent);
}

#[test]
fn written_while_every_value_is_in_the_key_byte_for_byte() {
    let journal = Ok(Some(proof_journal("g0")));
    let judged = judge(&journal, &Ok(vec![ours()]), Some(7));
    assert_eq!(judged.status, OverrideStatus::Written);
    let own = judged.own.expect("what was written is said");
    assert!(own.proof && own.restart_needed, "the run of Windows it was written in");
    assert_eq!(own.values, proof_journal("g0").written);
    assert_eq!(own.written_at_unix_s, 1_763_467_200);
    // Somebody else's value beside it changes nothing about the status.
    let beside = vec![ours(), fake_key_value("romOverride01", 0x7000, 1)];
    assert_eq!(status(journal.clone(), Ok(beside), Some(7)), OverrideStatus::Written);
    // A later run of Windows, or one that cannot be told: no restart is
    // said to be needed, because the driver may have loaded them.
    for now in [Some(8), None] {
        let judged = judge(&journal, &Ok(vec![ours()]), now);
        assert!(!judged.own.unwrap().restart_needed, "{now:?}");
    }
    let mut unknown_then = proof_journal("g0");
    unknown_then.boot_session = None;
    let judged = judge(&Ok(Some(unknown_then)), &Ok(vec![ours()]), Some(7));
    assert!(!judged.own.unwrap().restart_needed);
}

#[test]
fn a_value_gone_or_changed_is_removed_externally() {
    let journal = Ok(Some(proof_journal("g0")));
    assert_eq!(status(journal.clone(), Ok(Vec::new()), Some(7)), OverrideStatus::RemovedExternally);
    let mut changed = ours();
    changed.data_hex = "01000000000a10000004b0a70201".into();
    assert_eq!(status(journal.clone(), Ok(vec![changed]), Some(7)), OverrideStatus::RemovedExternally);
    let judged = judge(&journal, &Ok(Vec::new()), Some(7));
    assert_eq!(judged.own, None);
    // The same bytes in another case are the same bytes.
    let mut upper = ours();
    upper.data_hex = OURS.to_uppercase();
    assert_eq!(status(journal, Ok(vec![upper]), Some(7)), OverrideStatus::Written);
}

#[test]
fn a_removal_is_pending_until_the_next_run_of_windows() {
    let mut journal = proof_journal("g0");
    let pending = |boot_session| JournalStatus::RemovalPending {
        removed_at_unix_s: 5,
        removed_in_session: boot_session,
        removed_by: "w".into(),
    };
    journal.status = pending(Some(8));
    let journal = Ok(Some(journal));
    assert_eq!(status(journal.clone(), Ok(Vec::new()), Some(8)), OverrideStatus::RemovalPending);
    assert_eq!(status(journal.clone(), Ok(Vec::new()), Some(9)), OverrideStatus::None);
    // A run that cannot be told is never taken for the next one.
    assert_eq!(status(journal, Ok(Vec::new()), None), OverrideStatus::RemovalPending);
    let mut untold = proof_journal("g0");
    untold.status = pending(None);
    assert_eq!(status(Ok(Some(untold)), Ok(Vec::new()), Some(9)), OverrideStatus::RemovalPending);
}

#[test]
fn a_journal_that_cannot_be_read_is_unknown_and_so_is_an_unreadable_key_beside_written() {
    let judged = judge(&Err("it is not valid".into()), &Ok(Vec::new()), Some(7));
    assert_eq!(judged.status, OverrideStatus::Unknown);
    assert_eq!(judged.unknown.as_deref(), Some("the override journal cannot be used: it is not valid"));
    let judged = judge(&Ok(Some(proof_journal("g0"))), &Err("access denied".into()), Some(7));
    assert_eq!(judged.status, OverrideStatus::Unknown);
    assert!(judged.unknown.unwrap().ends_with(": access denied"));
    // With no open journal an unreadable key says nothing about this app.
    assert_eq!(status(Ok(None), Err("access denied".into()), Some(7)), OverrideStatus::None);
}

#[test]
fn own_values_are_marked_and_are_not_foreign() {
    let journal = proof_journal("g0");
    let theirs = fake_key_value("romOverride01", 0x7000, 1);
    let key = vec![ours(), theirs.clone()];
    let mut values: Vec<KeyValue> = key.iter().map(|v| KeyValue::explain(v.clone(), None)).collect();
    mark_own(&mut values, Some(&journal));
    assert_eq!(values.iter().map(|v| v.own).collect::<Vec<_>>(), [true, false]);
    assert_eq!(foreign(&key, Some(&journal)), [&theirs]);
    // A closed journal names nothing as the app's own.
    let mut closed = journal.clone();
    closed.status = JournalStatus::Closed { closed_at_unix_s: 1, how: Closing::Removed, detail: "x".into() };
    let mut values: Vec<KeyValue> = key.iter().map(|v| KeyValue::explain(v.clone(), None)).collect();
    mark_own(&mut values, Some(&closed));
    assert!(values.iter().all(|v| !v.own));
    assert_eq!(foreign(&key, Some(&closed)).len(), 2);
    assert_eq!(foreign(&key, None).len(), 2);
}

fn found_values(names: &str) -> Partial<Vec<ExternalModification>> {
    Partial::complete(vec![ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Another tool has stored power-ceiling override values".into(),
        evidence: names.into(),
    }])
}

#[test]
fn own_values_are_no_external_modification() {
    let journal = proof_journal("g0");
    // Only the app's own value in the key: nothing is found.
    let left = without_own(found_values("1 value(s): romOverride00"), Some(&journal), || Ok(vec![ours()]));
    assert!(left.value.is_empty(), "{left:?}");
    // Beside somebody else's: only theirs is named.
    let theirs = fake_key_value("romOverride01", 0x7000, 1);
    let key = vec![ours(), theirs];
    let left = without_own(found_values("2 value(s): romOverride00, romOverride01"), Some(&journal), || Ok(key));
    assert_eq!(left.value.len(), 1);
    assert_eq!(left.value[0].evidence, "1 value(s): romOverride01");
    // No open journal, or a key that cannot be read now: as it was found.
    let found = found_values("1 value(s): romOverride00");
    assert_eq!(without_own(found.clone(), None, || Ok(vec![ours()])), found);
    let failed = || Err(GpuError::other("access denied"));
    assert_eq!(without_own(found.clone(), Some(&journal), failed), found);
    // Other findings stay whatever happens.
    let mut other = found_values("1 value(s): romOverride00");
    other.value.push(ExternalModification {
        kind: ModificationKind::Other,
        description: "d".into(),
        evidence: "e".into(),
    });
    let left = without_own(other, Some(&journal), || Ok(vec![ours()]));
    assert_eq!(left.value.iter().map(|m| m.kind).collect::<Vec<_>>(), [ModificationKind::Other]);
}

#[test]
fn a_baseline_is_told_when_the_driver_may_hold_the_apps_own_values() {
    let journal = proof_journal("g0");
    let built = |now| for_baseline(found_values("1 value(s): romOverride00"), Some(&journal), now, || Ok(vec![ours()]));
    // In the run of Windows they were written in the driver has not
    // loaded them: nothing is found.
    assert!(built(Some(7)).value.is_empty());
    // In a later one, or one that cannot be told, it may have.
    for now in [Some(8), None] {
        let found = built(now).value;
        assert_eq!(found.len(), 1, "{now:?}");
        assert_eq!(found[0].kind, ModificationKind::Other);
        assert_eq!(found[0].description, OWN_MAY_BE_IN_EFFECT);
        assert_eq!(found[0].evidence, "1 value(s): romOverride00");
    }
    assert_eq!(own_in_effect(None, Some(8)), None);
}

#[test]
fn a_check_that_passed_is_on_trial_with_the_values_still_own() {
    let mut journal = proof_journal("g0");
    journal.check = Some(gt_core::OverrideCheck {
        at_unix_s: 1,
        passed: true,
        text: "passed".into(),
        platform_before: None,
        platform_after: None,
        enforced_limit_mw: None,
    });
    let judged = judge(&Ok(Some(journal.clone())), &Ok(vec![ours()]), Some(8));
    assert_eq!(judged.status, OverrideStatus::OnTrial);
    assert!(!judged.own.expect("the values are the app's own").restart_needed);
    assert_eq!(status(Ok(Some(journal)), Ok(Vec::new()), Some(8)), OverrideStatus::RemovedExternally);
}

#[test]
fn a_journal_closed_after_the_driver_loaded_shows_its_status_once_windows_started_again() {
    use crate::ceiling::journal::DeletedAfterLoad;
    let cases = [
        (Closing::Ineffective, OverrideStatus::Ineffective),
        (Closing::Unexpected, OverrideStatus::Unexpected),
        (Closing::RemovedAtStart, OverrideStatus::RemovedAtStart),
        (Closing::IdentityChanged, OverrideStatus::IdentityChanged),
    ];
    for (how, shown) in cases {
        let mut journal = proof_journal("g0");
        journal.status = JournalStatus::Closed { closed_at_unix_s: 1, how, detail: "x".into() };
        // Deleted before the driver could have loaded them: the status.
        let judged = judge(&Ok(Some(journal.clone())), &Ok(Vec::new()), Some(8));
        assert_eq!((judged.status, judged.own), (shown, None), "{how:?}");
        // Deleted in the run of Windows 8, after the driver loaded them: a
        // restart is needed while this is that run, or cannot be told.
        journal.deleted_after_load = Some(DeletedAfterLoad { in_session: Some(8) });
        let journal = Ok(Some(journal));
        assert_eq!(status(journal.clone(), Ok(Vec::new()), Some(8)), OverrideStatus::RemovalPending, "{how:?}");
        assert_eq!(status(journal.clone(), Ok(Vec::new()), None), OverrideStatus::RemovalPending, "{how:?}");
        assert_eq!(status(journal, Ok(Vec::new()), Some(9)), shown, "{how:?}");
    }
}

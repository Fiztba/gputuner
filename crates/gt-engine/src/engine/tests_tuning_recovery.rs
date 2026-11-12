//! What a new service run does with the journal a previous one left behind
//! ("After a crash"). Decided from what the fake hardware holds.

use std::fs;

use gt_core::{IncidentKind, TuningSource, TuningState, TuningStatus};

use super::tests::test_trust;
use super::tests_tuning::{engine_in, id, limit_mc, rig, start_in, tuning_events, Rig};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::identity;
use crate::tuning::store::{self, Journal, JournalEntry, Phase};
use crate::tuning::BootSession;

/// A service run that applied 80 C over 87 C and then ended without putting
/// it back; the rig that comes back is the next run, before recovery.
fn after_a_crash(name: &str) -> Rig {
    let first = rig(name);
    first.apply(80_000).unwrap();
    let Rig { dir, limit, engine } = first;
    drop(engine);
    Rig { engine: engine_in(&dir, &limit), dir, limit }
}

/// The one line recovery returns for the one entry.
fn recover(rig: &Rig) -> String {
    let mut lines = rig.engine.recover_tuning_at_start();
    assert_eq!(lines.len(), 1, "{lines:?}");
    lines.remove(0)
}

/// Checks that the entry is closed, nothing is applied and `kind` is the
/// newest incident, in memory and on disk; returns its detail.
fn closed_with(rig: &Rig, kind: IncidentKind) -> String {
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    assert!(state.applied.is_none() && state.before.is_none());
    let incident = state.last_incident.expect("an incident");
    assert_eq!(incident.kind, kind);
    let journal = rig.journal();
    assert!(journal.entries.is_empty(), "{journal:?}");
    assert_eq!(journal.incident(&id()), Some(&incident));
    incident.detail
}

#[test]
fn values_that_are_gone_close_the_entry_as_lost() {
    let rig = after_a_crash("recover-lost");
    // Windows or the driver restarted: the limit is back at its default.
    rig.limit.set_current(87_000);
    let events = rig.engine.subscribe_events();
    let line = recover(&rig);
    let detail = closed_with(&rig, IncidentKind::Lost);
    assert_eq!(
        detail,
        "the GPU temperature limit of 80.0 C, applied earlier, is gone (the GPU temperature \
         limit reads 87.0 C): Windows or the driver restarted; the journal entry was closed as \
         lost and nothing was written"
    );
    // The line names the GPU, and says what the clock knows about Windows.
    assert_eq!(line, format!("tuning recovery for g0: {detail} (Windows has not restarted since)"));
    assert_eq!(rig.limit.writes(), [80_000], "nothing was written at start");
    assert_eq!(tuning_events(&events), [rig.state()]);
    // Nothing is applied again by itself, and there is nothing left to do.
    let [line] = &rig.engine.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("the journal holds no entry"), "{line}");
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.limit.current(), Some(87_000));
    rig.finish();
}

#[test]
fn values_that_are_still_there_are_put_back() {
    let rig = after_a_crash("recover-still-there");
    // Only the service restarted: the limit is still what it applied, and
    // the journal says so before anything is decided.
    assert_eq!(rig.limit.current(), Some(80_000));
    assert_eq!(rig.state().status, TuningStatus::Applied);
    let events = rig.engine.subscribe_events();
    let line = recover(&rig);
    let detail = closed_with(&rig, IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "the GPU temperature limit of 80.0 C was still applied when the service started, with \
         nobody watching it; it was put back to 87.0 C"
    );
    assert!(line.starts_with("tuning recovery for g0: ") && line.contains(&detail), "{line}");
    assert_eq!(rig.limit.writes(), [80_000, 87_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(tuning_events(&events), [rig.state()]);
    rig.finish();
}

#[test]
fn something_else_is_left_alone_and_recorded() {
    let rig = after_a_crash("recover-other");
    // Another program has set a value of its own.
    rig.limit.set_current(83_000);
    let line = recover(&rig);
    let detail = closed_with(&rig, IncidentKind::UnresolvedAtStart);
    assert_eq!(
        detail,
        "the GPU temperature limit of 80.0 C, applied earlier, could not be accounted for at \
         start: the GPU temperature limit reads 83.0 C, which is neither what was applied \
         (80.0 C) nor what was there before (87.0 C); nothing was written and the journal entry \
         was closed"
    );
    assert!(line.contains(&detail), "{line}");
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(83_000), "it is not this app's to change");
    rig.finish();
}

#[test]
fn a_limit_that_cannot_be_read_at_start_is_left_alone_and_recorded() {
    let rig = after_a_crash("recover-unreadable");
    rig.limit.fail_reads(Some(GpuError::DeviceNotFound));
    recover(&rig);
    let detail = closed_with(&rig, IncidentKind::UnresolvedAtStart);
    assert!(detail.contains("the GPU temperature limit could not be read (GPU not found)"), "{detail}");
    assert_eq!(rig.limit.writes(), [80_000]);
    rig.limit.fail_reads(None);
    rig.finish();
}

#[test]
fn a_default_that_differs_from_what_was_there_before_still_counts_as_gone() {
    // Before this app's change another program had set 85 C. After a
    // restart of Windows the limit is at the driver's default, 87 C: not
    // what was applied, not what was there before, and still plainly gone.
    let first = rig("recover-default");
    first.limit.set_current(85_000);
    first.apply(80_000).unwrap();
    assert_eq!(first.state().before, Some(limit_mc(85_000)));
    let Rig { dir, limit, engine } = first;
    drop(engine);
    limit.set_current(87_000);
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    recover(&rig);
    closed_with(&rig, IncidentKind::Lost);
    assert_eq!(rig.limit.writes(), [80_000]);
    rig.finish();
}

/// A journal entry as a crash in the middle of an apply leaves it: written,
/// flushed, and the hardware write may or may not have happened.
fn pending_entry() -> JournalEntry {
    JournalEntry {
        gpu: id(),
        pci: identity("g0", 0x10de, "1.0").pci,
        phase: Phase::Pending,
        applied: limit_mc(80_000),
        before: limit_mc(87_000),
        applied_at_unix_s: 1_762_790_401,
        source: TuningSource::Manual,
        // An earlier run of Windows.
        boot_session: Some(BootSession { started_unix_s: 1_000_000_000 }),
    }
}

/// A new service run over a journal that holds `entry`, with the limit at
/// `current_mc`.
fn run_over(name: &str, entry: JournalEntry, current_mc: i64) -> Rig {
    let first = rig(name);
    let mut journal = Journal::default();
    journal.set_entry(entry);
    store::save_journal(&first.dir, &test_trust(), &journal).unwrap();
    first.limit.set_current(current_mc);
    let Rig { dir, limit, engine } = first;
    drop(engine);
    Rig { engine: engine_in(&dir, &limit), dir, limit }
}

#[test]
fn an_entry_that_was_still_pending_is_decided_the_same_way() {
    // The crash came before the write: nothing to put back.
    let rig = run_over("recover-pending-before", pending_entry(), 87_000);
    assert_eq!(rig.state(), TuningState::none(id()), "a pending entry is not reported as applied");
    assert!(rig.engine.check_applied().is_empty(), "and it is not watched");
    let line = recover(&rig);
    assert!(line.ends_with("(Windows has restarted since)"), "{line}");
    closed_with(&rig, IncidentKind::Lost);
    assert!(rig.limit.writes().is_empty());
    rig.finish();

    // The crash came after the write: the value is put back.
    let rig = run_over("recover-pending-after", pending_entry(), 80_000);
    recover(&rig);
    closed_with(&rig, IncidentKind::RevertedAtStart);
    assert_eq!(rig.limit.writes(), [87_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    rig.finish();
}

#[test]
fn a_value_that_cannot_be_put_back_at_start_stays_applied_and_watched() {
    let rig = run_over("recover-stuck", pending_entry(), 80_000);
    rig.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let line = recover(&rig);
    assert!(line.contains("could not be put back to 87.0 C"), "{line}");
    // It is still in place, so it is reported as applied and can be reverted.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(limit_mc(80_000)), Some(limit_mc(87_000))));
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::PutBackFailed);
    assert_eq!(rig.journal().entry(&id()).unwrap().phase, Phase::Applied);
    assert_eq!(rig.limit.current(), Some(80_000));
    assert!(rig.engine.check_applied().is_empty(), "watched, and still there");
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, limit_mc(87_000));
    assert_eq!(rig.limit.current(), Some(87_000));
    rig.finish();
}

#[test]
fn an_entry_for_a_gpu_that_is_not_there_or_not_the_same_is_closed_untouched() {
    // The GPU is gone.
    let rig = run_over("recover-missing", pending_entry(), 80_000);
    let Rig { dir, limit, engine } = rig;
    drop(engine);
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let rig = Rig { engine: start_in(Vec::new(), store), dir, limit };
    let line = recover(&rig);
    assert!(line.contains("that GPU was not found"), "{line}");
    closed_with(&rig, IncidentKind::UnresolvedAtStart);
    assert!(rig.limit.writes().is_empty());
    rig.finish();

    // Another model answers to the same id: the values are not its own.
    let mut other_model = pending_entry();
    other_model.pci = identity("g0", 0x10de, "1.0").pci.map(|mut pci| {
        pci.device_id = 0x9999;
        pci
    });
    let rig = run_over("recover-other-model", other_model, 80_000);
    let line = recover(&rig);
    assert!(line.contains("is now a different model"), "{line}");
    closed_with(&rig, IncidentKind::UnresolvedAtStart);
    assert!(rig.limit.writes().is_empty());
    assert_eq!(rig.limit.current(), Some(80_000));
    rig.finish();
}

#[test]
fn a_clean_journal_has_nothing_to_recover() {
    let rig = rig("recover-clean");
    let lines = rig.engine.recover_tuning_at_start();
    assert_eq!(lines, ["tuning recovery: the journal holds no entry; nothing was left applied"]);
    assert_eq!(rig.limit.reads(), 0, "the hardware is not asked about nothing");
    // Applied and put back in the same run leaves nothing behind either.
    rig.apply(80_000).unwrap();
    rig.engine.revert(&id()).unwrap();
    let Rig { dir, limit, engine } = rig;
    drop(engine);
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert_eq!(rig.engine.recover_tuning_at_start().len(), 1);
    assert_eq!(rig.state(), TuningState::none(id()));
    assert_eq!(rig.limit.writes(), [80_000, 87_000]);
    assert!(fs::read_dir(&rig.dir).unwrap().count() >= 2);
    rig.finish();
}

#[test]
fn an_engine_that_replaces_a_running_one_knows_what_that_one_applied() {
    // The service builds a new engine while the old one still serves, and
    // swaps them afterwards. An apply through the old one in between must
    // not be lost on the new one.
    let old = rig("replace-running");
    let new = engine_in(&old.dir, &old.limit);
    old.apply(80_000).unwrap();
    assert_eq!(new.tuning_state(&id()), old.state());
    assert_eq!(new.controls(&id()).unwrap()[0].applied, Some(80_000));
    // The new engine builds on the old one's "before", and watches its value.
    let Rig { dir, limit, engine } = old;
    drop(engine);
    let new = Rig { engine: new, dir, limit };
    assert_eq!(new.apply(79_000).unwrap().state.before, Some(limit_mc(87_000)));
    new.limit.set_current(87_000);
    let [dropped] = &new.engine.check_applied()[..] else { panic!("one GPU dropped") };
    assert_eq!(dropped.last_incident.as_ref().unwrap().kind, IncidentKind::Dropped);
    // Once no engine holds the folder, the next one reads it from disk.
    let Rig { dir, limit, engine } = new;
    drop(engine);
    let fresh = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert_eq!(fresh.state().last_incident.unwrap().kind, IncidentKind::Dropped);
    assert_eq!(fresh.state().status, TuningStatus::None);
    fresh.finish();
}

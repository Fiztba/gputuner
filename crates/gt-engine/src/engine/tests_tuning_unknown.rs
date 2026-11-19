//! A journal entry whose GPU cannot be looked at when the service starts:
//! the entry is kept, the state is `unknown`, and a later look or a revert
//! settles it. What slice 1 closed as unresolved, and lost sight of.

use std::fs;

use gt_core::{IncidentKind, ProfileState, TuningState, TuningStatus};

use super::tests::{gpu, test_trust};
use super::tests_tuning::{engine_in, id, limit_mc, rig, start_in, tuning_events, Rig};
use super::tests_tuning_recovery::{closed_with, pending_entry, recover};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::{Fake, FakeLimit};
use crate::tuning::store::{self, Journal, JournalEntry, Phase};
use crate::tuning::{TuningError, LOST_ON_TRIAL};

/// Checks that the state of `g0` is unknown and that the incident it shows
/// is the one that says why.
fn kept_as_unknown_in_memory(engine: &Engine) {
    let state = engine.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::Unknown);
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::UnknownAtStart);
}

/// A data folder whose journal holds `entry`, left by a run that is over,
/// and the limit at `current_mc`. No engine runs over it yet.
fn left_behind(name: &str, entry: JournalEntry, current_mc: i64) -> (PathBuf, FakeLimit) {
    let first = rig(name);
    let mut journal = Journal::default();
    journal.set_entry(entry);
    store::save_journal(&first.dir, &test_trust(), &journal).unwrap();
    first.limit.set_current(current_mc);
    let Rig { dir, limit, engine } = first;
    drop(engine);
    (dir, limit)
}

fn store_in(dir: &Path) -> BaselineStore {
    BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() }
}

/// Checks that the state of `g0` is unknown because its entry could not be
/// looked at, that the entry is still in the journal on disk, and returns
/// the reason.
fn kept_as_unknown(engine: &Engine, dir: &Path) -> String {
    let state = engine.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::Unknown, "neither applied nor nothing");
    assert!(!state.is_applied() && state.is_unknown());
    assert!(state.applied.is_none() && state.before.is_none() && state.profile.is_none());
    let incident = state.last_incident.expect("the reason");
    assert_eq!(incident.kind, IncidentKind::UnknownAtStart);
    let journal = store::load_journal(dir, &test_trust()).unwrap();
    assert!(journal.entry(&id()).is_some(), "the entry is kept");
    assert_eq!(journal.incident(&id()), Some(&incident));
    incident.detail
}

#[test]
fn an_entry_for_a_gpu_that_is_missing_is_kept_until_an_engine_finds_the_gpu() {
    let (dir, limit) = left_behind("unknown-missing", pending_entry(), 80_000);
    // The first discovery of this run finds no GPU.
    let degraded = start_in(Vec::new(), store_in(&dir));
    let events = degraded.subscribe_events();
    let [line] = &degraded.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.starts_with("tuning recovery for g0: "), "{line}");
    assert!(line.contains("that GPU was not found") && line.contains("the journal entry is kept"), "{line}");
    let detail = kept_as_unknown(&degraded, &dir);
    assert_eq!(
        detail,
        "the GPU temperature limit of 80.0 C, applied earlier, could not be looked at when the \
         service started: that GPU was not found; nothing was written and the journal entry is \
         kept. It is looked at again once the GPU can be read, and putting back what was there \
         before (87.0 C) settles it too"
    );
    assert_eq!(tuning_events(&events), [degraded.tuning_state(&id())]);
    // Asking again changes nothing and tells nobody anything new.
    assert_eq!(degraded.recover_tuning_at_start().len(), 1);
    assert!(tuning_events(&events).is_empty());
    assert!(degraded.check_applied().is_empty());
    assert!(limit.writes().is_empty() && limit.reads() == 0);

    // A later discovery finds the GPU. The engine that replaces the first
    // one knows the entry is still to be looked at, and looks: the value is
    // still applied, so it is put back, as it would have been at start.
    let better = engine_in(&dir, &limit);
    assert_eq!(better.tuning_state(&id()).status, TuningStatus::Unknown);
    let [line] = &better.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("was still applied when the service started"), "{line}");
    let state = better.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::RevertedAtStart);
    assert_eq!(limit.writes(), [87_000]);
    assert!(store::load_journal(&dir, &test_trust()).unwrap().entries.is_empty());
    // The first engine, still alive, sees the same.
    assert_eq!(degraded.tuning_state(&id()).status, TuningStatus::None);
    drop((degraded, better));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_entry_for_a_gpu_on_a_backend_without_the_control_is_kept_until_a_better_engine() {
    // The value is gone (Windows restarted), but the first discovery has
    // the GPU on a backend that cannot read the limit, as the generic
    // backend cannot: nothing can be said yet.
    let (dir, limit) = left_behind("unknown-generic", pending_entry(), 87_000);
    let generic = gpu("g0", Fake { name: "generic", ..Fake::default() });
    let degraded = start_in(vec![generic], store_in(&dir));
    let [line] = &degraded.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("the GPU temperature limit could not be read"), "{line}");
    let detail = kept_as_unknown(&degraded, &dir);
    assert!(detail.contains("could not be read (the driver returned no value)"), "{detail}");
    // Nothing is applied on top of what is not known.
    let refused = degraded.apply(&id(), &limit_mc(79_000), crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(refused, TuningError::NotAvailable(_)), "{refused:?}");

    // The vendor backend comes up: the entry is closed as lost.
    let better = engine_in(&dir, &limit);
    let [line] = &better.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("is gone") && line.contains("closed as lost"), "{line}");
    let state = better.tuning_state(&id());
    assert_eq!((state.status, state.last_incident.unwrap().kind), (TuningStatus::None, IncidentKind::Lost));
    assert!(limit.writes().is_empty(), "nothing was written at any point");
    // What is known again can be tuned again.
    better.apply(&id(), &limit_mc(80_000), crate::ApplyLevel::Tune).unwrap();
    better.revert(&id()).unwrap();
    drop((degraded, better));
    fs::remove_dir_all(&dir).unwrap();
}

/// A run over a journal that says 80 C is applied to `g0`, whose limit
/// cannot be read when recovery runs. Reads work again when the rig comes
/// back.
fn unreadable_at_start(name: &str, current_mc: i64) -> Rig {
    let applied = JournalEntry { phase: Phase::Applied, ..pending_entry() };
    let (dir, limit) = left_behind(name, applied, current_mc);
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    rig.limit.fail_reads(Some(GpuError::DeviceNotFound));
    let line = recover(&rig);
    assert!(line.contains("the GPU temperature limit could not be read (GPU not found)"), "{line}");
    kept_as_unknown(&rig.engine, &rig.dir);
    rig.limit.fail_reads(None);
    rig
}

#[test]
fn nothing_is_applied_kept_or_watched_while_the_state_is_unknown() {
    let rig = unreadable_at_start("unknown-blocks", 80_000);
    let (reads, writes) = (rig.limit.reads(), rig.limit.writes());
    let refused = rig.apply(79_000).unwrap_err();
    assert!(matches!(refused, TuningError::NotAvailable(_)), "{refused:?}");
    let text = refused.to_string();
    assert!(text.starts_with("nothing more is applied to this GPU for now"), "{text}");
    assert!(text.contains("could not be looked at when the service started"), "{text}");
    assert!(text.contains("Putting back what was there before settles it"), "{text}");
    assert_eq!((rig.limit.reads(), rig.limit.writes()), (reads, writes), "no backend call");
    // A profile is refused the same way, and stays untested.
    let quiet = rig.save("Quiet", 79_000);
    let refused = rig.engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(refused, TuningError::NotAvailable(_)), "{refused:?}");
    assert_eq!(rig.profile(&quiet.id).state, ProfileState::Untested);
    let refused = rig.engine.keep(&id()).unwrap_err().to_string();
    assert!(refused.contains("what is applied to it is not known"), "{refused}");
    // The control does not claim that this app has a value applied, and
    // says before anyone tries that it cannot be changed for now.
    let control = rig.control();
    assert_eq!((control.state.clone(), control.applied), (CapabilityState::ReadOnly, None));
    assert_eq!(control.note.as_deref(), Some(text.as_str()));
    assert_eq!(control.current, Some(80_000), "what the hardware holds is still shown");
    // It is not watched: a value that moves is not called dropped.
    rig.limit.set_current(87_000);
    let reads = rig.limit.reads();
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.limit.reads(), reads);
    kept_as_unknown(&rig.engine, &rig.dir);
    assert!(rig.limit.writes().is_empty());

    // A later look can read the limit, and settles it: the value is gone.
    recover(&rig);
    closed_with(&rig, IncidentKind::Lost);
    rig.apply(79_000).unwrap();
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_revert_settles_a_state_that_is_unknown() {
    let rig = unreadable_at_start("unknown-revert", 80_000);
    // A revert that fails leaves it unknown, and the reason shown stays the
    // one that says why it is unknown.
    rig.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let failed = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(failed, TuningError::Backend(_)), "{failed:?}");
    kept_as_unknown_in_memory(&rig.engine);
    assert_eq!(rig.journal().incident(&id()).unwrap().kind, IncidentKind::PutBackFailed);
    let events = rig.engine.subscribe_events();
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, limit_mc(87_000));
    assert_eq!(rig.limit.writes(), [87_000, 87_000], "the one that failed, and this one");
    assert_eq!(rig.limit.current(), Some(87_000));
    // Nothing is applied, and that is known again; the newest incident is
    // shown again, as for any other state.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.as_ref().unwrap().kind, IncidentKind::PutBackFailed);
    assert_eq!(tuning_events(&events), [state]);
    assert!(rig.journal().entries.is_empty());
    let [line] = &rig.engine.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("the journal holds no entry"), "{line}");
    rig.finish();
}

#[test]
fn an_unknown_entry_that_named_a_profile_fails_it_once_it_is_seen_to_be_lost() {
    // A run applied a profile and ended; the next run cannot read the GPU.
    let first = rig("unknown-profile");
    let quiet = first.save("Quiet", 80_000);
    first.apply_profile(&quiet.id);
    let Rig { dir, limit, engine } = first;
    drop(engine);
    limit.set_current(87_000);
    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    rig.limit.fail_reads(Some(GpuError::DeviceNotFound));
    recover(&rig);
    kept_as_unknown(&rig.engine, &rig.dir);
    // Nothing is known yet, so the profile is as it was, and it cannot be
    // deleted while the entry names it.
    assert_eq!(rig.profile(&quiet.id).state, ProfileState::OnTrial);
    assert!(rig.engine.delete_profile(&quiet.id).is_err());
    rig.limit.fail_reads(None);
    recover(&rig);
    closed_with(&rig, IncidentKind::Lost);
    assert_eq!(
        rig.profile_state(&quiet.id),
        (ProfileState::Failed, Some(LOST_ON_TRIAL.to_owned()))
    );
    rig.finish();
}

#[test]
fn a_later_recovery_leaves_alone_what_this_run_applied() {
    let rig = rig("recover-again");
    assert_eq!(rig.engine.recover_tuning_at_start().len(), 1);
    rig.apply(80_000).unwrap();
    // A better engine replaces this one and sorts out the journal again:
    // the value this run applied is not a leftover, and stays applied.
    let better = engine_in(&rig.dir, &rig.limit);
    let lines = better.recover_tuning_at_start();
    assert_eq!(
        lines,
        ["tuning recovery: nothing is left to sort out; what the journal holds was applied in \
          this run of the service"]
    );
    assert_eq!(better.tuning_state(&id()).status, TuningStatus::Applied);
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(80_000));
    assert_eq!(rig.journal().entry(&id()).unwrap().phase, Phase::Applied);
    // An entry a previous run left, on which this run then applied, is this
    // run's own from then on as well.
    drop(better);
    let Rig { dir, limit, engine } = rig;
    drop(engine);
    let next = Rig { engine: engine_in(&dir, &limit), dir, limit };
    next.apply(79_000).unwrap();
    let [line] = &next.engine.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("nothing is left to sort out"), "{line}");
    assert_eq!(next.state().applied, Some(limit_mc(79_000)));
    assert_eq!(next.engine.revert(&id()).unwrap().restored, limit_mc(87_000));
    assert_eq!(next.state(), TuningState::none(id()));
    next.finish();
}

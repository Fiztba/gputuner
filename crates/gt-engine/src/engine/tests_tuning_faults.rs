//! Tuning when things go wrong: writes that fail or do not read back, and
//! engines with no data folder they can use. No hardware is touched.

use std::fs;

use gt_core::{IncidentKind, TuningState, TuningStatus};
use gt_platform::secure_dir::{self, Kind};

use super::tests::{temp_dir, test_trust};
use super::tests_tuning::{engine_in, id, limit_gpu, limit_mc, rig, start_in, tuning_events, Rig};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::{FakeLimit, FakeSystem};
use crate::tuning::store::{CONFIRMED_FILE, JOURNAL_FILE};
use crate::tuning::TuningError;

fn refused_by_driver() -> GpuError {
    GpuError::vendor_call("NVAPI", -5)
}

/// Checks that nothing stays applied after a failed apply: the state, the
/// journal on disk, and the control, which is read-only for this run.
fn nothing_stays_applied(rig: &Rig, kind: IncidentKind, detail: &str) {
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    assert!(state.applied.is_none() && state.before.is_none());
    let incident = state.last_incident.expect("the failure is recorded");
    assert_eq!((incident.kind, incident.detail.as_str()), (kind, detail));
    let journal = rig.journal();
    assert!(journal.entries.is_empty(), "the journal is closed: {journal:?}");
    assert_eq!(journal.incident(&id()), Some(&incident));
    let control = rig.control();
    assert_eq!(control.state, CapabilityState::ReadOnly);
    assert_eq!(control.applied, None);
    let note = control.note.expect("the reason");
    assert!(note.contains("failed earlier in this run") && note.contains(detail), "{note}");
    // A further apply is refused before the hardware is asked to do anything.
    let writes = rig.limit.writes();
    let again = rig.apply(79_000).unwrap_err();
    assert!(matches!(again, TuningError::NotAvailable(_)), "{again:?}");
    assert!(again.to_string().starts_with("the GPU temperature limit cannot be changed here: "));
    assert_eq!(rig.limit.writes(), writes);
}

#[test]
fn a_write_the_driver_ignores_is_a_mismatch_and_nothing_stays_applied() {
    let rig = rig("tune-ignored");
    let events = rig.engine.subscribe_events();
    rig.limit.ignore_next_writes(1);
    let error = rig.apply(80_000).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let text = "the GPU temperature limit was written as 80.0 C but reads back as 87.0 C; it was \
                put back and nothing stays applied";
    assert_eq!(error.to_string(), text);
    // The value never moved, so there was nothing to write back.
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    let [told] = &tuning_events(&events)[..] else { panic!("one event") };
    assert_eq!(*told, rig.state());
    nothing_stays_applied(&rig, IncidentKind::ApplyFailed, text);
    // A write that did not read back confirms nothing.
    assert!(rig.confirmed().writes.is_empty());
    rig.finish();
}

#[test]
fn a_write_that_lands_on_another_value_is_put_back() {
    let rig = rig("tune-misplaced");
    rig.limit.next_write_lands_on(83_000);
    let error = rig.apply(80_000).unwrap_err();
    let text = "the GPU temperature limit was written as 80.0 C but reads back as 83.0 C; it was \
                put back and nothing stays applied";
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(error.to_string(), text);
    assert_eq!(rig.limit.writes(), [80_000, 87_000], "what was there before was written back");
    assert_eq!(rig.limit.current(), Some(87_000));
    nothing_stays_applied(&rig, IncidentKind::ApplyFailed, text);
    rig.finish();
}

#[test]
fn a_mismatch_on_top_of_an_apply_goes_back_to_the_first_before() {
    let rig = rig("tune-misplaced-on-top");
    rig.apply(80_000).unwrap();
    rig.limit.next_write_lands_on(83_000);
    let error = rig.apply(78_000).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    // Not back to the 80 C this app had applied: nothing stays applied.
    assert_eq!(rig.limit.writes(), [80_000, 78_000, 87_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    let text = "the GPU temperature limit was written as 78.0 C but reads back as 83.0 C; it was \
                put back and nothing stays applied";
    nothing_stays_applied(&rig, IncidentKind::ApplyFailed, text);
    // The earlier write did read back, and stays confirmed.
    assert_eq!(rig.confirmed().writes.len(), 1);
    rig.finish();
}

#[test]
fn a_write_the_driver_refuses_leaves_nothing_applied() {
    let rig = rig("tune-refused");
    let events = rig.engine.subscribe_events();
    rig.limit.fail_next_writes(1, refused_by_driver());
    let error = rig.apply(80_000).unwrap_err();
    assert!(matches!(&error, TuningError::Backend(e) if *e == refused_by_driver()), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the driver did not accept the change: NVAPI failed with vendor status -5"
    );
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(tuning_events(&events).len(), 1);
    let detail = "the GPU temperature limit could not be set to 80.0 C: the driver did not \
                  accept the write (NVAPI failed with vendor status -5); nothing was changed and \
                  nothing stays applied";
    nothing_stays_applied(&rig, IncidentKind::ApplyFailed, detail);
    rig.finish();
}

#[test]
fn a_refused_write_on_top_of_an_apply_puts_the_first_before_back() {
    let rig = rig("tune-refused-on-top");
    rig.apply(80_000).unwrap();
    rig.limit.fail_next_writes(1, refused_by_driver());
    let error = rig.apply(78_000).unwrap_err();
    assert!(matches!(error, TuningError::Backend(_)), "{error:?}");
    assert_eq!(rig.limit.writes(), [80_000, 78_000, 87_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    let detail = "the GPU temperature limit could not be set to 78.0 C: the driver did not \
                  accept the write (NVAPI failed with vendor status -5); what was there before \
                  was put back and nothing stays applied";
    nothing_stays_applied(&rig, IncidentKind::ApplyFailed, detail);
    rig.finish();
}

#[test]
fn a_value_that_cannot_be_put_back_is_said_and_kept_in_the_journal() {
    let rig = rig("tune-stuck");
    rig.apply(80_000).unwrap();
    // The driver refuses the new value and the way back as well.
    rig.limit.fail_next_writes(2, refused_by_driver());
    let error = rig.apply(78_000).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(rig.limit.writes(), [80_000, 78_000, 87_000]);
    assert_eq!(rig.limit.current(), Some(80_000), "the hardware kept the earlier value");
    let detail = "the GPU temperature limit could not be set to 78.0 C: the driver did not \
                  accept the write (NVAPI failed with vendor status -5); it could not be put \
                  back to 87.0 C: the driver did not accept the write (NVAPI failed with vendor \
                  status -5); what was applied may still be in place (the GPU temperature limit \
                  of 78.0 C): it stays applied in part, is watched, and putting back what was \
                  there before (a revert) can be tried again";
    assert_eq!(error.to_string(), detail, "the client is told what to do");
    // The entry is not closed: a value that is not what was there before
    // stays in the journal, so that a revert has something to put back.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    let incident = state.last_incident.expect("the failure is recorded");
    assert_eq!((incident.kind, incident.detail.as_str()), (IncidentKind::PutBackFailed, detail));
    let entry = rig.journal().entry(&id()).cloned().expect("the entry stays");
    assert_eq!((entry.applied, entry.before), (limit_mc(78_000), limit_mc(87_000)));
    assert_eq!(rig.control().state, CapabilityState::ReadOnly);
    // The revert is tried again and puts back what was there before.
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, limit_mc(87_000));
    assert_eq!(rig.limit.current(), Some(87_000));
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_revert_that_fails_keeps_the_entry_so_that_it_can_be_tried_again() {
    let rig = rig("tune-revert-fails");
    rig.apply(80_000).unwrap();
    let events = rig.engine.subscribe_events();
    rig.limit.fail_next_writes(1, refused_by_driver());
    let error = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(&error, TuningError::Backend(e) if *e == refused_by_driver()), "{error:?}");
    // Still applied, and still in the journal.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.applied, Some(limit_mc(80_000)));
    let incident = state.last_incident.clone().expect("the failure is recorded");
    assert_eq!(incident.kind, IncidentKind::PutBackFailed);
    assert_eq!(
        incident.detail,
        "the GPU temperature limit could not be put back to 87.0 C: the driver did not accept \
         the write (NVAPI failed with vendor status -5); what was applied may still be in place"
    );
    assert!(rig.journal().entry(&id()).is_some());
    assert_eq!(tuning_events(&events), [state]);
    assert_eq!(rig.control().state, CapabilityState::ReadOnly);

    // The driver ignores the next one: it does not read back.
    rig.limit.ignore_next_writes(1);
    let error = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the GPU temperature limit could not be put back to 87.0 C: it reads 80.0 C after the \
         write; what was applied may still be in place"
    );
    assert_eq!(rig.state().status, TuningStatus::Applied);

    // The third time it works; a revert is never refused for the control's state.
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, limit_mc(87_000));
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

/// Checks that `engine` refuses to apply with `not_available`, that the
/// text holds every one of `parts`, and that no backend was asked anything.
fn refuses_without_asking(engine: &Engine, limit: &FakeLimit, parts: &[&str]) -> String {
    let (reads, writes) = (limit.reads(), limit.writes());
    let error = engine.apply(&id(), &limit_mc(80_000), crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    let text = error.to_string();
    for part in parts {
        assert!(text.contains(part), "`{part}` is missing from: {text}");
    }
    assert!(!text.to_lowercase().contains("repair"), "{text}");
    assert_eq!((limit.reads(), limit.writes()), (reads, writes), "no backend call");
    assert_eq!(limit.current(), Some(87_000));
    assert!(!engine.tuning_state(&id()).is_applied());
    text
}

/// Checks that `engine` says it does not know what is applied, with the
/// journal as the reason, and returns that reason.
fn state_is_unknown(engine: &Engine) -> String {
    let state = engine.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::Unknown, "never \"nothing applied\"");
    assert!(state.applied.is_none() && state.before.is_none() && state.source.is_none());
    let incident = state.last_incident.expect("the reason");
    assert_eq!(incident.kind, IncidentKind::JournalUnreadable);
    assert!(incident.detail.starts_with("the tuning journal cannot be used: "), "{}", incident.detail);
    incident.detail
}

#[test]
fn without_a_data_folder_nothing_is_applied_and_no_backend_is_asked() {
    let limit = FakeLimit::laptop();
    let engine = start_in(vec![limit_gpu(&limit)], BaselineStore::Memory);
    let text = refuses_without_asking(
        &engine,
        &limit,
        &[
            "nothing can be applied here",
            "started without a folder",
            "needs the installed service, or a foreground run of it with administrator rights",
        ],
    );
    // With no journal at all, nothing is applied: that much is known.
    assert_eq!(engine.tuning_state(&id()), TuningState::none(id()));
    // The control says the same before anyone tries.
    let control = engine.controls(&id()).unwrap().remove(0);
    assert_eq!(control.state, CapabilityState::ReadOnly);
    assert_eq!(control.note.as_deref(), Some(text.as_str()));
    assert_eq!(control.current, Some(87_000), "it is still shown");
    // Nothing is applied, so a revert has nothing to do and recovery
    // nothing to read.
    assert!(engine.revert(&id()).unwrap().restored.is_empty());
    assert!(engine.check_applied().is_empty());
    let [line] = &engine.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("no journal is kept"), "{line}");
    assert!(limit.writes().is_empty());
}

#[test]
fn an_engine_that_only_reads_never_applies() {
    let dir = temp_dir("tune-read-only");
    let limit = FakeLimit::laptop();
    // What the service left behind: something applied.
    let service = engine_in(&dir, &limit);
    service.apply(&id(), &limit_mc(80_000), crate::ApplyLevel::Tune).unwrap();
    drop(service);
    limit.set_current(87_000);

    let system = Arc::new(FakeSystem::default());
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let discovery = super::tests::discovery_of(vec![limit_gpu(&limit)]);
    let engine = Engine::read_only_with(discovery, store, journal, config, system).unwrap();
    // It can show what the journal says is applied...
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::Applied);
    let control = engine.controls(&id()).unwrap().remove(0);
    assert_eq!((control.state.clone(), control.applied), (CapabilityState::ReadOnly, Some(80_000)));
    assert!(control.note.unwrap().contains("only reads (direct mode)"));
    // ...and writes neither the hardware nor the folder, whatever is asked.
    let (reads, writes) = (limit.reads(), limit.writes());
    let before = fs::read(dir.join(JOURNAL_FILE)).unwrap();
    let refused = engine.apply(&id(), &limit_mc(79_000), crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(&refused, TuningError::NotAvailable(text) if text.contains("only reads")));
    assert_eq!(limit.reads(), reads, "no backend call");
    let refused = engine.revert(&id()).unwrap_err();
    assert!(matches!(&refused, TuningError::NotAvailable(text) if text.contains("only reads")));
    assert!(engine.recover_tuning_at_start()[0].contains("no journal is kept"));
    assert_eq!(limit.writes(), writes);
    assert_eq!(fs::read(dir.join(JOURNAL_FILE)).unwrap(), before);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_that_is_not_trusted_takes_no_journal_and_nothing_is_applied() {
    // An ordinary folder, as any user could make under ProgramData, judged
    // by the rule the service uses.
    let dir = temp_dir("tune-untrusted-folder");
    fs::create_dir_all(&dir).unwrap();
    let limit = FakeLimit::laptop();
    let store = BaselineStore::Dir { dir: dir.clone(), trust: Trust::machine() };
    let engine = start_in(vec![limit_gpu(&limit)], store);
    let text = refuses_without_asking(&engine, &limit, &["is not trusted and is not used"]);
    assert!(!text.contains("administrator rights"), "rights do not cure it: {text}");
    // What a journal in that folder may say is not known, and the state
    // says so instead of "nothing applied".
    assert!(state_is_unknown(&engine).contains("is not trusted and is not used"));
    let control = engine.controls(&id()).unwrap().remove(0);
    assert_eq!(control.state, CapabilityState::ReadOnly);
    assert!(control.note.unwrap().contains("is not trusted"));
    let [line] = &engine.recover_tuning_at_start()[..] else { panic!("one line") };
    assert!(line.contains("the journal could not be read") && line.contains("not trusted"), "{line}");
    drop(engine);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "nothing was put into it");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_journal_that_cannot_be_understood_blocks_applying_and_is_left_alone() {
    let dir = temp_dir("tune-corrupt");
    let limit = FakeLimit::laptop();
    drop(engine_in(&dir, &limit));
    secure_dir::write_file(&dir, JOURNAL_FILE, &test_trust(), Kind::Data, b"{broken").unwrap();

    let engine = engine_in(&dir, &limit);
    let text = refuses_without_asking(&engine, &limit, &[JOURNAL_FILE, "left untouched"]);
    assert!(text.starts_with("nothing can be applied here"), "{text}");
    // What is applied is not known: the state says so, with the reason, and
    // a revert cannot claim to have nothing to do.
    let reason = state_is_unknown(&engine);
    assert!(reason.contains(JOURNAL_FILE) && reason.contains("left untouched"), "{reason}");
    let unknown = engine.revert(&id()).unwrap_err();
    assert!(matches!(unknown, TuningError::Store(_)), "{unknown:?}");
    assert!(unknown.to_string().starts_with("what is applied is not known"), "{unknown}");
    let events = engine.subscribe_events();
    assert!(engine.check_applied().is_empty());
    assert!(tuning_events(&events).is_empty(), "still unreadable: nothing to tell");
    assert_eq!(fs::read(dir.join(JOURNAL_FILE)).unwrap(), b"{broken");
    assert!(limit.writes().is_empty());

    // An administrator removes the file. The next look at what is applied
    // reads the journal again, and the listeners hear that the state is
    // known again: nothing is applied.
    fs::remove_file(dir.join(JOURNAL_FILE)).unwrap();
    assert!(engine.check_applied().is_empty());
    assert_eq!(tuning_events(&events), [TuningState::none(id())]);
    assert_eq!(engine.tuning_state(&id()), TuningState::none(id()));
    // The same engine applies again.
    engine.apply(&id(), &limit_mc(80_000), crate::ApplyLevel::Tune).unwrap();
    assert_eq!(engine.controls(&id()).unwrap()[0].state, CapabilityState::Available);
    engine.revert(&id()).unwrap();
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_confirmation_that_cannot_be_recorded_leaves_the_control_unverified() {
    let rig = rig("tune-unrecorded");
    // The confirmed-writes file cannot be understood; the journal is fine.
    secure_dir::write_file(&rig.dir, CONFIRMED_FILE, &test_trust(), Kind::Data, b"{broken").unwrap();
    let applied = rig.apply(80_000).unwrap();
    // The apply stands: it was journaled, written and read back.
    assert_eq!(applied.state.status, TuningStatus::Applied);
    assert!(applied.first_confirmed.is_empty(), "nothing was recorded, so nothing is claimed");
    let control = rig.control();
    assert_eq!(control.state, CapabilityState::Unverified);
    let note = control.note.unwrap();
    assert!(note.contains("could not be recorded as confirmed") && note.contains(CONFIRMED_FILE), "{note}");
    assert_eq!(fs::read(rig.dir.join(CONFIRMED_FILE)).unwrap(), b"{broken");
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_value_outside_the_range_the_gpu_reports_now_is_not_written_even_to_put_it_back() {
    let rig = rig("tune-range-moved");
    rig.apply(80_000).unwrap();
    // The range the driver reports no longer holds what was there before.
    rig.limit.set_range(Some(75_000), Some(85_000), Some(85_000));
    let error = rig.engine.revert(&id()).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the GPU temperature limit could not be put back to 87.0 C: 87.0 C is outside the \
         75.0 C to 85.0 C the GPU reports now, so it was not written; what was applied may \
         still be in place"
    );
    assert_eq!(rig.limit.writes(), [80_000], "nothing was sent to the driver");
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied, "the entry stays");
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::PutBackFailed);
    // With the range back, the revert goes through.
    rig.limit.set_range(Some(75_000), Some(87_000), Some(87_000));
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, limit_mc(87_000));
    assert_eq!(rig.limit.writes(), [80_000, 87_000]);
    rig.finish();
}

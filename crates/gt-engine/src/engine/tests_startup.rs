//! Start-up apply and the boot guard, through the engine, with the run of
//! Windows told by a value the test chooses. On a fake temperature limit;
//! no hardware is touched.

use gt_core::{IncidentKind, Profile, ProfileDraft, ProfileState, TuningSource, TuningStatus};

use super::tests::test_trust;
use super::tests_profiles::change_of;
use super::tests_tuning::{engine_in, id, limit_mc, rig, tuning_events, Rig};
use super::*;
use crate::profiles::store::{self, StartPhase, StartRecord, StartRecords, START_APPLY_FILE};
use crate::profiles::{Settle, BOOT_GUARD_TRIPPED};
use crate::testing::FakeLimit;
use crate::tuning::store::{self as journal_store, Phase};

use ProfileState::{Kept, Suspect};

/// Two runs of Windows, as the creation time of the System process names
/// them, and a third.
pub(super) const MONDAY: u64 = 134_072_352_000_000_123;
pub(super) const TUESDAY: u64 = 134_073_216_000_000_456;
const WEDNESDAY: u64 = 134_074_080_000_000_789;

/// A data folder that holds the profile `Quiet` (80 C), kept and marked
/// "apply at start", with nothing applied; the run that made it is over.
pub(super) fn kept_and_marked(name: &str) -> (PathBuf, FakeLimit, Profile) {
    let first = rig(name);
    let quiet = first.kept("Quiet", 80_000);
    let marked = ProfileDraft { automatic: gt_core::Automatic::BOTH, ..change_of(&quiet) };
    let quiet = first.engine.put_profile(&marked).unwrap();
    first.engine.revert(&id()).unwrap();
    assert_eq!((quiet.state, quiet.automatic.any()), (Kept, true));
    let Rig { dir, limit, engine } = first;
    drop(engine);
    (dir, limit, quiet)
}

/// A run of the service over `dir`, in the run of Windows `session`, up to
/// the point where it has sorted out the journal: what the service does
/// before it calls start-up apply.
pub(super) fn service_run(dir: &Path, limit: &FakeLimit, session: Option<u64>) -> Rig {
    let mut engine = engine_in(dir, limit);
    engine.set_boot_session_source(Arc::new(move || session));
    engine.recover_tuning_at_start();
    Rig { dir: dir.to_path_buf(), limit: limit.clone(), engine }
}

impl Rig {
    /// The one line start-up apply returns.
    pub(super) fn start(&self) -> String {
        let mut lines = self.engine.start_up_apply();
        assert_eq!(lines.len(), 1, "{lines:?}");
        lines.remove(0)
    }

    fn records(&self) -> StartRecords {
        store::load_start_records(&self.dir, &test_trust()).unwrap()
    }

    /// The record of `g0`: the profile it names, its session and its phase.
    pub(super) fn record(&self) -> Option<(String, u64, StartPhase)> {
        let records = self.records();
        records.record(&id()).map(|r| (r.profile.clone(), r.boot_session, r.phase))
    }

    /// The service stops in an orderly way: the record is settled, what is
    /// applied is put back, and the engine goes.
    pub(super) fn stop(self) -> (PathBuf, FakeLimit) {
        self.engine.settle_start_up_apply(Settle::Stopped);
        self.engine.revert(&id()).unwrap();
        let Rig { dir, limit, engine } = self;
        drop(engine);
        (dir, limit)
    }

    /// The machine goes down: the engine is gone without a word, and the
    /// driver has lost what was applied.
    fn crash(self) -> (PathBuf, FakeLimit) {
        let Rig { dir, limit, engine } = self;
        drop(engine);
        limit.set_current(87_000);
        (dir, limit)
    }
}

#[test]
fn a_kept_profile_marked_for_start_is_applied_with_its_record_written_first() {
    let (dir, limit, quiet) = kept_and_marked("start-applied");
    let rig = service_run(&dir, &limit, Some(MONDAY));
    // What the two files hold at the moment the hardware is written.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (at, record) = (dir.clone(), Arc::clone(&seen));
    rig.limit.on_write(move |_| {
        let records = store::load_start_records(&at, &test_trust()).unwrap();
        let journal = journal_store::load_journal(&at, &test_trust()).unwrap();
        record.lock().unwrap().push((records, journal));
    });
    let events = rig.engine.subscribe_events();
    let writes = rig.limit.writes().len();
    let line = rig.start();
    rig.limit.on_write(|_| {});
    assert_eq!(
        line,
        format!(
            "start-up apply for g0: the profile `Quiet` ({}) was applied: the GPU temperature \
             limit of 80.0 C; before: 87.0 C",
            quiet.id
        )
    );
    // The record was on disk, in progress, before the write; and so was
    // the journal entry, which names the source and the profile.
    let seen = seen.lock().unwrap();
    let [(records, journal)] = &seen[..] else { panic!("one write: {}", seen.len()) };
    let expected = StartRecord {
        gpu: id(),
        profile: quiet.id.clone(),
        boot_session: MONDAY,
        phase: StartPhase::InProgress,
        at_unix_s: records.records[0].at_unix_s,
        raised: false,
    };
    assert_eq!(records.records, [expected]);
    let entry = journal.entry(&id()).expect("the journal entry");
    assert_eq!((entry.phase, entry.source), (Phase::Pending, TuningSource::StartUp));
    assert_eq!(entry.profile.as_deref(), Some(quiet.id.as_str()));

    // The same apply as any other: written once, read back, and announced.
    assert_eq!(rig.limit.writes()[writes..], [80_000]);
    let state = rig.state();
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(state.profile.as_deref(), Some(quiet.id.as_str()));
    assert_eq!((state.applied, state.before), (Some(limit_mc(80_000)), Some(limit_mc(87_000))));
    assert_eq!(tuning_events(&events), [state.clone()]);
    // A kept profile stays kept, and says when it was last applied.
    let applied = rig.profile(&quiet.id);
    assert_eq!((applied.state, applied.last_applied_at_unix_s), (Kept, state.applied_at_unix_s));
    // Until it is settled the record stays in progress.
    assert_eq!(rig.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
    // Once per run of Windows: asking again applies nothing.
    let again = rig.start();
    assert!(again.contains("was already made on this GPU in this run of Windows"), "{again}");
    assert_eq!(rig.limit.writes().len(), writes + 1);
    rig.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn without_a_boot_session_marker_nothing_is_applied_at_start() {
    let (dir, limit, quiet) = kept_and_marked("start-no-marker");
    let rig = service_run(&dir, &limit, None);
    let writes = rig.limit.writes();
    let line = rig.start();
    assert!(line.starts_with("start-up apply for g0: the profile `Quiet`"), "{line}");
    assert!(line.contains("is not applied: this run of Windows cannot be told from the last one"), "{line}");
    assert!(line.contains("the Windows System process"), "{line}");
    assert_eq!(rig.limit.writes(), writes, "nothing was written");
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(!rig.dir.join(START_APPLY_FILE).exists(), "no record was started");
    // The user expects it to be in force: the incident says why it is not.
    let incident = rig.state().last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::StartApplyRefused);
    assert!(incident.detail.contains("was not applied at start"), "{}", incident.detail);
    assert_eq!(rig.profile(&quiet.id).state, Kept);
    rig.finish();
}

#[test]
fn a_record_still_in_progress_from_another_run_of_windows_trips_the_boot_guard() {
    let (dir, limit, quiet) = kept_and_marked("start-guard");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    // The machine goes down inside the two minutes.
    let (dir, limit) = monday.crash();

    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    // Recovery found the values gone; a kept profile stays kept through that.
    assert_eq!(tuesday.profile(&quiet.id).state, Kept);
    let writes = tuesday.limit.writes();
    let events = tuesday.engine.subscribe_events();
    let line = tuesday.start();
    assert!(line.starts_with("start-up apply for g0: the boot guard tripped: "), "{line}");
    assert!(line.contains("did not end in an orderly way"), "{line}");
    // Nothing is applied, the profile is suspect, and the record is cleared.
    assert_eq!(tuesday.limit.writes(), writes);
    assert_eq!(tuesday.limit.current(), Some(87_000));
    let suspect = tuesday.profile(&quiet.id);
    assert_eq!((suspect.state, suspect.state_detail.as_deref()), (Suspect, Some(BOOT_GUARD_TRIPPED)));
    assert!(!suspect.automatic.any(), "marked again by hand, once it is kept again");
    assert_eq!(tuesday.stored_profiles(), [suspect]);
    assert_eq!(tuesday.record(), None);
    let state = tuesday.state();
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.clone().expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SuspectAtStart);
    assert!(incident.detail.contains("the machine may have gone down under it"), "{}", incident.detail);
    assert_eq!(tuning_events(&events), [state]);
    // Tripped once: asking again in the same start finds no marked profile.
    let again = tuesday.start();
    assert_eq!(again, "start-up apply: no profile is marked to be applied at start");
    let (dir, limit) = tuesday.stop();

    // Nor does the next start apply it.
    let wednesday = service_run(&dir, &limit, Some(WEDNESDAY));
    assert_eq!(wednesday.start(), "start-up apply: no profile is marked to be applied at start");
    assert_eq!(wednesday.record(), None);
    // The user applies it, keeps it and marks it again by hand...
    wednesday.apply_profile(&quiet.id);
    let (kept, _) = wednesday.engine.keep(&id()).unwrap();
    let marked = ProfileDraft { automatic: gt_core::Automatic::BOTH, ..change_of(&kept) };
    wednesday.engine.put_profile(&marked).unwrap();
    let (dir, limit) = wednesday.stop();
    // ...and from the start after that it is applied again.
    let later = service_run(&dir, &limit, Some(WEDNESDAY + 1));
    assert!(later.start().contains("was applied"));
    assert_eq!(later.limit.current(), Some(80_000));
    later.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_boot_guard_trips_on_a_record_whose_profile_was_deleted_since() {
    let (dir, limit, quiet) = kept_and_marked("start-guard-deleted");
    // The last start-up apply on this GPU never ended, and the profile it
    // applied is gone; another kept profile is marked for start now.
    let mut records = StartRecords::default();
    records.set(StartRecord {
        gpu: id(),
        profile: "p-00000000000000aa".into(),
        boot_session: MONDAY,
        phase: StartPhase::InProgress,
        at_unix_s: 1,
        raised: false,
    });
    store::save_start_records(&dir, &test_trust(), &records).unwrap();
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    let writes = tuesday.limit.writes();
    let line = tuesday.start();
    assert!(line.contains("the boot guard tripped"), "{line}");
    assert!(line.contains("the profile p-00000000000000aa (no longer stored)"), "{line}");
    // Nothing is applied to that GPU in this start, whatever is marked now;
    // the record is cleared, and the profile that is there is not blamed.
    assert_eq!(tuesday.limit.writes(), writes);
    assert_eq!(tuesday.record(), None);
    assert_eq!(tuesday.profile(&quiet.id).state, Kept);
    assert_eq!(tuesday.state().last_incident.unwrap().kind, IncidentKind::SuspectAtStart);
    tuesday.finish();
}

#[test]
fn a_record_from_this_run_of_windows_means_the_apply_was_already_attempted() {
    let (dir, limit, quiet) = kept_and_marked("start-same-session");
    let first = service_run(&dir, &limit, Some(MONDAY));
    first.start();
    // The service is stopped and started again; Windows keeps running.
    let (dir, limit) = first.stop();
    let second = service_run(&dir, &limit, Some(MONDAY));
    assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
    let writes = second.limit.writes();
    let line = second.start();
    assert!(line.contains("is not applied: a start-up apply was already made"), "{line}");
    assert!(line.contains("it ended with a stop"), "{line}");
    assert_eq!(second.limit.writes(), writes);
    assert_eq!(second.state().status, TuningStatus::None);
    assert_eq!(second.profile(&quiet.id).state, Kept);
    let (dir, limit) = second.stop();

    // In any phase: a record this run of Windows left in progress (the
    // service was ended without a word) is not taken for a crash of the
    // machine, and the apply is not repeated. (One whose journal entry this
    // start's recovery found left behind is settled as stopped since
    // 2026-12-02: `tests_startup_same_run`.)
    let in_progress = StartRecord {
        gpu: id(),
        profile: quiet.id.clone(),
        boot_session: MONDAY,
        phase: StartPhase::InProgress,
        at_unix_s: 1,
        raised: false,
    };
    for phase in [StartPhase::InProgress, StartPhase::Survived] {
        let mut records = StartRecords::default();
        records.set(StartRecord { phase, ..in_progress.clone() });
        store::save_start_records(&dir, &test_trust(), &records).unwrap();
        let third = service_run(&dir, &limit, Some(MONDAY));
        let lines = third.engine.start_up_apply();
        let line = lines.last().expect("a line");
        assert!(line.contains("was already made on this GPU in this run of Windows"), "{line}");
        assert_eq!(third.profile(&quiet.id).state, Kept, "{phase:?}");
        if phase == StartPhase::InProgress {
            // No journal entry of it was left: its values were gone before
            // that run ended, and the record stays for the boot guard.
            assert!(lines[0].contains("its record stays in progress"), "{lines:?}");
        } else {
            assert_eq!(lines.len(), 1, "{lines:?}");
        }
        assert_eq!(third.record(), Some((quiet.id.clone(), MONDAY, phase)));
        assert_eq!(third.limit.current(), Some(87_000));
        third.stop();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_apply_that_is_still_in_place_after_two_minutes_is_recorded_as_survived() {
    let (dir, limit, quiet) = kept_and_marked("start-survived");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    // Nothing to settle before anything was applied.
    assert_eq!(monday.engine.start_up_applies_pending(), 0);
    assert!(monday.engine.settle_start_up_apply(Settle::Survived).is_empty());
    monday.start();
    assert_eq!(monday.engine.start_up_applies_pending(), 1, "the service owes a settling");
    let reads = monday.limit.reads();
    let lines = monday.engine.settle_start_up_apply(Settle::Survived);
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("is recorded as survived: its values are still in place"), "{line}");
    assert_eq!(monday.limit.reads(), reads + 1, "the control was read back to see");
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Survived)));
    assert_eq!(monday.engine.start_up_applies_pending(), 0);
    // Settled once; a stop afterwards does not turn it into "stopped".
    assert!(monday.engine.settle_start_up_apply(Settle::Stopped).is_empty());
    assert_eq!(monday.record().unwrap().2, StartPhase::Survived);
    // The machine goes down later, for whatever reason: the guard is clear,
    // and the next start applies the profile again.
    let (dir, limit) = monday.crash();
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    assert!(tuesday.start().contains("was applied"));
    assert_eq!(tuesday.profile(&quiet.id).state, Kept);
    assert_eq!(tuesday.record(), Some((quiet.id.clone(), TUESDAY, StartPhase::InProgress)));
    tuesday.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The record's file is open elsewhere (a reader of this app's, a virus
/// scanner) for longer than a save waits, so the record cannot be written.
/// The apply is then not said to be recorded as survived, and it stays owed:
/// the next settling writes it. Until 2026-11-27 it was forgotten, the log
/// said "recorded as survived", and the boot guard would have tripped at the
/// next start of Windows on an apply that had survived.
#[test]
fn a_record_that_could_not_be_written_is_not_called_survived_and_is_settled_again() {
    let (dir, limit, quiet) = kept_and_marked("start-survived-held");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    let held = std::fs::File::open(dir.join(START_APPLY_FILE)).unwrap();
    let lines = monday.engine.settle_start_up_apply(Settle::Survived);
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("are still in place, but the record of start-up applies could not be written"), "{line}");
    assert!(line.contains("it is written again at the next settling"), "{line}");
    assert!(!line.contains("is recorded as survived"), "{line}");
    assert_eq!(monday.engine.start_up_applies_pending(), 1, "still owed a settling");
    drop(held);
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
    // The next settling, with the file free again.
    let lines = monday.engine.settle_start_up_apply(Settle::Survived);
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("is recorded as survived: its values are still in place"), "{line}");
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Survived)));
    assert_eq!(monday.engine.start_up_applies_pending(), 0);
    monday.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_stop_inside_the_two_minutes_is_recorded_as_stopped_and_is_no_crash() {
    let (dir, limit, quiet) = kept_and_marked("start-stopped");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    // Windows shuts down: the service settles its record and writes nothing
    // to hardware; the values go with the driver.
    let writes = monday.limit.writes();
    let lines = monday.engine.settle_start_up_apply(Settle::Stopped);
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("is recorded as stopped"), "{line}");
    assert_eq!(monday.limit.writes(), writes);
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
    let (dir, limit) = monday.crash();

    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    let line = tuesday.start();
    assert!(line.contains("was applied"), "an ordinary shutdown is not a crash: {line}");
    assert_eq!(tuesday.profile(&quiet.id).state, Kept);
    tuesday.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_apply_that_fails_at_start_clears_the_record_and_leaves_the_profile_kept() {
    // The driver refuses the write.
    let (dir, limit, quiet) = kept_and_marked("start-failed");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let line = monday.start();
    assert!(line.contains("was not applied: the driver did not accept the change"), "{line}");
    assert!(line.ends_with("the profile stays kept"), "{line}");
    assert_eq!(monday.record(), None, "the record is cleared");
    assert_eq!(monday.profile(&quiet.id).state, Kept);
    let state = monday.state();
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::ApplyFailed, "recorded by the apply");
    assert_eq!(monday.limit.current(), Some(87_000));
    let (dir, limit) = monday.crash();
    // No record is left, so the next start is no boot-guard matter.
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    assert!(tuesday.start().contains("was applied"));
    let (dir, limit) = tuesday.stop();

    // The apply is refused before anything is written: the range the GPU
    // reports no longer holds the profile's value.
    limit.set_range(Some(82_000), Some(87_000), Some(87_000));
    let wednesday = service_run(&dir, &limit, Some(WEDNESDAY));
    let writes = wednesday.limit.writes();
    let line = wednesday.start();
    assert!(line.contains("was not applied: 80.0 C is outside the 82.0 to 87.0 C"), "{line}");
    assert_eq!(wednesday.limit.writes(), writes);
    assert_eq!(wednesday.record(), None);
    assert_eq!(wednesday.profile(&quiet.id).state, Kept);
    let incident = wednesday.state().last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::StartApplyRefused);
    assert!(incident.detail.contains("was not applied at start: 80.0 C is outside"), "{}", incident.detail);
    wednesday.finish();
}

#[test]
fn values_gone_inside_the_two_minutes_are_not_recorded_as_survived() {
    let (dir, limit, quiet) = kept_and_marked("start-dropped");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    // The driver is reset a minute after the start-up apply.
    monday.limit.set_current(87_000);
    let lines = monday.engine.settle_start_up_apply(Settle::Survived);
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("is not recorded as survived"), "{line}");
    assert!(line.contains("reads 87.0 C where 80.0 C was applied"), "{line}");
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
    // The watch finds the drop; kept, the profile stays kept for now.
    assert_eq!(monday.engine.check_applied().len(), 1);
    assert_eq!(monday.profile(&quiet.id).state, Kept);
    let (dir, limit) = monday.crash();
    // The record never became "survived": the next start trips the guard.
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    assert!(tuesday.start().contains("the boot guard tripped"));
    assert_eq!(tuesday.profile(&quiet.id).state, Suspect);
    tuesday.finish();
}

#[test]
fn values_taken_away_on_purpose_inside_the_two_minutes_end_the_trial_in_order() {
    for by_hand in [false, true] {
        let (dir, limit, quiet) = kept_and_marked(&format!("start-released-{by_hand}"));
        let monday = service_run(&dir, &limit, Some(MONDAY));
        monday.start();
        // The user puts the values back, or applies others by hand.
        if by_hand {
            monday.apply(79_000).unwrap();
        } else {
            monday.engine.revert(&id()).unwrap();
        }
        assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
        // There is nothing left to settle after two minutes.
        assert_eq!(monday.engine.start_up_applies_pending(), 0);
        assert!(monday.engine.settle_start_up_apply(Settle::Survived).is_empty());
        let (dir, limit) = monday.crash();
        let tuesday = service_run(&dir, &limit, Some(TUESDAY));
        assert!(tuesday.start().contains("was applied"), "the guard is clear");
        tuesday.stop();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

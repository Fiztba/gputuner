//! Start-up apply and the boot guard through whole runs of the service: the
//! profile marked "apply at start" is applied once discovery has finished,
//! its record is settled after two minutes (shortened here), at a stop and
//! at a Windows shutdown, and the boot guard and "once per run of Windows"
//! hold. The run of Windows is a value each test chooses; the engines have
//! one GPU whose only control is the engine crate's fake temperature limit,
//! which lives in memory, and every file goes to a temporary folder.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gt_core::{GpuId, IncidentKind, Profile, ProfileState, TuningSource, TuningStatus};
use gt_engine::profiles::store::{load_applied_at_stop, load_profiles};
use gt_engine::profiles::{StartPhase, BOOT_GUARD_TRIPPED, START_APPLY_FILE};
use gt_engine::testing::FakeLimit;
use gt_engine::tuning::store::load_journal;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::tests::{context, fast, Run};
use super::*;
use crate::pipe_server::wire_tests::Client;
use crate::testing::{
    in_session, kept_and_marked, leave_start_record, start_record, temp_dir, test_trust,
    tuning_engine, unique_gpu, wait_for, Gate, MONDAY, TUESDAY,
};

const CLEAN_STOP: Outcome = Outcome { requested: true, failure: None, abandon: false };

/// A data folder that holds the profile `Quiet` (80 C), kept and marked
/// "apply at start", for a GPU with the laptop's limit (75 to 87 C, at
/// 87 C) and nothing applied. Making it wrote the limit twice.
struct Folder {
    dir: PathBuf,
    gpu: String,
    limit: FakeLimit,
    quiet: Profile,
}

impl Folder {
    fn prepared(tag: &str) -> Self {
        let (dir, gpu, limit) = (temp_dir(tag), unique_gpu(tag), FakeLimit::laptop());
        let quiet = kept_and_marked(&dir, &gpu, &limit);
        assert_eq!(limit.writes(), [80_000, 87_000]);
        Self { dir, gpu, limit, quiet }
    }

    /// Starts the service over this folder in the run of Windows `session`
    /// and waits until it owns its pipe.
    fn start(&self, tag: &str, timing: Timing, session: Option<u64>) -> Run {
        self.replace(tag, timing, session, None)
    }

    /// The same, told that it replaces the service that ran in `replaces`.
    fn replace(&self, tag: &str, timing: Timing, session: Option<u64>, replaces: Option<u32>) -> Run {
        let (dir, gpu, limit) = (self.dir.clone(), self.gpu.clone(), self.limit.clone());
        // The marker is injected before the engine is shared.
        let start = move || {
            let mut engine = in_session(tuning_engine(&dir, &gpu, &limit), session);
            if let Some(process) = replaces {
                engine.set_replaces(process);
            }
            Ok(engine)
        };
        let run = Run::start(tag, Limits::default(), timing, start);
        wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
        run
    }

    fn params(&self) -> Value {
        json!({ "gpu": self.gpu })
    }

    /// The log lines about this folder's GPU that contain `part`.
    fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|l| l.contains(part)).collect()
    }

    /// The one log line about this folder's GPU that contains `part`. It is
    /// waited for: the thread that finds the hardware logs what was done at
    /// start a moment after the engine has begun to serve clients.
    fn line(&self, part: &str) -> String {
        wait_for("the log line", || !self.lines(part).is_empty());
        let mut found = self.lines(part);
        assert_eq!(found.len(), 1, "`{part}`: {found:?}");
        found.remove(0)
    }

    fn record(&self) -> Option<(String, u64, StartPhase)> {
        start_record(&self.dir, &self.gpu)
    }

    /// The profile as the file holds it.
    fn stored(&self) -> Profile {
        load_profiles(&self.dir, &test_trust()).unwrap().remove(0)
    }

    /// What the start-up apply wrote: every write after the two that made
    /// the folder.
    fn written(&self) -> Vec<i64> {
        self.limit.writes()[2..].to_vec()
    }

    fn remove(self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

/// A client of `run`, connected once discovery has finished.
fn client_of(run: &Run) -> Client {
    let mut client = run.connect();
    wait_for("discovery to finish", || client.call(m::GetSystem::NAME, json!({})).is_ok());
    client
}

#[test]
fn a_kept_profile_marked_for_start_is_applied_at_start_and_settled_after_its_two_minutes() {
    // The contract's two minutes; the test does not wait that long.
    assert_eq!(Timing::default().start_up_settle_after, Duration::from_secs(120));
    let folder = Folder::prepared("start-applied");
    let id = folder.quiet.id.clone();
    // What the record says at the moment the hardware is written.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (at, gpu, record) = (folder.dir.clone(), folder.gpu.clone(), Arc::clone(&seen));
    folder.limit.on_write(move |_| record.lock().unwrap().push(start_record(&at, &gpu)));

    let timing = Timing { start_up_settle_after: Duration::from_millis(400), ..fast() };
    let run = folder.start("start-applied", timing, Some(MONDAY));
    let mut client = client_of(&run);

    // By the time a client is served, the profile is in force: applied with
    // the source `start_up`, journal first, its record written before that.
    let state = client.ok::<m::GetTuningState>(folder.params()).state;
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.source, Some(TuningSource::StartUp));
    assert_eq!(state.profile.as_deref(), Some(id.as_str()));
    assert_eq!(folder.limit.current(), Some(80_000));
    assert_eq!(folder.written(), [80_000]);
    assert_eq!(
        seen.lock().unwrap()[..],
        [Some((id.clone(), MONDAY, StartPhase::InProgress))],
        "the record was in progress on disk before the write"
    );
    let applied = folder.line("start-up apply for");
    assert!(
        applied.ends_with(&format!(
            "start-up apply for {}: the profile `Quiet` ({id}) was applied: the GPU temperature \
             limit of 80.0 C; before: 87.0 C",
            folder.gpu
        )),
        "{applied}"
    );
    // Start-up apply waits on nobody, and a kept profile stays kept.
    let listed = client.ok::<m::ListProfiles>(json!({})).profiles;
    assert_eq!((listed.len(), listed[0].state), (1, ProfileState::Kept));

    // The (shortened) two minutes later the values are still in place, and
    // the record says that the apply survived.
    wait_for("the apply to be recorded as survived", || {
        !folder.lines("is recorded as survived").is_empty()
    });
    assert_eq!(folder.record(), Some((id.clone(), MONDAY, StartPhase::Survived)));
    let survived = folder.line("is recorded as survived");
    assert!(survived.contains("its values are still in place"), "{survived}");

    // A stop afterwards puts the values back and leaves the record alone.
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(folder.written(), [80_000, 87_000]);
    assert_eq!(folder.record(), Some((id, MONDAY, StartPhase::Survived)));
    assert!(folder.lines("is recorded as stopped").is_empty());
    assert_eq!(folder.lines("is recorded as survived").len(), 1, "settled once");
    assert_eq!(folder.stored().state, ProfileState::Kept);
    folder.remove();
}

#[test]
fn a_start_up_apply_that_did_not_end_in_order_trips_the_boot_guard_at_the_next_start() {
    let folder = Folder::prepared("start-guard");
    let id = folder.quiet.id.clone();
    // The last start-up apply was never settled: the machine went down
    // inside its two minutes. Windows has started anew since.
    leave_start_record(&folder.dir, &folder.gpu, &id, MONDAY, StartPhase::InProgress);
    let run = folder.start("start-guard", fast(), Some(TUESDAY));
    let mut client = client_of(&run);

    // Nothing is applied, and the profile is suspect until it has been
    // applied and kept again by hand.
    assert!(folder.written().is_empty());
    assert_eq!(folder.limit.current(), Some(87_000));
    let state = client.ok::<m::GetTuningState>(folder.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|i| i.kind), Some(IncidentKind::SuspectAtStart));
    let suspect = client.ok::<m::ListProfiles>(json!({})).profiles.remove(0);
    assert_eq!(suspect.state, ProfileState::Suspect);
    assert_eq!(suspect.state_detail.as_deref(), Some(BOOT_GUARD_TRIPPED));
    assert!(!suspect.automatic.any(), "marked again by hand, once it is kept again");
    assert_eq!(folder.record(), None, "the record is cleared");
    let tripped = folder.line("start-up apply for");
    assert!(tripped.contains("the boot guard tripped"), "{tripped}");
    assert!(tripped.contains("did not end in an orderly way"), "{tripped}");

    // The user applies it and keeps it again: from then on it is kept.
    client.ok::<m::Apply>(json!({ "gpu": folder.gpu, "profile": id }));
    assert_eq!(client.ok::<m::Keep>(folder.params()).profile.state, ProfileState::Kept);
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(folder.written(), [80_000, 87_000], "the user's apply, and the stop's put-back");
    assert_eq!(folder.stored().state, ProfileState::Kept);
    folder.remove();
}

#[test]
fn a_start_up_apply_is_made_once_per_run_of_windows_and_not_without_a_marker() {
    // The service is started again while Windows keeps running: the record
    // of this run of Windows says that the apply was already attempted.
    let folder = Folder::prepared("start-once");
    let id = folder.quiet.id.clone();
    leave_start_record(&folder.dir, &folder.gpu, &id, MONDAY, StartPhase::Stopped);
    let run = folder.start("start-once", fast(), Some(MONDAY));
    let mut client = client_of(&run);
    assert_eq!(client.ok::<m::GetTuningState>(folder.params()).state.status, TuningStatus::None);
    assert!(folder.written().is_empty());
    let skipped = folder.line("start-up apply for");
    let already = "is not applied: a start-up apply was already made on this GPU in this run of \
                   Windows (it ended with a stop)";
    assert!(skipped.contains(already), "{skipped}");
    assert_eq!(folder.record(), Some((id, MONDAY, StartPhase::Stopped)));
    assert_eq!(client.ok::<m::ListProfiles>(json!({})).profiles[0].state, ProfileState::Kept);
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    folder.remove();

    // This run of Windows cannot be told from the last one: nothing is
    // applied, and the incident says why.
    let folder = Folder::prepared("start-no-marker");
    let run = folder.start("start-no-marker", fast(), None);
    let mut client = client_of(&run);
    let state = client.ok::<m::GetTuningState>(folder.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|i| i.kind), Some(IncidentKind::StartApplyRefused));
    assert!(folder.written().is_empty());
    assert!(!folder.dir.join(START_APPLY_FILE).exists(), "no record was started");
    let refused = folder.line("start-up apply for");
    assert!(refused.contains("this run of Windows cannot be told from the last one"), "{refused}");
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    folder.remove();
}

#[test]
fn a_stop_inside_the_two_minutes_settles_the_record_as_stopped_and_is_no_crash() {
    let folder = Folder::prepared("start-stop");
    let id = folder.quiet.id.clone();
    let run = folder.start("start-stop", fast(), Some(MONDAY));
    let client = client_of(&run);
    assert_eq!(folder.record(), Some((id.clone(), MONDAY, StartPhase::InProgress)));

    // The service is asked to stop a moment after it started.
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(folder.record(), Some((id.clone(), MONDAY, StartPhase::Stopped)));
    let stopped = folder.line("is recorded as stopped");
    assert!(stopped.contains(&format!("start-up apply for {}: the profile {id}", folder.gpu)));
    // What was applied at start is put back like anything else.
    assert_eq!(folder.written(), [80_000, 87_000]);
    assert_eq!(folder.lines("was put back").len(), 1);
    assert!(load_journal(&folder.dir, &test_trust()).unwrap().entries.is_empty());
    assert!(folder.lines("is recorded as survived").is_empty());

    // Windows starts anew: an ordinary stop was no crash, so the guard is
    // clear and the profile, still kept, is applied again.
    let again = folder.start("start-stop-again", fast(), Some(TUESDAY));
    let mut client = client_of(&again);
    let state = client.ok::<m::GetTuningState>(folder.params()).state;
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(folder.record(), Some((id, TUESDAY, StartPhase::InProgress)));
    // The line is written after the state shows the apply: wait for it.
    crate::testing::wait_for("the line of the second start-up apply", || {
        folder.lines("was applied: the GPU temperature limit of 80.0 C").len() == 2
    });
    assert!(folder.lines("the boot guard tripped").is_empty());
    drop(client);
    again.stop.request();
    assert_eq!(again.outcome(), CLEAN_STOP);
    assert_eq!(folder.stored().state, ProfileState::Kept);
    folder.remove();
}

#[test]
fn a_stop_that_begins_while_the_profile_is_being_applied_waits_and_then_puts_it_back() {
    let folder = Folder::prepared("start-in-flight");
    let id = folder.quiet.id.clone();
    // The driver takes its time over the write of the start-up apply.
    let gate = Gate::new();
    let held = gate.clone();
    folder.limit.on_write(move |mc| {
        if mc == 80_000 {
            held.wait();
        }
    });
    let run = folder.start("start-in-flight", fast(), Some(MONDAY));
    wait_for("the start-up apply to be inside the driver call", || gate.reached());
    // No client is served by an engine whose start-up apply has not ended.
    let mut client = run.connect();
    assert_eq!(client.refused(m::GetSystem::NAME, json!({})).code, ErrorCode::Starting);

    // The service is asked to stop at that moment.
    run.stop.request();
    thread::sleep(Duration::from_millis(150));
    // The stop waits: it has not concluded that there is nothing to settle
    // or to put back, and it writes nothing behind the apply's back.
    assert_eq!(folder.record(), Some((id.clone(), MONDAY, StartPhase::InProgress)));
    assert!(folder.written().is_empty(), "the one write is still inside the driver call");
    assert!(folder.lines("was put back").is_empty());
    assert!(folder.lines("is recorded as stopped").is_empty());
    gate.open();
    assert_eq!(run.outcome(), CLEAN_STOP);

    // The apply went through; the stop then settled its record and put the
    // values back: the GPU is not left tuned with nobody watching, and the
    // boot guard will not take this for a crash.
    assert_eq!(folder.written(), [80_000, 87_000]);
    assert_eq!(folder.limit.current(), Some(87_000));
    assert_eq!(folder.record(), Some((id, MONDAY, StartPhase::Stopped)));
    assert!(load_journal(&folder.dir, &test_trust()).unwrap().entries.is_empty());
    // What was done at start is logged although nobody waited for it.
    assert_eq!(folder.lines("was applied: the GPU temperature limit of 80.0 C").len(), 1);
    assert_eq!(folder.lines("is recorded as stopped").len(), 1);
    assert_eq!(folder.lines("was put back").len(), 1);
    assert_eq!(folder.stored().state, ProfileState::Kept);
    drop(client);
    folder.remove();
}

#[test]
fn a_windows_shutdown_inside_the_two_minutes_settles_the_record_and_writes_no_hardware() {
    let folder = Folder::prepared("start-shutdown");
    let id = folder.quiet.id.clone();
    // The watch is kept out of the way, so that every read of the limit
    // counted below is the stop's own.
    let unwatched = Timing { applied_check_every: Duration::from_secs(3_600), ..fast() };
    let run = folder.start("start-shutdown", unwatched, Some(MONDAY));
    let client = client_of(&run);
    assert_eq!(folder.limit.current(), Some(80_000));
    let reads = folder.limit.reads();

    // Windows shuts down a moment after it started.
    drop(client);
    run.stop.request_shutdown();
    assert_eq!(run.outcome(), CLEAN_STOP);
    // The service's own record is settled...
    assert_eq!(folder.record(), Some((id.clone(), MONDAY, StartPhase::Stopped)));
    assert_eq!(folder.lines("is recorded as stopped").len(), 1);
    // ...and nothing was written to the hardware, which was not even read:
    // the values go with the driver, and the journal keeps its entry.
    assert_eq!(folder.written(), [80_000]);
    assert_eq!(folder.limit.current(), Some(80_000));
    assert_eq!(folder.limit.reads(), reads);
    assert_eq!(folder.lines("is left as it is and nothing is written").len(), 1);
    let journal = load_journal(&folder.dir, &test_trust()).unwrap();
    assert!(journal.entry(&GpuId::new(folder.gpu.as_str())).is_some());

    // Windows starts again and the driver comes up with its own default.
    // The entry is closed as lost, the guard is clear, and the profile is
    // applied again: the shutdown was not mistaken for a crash.
    folder.limit.set_current(87_000);
    let again = folder.start("start-shutdown-again", fast(), Some(TUESDAY));
    let mut client = client_of(&again);
    let state = client.ok::<m::GetTuningState>(folder.params()).state;
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(folder.written(), [80_000, 80_000]);
    assert!(folder.line("tuning recovery for").contains("is gone"));
    assert!(folder.lines("the boot guard tripped").is_empty());
    assert_eq!(client.ok::<m::ListProfiles>(json!({})).profiles[0].state, ProfileState::Kept);
    drop(client);
    again.stop.request();
    assert_eq!(again.outcome(), CLEAN_STOP);
    assert_eq!(folder.record(), Some((id, TUESDAY, StartPhase::Stopped)));
    folder.remove();
}

#[test]
fn values_that_are_gone_after_the_two_minutes_are_not_recorded_as_survived() {
    let folder = Folder::prepared("start-dropped");
    let id = folder.quiet.id.clone();
    // The watch is kept out of the way: here only the settling looks.
    let timing = Timing {
        start_up_settle_after: Duration::from_millis(1_500),
        applied_check_every: Duration::from_secs(3_600),
        ..fast()
    };
    let run = folder.start("start-dropped", timing, Some(MONDAY));
    let client = client_of(&run);
    assert_eq!(folder.limit.current(), Some(80_000));
    // The driver is reset inside the two minutes.
    folder.limit.set_current(87_000);
    wait_for("the settling", || !folder.lines("is not recorded as survived").is_empty());
    let line = folder.line("is not recorded as survived");
    assert!(line.contains("the boot guard trips at the next start of Windows"), "{line}");
    assert_eq!(folder.record(), Some((id, MONDAY, StartPhase::InProgress)));
    assert_eq!(folder.written(), [80_000], "the settling wrote nothing to hardware");
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    // Settled once, as not survived: the stop does not turn it into
    // "stopped".
    assert!(folder.lines("is recorded as stopped").is_empty());
    assert_eq!(folder.record().map(|record| record.2), Some(StartPhase::InProgress));
    folder.remove();
}

#[test]
fn an_update_brings_back_what_was_applied_and_a_start_by_hand_does_not() {
    let folder = Folder::prepared("start-update");
    let applied = |run: &Run| client_of(run).ok::<m::GetTuningState>(folder.params()).state;
    // Applied at the start of Windows, and noted at the stop, before it is
    // put back.
    let run = folder.start("start-update", fast(), Some(MONDAY));
    assert_eq!(applied(&run).status, TuningStatus::Applied);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(folder.limit.current(), Some(87_000));
    let note = load_applied_at_stop(&folder.dir, &test_trust()).unwrap();
    assert_eq!((note.process, note.gpus.len()), (std::process::id(), 1));

    // Started by hand in the same run of Windows: nothing.
    let run = folder.start("start-update-hand", fast(), Some(MONDAY));
    assert_eq!(applied(&run).status, TuningStatus::None);
    // Windows shuts down with nothing applied: the note stays as it was.
    run.stop.request_shutdown();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(load_applied_at_stop(&folder.dir, &test_trust()).unwrap(), note);

    // Started by the update: in force before the first client is answered.
    let run = folder.replace("start-update-new", fast(), Some(MONDAY), Some(std::process::id()));
    let state = applied(&run);
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(state.profile.as_deref(), Some(folder.quiet.id.as_str()));
    let line = folder.line("after the update, ");
    assert!(line.contains("the profile `Quiet`") && line.contains("was applied"), "{line}");
    assert!(load_applied_at_stop(&folder.dir, &test_trust()).unwrap().gpus.is_empty(), "used once");

    // A shutdown of Windows leaves no note.
    run.stop.request_shutdown();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert!(load_applied_at_stop(&folder.dir, &test_trust()).unwrap().gpus.is_empty());
    folder.remove();
}

#[test]
fn a_run_that_ends_its_process_leaves_the_record_of_a_start_up_apply_in_progress() {
    let folder = Folder::prepared("start-abandoned");
    let id = folder.quiet.id.clone();
    let ctx = context();
    let engine = in_session(tuning_engine(&folder.dir, &folder.gpu, &folder.limit), Some(MONDAY));
    let (engine, lines) = ctx.slot.install_and(engine, Engine::start_up_apply).ok().unwrap();
    assert!(lines[0].contains("was applied"), "{lines:?}");
    let reads = folder.limit.reads();

    // A thread is stuck or unsafe, and the process is ended without winding
    // down: the engine's turn may be held by that thread, so nothing is
    // settled, and the log says what that means.
    ctx.stop.request();
    ctx.stop.fail_and_abandon(ServiceExit::DiscoveryTimedOut, "a discovery hangs (a test)");
    let outcome = finish(&ctx, Threads::default(), &AtomicBool::new(false), fast());
    assert!(outcome.abandon && outcome.requested, "{outcome:?}");
    assert_eq!(folder.record(), Some((id, MONDAY, StartPhase::InProgress)));
    assert_eq!((folder.limit.reads(), folder.written()), (reads, vec![80_000]));
    let logged = log::capture::containing("start-up apply: the record of 1 start-up apply(s)");
    assert!(logged.iter().any(|line| line.contains("stays in progress")), "{logged:?}");
    assert_eq!(folder.lines("left as it is").len(), 1);
    drop(engine);
    let _ = fs::remove_dir_all(&folder.dir);
}

//! One run of the service with something applied: the watch while it runs,
//! and what a stop, a Windows shutdown and the start after either do about
//! it. The engines have one GPU whose only control is the engine crate's
//! fake temperature limit, which lives in memory: no hardware is touched,
//! and every journal goes to a temporary folder.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gt_core::{GpuId, IncidentKind, TuningStatus};
use gt_engine::testing::FakeLimit;
use gt_engine::tuning::store::{load_journal, Phase};
use gt_ipc::methods as m;
use gt_ipc::{Request, ServerMessage};
use serde_json::{json, Value};

use super::tests::{context, fast, Run};
use super::*;
use crate::pipe_server::wire_tests::Client;
use crate::testing::{limit_mc, temp_dir, test_trust, tuning_engine, unique_gpu, wait_for, Gate};

/// A run of the service whose discovery finds one GPU with a fake
/// temperature limit (the laptop's: 75 to 87 C, at 87 C), with its data
/// folder in a temporary folder.
struct Tuned {
    dir: PathBuf,
    gpu: String,
    limit: FakeLimit,
    run: Run,
}

impl Tuned {
    /// Starts a run over a new folder and a new limit.
    fn start(tag: &str, timing: Timing) -> Self {
        Self::over(tag, timing, temp_dir(tag), unique_gpu(tag), FakeLimit::laptop())
    }

    /// Starts a run over a folder and a limit that an earlier run used:
    /// what a restart of the service comes to.
    fn over(tag: &str, timing: Timing, dir: PathBuf, gpu: String, limit: FakeLimit) -> Self {
        let run = {
            let (dir, gpu, limit) = (dir.clone(), gpu.clone(), limit.clone());
            let start = move || Ok(tuning_engine(&dir, &gpu, &limit));
            // The test process is the account the service runs as, so its
            // clients hold `tune`, elevated or not.
            Run::start(tag, Limits::default(), timing, start)
        };
        wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
        Self { dir, gpu, limit, run }
    }

    fn id(&self) -> GpuId {
        GpuId::new(self.gpu.as_str())
    }

    fn params(&self) -> Value {
        json!({ "gpu": self.gpu })
    }

    fn apply_params(&self, mc: i32) -> Value {
        json!({ "gpu": self.gpu, "values": { "gpu_temp_limit_mc": mc } })
    }

    /// A client, connected once discovery has finished.
    fn client(&self) -> Client {
        let mut client = self.run.connect();
        wait_for("discovery to finish", || client.call(m::GetSystem::NAME, json!({})).is_ok());
        client
    }

    /// The log lines about this run's GPU that contain `part`.
    fn lines(&self, part: &str) -> Vec<String> {
        lines(&self.gpu, part)
    }

    /// As [`Tuned::lines`], once there is at least one: the thread that
    /// finds the hardware logs what it did at start a moment after the
    /// engine has begun to serve clients.
    fn lines_soon(&self, part: &str) -> Vec<String> {
        wait_for("the log line", || !self.lines(part).is_empty());
        self.lines(part)
    }
}

/// The log lines about `gpu` that contain `part`.
fn lines(gpu: &str, part: &str) -> Vec<String> {
    log::capture::containing(gpu).into_iter().filter(|line| line.contains(part)).collect()
}

const CLEAN_STOP: Outcome = Outcome { requested: true, failure: None, abandon: false };

#[test]
fn a_stop_first_puts_back_what_a_client_applied() {
    let tuned = Tuned::start("serve-stop-puts-back", fast());
    let mut client = tuned.client();
    let applied = client.ok::<m::Apply>(tuned.apply_params(80_000));
    assert!(applied.state.is_applied());
    assert_eq!(tuned.limit.current(), Some(80_000));

    // The service is asked to stop while the client is still connected.
    tuned.run.stop.request();
    let Tuned { dir, gpu, limit, run } = tuned;
    assert_eq!(run.outcome(), CLEAN_STOP);

    // What was there before is back, written once and read back.
    assert_eq!(limit.writes(), [80_000, 87_000]);
    assert_eq!(limit.current(), Some(87_000));
    // The journal is clear: the next start has nothing to sort out.
    assert!(load_journal(&dir, &test_trust()).unwrap().entries.is_empty());
    let put_back = lines(&gpu, "was put back");
    assert_eq!(put_back.len(), 1, "{put_back:?}");
    assert!(put_back[0].contains("(gpu_temp_limit 80.0 C) was put back: gpu_temp_limit 87.0 C"));
    assert!(gt_ipc::read_frame(&mut client.pipe).is_err(), "the session left");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_windows_shutdown_writes_nothing_and_the_next_start_closes_the_entry_as_lost() {
    // The watch is kept out of the way, so that every read of the limit
    // counted below is the stop's own.
    let unwatched = Timing { applied_check_every: Duration::from_secs(3_600), ..fast() };
    let tuned = Tuned::start("serve-shutdown", unwatched);
    let mut client = tuned.client();
    client.ok::<m::Apply>(tuned.apply_params(80_000));
    let reads = tuned.limit.reads();

    // Windows shuts down.
    tuned.run.stop.request_shutdown();
    let id = tuned.id();
    let Tuned { dir, gpu, limit, run } = tuned;
    assert_eq!(run.outcome(), CLEAN_STOP);

    // Nothing was written to the hardware, and it was not even read.
    assert_eq!(limit.writes(), [80_000]);
    assert_eq!(limit.current(), Some(80_000));
    assert_eq!(limit.reads(), reads);
    // The journal keeps the entry.
    let journal = load_journal(&dir, &test_trust()).unwrap();
    assert_eq!(journal.entry(&id).map(|entry| entry.phase), Some(Phase::Applied));
    let left = lines(&gpu, "Windows is shutting down");
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("is left as it is and nothing is written"), "{left:?}");
    assert!(lines(&gpu, "was put back").is_empty());
    assert!(!log::capture::containing("stopping: Windows is shutting down").is_empty());

    // Windows starts again: the driver comes up with its own default. The
    // next run of the service finds the values gone and closes the entry,
    // without writing anything.
    limit.set_current(87_000);
    let again = Tuned::over("serve-after-shutdown", fast(), dir, gpu, limit);
    let mut client = again.client();
    let state = client.ok::<m::GetTuningState>(again.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::Lost));
    assert_eq!(again.limit.writes(), [80_000]);
    let recovered = again.lines_soon("tuning recovery for");
    assert_eq!(recovered.len(), 1, "{recovered:?}");
    assert!(recovered[0].contains("is gone"), "{recovered:?}");
    drop(client);
    again.run.stop.request();
    let Tuned { dir, limit, run, .. } = again;
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(limit.writes(), [80_000], "nothing was applied, so nothing was put back");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn values_left_applied_by_a_run_that_did_not_put_them_back_are_put_back_at_the_next_start() {
    // A run ends without putting back what it applied, as a crash of the
    // service would; here by way of a shutdown that Windows then called off.
    let tuned = Tuned::start("serve-crashed", fast());
    let mut client = tuned.client();
    client.ok::<m::Apply>(tuned.apply_params(80_000));
    tuned.run.stop.request_shutdown();
    let Tuned { dir, gpu, limit, run } = tuned;
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(limit.current(), Some(80_000), "still applied, with nobody watching");

    // The service starts again: before any client is served, the values
    // are put back.
    let again = Tuned::over("serve-after-crash", fast(), dir, gpu, limit);
    let mut client = again.client();
    assert_eq!(again.limit.current(), Some(87_000));
    assert_eq!(again.limit.writes(), [80_000, 87_000]);
    let state = client.ok::<m::GetTuningState>(again.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.expect("the incident");
    assert_eq!(incident.kind, IncidentKind::RevertedAtStart);
    // Logged after the discovery it belongs to, once.
    let recovered = again.lines_soon("tuning recovery for");
    assert_eq!(recovered.len(), 1, "{recovered:?}");
    assert!(recovered[0].contains("was still applied when the service started"), "{recovered:?}");
    assert!(recovered[0].contains("it was put back to 87.0 C"), "{recovered:?}");
    // The control works from here on.
    assert!(client.ok::<m::Apply>(again.apply_params(79_000)).state.is_applied());
    drop(client);
    again.run.stop.request();
    let Tuned { dir, limit, run, .. } = again;
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(limit.writes(), [80_000, 87_000, 79_000, 87_000]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_running_service_notices_a_dropped_value_logs_it_once_and_tells_its_subscribers() {
    // The contract's pace is five seconds; the test does not wait that long.
    assert_eq!(Timing::default().applied_check_every, Duration::from_secs(5));
    let timing = Timing { applied_check_every: Duration::from_millis(40), ..fast() };
    let tuned = Tuned::start("serve-watch", timing);
    let mut client = tuned.client();
    client.ok::<m::Apply>(tuned.apply_params(80_000));
    let mut watcher = tuned.run.connect();
    watcher.ok::<m::Subscribe>(json!({}));

    // The driver is reset behind the service's back.
    tuned.limit.set_current(87_000);
    wait_for("the dropped value to be logged", || !tuned.lines("is gone").is_empty());
    // The subscriber is told, as a `tuning` event.
    let deadline = Instant::now() + Duration::from_secs(10);
    let event = loop {
        let event = watcher.event();
        if event.event == gt_ipc::TUNING_EVENT {
            break event;
        }
        assert!(Instant::now() < deadline, "no tuning event arrived");
    };
    assert_eq!(event.data["state"]["status"], "none");
    assert_eq!(event.data["state"]["last_incident"]["kind"], "dropped");
    let state = client.ok::<m::GetTuningState>(tuned.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::Dropped));

    // Many looks later it is still one line, and nothing was written or
    // applied again.
    thread::sleep(Duration::from_millis(300));
    assert_eq!(tuned.lines("is gone").len(), 1);
    assert_eq!(tuned.limit.writes(), [80_000]);
    assert_eq!(tuned.limit.current(), Some(87_000));

    drop((client, watcher));
    tuned.run.stop.request();
    let Tuned { dir, limit, run, .. } = tuned;
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(limit.writes(), [80_000], "nothing was applied any more at the stop");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_apply_in_flight_when_the_stop_begins_is_waited_for_and_then_put_back() {
    let tuned = Tuned::start("serve-in-flight", fast());
    let mut client = tuned.client();
    // The driver takes its time over the write of the new value.
    let gate = Gate::new();
    let held = gate.clone();
    tuned.limit.on_write(move |mc| {
        if mc == 80_000 {
            held.wait();
        }
    });
    let request = Request::new(7, m::Apply::NAME, tuned.apply_params(80_000));
    gt_ipc::write_frame(&mut client.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
    wait_for("the apply to be inside the driver call", || gate.reached());

    // The service is asked to stop at that moment.
    tuned.run.stop.request();
    thread::sleep(Duration::from_millis(150));
    // The stop waits: nothing is put back behind the apply's back, and the
    // stop has not concluded that there is nothing to put back.
    assert_eq!(tuned.limit.current(), Some(87_000));
    assert!(tuned.limit.writes().is_empty(), "the one write is still inside the driver call");
    assert!(tuned.lines("was put back").is_empty());
    gate.open();
    let Tuned { dir, gpu, limit, run } = tuned;
    assert_eq!(run.outcome(), CLEAN_STOP);

    // The apply went through, and the stop then put it back: the GPU is not
    // left tuned with nobody watching.
    assert_eq!(limit.writes(), [80_000, 87_000]);
    assert_eq!(limit.current(), Some(87_000));
    assert!(load_journal(&dir, &test_trust()).unwrap().entries.is_empty());
    assert_eq!(lines(&gpu, "applied; before").len(), 1);
    assert_eq!(lines(&gpu, "was put back").len(), 1);
    // The client may or may not have been told; the connection is gone.
    while let Ok(text) = gt_ipc::read_frame(&mut client.pipe) {
        let _: ServerMessage = serde_json::from_str(&text).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_put_back_that_hangs_holds_up_the_stop_no_longer_than_the_engines_limit() {
    let dir = temp_dir("serve-put-back-hangs");
    let (gpu, limit) = (unique_gpu("serve-put-back-hangs"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    let ctx = context();
    let (engine, _) = ctx.slot.install(tuning_engine(&dir, &gpu, &limit));
    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    // The driver call that would put the value back does not return.
    let gate = Gate::new();
    let held = gate.clone();
    limit.on_write(move |_| held.wait());

    ctx.stop.request();
    let timing = Timing { engine_stop: Duration::from_millis(300), ..fast() };
    let begun = Instant::now();
    let outcome = finish(&ctx, Threads::default(), &AtomicBool::new(false), timing);
    assert!(begun.elapsed() >= Duration::from_millis(300), "after {:?}", begun.elapsed());
    assert!(begun.elapsed() < Duration::from_secs(3), "took {:?}", begun.elapsed());
    // The thread is left behind, so the caller ends the process; a stop that
    // was asked for is still no error.
    assert_eq!(outcome, Outcome { requested: true, failure: None, abandon: true });
    assert_eq!(outcome.exit_code(), 0);
    assert!(gate.reached(), "the put-back was inside the driver call");
    let logged = log::capture::containing("what was applied could not be put back within 0.3 s");
    assert!(!logged.is_empty());
    // Nothing is claimed that did not happen: the journal keeps the entry.
    assert!(lines(&gpu, "was put back").is_empty());
    assert!(engine.tuning_state(&id).is_applied());

    // Let the "driver call" return, so that the test leaves no thread behind.
    gate.open();
    wait_for("the put-back to end", || !lines(&gpu, "was put back").is_empty());
    assert_eq!(limit.current(), Some(87_000));
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_service_that_stops_by_itself_puts_back_too_unless_it_has_to_end_its_process() {
    // Something failed and the service winds down: nobody will be watching
    // what is applied, so it is put back like at any other stop.
    let dir = temp_dir("serve-failed");
    let (gpu, limit) = (unique_gpu("serve-failed"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    let ctx = context();
    let (engine, _) = ctx.slot.install(tuning_engine(&dir, &gpu, &limit));
    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    drop(engine);
    ctx.stop.fail(ServiceExit::PipeInstanceNotCreated, "no pipe instance could be made (a test)");
    let outcome = finish(&ctx, Threads::default(), &AtomicBool::new(false), fast());
    let failed = Some(ServiceExit::PipeInstanceNotCreated);
    assert_eq!(outcome, Outcome { requested: false, failure: failed, abandon: false });
    assert_eq!(limit.writes(), [80_000, 87_000]);
    assert_eq!(limit.current(), Some(87_000));
    assert_eq!(lines(&gpu, "was put back").len(), 1);
    fs::remove_dir_all(&dir).unwrap();

    // A thread is stuck or unsafe and the process is ended without winding
    // down: nothing is asked of the driver, and the log says what stays.
    let dir = temp_dir("serve-abandoned");
    let (gpu, limit) = (unique_gpu("serve-abandoned"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    let ctx = context();
    let (engine, _) = ctx.slot.install(tuning_engine(&dir, &gpu, &limit));
    engine.apply(&id, &limit_mc(80_000), gt_engine::ApplyLevel::Tune).unwrap();
    let reads = limit.reads();
    ctx.stop.fail_and_abandon(ServiceExit::DiscoveryTimedOut, "a discovery hangs (a test)");
    let outcome = finish(&ctx, Threads::default(), &AtomicBool::new(false), fast());
    assert!(outcome.abandon && !outcome.requested, "{outcome:?}");
    assert_eq!(outcome.exit_code(), 4);
    assert_eq!((limit.reads(), limit.writes()), (reads, vec![80_000]));
    assert_eq!(limit.current(), Some(80_000));
    let left = lines(&gpu, "left as it is");
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("ended without winding down"), "{left:?}");
    // The journal keeps the entry for the next start of the service.
    assert!(load_journal(&dir, &test_trust()).unwrap().entry(&id).is_some());
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

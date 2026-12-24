//! One run of the service from start to stop, on a private pipe name, with
//! engines that touch no hardware.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use gt_platform::token::TokenFacts;
use serde_json::json;

use super::*;
use crate::pipe_server::wire_tests::Client;
use crate::pipe_server::{pipe_sddl, Descriptor, Pipe, STARTING_MESSAGE};
use crate::testing::{
    closing_gpu, engine_with_gpus, engine_without_gpus, fake_gpu, open_client, stuck_gpu,
    test_pipe_name, wait_for, Gate,
};

fn facts(user_sid: &str, is_system: bool, elevated: bool) -> TokenFacts {
    TokenFacts {
        is_system,
        user_sid: user_sid.to_owned(),
        in_administrators_group: true,
        administrators_enabled: elevated,
        is_elevated: elevated,
    }
}

#[test]
fn the_account_line_says_who_runs_the_service_and_with_what_rights() {
    const USER: &str = "S-1-5-21-10-20-30-1001";
    assert_eq!(account_line(Some(&facts("S-1-5-18", true, true))), "account: S-1-5-18 (SYSTEM)");
    assert_eq!(
        account_line(Some(&facts(USER, false, true))),
        format!("account: {USER} (an elevated administrator)")
    );
    let unelevated = account_line(Some(&facts(USER, false, false)));
    assert!(unelevated.starts_with(&format!("account: {USER} (")), "{unelevated}");
    assert!(unelevated.contains("no administrator rights"), "{unelevated}");
    assert_eq!(account_line(None), "account: could not be read");
}

#[test]
fn the_data_folder_line_says_what_the_folder_is_good_for() {
    let dir = PathBuf::from(r"C:\ProgramData\GPUTuner2");
    let trusted = data_folder_line(&DataFolder::Trusted(dir.clone()), true);
    assert_eq!(
        trusted,
        r"data folder C:\ProgramData\GPUTuner2: trusted; the log is service.log in it"
    );

    // An unelevated console run: no folder can be made, and it says so.
    let missing = data_folder_line(&DataFolder::Missing(dir.clone()), false);
    for part in [
        "no administrator rights to create it",
        "baselines are kept in memory",
        "no log file is written",
        "`gputuner service install` from an administrator terminal",
    ] {
        assert!(missing.contains(part), "{missing}");
    }
    let unreadable = data_folder_line(&DataFolder::Trusted(dir.clone()), false);
    assert!(unreadable.contains("may not read or write in it"), "{unreadable}");
    assert!(unreadable.contains("no log file is written"), "{unreadable}");
    let to_come = data_folder_line(&DataFolder::Missing(dir.clone()), true);
    assert!(to_come.contains("creates it protected"), "{to_come}");

    // A folder that fails the check is never to be "repaired": whatever
    // another account put in it would then pass.
    let reason = "is owned by S-1-5-21-1, not by SYSTEM or Administrators".to_string();
    for has_rights in [true, false] {
        let refused =
            data_folder_line(&DataFolder::Refused(dir.clone(), reason.clone()), has_rights);
        assert!(refused.contains(&reason) && refused.contains("not used"), "{refused}");
        assert!(refused.contains("An administrator has to remove it"), "{refused}");
        assert!(
            refused.contains("which sets it aside") && !refused.contains("repair"),
            "{refused}"
        );
    }
    let unresolved = data_folder_line(&DataFolder::Unresolved("no Windows volume".into()), true);
    assert!(unresolved.contains("cannot be located (no Windows volume)"), "{unresolved}");
}

#[test]
fn looking_at_the_data_folder_changes_nothing() {
    // Whatever state the real folder is in on this machine, it is the same
    // afterwards: the service's start only looks.
    let before = data_folder();
    assert_eq!(data_folder(), before);
    if let DataFolder::Missing(dir) = &before {
        assert!(!dir.exists());
    }
}

pub(super) fn fast() -> Timing {
    Timing {
        discovery_limit: Duration::from_secs(10),
        retry: |_| Duration::from_secs(60),
        engine_stop: Duration::from_secs(5),
        refresh_every: Duration::from_secs(60),
        poll: Duration::from_millis(10),
        ..Timing::default()
    }
}

/// A run of [`serve`] on its own thread.
pub(super) struct Run {
    pub(super) name: String,
    pub(super) stop: Arc<Stop>,
    pub(super) ready: Arc<AtomicBool>,
    thread: thread::JoinHandle<Outcome>,
}

impl Run {
    pub(super) fn start(
        tag: &str,
        limits: Limits,
        timing: Timing,
        start_engine: impl Fn() -> io::Result<Engine> + Send + Sync + 'static,
    ) -> Self {
        Self::start_identifying(tag, limits, timing, pipe_server::live_identify(), start_engine)
    }

    pub(super) fn start_identifying(
        tag: &str,
        limits: Limits,
        timing: Timing,
        identify: Arc<Identify>,
        start_engine: impl Fn() -> io::Result<Engine> + Send + Sync + 'static,
    ) -> Self {
        let watcher = crate::testing::HandWatcher::new(Vec::new());
        Self::start_watched(tag, limits, timing, identify, watcher, start_engine)
    }

    /// As [`Run::start_identifying`], with the watch over display adapters
    /// that `watcher` gives, which the test drives.
    pub(super) fn start_watched(
        tag: &str,
        limits: Limits,
        timing: Timing,
        identify: Arc<Identify>,
        watcher: Arc<dyn crate::adapters::AdapterWatcher>,
        start_engine: impl Fn() -> io::Result<Engine> + Send + Sync + 'static,
    ) -> Self {
        let service = Service {
            pipe_name: test_pipe_name(tag),
            stop: Stop::new(),
            start_engine: Arc::new(start_engine),
            reload_settings: Box::new(|_| {}),
            identify,
            limits,
            timing,
            adapters: watcher,
            frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
            without_pipe: WithoutPipe::CarryOn,
            registration: None,
        };
        Self::of(service)
    }

    /// A run of `service`, as it is given.
    pub(super) fn of(service: Service) -> Self {
        let (name, stop) = (service.pipe_name.clone(), Arc::clone(&service.stop));
        let ready = Arc::new(AtomicBool::new(false));
        let became_ready = Arc::clone(&ready);
        let thread = thread::spawn(move || {
            serve(service, || became_ready.store(true, Ordering::SeqCst))
        });
        Self { name, stop, ready, thread }
    }

    pub(super) fn connect(&self) -> Client {
        Client { pipe: open_client(&self.name), next_id: 1 }
    }

    pub(super) fn outcome(self) -> Outcome {
        self.thread.join().unwrap()
    }

    /// As [`Run::outcome`], for a run that must end by itself within
    /// `limit`: a run that hangs fails the test instead of hanging it.
    pub(super) fn outcome_within(self, limit: Duration) -> Outcome {
        let deadline = Instant::now() + limit;
        while !self.thread.is_finished() {
            assert!(Instant::now() < deadline, "the run did not end within {limit:?}");
            thread::sleep(Duration::from_millis(10));
        }
        self.outcome()
    }
}

fn hello_params() -> serde_json::Value {
    json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION })
}

#[test]
fn clients_are_told_starting_until_discovery_has_finished_and_a_requested_stop_is_clean() {
    // Discovery is held back until the test lets it finish.
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock().unwrap();
    let waiting = Arc::clone(&gate);
    let run = Run::start("serve-starting", Limits::default(), fast(), move || {
        drop(waiting.lock());
        Ok(engine_with_gpus(vec![fake_gpu("g0", false)]))
    });
    // "Running" is reported while discovery has not even begun to answer.
    wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
    let mut client = run.connect();
    assert_eq!(client.ok::<m::Hello>(hello_params()).service_version, env!("CARGO_PKG_VERSION"));
    let error = client.refused(m::GetSystem::NAME, json!({}));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::Starting, STARTING_MESSAGE));

    drop(held);
    wait_for("discovery to finish", || {
        client.call(m::GetSystem::NAME, json!({})).is_ok()
    });
    let system = client.ok::<m::GetSystem>(json!({}));
    assert_eq!(system.gpus.len(), 1);
    assert_eq!(system.gpus[0].identity.id.as_str(), "g0");

    // A stop is asked for while the client is still connected.
    let begun = Instant::now();
    run.stop.request();
    let outcome = run.outcome();
    assert_eq!(outcome, Outcome { requested: true, failure: None, abandon: false });
    assert_eq!(outcome.exit_code(), 0);
    assert!(begun.elapsed() < Duration::from_secs(5), "took {:?}", begun.elapsed());
    assert!(gt_ipc::read_frame(&mut client.pipe).is_err(), "the session left");
}

#[test]
fn a_console_run_whose_pipe_name_stays_held_stops_with_exit_code_2_before_it_is_ready() {
    let name = test_pipe_name("serve-held");
    // Another server of that name: a run of the service that came first.
    let other = Run::start("serve-held", Limits::default(), fast(), || Ok(engine_without_gpus()));
    wait_for("the first service to own the pipe", || other.ready.load(Ordering::SeqCst));
    assert_eq!(other.name, name);

    let limits = Limits { claim_wait: Duration::from_millis(400), ..Limits::default() };
    let started = Arc::new(AtomicBool::new(false));
    let touched = Arc::clone(&started);
    let late = Run::of(Service {
        pipe_name: name.clone(),
        stop: Stop::new(),
        start_engine: Arc::new(move || {
            touched.store(true, Ordering::SeqCst);
            Ok(engine_without_gpus())
        }),
        reload_settings: Box::new(|_| {}),
        identify: pipe_server::live_identify(),
        limits,
        timing: fast(),
        adapters: crate::testing::HandWatcher::new(Vec::new()),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
        // A console run, which must not run beside the service that holds
        // the name.
        without_pipe: WithoutPipe::Stop,
        registration: None,
    });
    let ready = Arc::clone(&late.ready);
    let outcome = late.outcome();
    assert_eq!(outcome.failure, Some(ServiceExit::PipeNameHeld));
    assert_eq!((outcome.exit_code(), outcome.requested, outcome.abandon), (2, false, false));
    assert!(!ready.load(Ordering::SeqCst), "it never reported that it was running");
    assert!(!started.load(Ordering::SeqCst), "no hardware was touched");

    // The first service was not disturbed.
    let mut client = other.connect();
    client.ok::<m::Hello>(hello_params());
    drop(client);
    other.stop.request();
    assert_eq!(other.outcome().exit_code(), 0);
}

#[test]
fn a_discovery_that_hangs_ends_the_run_with_exit_code_4_and_no_waiting() {
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock().unwrap();
    let waiting = Arc::clone(&gate);
    let timing = Timing { discovery_limit: Duration::from_millis(200), ..fast() };
    let begun = Instant::now();
    let run = Run::start("serve-timeout", Limits::default(), timing, move || {
        drop(waiting.lock());
        Ok(engine_without_gpus())
    });
    let outcome = run.outcome();
    assert_eq!(outcome, Outcome {
        requested: false,
        failure: Some(ServiceExit::DiscoveryTimedOut),
        abandon: true,
    });
    assert_eq!(outcome.exit_code(), 4);
    // The stuck thread is not waited for: the process would be ended now.
    assert!(begun.elapsed() < Duration::from_secs(3), "took {:?}", begun.elapsed());
    drop(held);
}

#[test]
fn a_stop_during_a_discovery_that_ends_soon_is_still_clean() {
    let run = Run::start("serve-stop-early", Limits::default(), fast(), || {
        thread::sleep(Duration::from_millis(300));
        Ok(engine_without_gpus())
    });
    wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
    run.stop.request();
    let outcome = run.outcome();
    assert_eq!(outcome, Outcome { requested: true, failure: None, abandon: false });
}

#[test]
fn a_session_that_does_not_leave_in_time_makes_the_caller_end_the_process() {
    // A session whose thread is busy for longer than sessions get to leave:
    // here it takes its time working out who the client is.
    let live = pipe_server::live_identify();
    let slow: Arc<Identify> = Arc::new(move |pipe: &Pipe| {
        thread::sleep(Duration::from_millis(1_500));
        live(pipe)
    });
    let limits = Limits { sessions_leave: Duration::from_millis(100), ..Limits::default() };
    let start = || Ok(engine_without_gpus());
    let run = Run::start_identifying("serve-overstay", limits, fast(), slow, start);
    wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
    let mut client = run.connect();
    let request = gt_ipc::Request::new(1, m::Hello::NAME, hello_params());
    gt_ipc::write_frame(&mut client.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
    thread::sleep(Duration::from_millis(100));
    run.stop.request();
    let begun = Instant::now();
    let outcome = run.outcome();
    assert!(outcome.requested && outcome.abandon, "{outcome:?}");
    // Asked for, so not an error, even though the process has to be ended.
    assert_eq!(outcome.exit_code(), 0);
    assert!(begun.elapsed() < Duration::from_millis(1_400), "the session was waited for");
}

#[test]
fn a_sampler_that_stalls_stops_the_service_with_exit_code_5_and_is_left_behind() {
    // Every sample of the one GPU waits in a driver call that does not
    // return, from the first pass on.
    let gate = Gate::new();
    let stuck = gate.clone();
    // The engine samples every 250 ms: the sampler counts as stalled after
    // ten intervals.
    let timing = Timing {
        stall_floor: Duration::from_millis(100),
        engine_stop: Duration::from_millis(300),
        ..fast()
    };
    let begun = Instant::now();
    let run = Run::start("serve-stall", Limits::default(), timing, move || {
        Ok(engine_with_gpus(vec![stuck_gpu("g0", false, &stuck)]))
    });
    let outcome = run.outcome_within(Duration::from_secs(20));
    assert_eq!(outcome, Outcome {
        requested: false,
        failure: Some(ServiceExit::SamplerStalled),
        // The sampler did not stop within the engine's limit either.
        abandon: true,
    });
    assert_eq!(outcome.exit_code(), 5);
    assert!(begun.elapsed() > Duration::from_millis(2_500), "after {:?}", begun.elapsed());
    let logged = log::capture::containing("the engine did not stop its sampler within 0.3 s");
    assert!(!logged.is_empty());
    gate.open();
}

#[test]
fn a_run_that_ends_its_process_does_not_wait_for_the_sampler_of_the_engine_in_use() {
    // The first discovery finds a GPU that fell back, so discovery is
    // repeated; its sampler is stuck in a driver call from the start. The
    // repeated discovery then hangs in the same driver, runs out of time,
    // and the process has to be ended (exit code 4). Nothing may wait for
    // the stuck sampler on the way out, or "stopped" would never be reported.
    let gate = Gate::new();
    let (stuck, hung) = (gate.clone(), gate.clone());
    let calls = Arc::new(AtomicU32::new(0));
    let timing = Timing {
        discovery_limit: Duration::from_millis(300),
        retry: |_| Duration::from_millis(50),
        ..fast()
    };
    let run = Run::start("serve-abandon", Limits::default(), timing, move || {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(engine_with_gpus(vec![stuck_gpu("g0", true, &stuck)]));
        }
        hung.wait();
        Ok(engine_without_gpus())
    });
    let outcome = run.outcome_within(Duration::from_secs(10));
    assert_eq!(outcome, Outcome {
        requested: false,
        failure: Some(ServiceExit::DiscoveryTimedOut),
        abandon: true,
    });
    assert_eq!(outcome.exit_code(), 4);
    assert!(gate.reached());
    gate.open();
}

#[test]
fn a_supervisor_that_ends_by_itself_stops_the_service_with_exit_code_3() {
    // The supervisor's own thread panics once the first discovery is in
    // use: here, when it works out how long to wait before the next one.
    let timing = Timing { retry: |_| panic!("the supervisor panics (a test)"), ..fast() };
    let start = || Ok(engine_without_gpus());
    let run = Run::start("serve-supervisor", Limits::default(), timing, start);
    wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
    let outcome = run.outcome_within(Duration::from_secs(10));
    // Nothing is stuck, so the service winds down; Windows then restarts it.
    assert_eq!(outcome, Outcome {
        requested: false,
        failure: Some(ServiceExit::Panic),
        abandon: false,
    });
    assert_eq!(outcome.exit_code(), 3);
}

/// Brief P46-F, finding 6: the watch over what is applied ends by itself
/// (here it panics as it starts, outside any turn: its pace is too long to
/// be added to the clock) while no stop is asked for. Nothing would hold a
/// raised ceiling, make the override's checks or count the brakes from then
/// on, while clients are still answered; the service's tick notices and
/// fails the service as for the supervisor, so that Windows restarts it.
#[test]
fn a_watch_that_ends_by_itself_stops_the_service_with_exit_code_3() {
    let timing = Timing { applied_check_every: Duration::MAX, ..fast() };
    let start = || Ok(engine_without_gpus());
    let run = Run::start("serve-watch-gone", Limits::default(), timing, start);
    wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
    let outcome = run.outcome_within(Duration::from_secs(10));
    assert_eq!(outcome, Outcome {
        requested: false,
        failure: Some(ServiceExit::Panic),
        abandon: false,
    });
    assert_eq!(outcome.exit_code(), 3);
}

pub(super) fn context() -> Context {
    Context {
        slot: Arc::new(EngineSlot::new()),
        stop: Stop::new(),
        sessions: Arc::new(Sessions::new()),
        identify: pipe_server::live_identify(),
        limits: Limits::default(),
        adapters: crate::adapters::Adapters::new(
            crate::testing::HandWatcher::new(Vec::new()),
            crate::adapters::CLOSE_LIMIT,
        ),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
    }
}

#[test]
fn a_pipe_instance_that_cannot_be_created_while_running_stops_the_service_with_exit_code_7() {
    // Provoked with a pipe whose descriptor has only the fixed entries: a
    // process without administrator rights can create its first instance
    // and no further one. With those rights nothing fails, and there is
    // nothing to see.
    let own = gt_platform::token::current_process_token_facts().unwrap();
    if own.is_system || own.administrators_enabled {
        return;
    }
    let name = test_pipe_name("serve-no-instance");
    let ready = Arc::new(AtomicBool::new(false));
    let run = {
        let (name, ready) = (name.clone(), Arc::clone(&ready));
        thread::spawn(move || {
            // The creation is tried again after a pause, up to the accept
            // loop's limit of failures in a row (brief P47-P, finding 5);
            // the pause is short here, so that the limit comes soon.
            let mut ctx = context();
            ctx.limits.instance_retry = Duration::from_millis(5);
            let ctx = Arc::new(ctx);
            let descriptor = Descriptor::from_sddl(&pipe_sddl(None)).unwrap();
            let claimed = pipe_server::claim_with(&name, &ctx, descriptor);
            let start: Arc<StartEngine> = Arc::new(|| Ok(engine_without_gpus()));
            let on_ready = || ready.store(true, Ordering::SeqCst);
            let adapters = Adapters::new(crate::testing::HandWatcher::new(Vec::new()), fast().adapter_close);
            let without_pipe = WithoutPipe::CarryOn;
            let parts = super::Parts { pipe_name: &name, start_engine: start, adapters, timing: fast(), without_pipe };
            serve_claimed(claimed, &ctx, parts, on_ready)
        })
    };
    wait_for("the service to own its pipe", || ready.load(Ordering::SeqCst));
    // The first client connects; the instance for the one after it cannot
    // be created, however often it is tried, and the server is not left
    // without one silently.
    let client = open_client(&name);
    let outcome = run.join().unwrap();
    assert_eq!(outcome, Outcome {
        requested: false,
        failure: Some(ServiceExit::PipeInstanceNotCreated),
        abandon: false,
    });
    assert_eq!(outcome.exit_code(), 7);
    let logged = log::capture::containing(&format!("could not create the next instance of pipe {name}"));
    // The first failure is logged as it happens, the last with the stop.
    assert!(logged.iter().any(|line| line.contains("tried again every 5 ms")), "{logged:?}");
    assert!(logged.iter().any(|line| line.contains("stopping with exit code 7")), "{logged:?}");
    drop(client);
}

#[test]
fn a_stop_asked_for_while_the_service_stops_by_itself_reports_no_error() {
    let gate = Gate::new();
    let ctx = context();
    ctx.slot.install(engine_with_gpus(vec![stuck_gpu("g0", false, &gate)]));
    wait_for("the sampler to be inside a pass", || gate.reached());
    // The service stops by itself: its sampler has stalled.
    ctx.stop.fail(ServiceExit::SamplerStalled, "sampler stalled: no pass completed (a test)");
    // While it winds down (the stuck sampler takes the engine's whole
    // limit), somebody tells the service to stop.
    let stop = Arc::clone(&ctx.stop);
    let asking = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        stop.request();
    });
    let timing = Timing { engine_stop: Duration::from_millis(600), ..fast() };
    let outcome = finish(&ctx, Threads::default(), &AtomicBool::new(false), timing);
    asking.join().unwrap();
    // Windows must not restart a service that was just told to stop.
    assert_eq!(outcome, Outcome {
        requested: true,
        failure: Some(ServiceExit::SamplerStalled),
        abandon: true,
    });
    assert_eq!(outcome.exit_code(), 0);
    assert!(ctx.slot.get().is_none());
    gate.open();
}

#[test]
fn an_engine_gets_its_limit_to_stop_its_sampler_and_to_close_its_backends() {
    // An engine that stops: its sampler ends, and letting go of it closes
    // its backends.
    let healthy = Arc::new(engine_with_gpus(vec![fake_gpu("g0", false)]));
    assert_eq!(stop_engine(healthy, Duration::from_secs(5)), Ok(()));

    // A sampler inside a driver call that does not return.
    let gate = Gate::new();
    let stuck = Arc::new(engine_with_gpus(vec![stuck_gpu("g0", false, &gate)]));
    wait_for("the sampler to be inside a pass", || gate.reached());
    let begun = Instant::now();
    assert_eq!(stop_engine(stuck, Duration::from_millis(300)), Err(EngineStuck::Sampler));
    assert!(begun.elapsed() >= Duration::from_millis(300));
    assert!(begun.elapsed() < Duration::from_secs(3), "took {:?}", begun.elapsed());
    gate.open();

    // A backend whose vendor library hangs when it is closed. The stop is
    // not held up beyond the limit: the close happens on its own thread.
    let closing = Gate::new();
    let hangs_on_close = Arc::new(engine_with_gpus(vec![closing_gpu("g0", &closing)]));
    let begun = Instant::now();
    assert_eq!(stop_engine(hangs_on_close, Duration::from_millis(300)), Err(EngineStuck::Backends));
    assert!(closing.reached(), "the backend was being closed");
    assert!(begun.elapsed() < Duration::from_secs(3), "took {:?}", begun.elapsed());
    closing.open();
}

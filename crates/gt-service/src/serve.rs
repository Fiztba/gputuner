//! One run of the service, from "start pending" to "stopped".
//!
//! Order of a start ("The service at run time" in `docs/ARCHITECTURE.md`):
//! the pipe name is claimed, `on_ready` tells the service control manager
//! "running", and only then does hardware discovery begin, on its own
//! thread. "Running" is reached without touching a driver.
//!
//! A name that is still held by another process after the claim's wait, or
//! that cannot be claimed for another reason, does not end the installed
//! service ([`without_pipe`]): it reports "running" all the same, finds the
//! hardware and watches what is applied as usual, serves no client, and
//! tries to claim the name again every five seconds until it has it.
//!
//! Order of a stop: first of all, on a thread of its own, a start-up apply
//! that is still inside its two minutes is settled as "stopped", and what
//! the service applied to the hardware begins to be put back (not at a
//! Windows shutdown, which writes nothing to hardware: see
//! [`crate::applied`]). Meanwhile sessions get
//! their limit to leave, and the thread that finds the hardware and a
//! discovery it may have running get the engine's limit to end. The
//! put-back has the engine's limit, counted from the moment the stop began;
//! once it has ended, or that limit has passed, the engine gets its limit to
//! stop its sampler and close its backends. When a limit passes, or a thread
//! is stuck in a call that cannot be cancelled, the caller is told to report
//! "stopped" and end the process ([`Outcome::abandon`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_engine::{BaselineStore, Engine, SamplerConfig};
use gt_platform::secure_dir::{self, Trust};
use gt_platform::token::TokenFacts;

use crate::access;
use crate::adapters::{AdapterWatcher, Adapters, PlatformWatcher};
use crate::frames::{self, Frames};
use crate::applied::{self, Stopping, Watch};
use crate::exit::{self, ServiceExit};
use crate::log;
use crate::pipe_server::{self, ClaimError, Context, Identify, Limits, Listener, Sessions};
use crate::safe_mode::{self, Registration, SafeMode};
use crate::slot::{self, EngineSlot};
use crate::stop::{Outcome, Stop};
use crate::supervisor::{StartEngine, Supervisor, Timing};
use crate::watchdog::Watchdog;

mod without_pipe;
pub use without_pipe::WithoutPipe;

/// How much longer than an engine's stop limit the supervisor thread gets
/// to end: it may be stopping an engine it has just replaced.
const SUPERVISOR_MARGIN: Duration = Duration::from_secs(1);
/// How long the trace of presents has to end.
const FRAMES_STOP: Duration = Duration::from_secs(2);
/// Why the service stops when the supervisor's thread has ended by itself.
const SUPERVISOR_GONE: &str =
    "the thread that finds the hardware ended in a panic, which is logged above";
/// Why the service stops when the watch over what is applied has ended by
/// itself.
const WATCH_GONE: &str = "the thread that watches what is applied ended in a panic, which is \
    logged above; without it nothing holds a raised power ceiling or makes the override's checks";

/// Everything one run of the service needs. [`Service::real`] is the
/// installed service; tests use a private pipe name, their own engine and
/// shorter limits.
pub struct Service {
    /// The pipe clients connect to.
    pub pipe_name: String,
    /// The stop state; a control handler holds another reference.
    pub stop: Arc<Stop>,
    /// Starts an engine (discovery, baselines, sampler).
    pub start_engine: Arc<StartEngine>,
    /// Makes an engine that replaces another read the stored machine
    /// settings again.
    pub reload_settings: Box<slot::ReloadSettings>,
    /// Says who a client is.
    pub identify: Arc<Identify>,
    /// The pipe server's limits.
    pub limits: Limits,
    /// The supervisor's limits.
    pub timing: Timing,
    /// Where the watch over the display adapters of the engine in use comes
    /// from: Windows for the installed service, a test's own hand in tests.
    pub adapters: Arc<dyn AdapterWatcher>,
    /// The frame times of programs: from Windows for the installed service.
    pub frames: Arc<Frames>,
    /// What the run does when the pipe name cannot be claimed at start.
    pub without_pipe: WithoutPipe,
    /// The service's registration for Safe Mode, looked after at a start
    /// outside Safe Mode; `None` for a run that is not the installed
    /// service's.
    pub registration: Option<Box<dyn Registration>>,
}

impl Service {
    /// The service as it runs for real: the app's pipe, the machine's
    /// hardware, state in the data folder, the contract's limits. `replaces`
    /// is the process of the service an update has just stopped.
    pub fn real(stop: Arc<Stop>, replaces: Option<u32>) -> Self {
        let trends = Arc::new(gt_engine::Trends::default());
        Self {
            pipe_name: gt_ipc::PIPE_NAME.to_owned(),
            stop,
            // The real display class key, which `remove_foreign_override`
            // **writes**, and the machine's power plan, which the cap on the
            // processor's frequency **writes**; only this engine, the
            // installed service's, is given them.
            start_engine: Arc::new(move || {
                let mut engine = Engine::start(SamplerConfig::default(), BaselineStore::Machine)?;
                engine.use_trends(Arc::clone(&trends));
                if let Some(process) = replaces {
                    engine.set_replaces(process);
                }
                engine.use_class_key(Arc::new(gt_engine::PlatformRegistry));
                engine.use_power_plan(Arc::new(gt_engine::PlatformPowerPlan::writing()));
                // The load a calibration makes, which **keeps every core
                // busy** while a calibration needs it; only this engine is
                // given it.
                engine.use_calibration_load(Arc::new(gt_engine::ThreadLoad::new()));
                // What Windows says of each GPU without asking it ("The idle
                // GPU"): a GPU left alone is not asked by the service's own
                // periodic work. It only reads.
                engine.use_windows_facts(crate::idle::PlatformFacts::new());
                // Whether each GPU's device reports a problem to Windows,
                // for the override's decisions at start. It only reads.
                engine.use_device_status(crate::device_status::PlatformDevices::new());
                Ok(engine)
            }),
            reload_settings: Box::new(slot::reload_machine_settings),
            identify: pipe_server::live_identify(),
            limits: Limits::default(),
            timing: Timing::default(),
            adapters: Arc::new(PlatformWatcher),
            frames: Frames::new(frames::Windows),
            without_pipe: WithoutPipe::CarryOn,
            registration: None,
        }
    }
}

/// The state of the data folder when the service starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataFolder {
    /// Its path cannot be worked out; the reason.
    Unresolved(String),
    /// It is not there.
    Missing(PathBuf),
    /// It is there and passes the trust check.
    Trusted(PathBuf),
    /// It is there and is not used; what the check found.
    Refused(PathBuf, String),
}

/// Looks at the data folder without changing anything.
fn data_folder() -> DataFolder {
    let dir = match gt_platform::dirs::machine_data_dir() {
        Ok(dir) => dir,
        Err(error) => return DataFolder::Unresolved(error.to_string()),
    };
    match secure_dir::check_dir(&dir, &Trust::machine()) {
        Ok(()) => DataFolder::Trusted(dir),
        Err(error) if error.is_not_found() => DataFolder::Missing(dir),
        Err(error) => DataFolder::Refused(dir, error.to_string()),
    }
}

/// The log line about the account the service runs as. Pure.
pub fn account_line(facts: Option<&TokenFacts>) -> String {
    match facts {
        None => "account: could not be read".to_string(),
        Some(facts) if facts.is_system => format!("account: {} (SYSTEM)", facts.user_sid),
        Some(facts) if facts.is_elevated && facts.administrators_enabled => {
            format!("account: {} (an elevated administrator)", facts.user_sid)
        }
        Some(facts) => format!(
            "account: {} (neither SYSTEM nor an elevated administrator: no administrator rights)",
            facts.user_sid
        ),
    }
}

/// The log line about the data folder. `has_rights` says whether this
/// process can create and write the folder (SYSTEM or elevated). Pure.
pub fn data_folder_line(folder: &DataFolder, has_rights: bool) -> String {
    const IN_MEMORY: &str = "baselines are kept in memory, the machine settings cannot be stored, \
                             and no log file is written";
    const INSTALL: &str =
        "To install the service, run `gputuner service install` from an administrator terminal";
    match folder {
        DataFolder::Unresolved(reason) => {
            format!("data folder: cannot be located ({reason}); {IN_MEMORY}")
        }
        DataFolder::Trusted(dir) if has_rights => format!(
            "data folder {}: trusted; the log is {} in it",
            dir.display(),
            gt_platform::SERVICE_LOG_NAME
        ),
        DataFolder::Trusted(dir) => format!(
            "data folder {}: trusted, but this process has no administrator rights and may not \
             read or write in it: {IN_MEMORY}. {INSTALL}",
            dir.display()
        ),
        DataFolder::Missing(dir) if has_rights => format!(
            "data folder {}: not there yet; the engine creates it protected when it first has \
             something to store, and the log file starts then",
            dir.display()
        ),
        DataFolder::Missing(dir) => format!(
            "data folder {}: not there, and this process has no administrator rights to create \
             it: {IN_MEMORY}. {INSTALL}",
            dir.display()
        ),
        DataFolder::Refused(dir, reason) => format!(
            "data folder {}: not used, because it {reason}; {IN_MEMORY}. An administrator has \
             to remove it, or run `gputuner service install`, which sets it aside",
            dir.display()
        ),
    }
}

/// Logs what the service is and where it stands, once, at start.
fn log_start() {
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    log::line(&format!(
        "starting: version {} ({build} build), protocol {}, process id {}",
        env!("CARGO_PKG_VERSION"),
        gt_ipc::PROTOCOL_VERSION,
        gt_platform::process::current_process_id()
    ));
    let facts = access::service_token_facts();
    log::line(&account_line(facts.as_ref()));
    // An account that could not be read is not told that it lacks rights.
    let has_rights = facts.as_ref().is_none_or(access::has_administrator_rights);
    log::line(&data_folder_line(&data_folder(), has_rights));
}

/// Waits for `thread` to end, at most `limit`. Returns whether it ended.
fn join_within(thread: JoinHandle<()>, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while !thread.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    // It has ended, so this returns at once; a panic in it was logged.
    let _ = thread.join();
    true
}

/// Waits for `flag` to clear, at most `limit`. Returns whether it cleared.
fn cleared_within(flag: &AtomicBool, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while flag.load(Ordering::SeqCst) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

/// What is wrong with an engine that did not stop within its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EngineStuck {
    /// Its sampler did not end: it is inside a call that does not return.
    Sampler,
    /// Its backends did not close.
    Backends,
}

/// Stops `engine` within `limit`: first its sampler, then, with what is
/// left of the limit, its backends, which close when the engine is let go
/// of. Closing them calls into the vendor libraries, so it happens on a
/// thread of its own, where a call that hangs cannot hold up the stop.
fn stop_engine(engine: Arc<Engine>, limit: Duration) -> Result<(), EngineStuck> {
    let begun = Instant::now();
    if !engine.shutdown_within(limit) {
        // The engine can be let go of here: its sampler is marked as left
        // behind, and the sampler's thread keeps the backends open.
        return Err(EngineStuck::Sampler);
    }
    let closing = thread::Builder::new().name("gt-engine-close".into()).spawn(move || drop(engine));
    let Ok(closing) = closing else {
        // Without a thread the engine was let go of on this one, when the
        // closure that held it was dropped.
        return Ok(());
    };
    if join_within(closing, limit.saturating_sub(begun.elapsed())) {
        Ok(())
    } else {
        Err(EngineStuck::Backends)
    }
}

/// The threads a run starts besides the sessions and the discoveries.
#[derive(Default)]
struct Threads {
    /// The thread that finds the hardware.
    supervisor: Option<JoinHandle<()>>,
    /// The thread that watches what is applied.
    watch: Option<JoinHandle<()>>,
}

/// Lets everything end within its limit: what is applied is put back, the
/// sessions leave, the supervisor and a discovery that is still running
/// end, and the engine stops. Returns true when something did not end in
/// time and is left behind.
fn wind_down(ctx: &Context, threads: Threads, discovering: &AtomicBool, timing: Timing) -> bool {
    let mut left_behind = false;
    // First of all, and before anything else is waited for: a start-up
    // apply that is still inside its two minutes is settled as "stopped",
    // and what the service applied is put back, so that the GPU is not left
    // tuned with nobody watching. At a Windows shutdown the same thread
    // closes the gate, settles that record and writes nothing to hardware.
    let begun = Instant::now();
    let settling = applied::spawn_settle(Arc::clone(&ctx.slot), Stopping::of(&ctx.stop));
    if !ctx.sessions.wait_until_empty(ctx.limits.sessions_leave) {
        log::line(&format!(
            "{} client session(s) did not leave within {} s",
            ctx.sessions.live(),
            ctx.limits.sessions_leave.as_secs_f64()
        ));
        left_behind = true;
    }
    let supervisor_limit = timing.engine_stop + SUPERVISOR_MARGIN;
    if threads.supervisor.is_some_and(|thread| !join_within(thread, supervisor_limit)) {
        log::line(&format!(
            "the thread that finds the hardware did not end within {} s",
            supervisor_limit.as_secs_f64()
        ));
        left_behind = true;
    }
    // Its trace is Windows', not this process's: it would go on without it.
    ctx.frames.stop(FRAMES_STOP);
    if !cleared_within(discovering, timing.engine_stop) {
        log::line(&format!(
            "a hardware discovery is still running after {} s and cannot be cancelled",
            timing.engine_stop.as_secs_f64()
        ));
        left_behind = true;
    }
    // The watch and the put-back both ask the driver. They have the engine's
    // limit, counted from the moment the stop began, so they add nothing to
    // the time a stop may take.
    let left = || timing.engine_stop.saturating_sub(begun.elapsed());
    if threads.watch.is_some_and(|thread| !join_within(thread, left())) {
        log::line(&format!(
            "the thread that watches what is applied did not end within {} s",
            timing.engine_stop.as_secs_f64()
        ));
        left_behind = true;
    }
    match settling.map(|thread| join_within(thread, left())) {
        Ok(true) => {}
        Ok(false) => {
            log::line(&format!(
                "what was applied could not be put back within {} s: a driver call does not \
                 return; it is looked at again when the service starts next",
                timing.engine_stop.as_secs_f64()
            ));
            left_behind = true;
        }
        // Not done on this thread instead: a driver call that hangs would
        // then hold up the stop without limit.
        Err(error) => log::line(&format!(
            "what was applied is not put back, because the thread for it could not be started \
             ({error}); it is looked at again when the service starts next"
        )),
    }
    if let Some(engine) = ctx.slot.take() {
        if let Err(stuck) = stop_engine(engine, timing.engine_stop) {
            let what = match stuck {
                EngineStuck::Sampler => "stop its sampler",
                EngineStuck::Backends => "close its backends",
            };
            log::line(&format!(
                "the engine did not {what} within {} s",
                timing.engine_stop.as_secs_f64()
            ));
            left_behind = true;
        }
    }
    left_behind
}

/// Ends a run: logs why, winds everything down within its limits, and says
/// how the caller must finish.
fn finish(ctx: &Context, threads: Threads, discovering: &AtomicBool, timing: Timing) -> Outcome {
    let stop = &ctx.stop;
    let requested = stop.was_requested();
    let at_first = stop.failures();
    let failure = at_first.first().map(|failure| failure.exit);
    match (requested, at_first.first()) {
        // A stop that was asked for is not an error, whatever else failed.
        (true, _) if stop.is_shutdown() => log::line("stopping: Windows is shutting down"),
        (true, _) => log::line("stopping: a stop was requested"),
        // The reason the service stops with an error also goes to the
        // Windows event log.
        (false, Some(first)) => log::fatal(&format!(
            "stopping with exit code {}: {}",
            exit::describe(failure),
            first.reason
        )),
        (false, None) => log::line("stopping"),
    }
    let skip = usize::from(!requested);
    for other in at_first.iter().skip(skip) {
        log::line(&format!("also went wrong: {}", other.reason));
    }
    // A thread that is stuck or unsafe leaves nothing to wait for.
    let mut abandon = at_first.iter().any(|failure| failure.abandon);
    if abandon {
        // Nothing is put back either: that asks the driver a stuck thread
        // may be inside. The journal keeps what is applied for the next
        // start of the service. The record of a start-up apply is not
        // settled, for the same reason: it stays "in progress".
        applied::note_left_applied(&ctx.slot);
        // Not even for the sampler of the engine in use, which may be stuck
        // in the same driver: letting go of the engine must not wait for it.
        ctx.slot.abandon();
    } else {
        abandon = wind_down(ctx, threads, discovering, timing);
    }
    let later = stop.failures();
    for other in later.iter().skip(at_first.len()) {
        log::line(&format!("while stopping: {}", other.reason));
        abandon |= other.abandon;
    }
    // A stop that was asked for while the service was already stopping by
    // itself is still a stop that was asked for: Windows must not restart a
    // service that somebody has just told to stop.
    let outcome = Outcome { requested: stop.was_requested(), failure, abandon };
    if outcome.requested && !requested {
        log::line("a stop was requested while the service was stopping: no error is reported");
    }
    let ending = if abandon {
        "; threads were left behind, so the process is ended instead of left to finish"
    } else {
        ""
    };
    log::line(&format!("stopped: exit code {}{ending}", exit::describe(outcome.reported())));
    outcome
}

/// Runs the service until it is told to stop or something fails, outside
/// Safe Mode: [`serve_in`] with `None`. For the tests; the installed service
/// decides about Safe Mode and calls [`serve_in`].
#[cfg(test)]
pub fn serve(service: Service, on_ready: impl FnOnce()) -> Outcome {
    serve_in(service, None, on_ready)
}

/// Runs the service until it is told to stop or something fails.
///
/// `on_ready` runs once the claim of the pipe name has come to something,
/// before any hardware is touched; under the service control manager it
/// reports "running". With [`WithoutPipe::CarryOn`] it runs also when the
/// name could not be claimed, and the run goes on without it; with
/// [`WithoutPipe::Stop`] it is not called then. It is not called either
/// when the service was told to stop while it waited for the name.
///
/// `safe_mode` is `Some` when Windows runs in Safe Mode
/// ([`crate::safe_mode`]): the gate for changes to hardware is then shut
/// for the whole run, and right after `on_ready`, before the hardware is
/// looked for and before any client is served, this app's override values
/// are deleted, which **writes the registry**, with every step logged.
/// Outside Safe Mode the service's registration for it is put back at the
/// same point when it is missing, which **writes the registry** as well
/// ([`safe_mode::keep_registered`]).
///
/// The caller reports "stopped" with [`Outcome::exit_code`] and, when
/// [`Outcome::abandon`] is set, ends the process at once.
pub fn serve_in(service: Service, safe_mode: Option<SafeMode>, on_ready: impl FnOnce()) -> Outcome {
    let Service {
        pipe_name,
        stop,
        start_engine,
        reload_settings,
        identify,
        limits,
        timing,
        adapters,
        frames,
        without_pipe,
        registration,
    } = service;
    log_start();
    let adapters = Adapters::new(adapters, timing.adapter_close);
    let ctx = Arc::new(Context {
        slot: Arc::new(EngineSlot::reloading(reload_settings).with_safe_mode(safe_mode.is_some())),
        stop,
        sessions: Arc::new(Sessions::new()),
        identify,
        limits,
        adapters: Arc::clone(&adapters),
        frames,
    });
    let claimed = pipe_server::claim(&pipe_name, &ctx);
    let on_ready = move || {
        on_ready();
        let lines = match (&safe_mode, &registration) {
            (Some(safe), _) => safe_mode::remove_at_start(safe),
            (None, Some(ours)) => safe_mode::keep_registered(ours.as_ref()).into_iter().collect(),
            (None, None) => Vec::new(),
        };
        for line in lines {
            log::line(&line);
        }
    };
    let parts = Parts { pipe_name: &pipe_name, start_engine, adapters, timing, without_pipe };
    serve_claimed(claimed, &ctx, parts, on_ready)
}

/// What [`serve_claimed`] needs besides the claim and the context.
struct Parts<'a> {
    pipe_name: &'a str,
    start_engine: Arc<StartEngine>,
    adapters: Arc<Adapters>,
    timing: Timing,
    without_pipe: WithoutPipe,
}

/// The run from the moment the claim of the pipe name has come to
/// something: the hardware is found and what is applied watched until the
/// service stops, and clients are served while it owns the name. A name
/// that could not be claimed is tried again meanwhile; with
/// [`WithoutPipe::Stop`], or after a stop while the claim waited, the run
/// ends at once instead. Either way the run is wound down and its outcome
/// returned.
fn serve_claimed(
    claimed: Result<Listener, ClaimError>,
    ctx: &Arc<Context>,
    parts: Parts<'_>,
    on_ready: impl FnOnce(),
) -> Outcome {
    let Parts { pipe_name, start_engine, adapters, timing, without_pipe } = parts;
    let stop = &ctx.stop;
    let discovering = Arc::new(AtomicBool::new(false));
    let mut threads = Threads::default();
    // Whether the run goes on, and with the name or without it.
    let (go_on, listener) = match claimed {
        Ok(listener) => {
            log::line(&format!("owns the pipe {pipe_name}; clients are accepted from now on"));
            (true, Some(listener))
        }
        Err(ClaimError::Stopped) => (false, None),
        Err(error) if without_pipe == WithoutPipe::Stop => {
            match error {
                ClaimError::Held { .. } => stop.fail(ServiceExit::PipeNameHeld, error.to_string()),
                // The first instance could not be created for a reason
                // other than a name that is held. The table of exit codes
                // has one code for a pipe instance that cannot be created,
                // and this is the nearest.
                other => stop.fail(ServiceExit::PipeInstanceNotCreated, other.to_string()),
            }
            (false, None)
        }
        // Owning the name is needed to serve clients and for nothing else.
        Err(error) => {
            log::line(&without_pipe::carry_on_line(&error, timing.pipe_claim_every));
            (true, None)
        }
    };
    if go_on {
        on_ready();
        {
            let background = Supervisor {
                slot: Arc::clone(&ctx.slot),
                stop: Arc::clone(stop),
                sessions: Arc::clone(&ctx.sessions),
                start: start_engine,
                timing,
                discovering: Arc::clone(&discovering),
                adapters,
            };
            match background.spawn() {
                Ok(thread) => threads.supervisor = Some(thread),
                Err(error) => stop.fail(
                    ServiceExit::EngineNotStarted,
                    format!("the thread that finds the hardware could not be started: {error}"),
                ),
            }
            // What is applied is read back at a fixed pace for as long as
            // the service runs, on a thread that may wait for a driver. The
            // same thread settles a start-up apply after its two minutes.
            let watch = Watch {
                slot: Arc::clone(&ctx.slot),
                stop: Arc::clone(stop),
                every: timing.applied_check_every,
                poll: timing.poll,
                settle_after: timing.start_up_settle_after,
                check_after: timing.override_check_after,
                discovery_minute: timing.discovery_minute,
            };
            match watch.spawn() {
                Ok(thread) => threads.watch = Some(thread),
                // Without the watch, applied values would go unwatched.
                Err(error) => stop.fail(
                    ServiceExit::EngineNotStarted,
                    format!(
                        "the thread that watches what is applied could not be started: {error}"
                    ),
                ),
            }
            let supervisor = threads.supervisor.as_ref();
            let watch = threads.watch.as_ref();
            let mut watchdog = Watchdog::new(timing.stall_floor);
            let mut tick = || {
                watchdog.check(&ctx.slot, stop);
                // The supervisor ends only when the service stops. One that
                // ended by itself has panicked; nothing would find the
                // hardware or look after the baselines from then on, and
                // clients could be told `starting` for ever.
                if supervisor.is_some_and(JoinHandle::is_finished) && !stop.is_set() {
                    stop.fail(ServiceExit::Panic, SUPERVISOR_GONE);
                }
                // The same for the watch over what is applied: without it
                // nothing holds a raised ceiling, makes the override's
                // checks, counts the safeguard's brakes or moves a
                // calibration on, while clients are still answered. The
                // service's failure actions start it again, and a start
                // settles everything (brief P46-F, finding 6).
                if watch.is_some_and(JoinHandle::is_finished) && !stop.is_set() {
                    stop.fail(ServiceExit::Panic, WATCH_GONE);
                }
            };
            // Without the name, the run waits for it, ticking as the accept
            // loop does, and serves clients from the moment it has it.
            let listener = listener.or_else(|| {
                without_pipe::wait_for_name(pipe_name, ctx, timing, &mut tick)
            });
            // The loop ends with an error when the server can no longer be
            // sure of an instance of its pipe to listen on.
            if let Some(Err(error)) = listener.map(|listener| listener.run(ctx, &mut tick)) {
                stop.fail(ServiceExit::PipeInstanceNotCreated, error.to_string());
            }
        }
    }
    finish(ctx, threads, &discovering, timing)
}

#[cfg(test)]
mod adapter_tests;
#[cfg(test)]
mod cpu_cap_tests;
#[cfg(test)]
mod safe_mode_tests;
#[cfg(test)]
mod safeguard_tests;
#[cfg(test)]
mod start_up_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tuning_tests;
#[cfg(test)]
mod without_pipe_tests;

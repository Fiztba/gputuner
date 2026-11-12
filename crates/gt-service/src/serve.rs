//! One run of the service, from "start pending" to "stopped".
//!
//! Order of a start ("The service at run time" in `docs/ARCHITECTURE.md`):
//! the pipe name is claimed, `on_ready` tells the service control manager
//! "running", and only then does hardware discovery begin, on its own
//! thread. "Running" therefore means "owns the pipe" and is reached without
//! touching a driver.
//!
//! Order of a stop: sessions get their limit to leave, the thread that
//! finds the hardware and a discovery it may have running get the engine's
//! limit to end, and then the engine gets its limit to stop its sampler
//! and close its backends. When a limit passes, or a thread is stuck in a
//! call that cannot be cancelled, the caller is told to report "stopped"
//! and end the process ([`Outcome::abandon`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_engine::{BaselineStore, Engine, SamplerConfig};
use gt_platform::secure_dir::{self, Trust};
use gt_platform::token::TokenFacts;

use crate::access;
use crate::exit::{self, ServiceExit};
use crate::log;
use crate::pipe_server::{self, ClaimError, Context, Identify, Limits, Listener, Sessions};
use crate::slot::{self, EngineSlot};
use crate::stop::{Outcome, Stop};
use crate::supervisor::{StartEngine, Supervisor, Timing};
use crate::watchdog::Watchdog;

/// How much longer than an engine's stop limit the supervisor thread gets
/// to end: it may be stopping an engine it has just replaced.
const SUPERVISOR_MARGIN: Duration = Duration::from_secs(1);
/// Why the service stops when the supervisor's thread has ended by itself.
const SUPERVISOR_GONE: &str =
    "the thread that finds the hardware ended in a panic, which is logged above";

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
}

impl Service {
    /// The service as it runs for real: the app's pipe, the machine's
    /// hardware, state in the data folder, the contract's limits.
    pub fn real(stop: Arc<Stop>) -> Self {
        Self {
            pipe_name: gt_ipc::PIPE_NAME.to_owned(),
            stop,
            start_engine: Arc::new(|| {
                Engine::start(SamplerConfig::default(), BaselineStore::Machine)
            }),
            reload_settings: Box::new(slot::reload_machine_settings),
            identify: pipe_server::live_identify(),
            limits: Limits::default(),
            timing: Timing::default(),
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

/// Lets everything end within its limit: the sessions, the supervisor, a
/// discovery that is still running, and the engine. Returns true when
/// something did not end in time and is left behind.
fn wind_down(
    ctx: &Context,
    supervisor: Option<JoinHandle<()>>,
    discovering: &AtomicBool,
    timing: Timing,
) -> bool {
    let mut left_behind = false;
    if !ctx.sessions.wait_until_empty(ctx.limits.sessions_leave) {
        log::line(&format!(
            "{} client session(s) did not leave within {} s",
            ctx.sessions.live(),
            ctx.limits.sessions_leave.as_secs_f64()
        ));
        left_behind = true;
    }
    let supervisor_limit = timing.engine_stop + SUPERVISOR_MARGIN;
    if supervisor.is_some_and(|thread| !join_within(thread, supervisor_limit)) {
        log::line(&format!(
            "the thread that finds the hardware did not end within {} s",
            supervisor_limit.as_secs_f64()
        ));
        left_behind = true;
    }
    if !cleared_within(discovering, timing.engine_stop) {
        log::line(&format!(
            "a hardware discovery is still running after {} s and cannot be cancelled",
            timing.engine_stop.as_secs_f64()
        ));
        left_behind = true;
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
fn finish(
    ctx: &Context,
    supervisor: Option<JoinHandle<()>>,
    discovering: &AtomicBool,
    timing: Timing,
) -> Outcome {
    let stop = &ctx.stop;
    let requested = stop.was_requested();
    let at_first = stop.failures();
    let failure = at_first.first().map(|failure| failure.exit);
    match (requested, at_first.first()) {
        // A stop that was asked for is not an error, whatever else failed.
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
        // Not even for the sampler of the engine in use, which may be stuck
        // in the same driver: letting go of the engine must not wait for it.
        ctx.slot.abandon();
    } else {
        abandon = wind_down(ctx, supervisor, discovering, timing);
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

/// Runs the service until it is told to stop or something fails.
///
/// `on_ready` runs once the service owns its pipe, before any hardware is
/// touched; under the service control manager it reports "running". It is
/// not called when the pipe name could not be claimed.
///
/// The caller reports "stopped" with [`Outcome::exit_code`] and, when
/// [`Outcome::abandon`] is set, ends the process at once.
pub fn serve(service: Service, on_ready: impl FnOnce()) -> Outcome {
    let Service { pipe_name, stop, start_engine, reload_settings, identify, limits, timing } =
        service;
    log_start();
    let ctx = Arc::new(Context {
        slot: Arc::new(EngineSlot::reloading(reload_settings)),
        stop,
        sessions: Arc::new(Sessions::new()),
        identify,
        limits,
    });
    let claimed = pipe_server::claim(&pipe_name, &ctx);
    serve_claimed(claimed, &pipe_name, &ctx, start_engine, timing, on_ready)
}

/// The run from the moment the claim of the pipe name has come to
/// something: with the name, clients are served and the hardware is found
/// until the service stops; without it, the run ends at once. Either way
/// the run is wound down and its outcome returned.
fn serve_claimed(
    claimed: Result<Listener, ClaimError>,
    pipe_name: &str,
    ctx: &Arc<Context>,
    start_engine: Arc<StartEngine>,
    timing: Timing,
    on_ready: impl FnOnce(),
) -> Outcome {
    let stop = &ctx.stop;
    let discovering = Arc::new(AtomicBool::new(false));
    let mut supervisor = None;
    match claimed {
        Ok(listener) => {
            log::line(&format!("owns the pipe {pipe_name}; clients are accepted from now on"));
            on_ready();
            let background = Supervisor {
                slot: Arc::clone(&ctx.slot),
                stop: Arc::clone(stop),
                sessions: Arc::clone(&ctx.sessions),
                start: start_engine,
                timing,
                discovering: Arc::clone(&discovering),
            };
            match background.spawn() {
                Ok(thread) => supervisor = Some(thread),
                Err(error) => stop.fail(
                    ServiceExit::EngineNotStarted,
                    format!("the thread that finds the hardware could not be started: {error}"),
                ),
            }
            let mut watchdog = Watchdog::new(timing.stall_floor);
            let mut tick = || {
                watchdog.check(&ctx.slot, stop);
                // The supervisor ends only when the service stops. One that
                // ended by itself has panicked; nothing would find the
                // hardware or look after the baselines from then on, and
                // clients could be told `starting` for ever.
                if supervisor.as_ref().is_some_and(JoinHandle::is_finished) && !stop.is_set() {
                    stop.fail(ServiceExit::Panic, SUPERVISOR_GONE);
                }
            };
            // The loop ends with an error when the server can no longer be
            // sure of an instance of its pipe to listen on.
            if let Err(error) = listener.run(ctx, &mut tick) {
                stop.fail(ServiceExit::PipeInstanceNotCreated, error.to_string());
            }
        }
        Err(ClaimError::Stopped) => {}
        Err(error @ ClaimError::Held { .. }) => {
            stop.fail(ServiceExit::PipeNameHeld, error.to_string());
        }
        // The first instance could not be created for a reason other than
        // a name that is held. The table of exit codes has one code for a
        // pipe instance that cannot be created, and this is the nearest.
        Err(ClaimError::Failed(error)) => {
            stop.fail(ServiceExit::PipeInstanceNotCreated, error.to_string());
        }
    }
    finish(ctx, supervisor, &discovering, timing)
}

#[cfg(test)]
mod tests;

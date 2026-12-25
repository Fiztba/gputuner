//! Steps 6 to 8 of install: the registration, the start with its check that
//! the service just started is the one answering on the pipe, and the
//! failure actions, set last. Also what install puts back and reports when
//! a step after step 3 fails.

use std::path::Path;

use gt_platform::{PIPE_NAME, REPLACES_ARGUMENT, SERVICE_NAME};
use gt_svcctl::{exit_code_name, wait_for_state_with, StartType, State, Status, SvcError};

use super::env::{desired, wanted_failure_actions, ConnectError, Env, HelloInfo, Session};
use super::text;

/// The name of step 6 in messages.
pub const STEP_REGISTER: &str = "Step 6 (registration)";
/// The name of step 7 in messages.
pub const STEP_START: &str = "Step 7 (start and verify)";
/// The name of step 8 in messages.
pub const STEP_FAILURE_ACTIONS: &str = "Step 8 (failure actions)";

/// What step 7 established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// The process the service runs in.
    pub process_id: u32,
    /// What the service said about itself.
    pub hello: HelloInfo,
    /// One line per GPU it found.
    pub gpus: Vec<String>,
}

/// Step 6. Creates the registration, or rewrites it with every field
/// written and none kept. `true` when it was created.
pub fn register(env: &Env<'_>, program_dir: &Path) -> Result<bool, String> {
    env.control.create_or_rewrite(&desired(program_dir)).map_err(|error| match error {
        SvcError::DisplayNameInUse => format!(
            "Another service already uses the display name \"{}\", so {SERVICE_NAME} could not \
             be registered. That other service has to be renamed or removed first.",
            gt_platform::SERVICE_DISPLAY_NAME
        ),
        other => format!("The service {SERVICE_NAME} could not be registered: {other}"),
    })
}

/// Asks Windows to start the service. Returns as soon as the start is under
/// way; [`wait_running`] waits for the rest.
///
/// Windows answers "already running" in two different situations. Either
/// the service really is starting or running (something else started it
/// first), which is fine: the checks that follow apply all the same. Or the
/// service has reported "stopped" and the process it ran in has not ended
/// yet; Windows then refuses to start a second one. That is tried again for
/// `env.limits.settle` and then given up as [`SvcError::AlreadyRunning`].
///
/// `replaces` is the process of the service an install has just stopped:
/// the one that starts is told so, and applies again what that one had
/// applied.
pub fn start_service(env: &Env<'_>, replaces: Option<u32>) -> Result<(), SvcError> {
    let arguments: Vec<String> =
        replaces.iter().map(|process| format!("{REPLACES_ARGUMENT}{process}")).collect();
    let started = env.clock.now();
    loop {
        match env.control.start(&arguments) {
            Ok(()) => return Ok(()),
            Err(SvcError::AlreadyRunning) => {}
            Err(error) => return Err(error),
        }
        let on_its_way_out = match env.control.status()? {
            Some(status) => matches!(status.state, State::Stopped | State::StopPending),
            None => return Err(SvcError::NotInstalled),
        };
        if !on_its_way_out {
            return Ok(());
        }
        let waited = env.clock.now().saturating_sub(started);
        if waited >= env.limits.settle {
            return Err(SvcError::AlreadyRunning);
        }
        env.clock.sleep(env.limits.poll.min(env.limits.settle - waited));
    }
}

/// Why [`start_service`] failed, in words a user can act on.
pub fn start_failure(error: &SvcError) -> String {
    match error {
        SvcError::Disabled => "The service is disabled, so Windows will not start it. Run \
                               'gputuner service install' from an administrator terminal: it \
                               sets the service to start with Windows again and starts it."
            .to_owned(),
        SvcError::AlreadyRunning => format!(
            "Windows will not start the service yet: the process it ran in before has not \
             ended. Nothing ends that process for you. Try again in a moment; 'gputuner \
             service status' shows the state of {SERVICE_NAME}."
        ),
        // Windows could not open the service program to run it: another
        // program holds it open without sharing.
        SvcError::Other { call, code: 32 } => format!(
            "The service could not be started: {call} failed with Windows error 32. Another \
             program has the service program open in a way that keeps it from being run. It \
             is free again when that program closes it or its user signs out."
        ),
        // The code says why the program could not be run; name it.
        SvcError::Other { call, code } => format!(
            "The service could not be started: {call} failed with {}.",
            exit_code_name(*code, 0)
        ),
        other => format!("The service could not be started: {other}"),
    }
}

/// Waits for the service to be running and returns its status.
pub fn wait_running(env: &Env<'_>) -> Result<Status, String> {
    let limit = env.limits.running;
    match wait_for_state_with(env.control, env.clock, State::Running, limit, env.limits.poll) {
        Ok(status) if status.state == State::Running => Ok(status),
        Ok(status) => Err(format!(
            "The service started and stopped again: {}.",
            exit_code_name(status.win32_exit_code, status.service_exit_code)
        )),
        Err(SvcError::Timeout { last }) => Err(format!(
            "The service did not reach \"running\" within {} s; it is {last}. Nothing ends its \
             process for you.",
            limit.as_secs()
        )),
        Err(error) => Err(format!("The state of {SERVICE_NAME} could not be read: {error}")),
    }
}

/// Whether the service still runs in process `pid`; otherwise what became
/// of it.
fn still_running(env: &Env<'_>, pid: u32) -> Result<(), String> {
    match env.control.status() {
        Ok(Some(status)) if status.state == State::Running && status.process_id == Some(pid) => {
            Ok(())
        }
        Ok(Some(status)) => {
            Err(format!("The service did not stay running: it is {}.", text::state_line(&status)))
        }
        Ok(None) => Err(format!("The service {SERVICE_NAME} is no longer registered.")),
        Err(error) => Err(format!("The state of {SERVICE_NAME} could not be read: {error}")),
    }
}

/// Opens the pipe at the identification level and, before anything is
/// written, checks on that handle that the pipe's owner is SYSTEM or
/// Administrators and that its server is process `pid`, the one the service
/// control manager names. Otherwise the pipe is closed with nothing sent.
fn verified_session(env: &Env<'_>, pid: u32) -> Result<Box<dyn Session>, String> {
    let started = env.clock.now();
    let session = loop {
        match env.hooks.connect() {
            Ok(session) => break session,
            Err(ConnectError::Failed(reason)) => {
                return Err(format!(
                    "The service's pipe {PIPE_NAME} could not be opened: {reason}."
                ))
            }
            // "Running" is reported only once the service owns the pipe, so
            // a missing pipe is given a short time and no more.
            Err(ConnectError::NoPipe) => {
                still_running(env, pid)?;
                if env.clock.now().saturating_sub(started) >= env.limits.settle {
                    return Err(format!(
                        "The service reports \"running\" (process id {pid}), but its pipe \
                         {PIPE_NAME} does not exist."
                    ));
                }
                env.clock.sleep(env.limits.poll);
            }
        }
    };
    let peer = session.peer().map_err(|reason| {
        format!(
            "Who serves the pipe {PIPE_NAME} could not be read, so nothing was sent to it: \
             {reason}."
        )
    })?;
    if !text::is_system_or_administrators(&peer.owner_sid) || peer.server_pid != Some(pid) {
        // Dropping the session closes the pipe; not a byte was written.
        drop(session);
        return Err(format!(
            "The pipe {PIPE_NAME} is served by {} and owned by {}. That is not the service that \
             was just started (process id {pid}, whose pipe SYSTEM or Administrators own), so \
             nothing was sent to it. End the process that holds the pipe name, then run install \
             again.",
            text::server(env, &peer),
            text::account(&peer.owner_sid)
        ));
    }
    Ok(session)
}

/// Waits on a checked connection until hardware discovery has finished and
/// returns one line per GPU found.
fn wait_for_discovery(
    env: &Env<'_>,
    pid: u32,
    mut session: Box<dyn Session>,
) -> Result<Vec<String>, String> {
    let limit = env.limits.discovery;
    let started = env.clock.now();
    let mut last_problem: Option<String> = None;
    loop {
        match session.discovery() {
            Ok(Some(gpus)) => return Ok(gpus),
            Ok(None) => {}
            // The service disconnects its clients when a later discovery
            // gives a better result; connect again, with the same checks.
            Err(problem) => {
                still_running(env, pid)?;
                session = verified_session(env, pid)?;
                last_problem = Some(problem);
            }
        }
        still_running(env, pid)?;
        if env.clock.now().saturating_sub(started) >= limit {
            let detail = last_problem.map_or_else(String::new, |p| format!(" (last problem: {p})"));
            return Err(format!(
                "The service is running (process id {pid}) but did not finish finding the \
                 hardware within {} s{detail}.",
                limit.as_secs()
            ));
        }
        env.clock.sleep(env.limits.poll);
    }
}

/// Step 7. Starts the service, waits for "running", checks who serves the
/// pipe before writing to it, calls `hello`, and waits for hardware
/// discovery to finish.
pub fn start_and_verify(env: &Env<'_>, replaces: Option<u32>) -> Result<Verified, String> {
    start_service(env, replaces).map_err(|error| start_failure(&error))?;
    let status = wait_running(env)?;
    let pid = status.process_id.ok_or_else(|| {
        "Windows reports the service as running without saying in which process.".to_owned()
    })?;
    let mut session = verified_session(env, pid)?;
    let hello = session.hello().map_err(|reason| {
        format!(
            "The service is running (process id {pid}) and owns its pipe, but 'hello' failed: \
             {reason}."
        )
    })?;
    let gpus = wait_for_discovery(env, pid, session)?;
    Ok(Verified { process_id: pid, hello, gpus })
}

/// Step 8. Sets the failure actions, last, so that a failed first start is
/// not retried behind the report.
pub fn set_failure_actions(env: &Env<'_>) -> Result<(), String> {
    env.control
        .set_failure_actions(Some(&wanted_failure_actions()))
        .map_err(|error| format!("The failure actions could not be set: {error}"))
}

/// What install does when a step after step 3 failed: puts back automatic
/// start and (for a service that was registered before this install) the
/// failure actions, tries to start whichever service program is in place,
/// and reports the state with the exit codes by name, who holds the pipe,
/// and the end of the service log. Returns the report, one line each.
///
/// A service that was not registered before gets no failure actions here:
/// there are none to put back, and a first start that failed must not be
/// tried again behind the report. `replaces` is as for [`start_service`].
pub fn put_back(
    env: &Env<'_>,
    data_dir: &Path,
    existed_before: bool,
    replaces: Option<u32>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let registered = match env.control.status() {
        Ok(Some(status)) => Some(status),
        Ok(None) => None,
        Err(error) => {
            lines.push(format!("The state of {SERVICE_NAME} could not be read: {error}"));
            None
        }
    };
    let Some(mut status) = registered else {
        lines.push(format!("The service {SERVICE_NAME} is not registered."));
        lines.push(text::pipe_line(env, &env.hooks.pipe()));
        return lines;
    };
    match env.control.set_start_type(StartType::Automatic) {
        Ok(()) => lines.push("Put back: the service starts with Windows (automatic start).".into()),
        Err(error) => lines.push(format!(
            "Automatic start could not be put back: {error} The service may be left disabled; \
             run 'gputuner service install' again."
        )),
    }
    if existed_before {
        match env.control.set_failure_actions(Some(&wanted_failure_actions())) {
            Ok(()) => lines.push("Put back: the failure actions (restart after a failure).".into()),
            Err(error) => lines.push(format!("The failure actions could not be put back: {error}")),
        }
    }
    if status.state == State::Stopped {
        match start_service(env, replaces) {
            Ok(()) => match wait_running(env) {
                Ok(running) => {
                    status = running;
                    lines.push("Started the service program that is in place.".into());
                }
                Err(reason) => {
                    lines.push(format!("The service program in place was started. {reason}"));
                }
            },
            Err(error) => lines.push(start_failure(&error)),
        }
        // What it is now, whatever the start came to.
        if let Ok(Some(now)) = env.control.status() {
            status = now;
        }
    }
    lines.push(format!("The service is now {}.", text::state_line(&status)));
    lines.push(text::pipe_line(env, &env.hooks.pipe()));
    lines.extend(text::log_report(env, data_dir));
    lines
}

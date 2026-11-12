//! Step 4 of install, shared with `uninstall` and `stop`: stopping the
//! service and waiting for its process to be gone, within one limit for the
//! whole step, and then looking at who holds the pipe name.
//!
//! Nothing here ends a process. When the limit passes, the action stops and
//! reports the state and the process id.

use std::time::Duration;

use gt_platform::{PIPE_NAME, SERVICE_NAME};
use gt_svcctl::{StartType, State, Status, SvcError};

use super::env::{Env, PipeState, Process};
use super::text;

/// The name of this step in messages.
pub const STEP: &str = "Step 4 (stop the old service)";

/// What stopping found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    /// Whether the service was doing anything but being stopped.
    pub was_active: bool,
    /// The process the service ran in, when it was running and this action
    /// sent it the stop. `None` also for a service that was found already
    /// stopping: Windows does not vouch for the process id then.
    pub process_id: Option<u32>,
    /// Whether that process was opened and seen to exit. When it could not
    /// be opened, only the service's own "stopped" report was waited for.
    pub exit_seen: bool,
    /// What is left of the limit for the stop and the process's exit.
    pub time_left: Duration,
}

/// Sets the registration to disabled and clears its failure actions, so
/// that Windows starts nothing behind the action's back: a restart that is
/// already queued cannot be cancelled in any other way.
pub fn disable(env: &Env<'_>) -> Result<(), String> {
    env.control.set_start_type(StartType::Disabled).map_err(|e| {
        format!("The service {SERVICE_NAME} could not be set to disabled before stopping it: {e}")
    })?;
    env.control.set_failure_actions(None).map_err(|e| {
        format!(
            "The failure actions of {SERVICE_NAME} could not be cleared before stopping it: {e}"
        )
    })
}

fn query(env: &Env<'_>) -> Result<Option<Status>, String> {
    env.control.status().map_err(|e| format!("The state of {SERVICE_NAME} could not be read: {e}"))
}

/// Stops the service and waits, within `env.limits.stop` for all of it:
/// a pending start or stop is waited out; a running service's process is
/// opened before the stop is sent; then "stopped" is waited for, and then
/// that process's exit. A service that is not installed or already stopped
/// needs nothing.
pub fn stop_and_wait(env: &Env<'_>) -> Result<Stopped, String> {
    let limit = env.limits.stop;
    let started = env.clock.now();
    let left = || limit.saturating_sub(env.clock.now().saturating_sub(started));
    let mut outcome =
        Stopped { was_active: false, process_id: None, exit_seen: false, time_left: limit };
    // The service is gone from the list: nothing is left to wait for.
    let gone = |outcome: Stopped| Ok(Stopped { time_left: left(), ..outcome });
    let Some(mut status) = query(env)? else {
        return Ok(outcome);
    };
    let mut watched: Option<Box<dyn Process>> = None;
    let mut stop_sent = false;
    while status.state != State::Stopped {
        outcome.was_active = true;
        if let (Some(pid), false) = (status.process_id, stop_sent) {
            let confirmed = if outcome.process_id == Some(pid) {
                true
            } else {
                // Open the process first: once the service reports
                // "stopped" Windows no longer says which process it was,
                // and the number may by then belong to another one. A
                // process that cannot be opened is not watched; the pipe
                // name is watched instead.
                let process = env.hooks.open_process(pid).ok();
                // Looked at again, so that the handle and the number are
                // known to be those of the process the service runs in now.
                match query(env)? {
                    None => return gone(outcome),
                    Some(again) if again.process_id == Some(pid) => {
                        watched = process;
                        outcome.process_id = Some(pid);
                        true
                    }
                    // It changed in between: decided again on what it is now.
                    Some(again) => {
                        status = again;
                        false
                    }
                }
            };
            if confirmed {
                match env.control.request_stop() {
                    Ok(()) | Err(SvcError::NotRunning) => stop_sent = true,
                    // Starting or stopping: asked again after a pause.
                    Err(SvcError::CannotAcceptControl) => {}
                    Err(SvcError::NotInstalled) => return gone(outcome),
                    Err(error) => {
                        return Err(format!(
                            "The service {SERVICE_NAME} could not be told to stop: {error}"
                        ))
                    }
                }
            } else if status.state == State::Stopped {
                break;
            }
        }
        let remaining = left();
        if remaining.is_zero() {
            return Err(format!(
                "The service {SERVICE_NAME} did not stop within {} s; it is {status}. Nothing \
                 ends its process for you: look at that process, or restart Windows, and run \
                 the command again.",
                limit.as_secs()
            ));
        }
        env.clock.sleep(env.limits.poll.min(remaining));
        match query(env)? {
            Some(next) => status = next,
            None => return gone(outcome),
        }
    }
    if let (Some(process), Some(pid)) = (watched, outcome.process_id) {
        if !process.wait_exit(left()) {
            return Err(format!(
                "The service {SERVICE_NAME} reports that it is stopped, but its process {pid} \
                 has not exited within {} s. Nothing ends that process for you: look at it, or \
                 restart Windows, and run the command again.",
                limit.as_secs()
            ));
        }
        outcome.exit_seen = true;
    }
    outcome.time_left = left();
    Ok(outcome)
}

/// After the stop the pipe name must be free: the new service has to
/// create it. When another process serves it, install stops and names that
/// process and the pipe's owner.
///
/// A service that was stopped just now and whose process could not be
/// watched (it could not be opened, or the service was already stopping
/// when it was found) gets a short time to let go of the name: what is left
/// of the step's limit, and no more than `env.limits.settle`. A pipe that
/// is known to be served by another process is not waited for.
pub fn pipe_must_be_free(env: &Env<'_>, stopped: &Stopped) -> Result<(), String> {
    let grace = if stopped.was_active && !stopped.exit_seen {
        stopped.time_left.min(env.limits.settle)
    } else {
        Duration::ZERO
    };
    let started = env.clock.now();
    loop {
        let state = env.hooks.pipe();
        let may_still_be_leaving = match &state {
            PipeState::Free => return Ok(()),
            PipeState::Served(peer) => match (stopped.process_id, peer.server_pid) {
                (Some(stopped), Some(server)) => stopped == server,
                // One of the two is not known: it may be the service's
                // process on its way out.
                _ => true,
            },
            PipeState::InUse(_) => true,
        };
        let waited = env.clock.now().saturating_sub(started);
        if !may_still_be_leaving || waited >= grace {
            return Err(pipe_held(env, &state));
        }
        env.clock.sleep(env.limits.poll.min(grace - waited));
    }
}

/// What install says when a process other than the service holds the pipe
/// name: who it is, and what to do about it.
pub fn pipe_held(env: &Env<'_>, state: &PipeState) -> String {
    format!(
        "{} The service must be the one to create the pipe {PIPE_NAME}, so install stops \
         here. End that process (a 'gputuner-service --console' left running, for example), \
         then run install again.",
        text::pipe_line(env, state)
    )
}

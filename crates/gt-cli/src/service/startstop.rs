//! `gputuner service start` and `gputuner service stop`: starting and
//! stopping the installed service. Both need administrator rights and take
//! the same lock as install, so that they cannot run in the middle of one.

use gt_platform::SERVICE_NAME;
use gt_svcctl::{State, SvcError};

use super::env::{desired, Env};
use super::{checks, folders, stop, text, verify, ActionError, Progress, Report};

const STEP_START: &str = "Starting the service";
const STEP_STOP: &str = "Stopping the service";
const NOT_INSTALLED: &str = "The GPUTuner service is not installed. To install it, run \
                             'gputuner service install' from an administrator terminal.";

/// Starts the installed service and waits until it is running.
pub fn start(env: &Env<'_>) -> Result<Report, ActionError> {
    let failed = |message: String| ActionError::failed(STEP_START, message);
    checks::require_rights(env, "start")?;
    let checked = checks::folders(env)?;
    let _lock = folders::lock_if_present(env, &checked.program_dir).map_err(failed)?;
    let mut progress = Progress::new(env.hooks);

    let (registration, status) = env
        .control
        .query()
        .map_err(|e| failed(format!("The registration of {SERVICE_NAME} could not be read: {e}")))?
        .ok_or_else(|| failed(NOT_INSTALLED.to_owned()))?;
    if status.state == State::Running {
        progress.say(format!("The GPUTuner service is already {status}."));
        return Ok(progress.into_report());
    }
    match verify::start_service(env, None) {
        Ok(()) => {}
        Err(SvcError::NotInstalled) => return Err(failed(NOT_INSTALLED.to_owned())),
        Err(error) => return Err(failed(verify::start_failure(&error))),
    }
    let running = verify::wait_running(env).map_err(|message| {
        // It did not come up: say who holds the pipe and what the log ends
        // with, which is where the reason usually is.
        let mut aftermath = Vec::new();
        if let Ok(Some(now)) = env.control.status() {
            aftermath.push(format!("The service is now {}.", text::state_line(&now)));
        }
        aftermath.push(text::pipe_line(env, &env.hooks.pipe()));
        aftermath.extend(text::log_report(env, &checked.data_dir));
        ActionError::Failed { step: STEP_START, message, aftermath }
    })?;
    progress.say(format!("The GPUTuner service is {running}."));
    if !registration.differences(&desired(&checked.program_dir)).is_empty() {
        progress.say(
            "Note: its registration is not what install writes; 'gputuner service status' \
             lists the differences.",
        );
    }
    Ok(progress.into_report())
}

/// Stops the installed service and waits until it has stopped and its
/// process has exited. The registration is left as it is, so the service
/// starts again with Windows.
pub fn stop(env: &Env<'_>) -> Result<Report, ActionError> {
    let failed = |message: String| ActionError::failed(STEP_STOP, message);
    checks::require_rights(env, "stop")?;
    let checked = checks::folders(env)?;
    let _lock = folders::lock_if_present(env, &checked.program_dir).map_err(failed)?;
    let mut progress = Progress::new(env.hooks);

    let before = env
        .control
        .status()
        .map_err(|e| failed(format!("The state of {SERVICE_NAME} could not be read: {e}")))?
        .ok_or_else(|| failed(NOT_INSTALLED.to_owned()))?;
    if before.state == State::Stopped {
        progress.say(format!("The GPUTuner service is already {}.", text::state_line(&before)));
        if text::ended_with_failure(&before) {
            progress.say(
                "It did not end by a stop request, so Windows may start it again by itself \
                 (its failure actions). 'gputuner service status' shows the state.",
            );
        }
        return Ok(progress.into_report());
    }
    let stopped = stop::stop_and_wait(env).map_err(failed)?;
    match stopped.process_id {
        Some(pid) => progress.say(format!(
            "The GPUTuner service is stopped (it ran as process {pid}). It starts again with \
             Windows, or with: gputuner service start"
        )),
        None => progress.say(
            "The GPUTuner service is stopped. It starts again with Windows, or with: gputuner \
             service start",
        ),
    }
    Ok(progress.into_report())
}

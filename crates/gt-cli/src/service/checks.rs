//! Step 1 of install, and the same checks for the other actions: rights,
//! the paths of both folders, the folder install runs from, whether the
//! service control manager will let the later steps change the service, and
//! whether a process other than the service already holds the pipe name.
//! Nothing here changes anything.

use std::path::{Path, PathBuf};

use gt_platform::secure_dir::{self, SecureDirError, Trust};
use gt_platform::token::TokenFacts;
use gt_platform::{dirs, CLI_EXE_NAME, SERVICE_EXE_NAME, SERVICE_NAME};
use gt_svcctl::{Registration, State, Status, SvcError};

use super::env::{Env, PipeState};
use super::{programs, stop, ActionError};

/// The name of this step in messages.
pub const STEP: &str = "Step 1 (checks)";

/// What every later step of an action works with.
#[derive(Debug)]
pub struct Checked {
    /// The program folder.
    pub program_dir: PathBuf,
    /// The data folder.
    pub data_dir: PathBuf,
}

/// Where the programs to install come from.
#[derive(Debug)]
pub enum Source {
    /// Install runs from the program folder itself: nothing is copied.
    ProgramFolder,
    /// Install runs from another folder, which passed the source check.
    Folder {
        /// The folder.
        dir: PathBuf,
        /// Who may own and write it: SYSTEM, Administrators or the caller.
        trust: Trust,
    },
}

/// Refuses an action that needs administrator rights when this process has
/// none: it runs neither as SYSTEM nor elevated with the Administrators
/// group enabled. Nothing has been touched when this fails.
pub fn require_rights<'e>(
    env: &'e Env<'_>,
    action: &'static str,
) -> Result<&'e TokenFacts, ActionError> {
    match &env.token {
        Some(token) if env.has_administrator_rights() => Ok(token),
        _ => Err(ActionError::NeedsRights { action, commands: env.command_for(action) }),
    }
}

/// Why a registration of this app's service name that is not an own-process
/// service is left alone, as the start of a message. Such a service was not
/// registered by this app: install always writes an own-process service.
pub fn not_this_apps_service(registration: &Registration) -> String {
    format!(
        "A service named {SERVICE_NAME} exists and does not run in a process of its own (type \
         {:#x}), so it is not this app's service",
        registration.service_type
    )
}

/// The paths of both folders. A path that cannot be worked out stops the
/// action: there is never a second place to fall back to.
pub fn folders(env: &Env<'_>) -> Result<Checked, ActionError> {
    let unresolved = |what: &str, reason: &String| {
        ActionError::failed(
            STEP,
            format!("The {what} folder cannot be located: {reason}. Nothing was changed."),
        )
    };
    let program_dir = env.program_dir.clone().map_err(|e| unresolved("program", &e))?;
    let data_dir = env.data_dir.clone().map_err(|e| unresolved("data", &e))?;
    Ok(Checked { program_dir, data_dir })
}

/// What is wrong with the folder install runs from, as the rest of a
/// sentence that starts with the path.
fn source_problem(what: &Path, error: &SecureDirError) -> String {
    let advice = "Move gputuner.exe and gputuner-service.exe to a folder that only you can write \
                  (for example a new folder in your user profile), and run install from there";
    // The platform's wording names the machine's owners; here the caller's
    // own account is acceptable too.
    let found = match error {
        SecureDirError::Owner { sid } => {
            format!("is owned by {sid}, not by SYSTEM, Administrators or your own account")
        }
        other => other.to_string(),
    };
    format!(
        "Install copies the programs from the folder it runs from, and {} {found}. Whoever can \
         change these files would become SYSTEM. {advice}. Nothing was changed.",
        what.display()
    )
}

/// The folder install runs from, compared with the program folder by file
/// identity, not by the text of the paths. Unless it is the program folder
/// itself, that folder and both programs in it must be real (not a junction
/// or symbolic link), owned by SYSTEM, Administrators or the caller, and
/// writable by no other account. A program there may have a second name (a
/// hard link), as every build tool's output has: see
/// `secure_dir::check_source_file`.
pub fn source(
    env: &Env<'_>,
    token: &TokenFacts,
    program_dir: &Path,
) -> Result<Source, ActionError> {
    let failed = |message: String| ActionError::failed(STEP, message);
    let dir = env.source_dir().map_err(|reason| {
        failed(format!(
            "The folder install runs from cannot be found out: {reason}. Nothing was changed."
        ))
    })?;
    // A program folder that does not exist yet is another folder. So is one
    // that cannot be compared: the source check below then applies, which is
    // the careful side.
    if dirs::same_file(dir, program_dir).unwrap_or(false) {
        // Nothing will be copied, so the service program that is there now
        // is what would be registered. If it cannot be, that is found out
        // here, before the running service is stopped for nothing. (A
        // folder that fails the trust check is step 2's to report; the
        // file is checked again in step 5, just before it is registered.)
        if secure_dir::check_dir(program_dir, &env.trust).is_ok() {
            programs::check_service_file(env, program_dir)
                .map_err(|problem| failed(format!("{problem} Nothing was changed.")))?;
        }
        return Ok(Source::ProgramFolder);
    }
    let trust = Trust::with_account(&token.user_sid).map_err(|e| {
        failed(format!("This account could not be read: {e}. Nothing was changed."))
    })?;
    secure_dir::check_dir(dir, &trust).map_err(|e| failed(source_problem(dir, &e)))?;
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME] {
        let path = dir.join(name);
        match secure_dir::check_source_file(&path, &trust) {
            Ok(_) => {}
            Err(error) if error.is_not_found() => {
                return Err(failed(format!(
                    "{} is missing. Install needs gputuner.exe and gputuner-service.exe side by \
                     side in the folder it runs from. Nothing was changed.",
                    path.display()
                )))
            }
            Err(error) => return Err(failed(source_problem(&path, &error))),
        }
    }
    Ok(Source::Folder { dir: dir.to_path_buf(), trust })
}

/// Opens the service control manager and an existing registration with
/// every right the later steps need, and returns the registration that is
/// there, if any. A registration that is marked for deletion, or that is
/// not an own-process service, stops the action here with what to do about
/// it. Changes nothing.
pub fn registration(env: &Env<'_>) -> Result<Option<(Registration, Status)>, ActionError> {
    let failed = |message: String| ActionError::failed(STEP, message);
    match env.control.probe_changeable() {
        Ok(()) => {}
        Err(SvcError::MarkedForDeletion) => {
            return Err(failed(format!(
                "The service {SERVICE_NAME} is marked for deletion: it was removed while another \
                 program still had it open. Close the Services console, Task Manager and other \
                 tools that show this service, or restart Windows; then run the command again. \
                 Nothing was changed."
            )))
        }
        Err(error) => {
            return Err(failed(format!(
                "The service control manager will not let this process change the service \
                 {SERVICE_NAME}: {error} Nothing was changed."
            )))
        }
    }
    let existing = env.control.query().map_err(|error| {
        failed(format!(
            "The registration of {SERVICE_NAME} could not be read: {error} Nothing was changed."
        ))
    })?;
    if let Some((registration, _)) = &existing {
        if !registration.own_process {
            return Err(failed(format!(
                "{} and is not rewritten. An administrator has to remove it first (sc.exe \
                 delete {SERVICE_NAME}); then run install again. Nothing was changed.",
                not_this_apps_service(registration)
            )));
        }
    }
    Ok(existing)
}

/// Looks at who serves the pipe name, before anything is changed. The new
/// service has to create the pipe itself, and a process that holds the name
/// now will still hold it after the old service was stopped. So a pipe
/// served by anything but the registered service's own process stops the
/// install here, with the process and the pipe's owner named. Step 4 looks
/// again once the old service has stopped; this look only spares a service
/// that would be stopped for nothing. Writes nothing to the pipe.
pub fn pipe_name(
    env: &Env<'_>,
    existing: Option<&(Registration, Status)>,
) -> Result<(), ActionError> {
    let service_pid = match existing {
        Some((_, status)) => match (status.state, status.process_id) {
            (State::Stopped, _) => None,
            (_, Some(pid)) => Some(pid),
            // Starting or stopping: Windows does not vouch for the process
            // id then, so nothing can be said before step 4.
            (_, None) => return Ok(()),
        },
        None => None,
    };
    let state = env.hooks.pipe();
    let held_by_another = match (&state, service_pid) {
        (PipeState::Free, _) => false,
        (PipeState::Served(peer), Some(service)) => {
            peer.server_pid.is_some_and(|server| server != service)
        }
        // The service is running and the pipe cannot be looked at: left
        // to step 4.
        (PipeState::InUse(_), Some(_)) => false,
        // No service runs, and something holds the name.
        (PipeState::Served(_) | PipeState::InUse(_), None) => true,
    };
    if held_by_another {
        let message = format!("{} Nothing was changed.", stop::pipe_held(env, &state));
        return Err(ActionError::failed(STEP, message));
    }
    Ok(())
}

//! Step 1 of install, and the same checks for the other actions: rights,
//! the paths of both folders, the folder install runs from, whether the
//! service control manager will let the later steps change the service, and
//! whether a process other than the service already holds the pipe name.
//! Nothing here changes anything.

use std::path::{Path, PathBuf};

use gt_platform::secure_dir::{self, SecureDirError};
use gt_platform::token::TokenFacts;
use gt_platform::{dirs, CLI_EXE_NAME, SERVICE_NAME, WINDOW_EXE_NAME, WINDOW_LIBRARY_NAMES};
use gt_svcctl::{Registration, State, Status, SvcError};

use super::env::{Env, PipeState};
use super::{programs, staging, stop, text, ActionError};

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
    ProgramFolder {
        /// What is wrong with the shape of what is installed (a window with
        /// only part of its libraries, or libraries without a window), as
        /// [`programs::installed_build`] says it; `None` when it is whole.
        /// It does not stop install, which must still be able to put the
        /// service right.
        problem: Option<String>,
    },
    /// Install runs from another folder, which passed the source check
    /// under the same trust as the program folder (`Env::trust`).
    Folder {
        /// The folder.
        dir: PathBuf,
        /// What the folder holds besides the three programs every build
        /// has: the window (`gputuner-window.exe`) with or without its
        /// libraries, or no window. What is there passed the same checks as
        /// the three programs.
        build: programs::Build,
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

/// What a failed trust check found, as the rest of a sentence that starts
/// with the path: the owner, or who can write it, by name where Windows
/// defines one and marked when it is the caller's own account. Pure.
fn found_text(error: &SecureDirError, own_sid: &str) -> String {
    let who = |sid: &str| {
        let mut name = text::account(sid);
        if !own_sid.is_empty() && sid == own_sid {
            name.push_str(", your own account");
        }
        name
    };
    match error {
        SecureDirError::Owner { sid } => {
            format!("is owned by {}, not by SYSTEM or Administrators", who(sid))
        }
        SecureDirError::Writable { sid, mask } => {
            format!("can be written by {} (rights {mask:#010x})", who(sid))
        }
        other => other.to_string(),
    }
}

/// Whether `dir` is the staging folder of `program_dir`, by file identity.
pub fn is_staging_dir(dir: &Path, program_dir: &Path) -> bool {
    staging::staging_dir(program_dir)
        .is_some_and(|staging| dirs::same_file(dir, &staging).unwrap_or(false))
}

/// How the programs get into the staging folder, for a refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageAdvice {
    /// The command with which the GPUTuner that is installed stages the
    /// build (`service stage --from`), when one is installed in a program
    /// folder that passes the trust check. It only reads the build, so
    /// nothing from the build's folder runs as administrator.
    pub by_installed: Option<Vec<String>>,
    /// This program's own `service stage`, one line per kind of terminal
    /// when they differ: the way of a first install.
    pub by_this: Vec<String>,
}

/// The advice for the build in `source_dir`: by the installed program
/// where `program_dir` passes the trust check and holds one, and always
/// by this program itself. Only reads.
pub fn stage_advice(env: &Env<'_>, program_dir: &Path, source_dir: &Path) -> StageAdvice {
    let installed = program_dir.join(CLI_EXE_NAME);
    let trusted = secure_dir::check_dir(program_dir, &env.trust).is_ok() && installed.is_file();
    StageAdvice {
        by_installed: trusted.then(|| text::stage_from_lines(&installed, source_dir)),
        by_this: env.command_for("stage"),
    }
}

/// What is wrong with the folder install runs from, or with a program in
/// it: what was found, why that matters, and how the programs get to
/// where install takes them from. `path` is what failed.
///
/// A program cannot vouch for the folder it was itself started from: with
/// administrator rights, whatever lies in that folder under this program's
/// name, or under the name of a library Windows looks for beside it, has
/// already run. So the advice sends an upgrade to the GPUTuner that is
/// installed, which reads the new build as files, and tells a first
/// install to check the files with Windows' own means first.
pub fn source_problem(path: &Path, found: &str, advice: &StageAdvice) -> String {
    let mut message = format!(
        "Install takes the programs only from a folder that SYSTEM or Administrators own and \
         nobody else can write, and {} {found}. Whoever can change these files before install \
         becomes SYSTEM, and a program running as you without elevation can change files you \
         own. Nothing was changed.",
        path.display()
    );
    let lines = |message: &mut String, lines: &[String]| {
        for line in lines {
            message.push_str(&format!("\n  {line}"));
        }
    };
    match &advice.by_installed {
        Some(installed) => {
            message.push_str(
                " The GPUTuner that is installed can copy the build's files into a staging \
                 folder that only administrators can change. It reads them as files and runs \
                 nothing from this folder; in this administrator terminal:",
            );
            lines(&mut message, installed);
            message.push_str(
                "\nIt prints their SHA-256 values and the command that installs from there. If \
                 the installed GPUTuner is an older one that does not know 'stage', compare the \
                 SHA-256 of each file with the published values first, with Windows' own \
                 Get-FileHash, and then run this program's own:",
            );
            lines(&mut message, &advice.by_this);
        }
        None => {
            message.push_str(
                " No GPUTuner is installed on this machine yet, so no program here can be \
                 trusted to check these files for you: compare the SHA-256 of each with the \
                 published values first, with Windows' own Get-FileHash. Then copy them into a \
                 staging folder that only administrators can change, with 'gputuner service \
                 stage' from this folder in this administrator terminal:",
            );
            lines(&mut message, &advice.by_this);
            message.push_str("\nIt prints the command that installs from there.");
        }
    }
    message
}

/// The refusal of a source that is the staging folder itself and fails the
/// trust check: staging from it again would not help.
fn staging_folder_untrusted(dir: &Path, found: &str) -> String {
    format!(
        "Install runs from the staging folder {}, and it {found}. Whoever can change these files \
         before install becomes SYSTEM, so they are not installed. Nothing was changed. An \
         administrator has to remove that folder; then run 'gputuner service stage' again from \
         the folder the programs were unpacked to.",
        dir.display()
    )
}

/// The folder install runs from, compared with the program folder by file
/// identity, not by the text of the paths. Unless it is the program folder
/// itself, that folder and the three programs in it (and the window and its
/// libraries, when the build holds them) must be real (not a junction or
/// symbolic link), and pass the same trust as the program folder
/// (`env.trust`: owned by SYSTEM or Administrators and writable by nobody
/// else, the caller's own account included). A program there may have a
/// second name (a hard link), as every build tool's output has: see
/// `secure_dir::check_source_file`. A refusal names `gputuner service stage`,
/// which puts the programs into such a folder. Libraries of the window
/// without the window, or only a part of them, are refused here too
/// ([`programs::build_of`]).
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
        // The window and its libraries are judged as a build is, and a
        // wrong shape is said, not refused: repairing the service stays
        // possible.
        let problem = programs::installed_build(program_dir).err();
        return Ok(Source::ProgramFolder { problem });
    }
    let is_staging = is_staging_dir(dir, program_dir);
    let stage = stage_advice(env, program_dir, dir);
    let refuse = |path: &Path, error: &SecureDirError| {
        let found = found_text(error, &token.user_sid);
        failed(if is_staging {
            staging_folder_untrusted(dir, &found)
        } else {
            source_problem(path, &found, &stage)
        })
    };
    secure_dir::check_dir(dir, &env.trust).map_err(|e| refuse(dir, &e))?;
    let mut window = false;
    let mut libraries: Vec<&str> = Vec::new();
    for name in programs::ALL_PROGRAM_NAMES.into_iter().chain(WINDOW_LIBRARY_NAMES) {
        let path = dir.join(name);
        // The window and its libraries are optional in a build.
        let optional = name == WINDOW_EXE_NAME || programs::is_library(name);
        match secure_dir::check_source_file(&path, &env.trust) {
            Ok(_) if name == WINDOW_EXE_NAME => window = true,
            Ok(_) if optional => libraries.push(name),
            Ok(_) => {}
            Err(error) if error.is_not_found() && optional => {}
            Err(error) if error.is_not_found() => {
                return Err(failed(format!(
                    "{} is missing. Install needs {} side by side in the folder it runs from. \
                     Nothing was changed.",
                    path.display(),
                    programs::names_in_words(&programs::REQUIRED_PROGRAM_NAMES)
                )))
            }
            Err(error) => return Err(refuse(&path, &error)),
        }
    }
    let build = programs::build_of(dir, window, &libraries, "installed")
        .map_err(|problem| failed(format!("{problem} Nothing was changed.")))?;
    Ok(Source::Folder { dir: dir.to_path_buf(), build })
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

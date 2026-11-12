//! `gputuner service uninstall`: stops the service, removes the
//! registration and the installed programs. Keeps the data folder: the
//! baseline in it is the record of the machine before anything was changed.
//! Safe to repeat, also when the registration is already gone.

use std::path::{Path, PathBuf};

use gt_platform::secure_dir;
use gt_platform::{dirs, SERVICE_NAME};
use gt_svcctl::SvcError;

use super::env::Env;
use super::programs::PROGRAM_NAMES;
use super::{checks, folders, stop, ActionError, Progress, Report};

/// The names of the stages in messages.
const STEP_SERVICE: &str = "Removing the service";
const STEP_LOCK: &str = "Taking the lock in the program folder";

/// Stops the service and deletes its registration. Returns whether Windows
/// still lists the service afterwards (it is then only marked for
/// deletion).
fn remove_registration(env: &Env<'_>, progress: &mut Progress<'_>) -> Result<bool, String> {
    let marked = "Windows has only marked it for deletion: another program still has the service \
                  open. Closing that program (the Services console, Task Manager, a monitoring \
                  tool) or restarting Windows completes the removal.";
    // The same check as install's first step: can the service be changed?
    let already_marked = match env.control.probe_changeable() {
        Ok(()) => false,
        Err(SvcError::MarkedForDeletion) => true,
        Err(error) => {
            return Err(format!(
                "The service control manager will not let this process change the service \
                 {SERVICE_NAME}: {error} Nothing was changed."
            ))
        }
    };
    let existing = env
        .control
        .query()
        .map_err(|e| format!("The registration of {SERVICE_NAME} could not be read: {e}"))?;
    let Some((registration, _)) = &existing else {
        progress.say(format!("The service {SERVICE_NAME} is not registered."));
        return Ok(false);
    };
    // The same refusal as install's: such a service is not this app's.
    if !registration.own_process {
        return Err(format!(
            "{} and is not removed. If it is not wanted, an administrator has to remove it \
             (sc.exe delete {SERVICE_NAME}). Nothing was changed.",
            checks::not_this_apps_service(registration)
        ));
    }
    if already_marked {
        // Its settings can no longer be changed; it can still be stopped.
        let stopped = stop::stop_and_wait(env)?;
        let was = if stopped.was_active { "It was stopped. " } else { "" };
        progress.say(format!("The service {SERVICE_NAME} was removed earlier. {was}{marked}"));
        return Ok(true);
    }
    // Disabled first: a restart Windows has already queued cannot be
    // cancelled in any other way.
    const AGAIN: &str = "run uninstall again, or 'gputuner service install' to put it back.";
    stop::disable(env).map_err(|reason| {
        format!("{reason} The service is still registered and may be left disabled; {AGAIN}")
    })?;
    let stopped = stop::stop_and_wait(env).map_err(|reason| {
        format!("{reason} The service is left disabled and registered; {AGAIN}")
    })?;
    env.control.delete().map_err(|e| {
        format!(
            "The registration of {SERVICE_NAME} could not be deleted: {e} The service is \
             stopped and disabled."
        )
    })?;
    // Every handle of this program on the service is closed by now. Look
    // again: is it really gone?
    let still_listed = env
        .control
        .query()
        .map_err(|e| {
            format!("After deleting {SERVICE_NAME} its registration could not be read: {e}")
        })?
        .is_some();
    let what = match stopped.process_id {
        Some(pid) => format!("Stopped the service (process id {pid}) and deleted"),
        None if stopped.was_active => "The service has stopped. Deleted".to_owned(),
        None => "The service was not running. Deleted".to_owned(),
    };
    if still_listed {
        progress.say(format!("{what} its registration. {marked}"));
    } else {
        progress.say(format!("{what} the registration of {SERVICE_NAME}."));
    }
    Ok(still_listed)
}

/// Removes the two programs and install's leftovers from the program
/// folder, by name, and then the folder if it is empty. `lock` is the lock
/// file held in that folder; it is released (and so deleted) before the
/// folder is removed. Returns the full paths of what is left.
fn remove_programs(
    env: &Env<'_>,
    program_dir: &Path,
    lock: Option<std::fs::File>,
    progress: &mut Progress<'_>,
) -> Vec<PathBuf> {
    let (mut removed, kept) = folders::remove_leftovers(program_dir);
    let mut left: Vec<PathBuf> = kept.iter().map(|name| program_dir.join(name)).collect();
    let own_exe = env.own_exe.as_ref().ok();
    for name in PROGRAM_NAMES {
        let path = program_dir.join(name);
        // This program cannot delete the file it is running from.
        let is_self = own_exe.is_some_and(|exe| dirs::same_file(exe, &path).unwrap_or(false));
        if is_self {
            left.push(path);
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed.push(name.to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => left.push(path),
        }
    }
    // Closing the lock deletes it; only then can the folder be empty.
    drop(lock);
    let folder_removed = left.is_empty() && std::fs::remove_dir(program_dir).is_ok();
    let removed_text = if removed.is_empty() { "nothing".to_owned() } else { removed.join(", ") };
    if folder_removed {
        progress.say(format!(
            "Removed from the program folder: {removed_text}; then the folder {} itself.",
            program_dir.display()
        ));
    } else {
        progress.say(format!(
            "Removed from the program folder {}: {removed_text}.",
            program_dir.display()
        ));
        if left.is_empty() {
            // Not empty, or in use as some terminal's current folder.
            left.push(program_dir.to_path_buf());
        }
    }
    left
}

/// What to say about files that could not be removed: the paths, and the
/// commands that finish the job from an administrator terminal.
fn leftover_lines(program_dir: &Path, left: &[PathBuf]) -> Vec<String> {
    let heading = "Left in place, because a running program uses it (this program cannot delete \
                   the file it runs from) or because install did not put it there:";
    let mut lines = vec![heading.to_owned()];
    lines.extend(left.iter().map(|path| format!("  {}", path.display())));
    lines.push(
        "To finish, close the programs that use these files, change to another folder, and \
         run from an administrator terminal:"
            .to_owned(),
    );
    for path in left.iter().filter(|path| path.as_path() != program_dir) {
        lines.push(format!("  del \"{}\"", path.display()));
    }
    lines.push(format!("  rmdir \"{}\"", program_dir.display()));
    lines
}

/// Uninstalls the service. Needs administrator rights; without them
/// nothing is touched.
pub fn uninstall(env: &Env<'_>) -> Result<Report, ActionError> {
    checks::require_rights(env, "uninstall")?;
    let checked = checks::folders(env)?;
    let program_dir = checked.program_dir.as_path();
    let mut progress = Progress::new(env.hooks);

    // The program folder is judged before anything is done; nothing inside
    // one that fails the trust check is ever deleted.
    let folder = match secure_dir::check_dir(program_dir, &env.trust) {
        Ok(()) => Ok(true),
        Err(error) if error.is_not_found() => Ok(false),
        Err(error) => Err(error),
    };
    let lock = match folder {
        Ok(true) => Some(
            folders::take_lock(env, program_dir)
                .map_err(|message| ActionError::failed(STEP_LOCK, message))?,
        ),
        _ => None,
    };

    let still_listed = remove_registration(env, &mut progress)
        .map_err(|message| ActionError::failed(STEP_SERVICE, message))?;

    // Judged again, now that the service has been stopped: the folder is
    // checked right before what is in it is removed, not only at the start.
    let folder = match folder {
        Ok(true) => secure_dir::check_dir(program_dir, &env.trust).map(|()| true),
        other => other,
    };
    let mut left = Vec::new();
    match &folder {
        Ok(true) => left = remove_programs(env, program_dir, lock, &mut progress),
        Ok(false) => {
            progress.say(format!("There is no program folder at {}.", program_dir.display()));
        }
        Err(error) => progress.say(format!(
            "The program folder {} is not trusted (it {error}), so nothing in it was deleted. \
             An administrator has to remove that folder.",
            program_dir.display()
        )),
    }
    if !left.is_empty() {
        for line in leftover_lines(program_dir, &left) {
            progress.say(line);
        }
    }

    let service = if still_listed {
        "The GPUTuner service is stopped and marked for deletion"
    } else {
        "The GPUTuner service is removed"
    };
    let programs = if left.is_empty() && folder.is_ok() {
        "the installed programs are gone"
    } else {
        "part of the program folder is still there (see above)"
    };
    progress.say(format!("{service}; {programs}."));
    progress.say(format!(
        "The data folder {} was kept: the baseline in it is the record of this machine before \
         anything was changed.",
        checked.data_dir.display()
    ));
    Ok(progress.into_report())
}

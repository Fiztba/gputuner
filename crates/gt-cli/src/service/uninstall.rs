//! `gputuner service uninstall`: stops the service, removes this app's
//! power-ceiling override values (the offline removal without `all`, once
//! the service is stopped and before it is deleted), the registration, the
//! Safe Mode registration, the installed programs (with the remove program
//! and the window's libraries), the Start menu's shortcut (when it is a
//! plain file), the entry under "Installed apps" and the staging folder
//! that `stage` fills (when it is trusted and holds nothing else). Keeps
//! the data folder: the baseline in it is the record of the machine before
//! anything was changed. Safe to repeat, also when the registration is
//! already gone.
//!
//! With `--at-restart` (what the remove program runs), a file of the
//! program folder that cannot be deleted because a program runs from it or
//! holds it is renamed aside to `<name>.old.<unix ms>` and registered with
//! Windows for deletion at the next restart, and after the files the
//! folder itself when it could not be removed. Each registration is said,
//! and the last lines say plainly what goes at the next restart.
//!
//! With `--reload-driver` (what the remove program runs when `--will-reload`
//! said so), the running service is first asked to remove those values and
//! to reload the graphics driver, so that no restart of Windows is needed
//! to be back at the factory values (`reload_driver`).
//!
//! Next to that removal, an open entry of the CPU cap's journal is settled
//! (`cpu_cap_left`): a cap the service left in the power plan is put back
//! where the plan still holds what this app wrote.
//!
//! When the removal of the override values does not finish, or the cap
//! could not be settled, while the service is registered, uninstall stops
//! before the service is deleted and puts it back as install does, so that
//! it makes the deletion that is owed and puts back what it can at its next
//! start. When the cap could not be settled and no service is left to put
//! back, uninstall fails before any program is removed.

use std::path::{Path, PathBuf};

use gt_platform::secure_dir;
use gt_platform::{dirs, SERVICE_NAME};
use gt_svcctl::SvcError;

use super::env::{CapFailure, CapPutBack, Env};
use super::programs::{self, installed_names};
use super::{
    checks, cpu_cap_left, folders, installed_apps, reload_driver, safe_mode, shortcut, staging,
    stop, verify, winfile, ActionError, Progress, Report,
};
use crate::ceiling::offline::Removal;

/// The names of the stages in messages.
const STEP_SERVICE: &str = "Removing the service";
const STEP_LOCK: &str = "Taking the lock in the program folder";

/// What the removal of the service came to.
struct Removed {
    /// Whether Windows still lists the service (it is then only marked for
    /// deletion).
    still_listed: bool,
    /// What the removal of this app's override values did. (A CPU cap that
    /// was not settled never gets this far: uninstall stops before.)
    overrides: Removal,
}

/// A failure of the removal of the service, with nothing to say about the
/// aftermath.
fn service_failure(message: String) -> ActionError {
    ActionError::failed(STEP_SERVICE, message)
}

/// The failure when this app's override values were not all removed
/// (`overrides_left`), or a CPU cap of this app's may still be in the power
/// plan (`cap_left`), while the service is registered: it is put back, so
/// that it makes the deletion that is owed and puts back what it can at its
/// next start.
fn left_for_the_service(
    env: &Env<'_>,
    data_dir: &Path,
    overrides_left: bool,
    cap_left: Option<&CapFailure>,
) -> ActionError {
    let (step, message) = match (overrides_left, cap_left) {
        (true, cap) => {
            let mut message = "GPUTuner's override values were not all removed (the report is \
                               above), so the service was not removed: while it is installed it \
                               makes a deletion that is owed at its next start."
                .to_owned();
            if let Some(failure) = cap {
                message.push(' ');
                message.push_str(&cpu_cap_left::cause(failure, data_dir));
            }
            message.push_str(
                " Once the cause is put right, run 'gputuner service uninstall' again; 'gputuner \
                 override remove --offline' shows what is in the keys.",
            );
            if let Some(failure) = cap {
                message.push('\n');
                message.push_str(&cpu_cap_left::way_out(failure));
            }
            (safe_mode::STEP_REMOVAL, message)
        }
        (false, Some(failure)) => {
            (cpu_cap_left::STEP, cpu_cap_left::message(failure, data_dir, cpu_cap_left::Service::PutBack))
        }
        (false, None) => unreachable!("left_for_the_service is called only when something was left"),
    };
    let aftermath = verify::put_back(env, data_dir, true, None);
    ActionError::Failed { step, message, aftermath }
}

/// The failure when a CPU cap of this app's may still be in the power plan
/// and no service is left to put back (`service`): uninstall stops before
/// any program is removed, so that the command is still there to run again.
fn cap_left_without_service(data_dir: &Path, failure: &CapFailure, service: cpu_cap_left::Service) -> ActionError {
    ActionError::failed(cpu_cap_left::STEP, cpu_cap_left::message(failure, data_dir, service))
}

/// The removal of this app's override values and the settling of the CPU
/// cap's journal, in that order, once the service is stopped (or there is
/// none to stop).
fn take_back_what_stays(env: &Env<'_>, data_dir: &Path, progress: &mut Progress<'_>) -> (Removal, CapPutBack) {
    let overrides = safe_mode::remove_overrides(env, data_dir, progress);
    let cap = cpu_cap_left::put_back(env, data_dir, progress);
    (overrides, cap)
}

/// Stops the service, removes this app's override values from the data
/// folder `data_dir` and deletes the registration. With `reload_driver`
/// (`--reload-driver`) the running service is first asked to take the
/// values out of the graphics driver ([`reload_driver::before_stop`]): after
/// the registration has been read and judged this app's, before anything
/// is disabled or stopped.
fn remove_registration(
    env: &Env<'_>,
    data_dir: &Path,
    reload_driver: bool,
    progress: &mut Progress<'_>,
) -> Result<Removed, ActionError> {
    let marked = "Windows has only marked it for deletion: another program still has the service \
                  open. Closing that program (the Services console, Task Manager, a monitoring \
                  tool) or restarting Windows completes the removal.";
    // The same check as install's first step: can the service be changed?
    let already_marked = match env.control.probe_changeable() {
        Ok(()) => false,
        Err(SvcError::MarkedForDeletion) => true,
        Err(error) => {
            return Err(service_failure(format!(
                "The service control manager will not let this process change the service \
                 {SERVICE_NAME}: {error} Nothing was changed."
            )))
        }
    };
    let existing = env.control.query().map_err(|e| {
        service_failure(format!("The registration of {SERVICE_NAME} could not be read: {e}"))
    })?;
    let Some((registration, _)) = &existing else {
        // No service is registered, but something may still serve the pipe
        // (one that is only marked for deletion): it is asked all the same,
        // and where nothing answers, that is the warning.
        if reload_driver {
            reload_driver::before_stop(env, progress);
        }
        progress.say(format!("The service {SERVICE_NAME} is not registered."));
        let (overrides, cap) = take_back_what_stays(env, data_dir, progress);
        if let Some(failure) = &cap.failure {
            return Err(cap_left_without_service(data_dir, failure, cpu_cap_left::Service::NotRegistered));
        }
        return Ok(Removed { still_listed: false, overrides });
    };
    // The same refusal as install's: such a service is not this app's.
    if !registration.own_process {
        return Err(service_failure(format!(
            "{} and is not removed. If it is not wanted, an administrator has to remove it \
             (sc.exe delete {SERVICE_NAME}). Nothing was changed.",
            checks::not_this_apps_service(registration)
        )));
    }
    // While the service still runs: only it reloads the graphics driver.
    if reload_driver {
        reload_driver::before_stop(env, progress);
    }
    if already_marked {
        // Its settings can no longer be changed; it can still be stopped.
        let stopped = stop::stop_and_wait(env).map_err(service_failure)?;
        let was = if stopped.was_active { "It was stopped. " } else { "" };
        progress.say(format!("The service {SERVICE_NAME} was removed earlier. {was}{marked}"));
        let (overrides, cap) = take_back_what_stays(env, data_dir, progress);
        if let Some(failure) = &cap.failure {
            return Err(cap_left_without_service(data_dir, failure, cpu_cap_left::Service::Marked));
        }
        return Ok(Removed { still_listed: true, overrides });
    }
    // Disabled first: a restart Windows has already queued cannot be
    // cancelled in any other way.
    const AGAIN: &str = "run uninstall again, or 'gputuner service install' to put it back.";
    stop::disable(env).map_err(|reason| {
        service_failure(format!(
            "{reason} The service is still registered and may be left disabled; {AGAIN}"
        ))
    })?;
    let stopped = stop::stop_and_wait(env).map_err(|reason| {
        service_failure(format!("{reason} The service is left disabled and registered; {AGAIN}"))
    })?;
    // The service is stopped, so nothing else touches the journals now; it
    // is still registered, so it can be put back if this does not finish.
    let (overrides, cap) = take_back_what_stays(env, data_dir, progress);
    if !overrides.complete || !cap.complete() {
        return Err(left_for_the_service(env, data_dir, !overrides.complete, cap.failure.as_ref()));
    }
    env.control.delete().map_err(|e| {
        service_failure(format!(
            "The registration of {SERVICE_NAME} could not be deleted: {e} The service is \
             stopped and disabled."
        ))
    })?;
    // Every handle of this program on the service is closed by now. Look
    // again: is it really gone?
    let still_listed = env
        .control
        .query()
        .map_err(|e| {
            service_failure(format!(
                "After deleting {SERVICE_NAME} its registration could not be read: {e}"
            ))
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
    Ok(Removed { still_listed, overrides })
}

/// What became of the program folder.
#[derive(Debug, Default)]
struct ProgramsLeft {
    /// The full paths of what is left in place and not registered for
    /// deletion: files, and last the folder itself when it is still there
    /// and was not registered.
    left: Vec<PathBuf>,
    /// The full paths registered with Windows for deletion at the next
    /// restart, in the order they were registered: files renamed aside,
    /// then the folder.
    at_restart: Vec<PathBuf>,
}

impl ProgramsLeft {
    /// Whether the program folder itself was registered for deletion at the
    /// next restart.
    fn folder_registered(&self, program_dir: &Path) -> bool {
        self.at_restart.iter().any(|path| path == program_dir)
    }
}

/// With `--at-restart`: renames the file `name` of the program folder, which
/// could not be deleted, aside to `<name>.old.<unix ms>` (a `<program>.new`
/// to `<program>.old.<unix ms>`) and registers that
/// name with Windows for deletion at the next restart, saying each. Only a
/// name that was renamed aside is registered, and such a name is never used
/// again. Returns the path registered, or the path that is left when the
/// rename or the registration failed (said too).
fn set_aside_for_restart(
    env: &Env<'_>,
    program_dir: &Path,
    name: &str,
    progress: &mut Progress<'_>,
) -> Result<PathBuf, PathBuf> {
    // A `<program>.new` becomes `<program>.old.<unix ms>`, a name the
    // program folder knows, so that an install before the restart is not
    // refused for it.
    let base = match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".new") => &name[..at],
        _ => name,
    };
    let renamed =
        programs::rename_aside_as(env, program_dir, name, base, "removed or renamed", "uninstall");
    let aside = match renamed {
        Ok(aside) => program_dir.join(aside),
        Err(message) => {
            progress.warn(format!("{name} could not be deleted or renamed aside: {message}"));
            return Err(program_dir.join(name));
        }
    };
    let shown = aside.display();
    match env.at_restart.delete_at_restart(&aside) {
        Ok(()) => {
            progress.say(format!(
                "{name} is in use and could not be deleted: renamed it aside as {shown} and \
                 registered that with Windows for deletion at the next restart."
            ));
            Ok(aside)
        }
        Err(reason) => {
            progress.warn(format!(
                "{name} is in use and was renamed aside as {shown}, but that could not be \
                 registered with Windows for deletion at the next restart ({reason}). A later \
                 install or uninstall removes it."
            ));
            Err(aside)
        }
    }
}

/// Removes the programs (the service program, the command line program,
/// the remove program and the window with its libraries, where they are
/// installed) and install's leftovers from the program folder, by name, and
/// then the folder if it is empty. `lock` is the lock file held in that
/// folder; it is released (and so deleted) before the folder is removed.
///
/// With `at_restart`, a file that cannot be deleted (this program itself, or
/// one a running program holds) is renamed aside and registered with
/// Windows for deletion at the next restart, and so is a leftover
/// `<name>.new` that is still in use; a leftover `<name>.old.<number>` (a
/// name that was renamed aside already) is registered as it is; after the files, the folder itself is registered when it could
/// not be removed. A file that cannot be renamed is left, as without the
/// option.
fn remove_programs(
    env: &Env<'_>,
    program_dir: &Path,
    lock: Option<std::fs::File>,
    at_restart: bool,
    progress: &mut Progress<'_>,
) -> ProgramsLeft {
    let (mut removed, kept) = folders::remove_leftovers(program_dir);
    let mut result = ProgramsLeft::default();
    for name in kept {
        let path = program_dir.join(&name);
        // A leftover renamed aside earlier is such a name already; one
        // `.new` is not, and the next install writes that name again, so it
        // is renamed aside first, as a program is.
        let lower = name.to_ascii_lowercase();
        if at_restart && lower.ends_with(".new") {
            match set_aside_for_restart(env, program_dir, &name, progress) {
                Ok(registered) => result.at_restart.push(registered),
                Err(left) => result.left.push(left),
            }
            continue;
        }
        let aside = lower.contains(".old.");
        if at_restart && aside {
            match env.at_restart.delete_at_restart(&path) {
                Ok(()) => {
                    progress.say(format!(
                        "{} is still in use: registered it with Windows for deletion at the next \
                         restart.",
                        path.display()
                    ));
                    result.at_restart.push(path);
                }
                Err(reason) => {
                    progress.warn(format!(
                        "{} is still in use and could not be registered with Windows for \
                         deletion at the next restart ({reason}).",
                        path.display()
                    ));
                    result.left.push(path);
                }
            }
        } else {
            result.left.push(path);
        }
    }
    let own_exe = env.own_exe.as_ref().ok();
    for name in installed_names() {
        let path = program_dir.join(name);
        // This program cannot delete the file it is running from.
        let is_self = own_exe.is_some_and(|exe| dirs::same_file(exe, &path).unwrap_or(false));
        let deleted = if is_self { None } else { Some(std::fs::remove_file(&path)) };
        match deleted {
            Some(Ok(())) => {
                removed.push(name.to_owned());
                continue;
            }
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Some(Err(_)) | None => {}
        }
        if !at_restart {
            result.left.push(path);
            continue;
        }
        match set_aside_for_restart(env, program_dir, name, progress) {
            Ok(registered) => result.at_restart.push(registered),
            Err(left) => result.left.push(left),
        }
    }
    // Closing the lock deletes it; only then can the folder be empty.
    drop(lock);
    let folder_removed = result.left.is_empty()
        && result.at_restart.is_empty()
        && std::fs::remove_dir(program_dir).is_ok();
    let removed_text = if removed.is_empty() { "nothing".to_owned() } else { removed.join(", ") };
    if folder_removed {
        progress.say(format!(
            "Removed from the program folder: {removed_text}; then the folder {} itself.",
            program_dir.display()
        ));
        return result;
    }
    progress.say(format!(
        "Removed from the program folder {}: {removed_text}.",
        program_dir.display()
    ));
    // Not empty, or in use as some terminal's current folder.
    if !at_restart {
        if result.left.is_empty() {
            result.left.push(program_dir.to_path_buf());
        }
        return result;
    }
    // Last, after the files: Windows carries the registrations out in the
    // order they were made, and removes a folder only when it is empty then.
    match env.at_restart.delete_at_restart(program_dir) {
        Ok(()) => {
            progress.say(format!(
                "Registered the program folder {} with Windows for deletion at the next restart; \
                 Windows removes it then if it is empty.",
                program_dir.display()
            ));
            result.at_restart.push(program_dir.to_path_buf());
        }
        Err(reason) => {
            progress.warn(format!(
                "The program folder {} could not be registered with Windows for deletion at the \
                 next restart ({reason}).",
                program_dir.display()
            ));
            result.left.push(program_dir.to_path_buf());
        }
    }
    result
}

/// The lines that say what goes at the next restart of Windows: the files
/// and, last, the folder, as they were registered. Empty when nothing was
/// registered. Pure.
fn at_restart_lines(program_dir: &Path, programs: &ProgramsLeft) -> Vec<String> {
    if programs.at_restart.is_empty() {
        return Vec::new();
    }
    let files: Vec<&PathBuf> =
        programs.at_restart.iter().filter(|path| path.as_path() != program_dir).collect();
    let mut lines = Vec::new();
    if !files.is_empty() {
        lines.push(
            "These files are in use and go at the next restart of Windows, as registered above:"
                .to_owned(),
        );
        lines.extend(files.iter().map(|path| format!("  {}", path.display())));
    }
    if programs.folder_registered(program_dir) {
        lines.push(format!(
            "The program folder {} goes at the next restart of Windows too, after them (Windows \
             removes it only if it is empty then).",
            program_dir.display()
        ));
    }
    lines
}

/// What to say about files that could not be removed: the paths, and the
/// commands that finish the job from an administrator terminal. The
/// command that removes the folder is left out when the folder is
/// registered for deletion at the next restart (`folder_registered`).
fn leftover_lines(program_dir: &Path, left: &[PathBuf], folder_registered: bool) -> Vec<String> {
    let heading = "Left in place, because a running program uses it (this program cannot delete \
                   the file it runs from), another program has it open, or install did not put \
                   it there:";
    let mut lines = vec![heading.to_owned()];
    lines.extend(left.iter().map(|path| format!("  {}", path.display())));
    // What another program holds open is said for what it is: looked at
    // now, by opening each entry itself for deleting, sharing everything.
    for path in left {
        if winfile::try_open_for_delete(path) == Err(winfile::ERROR_SHARING_VIOLATION) {
            lines.push(format!("  {}", winfile::held_open(path, "removed")));
        }
    }
    lines.push(
        "To finish, close the programs that use these files, change to another folder, and \
         run from an administrator terminal:"
            .to_owned(),
    );
    for path in left.iter().filter(|path| path.as_path() != program_dir) {
        lines.push(format!("  del \"{}\"", path.display()));
    }
    if !folder_registered {
        lines.push(format!("  rmdir \"{}\"", program_dir.display()));
    }
    lines
}

/// Uninstalls the service without `--at-restart`: the tests' short form of
/// [`uninstall_with`].
#[cfg(test)]
pub fn uninstall(env: &Env<'_>) -> Result<Report, ActionError> {
    uninstall_with(env, false)
}

/// Uninstalls the service without `--reload-driver`: the tests' form of
/// [`uninstall_reloading`].
#[cfg(test)]
pub fn uninstall_with(env: &Env<'_>, at_restart: bool) -> Result<Report, ActionError> {
    uninstall_reloading(env, at_restart, false)
}

/// Uninstalls the service. Needs administrator rights; without them
/// nothing is touched. With `at_restart` (`--at-restart`), what cannot be
/// deleted from the program folder is renamed aside and registered with
/// Windows for deletion at the next restart, and the folder is registered
/// as it is (Windows removes it then if it is empty); without it, nothing
/// is registered. With `reload_driver` (`--reload-driver`), before the
/// service is stopped, it is asked to remove this app's values and to
/// reload the graphics driver where the driver holds them; what does not go
/// as meant is a warning, and the rest is as without it.
pub fn uninstall_reloading(
    env: &Env<'_>,
    at_restart: bool,
    reload_driver: bool,
) -> Result<Report, ActionError> {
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

    let removed = remove_registration(env, &checked.data_dir, reload_driver, &mut progress)?;
    let still_listed = removed.still_listed;
    let safe_mode_gone = safe_mode::unregister(env, &mut progress);

    // Judged again, now that the service has been stopped: the folder is
    // checked right before what is in it is removed, not only at the start.
    let folder = match folder {
        Ok(true) => secure_dir::check_dir(program_dir, &env.trust).map(|()| true),
        other => other,
    };
    let mut programs = ProgramsLeft::default();
    match &folder {
        Ok(true) => programs = remove_programs(env, program_dir, lock, at_restart, &mut progress),
        Ok(false) => {
            progress.say(format!("There is no program folder at {}.", program_dir.display()));
        }
        Err(error) => progress.warn(format!(
            "The program folder {} is not trusted (it {error}), so nothing in it was deleted. \
             An administrator has to remove that folder.",
            program_dir.display()
        )),
    }
    let left = &programs.left;
    // What is left in place and not registered is a warning (uninstall goes
    // on and ends with exit code 0), one text with the commands that finish
    // the job, so that a page showing the warnings alone still holds them.
    if !left.is_empty() {
        let folder_registered = programs.folder_registered(program_dir);
        progress.warn(leftover_lines(program_dir, left, folder_registered).join("\n"));
    }
    // The Start menu's shortcut goes when it is a plain file; anything else
    // is left and said.
    let shortcut_left = shortcut::remove(env, &mut progress);
    // The entry under "Installed apps" goes with it; one that is not there
    // is not mentioned.
    let entry_left = installed_apps::remove(env, &mut progress);
    installed_apps::remove_overlay_start(env, &mut progress);
    // The staging folder goes too, when it is trusted and holds nothing but
    // what stage puts there; otherwise it is left and said.
    let staging_left = staging::remove(env, program_dir, &mut progress);

    let service = if still_listed {
        "The GPUTuner service is stopped and marked for deletion"
    } else {
        "The GPUTuner service is removed"
    };
    let what_is_left = if !left.is_empty() || folder.is_err() {
        "part of the program folder is still there (see above)"
    } else if programs.at_restart.iter().all(|path| path.as_path() == program_dir) {
        // Nothing registered, or only the folder (every file was deleted).
        "the installed programs are gone"
    } else {
        "the installed programs are gone, apart from those that go at the next restart of Windows"
    };
    progress.say(format!("{service}; {what_is_left}."));
    for line in at_restart_lines(program_dir, &programs) {
        progress.say(line);
    }
    if shortcut_left {
        progress.say("Something is still there under the Start menu shortcut's name (see above).");
    }
    if entry_left {
        progress.say("The entry under Installed apps is still there (see above).");
    }
    if staging_left {
        progress.say("The staging folder is still there (see above).");
    }
    if !safe_mode_gone {
        progress.say("The Safe Mode registration is still there (see above).");
    }
    let overrides = &removed.overrides;
    if !overrides.complete {
        // No "see above": on the remove program's page this warning stands
        // without the report's lines.
        progress.warn(
            "GPUTuner's override values were not all removed: from an administrator \
             terminal, 'gputuner override remove --offline' shows what is left and 'gputuner \
             override remove --offline --yes' removes it.",
        );
    }
    progress.say(format!(
        "The data folder {} was kept: the baseline in it is the record of this machine before \
         anything was changed.",
        checked.data_dir.display()
    ));
    // Last, so that it is not missed.
    if overrides.restart_needed {
        progress.say(
            "Restart Windows: the graphics driver may still hold the override values it loaded \
             until it loads again.",
        );
    }
    Ok(progress.into_report())
}

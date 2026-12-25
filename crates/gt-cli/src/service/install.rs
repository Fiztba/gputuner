//! `gputuner service install`: the ten steps of the contract, in order.
//! Also the upgrade and the way to put a broken install right: it is safe
//! to repeat. Step 9, the Start menu's shortcut (`shortcut.rs`), and step
//! 10, the entry under "Installed apps" (`installed_apps.rs`), come after
//! the service runs and cannot fail the install: what they could not do
//! they say.
//!
//! A failed step stops the install and says what was and was not done.
//! One exception to the order: step 3 sets a data folder that fails the
//! trust check aside and makes a new one, but with a service registered
//! the service's files are carried over from it only after step 4 has
//! stopped that service. A running service writes the same files: what
//! it could not save while the folder was untrusted it writes into the
//! new one (at its next look, and at its stop), and that is newer than
//! the copy that was set aside. Carried over before the stop, a file
//! could replace what the service had just written, or be replaced by
//! it half a second later. So the folder is new before the stop, the
//! service flushes into it as it stops, and what it wrote is kept.
//! Steps 1 to 3 leave the service as it was. When a later step fails,
//! install puts back what it can and reports what is now true. Between the
//! registration (step 6) and the start (step 7) the service is registered
//! for Safe Mode (step 6b, `safe_mode.rs`); a later failure removes a Safe
//! Mode registration this install made.

use std::path::Path;

use gt_platform::{SERVICE_EXE_NAME, SERVICE_NAME, WINDOW_EXE_NAME};
use gt_svcctl::{Registration, StartType, Status};

use super::checks::{self, Checked, Source};
use super::env::{Env, HelloInfo};
use super::{
    folders, installed_apps, programs, safe_mode, shortcut, staging, stop, texts, verify,
    InstallError, Progress, Report,
};

/// The steps after the checks, in order, as messages name them.
const LATER_STEPS: [&str; 8] = [
    folders::STEP_PROGRAM,
    folders::STEP_DATA,
    stop::STEP,
    programs::STEP,
    verify::STEP_REGISTER,
    safe_mode::STEP,
    verify::STEP_START,
    verify::STEP_FAILURE_ACTIONS,
];

/// What the steps after step 3 produce.
struct Done {
    created: bool,
    verified: verify::Verified,
}

/// A step's name with what went wrong in it.
type StepFailure = (&'static str, String);

/// One line naming the steps install did not get to because `failed` did
/// not finish, ending with steps 9 and 10, the Start menu's shortcut and
/// the entry under "Installed apps", which come only after a successful
/// install; `None` for a step that is not one of [`LATER_STEPS`] (the
/// checks say it themselves). Pure.
fn not_reached(failed: &str) -> Option<String> {
    let last =
        format!("writing the Start menu shortcut (step 9) and {}", installed_apps::STEP_TEXT);
    // The second half of step 3 stands where step 4 stands.
    let failed = if failed == folders::STEP_DATA_LATE { stop::STEP } else { failed };
    let position = LATER_STEPS.iter().position(|step| *step == failed)?;
    let later: Vec<String> =
        LATER_STEPS[position + 1..].iter().map(|step| step.replacen("Step", "step", 1)).collect();
    Some(if later.is_empty() {
        format!("Install stopped before {last}.")
    } else {
        format!("Install stopped before: {}, and so before {last}.", later.join(", "))
    })
}

/// The service's version as it said it, for a message.
fn version_text(hello: &HelloInfo) -> String {
    match &hello.service_version {
        Some(version) => format!("version {version}"),
        None => "version not reported".to_owned(),
    }
}

/// Steps 4 to 8, with 6b, and after step 4 the second half of step 3 for
/// the folders in `carry_from` (data folders set aside while a service is
/// registered). The first failure is returned with the name of its step.
/// `made_safe_mode` is set once step 6b has made a Safe Mode registration
/// that was not there before, which a later failure undoes. `replaces` is
/// set to the process of the service step 4 stopped: whichever program is
/// started after it is told, so that what was applied is applied again.
#[allow(clippy::too_many_arguments)]
fn later_steps(
    env: &Env<'_>,
    checked: &Checked,
    source: &Source,
    existing: Option<&(Registration, Status)>,
    carry_from: &[std::path::PathBuf],
    made_safe_mode: &mut bool,
    replaces: &mut Option<u32>,
    progress: &mut Progress<'_>,
) -> Result<Done, StepFailure> {
    let program_dir = checked.program_dir.as_path();

    // Step 4: stop the old service; then the pipe name must be free.
    let step = |message: String| (stop::STEP, message);
    if existing.is_some() {
        stop::disable(env).map_err(step)?;
    }
    let stopped = stop::stop_and_wait(env).map_err(step)?;
    *replaces = stopped.process_id;
    let what_was_done = match (existing, stopped.process_id) {
        (None, _) => "No service is registered yet".to_owned(),
        (Some(_), Some(pid)) => format!("Stopped the old service (process id {pid})"),
        (Some(_), None) if stopped.was_active => "The old service has stopped".to_owned(),
        (Some(_), None) => "The old service was not running".to_owned(),
    };
    // A failure here still says what the stop did.
    stop::pipe_must_be_free(env, &stopped)
        .map_err(|message| step(format!("{what_was_done}. {message}")))?;
    progress.say(match existing {
        None => format!("{what_was_done}, and nothing serves the pipe {}.", gt_platform::PIPE_NAME),
        Some(_) => format!("{what_was_done}; the pipe name is free."),
    });

    // Step 3, second half: nothing of the old service writes the folder now.
    folders::carry_into_data_folder(env, carry_from, &checked.data_dir, progress)
        .map_err(|message| (folders::STEP_DATA_LATE, message))?;

    // Step 5: the programs.
    let step = |message: String| (programs::STEP, message);
    match source {
        Source::ProgramFolder { .. } => progress.say(format!(
            "Install runs from the program folder {}, so nothing is copied.",
            program_dir.display()
        )),
        Source::Folder { dir, build } => {
            programs::copy_programs(env, dir, program_dir, *build, progress).map_err(step)?;
        }
    }
    programs::check_installed_service(env, program_dir).map_err(step)?;
    texts::write(env, program_dir, progress);
    // Whether or not anything was copied: an earlier build's lists let
    // Users read the service program, and so hold it open.
    programs::narrow_installed(env, program_dir, progress).map_err(|message| {
        let copied = match source {
            Source::ProgramFolder { .. } => "",
            Source::Folder { .. } => "The new programs are in place. ",
        };
        step(format!("{copied}{message}"))
    })?;

    // Step 6: the registration.
    let created = verify::register(env, program_dir).map_err(|m| (verify::STEP_REGISTER, m))?;
    let was_disabled = existing.is_some_and(|(r, _)| r.start_type == StartType::Disabled);
    let mut line = if created {
        format!("Registered the service {SERVICE_NAME}")
    } else {
        format!("Rewrote the registration of {SERVICE_NAME}")
    };
    line.push_str(&format!(
        ": \"{}\", as LocalSystem, automatic start.",
        program_dir.join(SERVICE_EXE_NAME).display()
    ));
    if was_disabled {
        line.push_str(" The service was disabled before; it now starts with Windows.");
    }
    progress.say(line);

    // Step 6b: the registration for Safe Mode, when it is missing.
    *made_safe_mode = safe_mode::register(env, progress).map_err(|m| (safe_mode::STEP, m))?;

    // Step 7: start, and check that this service is the one answering.
    let verified = verify::start_and_verify(env, *replaces).map_err(|m| (verify::STEP_START, m))?;
    let hello = &verified.hello;
    let protocol = hello.protocol_version.map_or_else(String::new, |v| format!(", protocol {v}"));
    let build = hello.build.as_deref().map_or_else(String::new, |b| format!(", build {b}"));
    progress.say(format!(
        "Started the service: process id {}, {}{protocol}{build}. It owns the pipe and answers.",
        verified.process_id,
        version_text(hello)
    ));
    if verified.gpus.is_empty() {
        progress.say("Hardware discovery finished: no GPU found.");
    } else {
        progress.say(format!("Hardware discovery finished: {}.", verified.gpus.join("; ")));
    }

    // Step 8: the failure actions, last.
    verify::set_failure_actions(env).map_err(|m| (verify::STEP_FAILURE_ACTIONS, m))?;
    progress.say(
        "Set the failure actions: restart after 5 s, then after 30 s, then every 5 minutes; \
         the count starts again after a day without a failure.",
    );
    Ok(Done { created, verified })
}

/// The line of the summary that says where the window is, when one is in
/// the program folder: `None` when there is none. A build without a window
/// leaves one of an earlier install in place, and that is said again here.
/// Only reads.
fn window_line(program_dir: &Path, source: &Source) -> Option<String> {
    let path = program_dir.join(WINDOW_EXE_NAME);
    if !programs::is_there(&path) {
        return None;
    }
    Some(match source {
        Source::Folder { build: programs::Build::NoWindow, .. } => format!(
            "Window: {} (from an earlier install; it may not match the service)",
            path.display()
        ),
        _ => format!("Window: {}", path.display()),
    })
}

/// The last lines of a successful install: what is now true, and where the
/// folders are, with the window after the programs when one is installed.
fn summary(
    done: &Done,
    program_dir: &Path,
    window: Option<String>,
    data_dir: &Path,
) -> Vec<String> {
    let verb =
        if done.created { "installed" } else { "installed (the registration was rewritten)" };
    let mut lines = vec![
        format!(
            "The GPUTuner service is {verb} and running ({}, process id {}). It starts with \
             Windows.",
            version_text(&done.verified.hello),
            done.verified.process_id
        ),
        format!("Programs: {}", program_dir.display()),
    ];
    lines.extend(window);
    lines.push(format!("Data: {}", data_dir.display()));
    lines
}

/// A failure of step 2 or 3, which come before the service is touched.
fn early_failure(step: &'static str, message: String) -> InstallError {
    let mut aftermath: Vec<String> = not_reached(step).into_iter().collect();
    aftermath.push(
        "The service, its registration and the installed programs are as they were.".to_owned(),
    );
    InstallError::Failed { step, message, aftermath }
}

/// Installs the service: steps 1 to 10 of the contract. Needs administrator
/// rights; without them nothing is touched.
pub fn install(env: &Env<'_>) -> Result<Report, InstallError> {
    // Step 1: checks. Nothing is changed yet.
    let token = checks::require_rights(env, "install")?;
    let checked = checks::folders(env)?;
    let source = checks::source(env, token, &checked.program_dir)?;
    // Install from the staging folder holds stage's own lock from here to
    // its end, so that a stage at the same moment cannot replace one of
    // the build's files between install's reading of them. Taken before
    // anything is changed: a lock that is held stops install here.
    let _staging_lock = match &source {
        Source::Folder { dir, .. } if checks::is_staging_dir(dir, &checked.program_dir) => Some(
            folders::take_named_lock(env, dir, staging::STAGE_LOCK_NAME, staging::STAGING_KIND)
                .map_err(|held| {
                    InstallError::failed(checks::STEP, format!("{held} Nothing was changed."))
                })?,
        ),
        _ => None,
    };
    let existing = checks::registration(env)?;
    checks::pipe_name(env, existing.as_ref())?;
    let mut progress = Progress::new(env.hooks);
    progress.say(match &existing {
        Some((_, status)) => format!(
            "Checks passed. The service {SERVICE_NAME} is registered and {status}; this is an \
             upgrade."
        ),
        None => format!("Checks passed. The service {SERVICE_NAME} is not registered yet."),
    });
    // The window that stays in place cannot start, and install does not put
    // it right: a warning.
    if let Source::ProgramFolder { problem: Some(problem) } = &source {
        progress.warn(format!(
            "{problem} Install goes on, so that the service can be put right; to put the window \
             right, install a whole build from the folder it was unpacked to."
        ));
    }

    // Step 2: the program folder. The lock is held until install ends. When
    // programs are to be copied, one that another program keeps from being
    // replaced (or a library from being taken away) stops install here,
    // before the service is stopped.
    let replacing = match &source {
        Source::Folder { build, .. } => build.touched(),
        Source::ProgramFolder { .. } => Vec::new(),
    };
    let _lock = folders::prepare_program_folder(env, &checked.program_dir, &replacing, &mut progress)
        .map_err(|message| early_failure(folders::STEP_PROGRAM, message))?;

    // Step 3: the data folder. With a service registered, the files of a
    // folder that was set aside are carried over after step 4 (the module
    // says why); without one, now.
    let mut set_aside = folders::prepare_data_folder(env, &checked.data_dir, &mut progress)
        .map_err(|message| early_failure(folders::STEP_DATA, message))?;
    if existing.is_none() {
        folders::carry_into_data_folder(env, &set_aside, &checked.data_dir, &mut progress)
            .map_err(|message| early_failure(folders::STEP_DATA, message))?;
        set_aside.clear();
    } else if !set_aside.is_empty() {
        progress.say(
            "The service's files are carried over from what was set aside once the old \
             service has stopped: until then it may still write them."
                .to_owned(),
        );
    }

    let (mut made_safe_mode, mut replaces) = (false, None);
    let done = later_steps(
        env,
        &checked,
        &source,
        existing.as_ref(),
        &set_aside,
        &mut made_safe_mode,
        &mut replaces,
        &mut progress,
    );
    match done {
        Ok(done) => {
            // Step 9: the Start menu's shortcut, when a window is installed.
            // What it cannot do is said, and the install stands.
            shortcut::write(env, &checked.program_dir, &mut progress);
            // Step 10: the entry under "Installed apps". The same: what it
            // cannot do is said.
            installed_apps::write(env, &checked.program_dir, &mut progress);
            let window = window_line(&checked.program_dir, &source);
            for line in summary(&done, &checked.program_dir, window, &checked.data_dir) {
                progress.say(line);
            }
            Ok(progress.into_report())
        }
        Err((step, message)) => {
            let mut aftermath: Vec<String> = not_reached(step).into_iter().collect();
            if made_safe_mode {
                aftermath.push(safe_mode::undo(env));
            }
            let existed = existing.is_some();
            aftermath.extend(verify::put_back(env, &checked.data_dir, existed, replaces));
            Err(InstallError::Failed { step, message, aftermath })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_step_names_the_steps_that_were_not_reached() {
        assert_eq!(
            not_reached(folders::STEP_DATA).unwrap(),
            "Install stopped before: step 4 (stop the old service), step 5 (programs), step 6 \
             (registration), step 6b (Safe Mode registration), step 7 (start and verify), step 8 \
             (failure actions), and so before writing the Start menu shortcut (step 9) and \
             writing the entry under Installed apps (step 10)."
        );
        assert_eq!(
            not_reached(verify::STEP_REGISTER).unwrap(),
            "Install stopped before: step 6b (Safe Mode registration), step 7 (start and verify), \
             step 8 (failure actions), and so before writing the Start menu shortcut (step 9) and \
             writing the entry under Installed apps (step 10)."
        );
        assert_eq!(
            not_reached(verify::STEP_START).unwrap(),
            "Install stopped before: step 8 (failure actions), and so before writing the Start \
             menu shortcut (step 9) and writing the entry under Installed apps (step 10)."
        );
        assert_eq!(
            not_reached(verify::STEP_FAILURE_ACTIONS).unwrap(),
            "Install stopped before writing the Start menu shortcut (step 9) and writing the entry \
             under Installed apps (step 10)."
        );
        assert_eq!(
            not_reached(folders::STEP_DATA_LATE).unwrap(),
            "Install stopped before: step 5 (programs), step 6 (registration), step 6b (Safe \
             Mode registration), step 7 (start and verify), step 8 (failure actions), and so \
             before writing the Start menu shortcut (step 9) and writing the entry under \
             Installed apps (step 10)."
        );
        assert_eq!(not_reached(checks::STEP), None, "the checks say it themselves");
    }

    #[test]
    fn a_version_the_service_did_not_report_is_said_to_be_missing() {
        let mut hello = HelloInfo { protocol_version: None, service_version: None, build: None };
        assert_eq!(version_text(&hello), "version not reported");
        hello.service_version = Some("0.1.0".to_owned());
        assert_eq!(version_text(&hello), "version 0.1.0");
    }
}

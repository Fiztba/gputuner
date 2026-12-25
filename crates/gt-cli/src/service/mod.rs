//! `gputuner service <action>`: installing and managing the Windows service.
//!
//! The specification is the "Service install" section of
//! `docs/ARCHITECTURE.md`. In short:
//!
//! - `status` needs no rights and changes nothing.
//! - `stage`, `install`, `uninstall`, `start` and `stop` need administrator
//!   rights. Without them they refuse before changing anything, print the
//!   command to run from an administrator terminal, and exit with code 3.
//!   This program never raises its own rights.
//! - Install takes its programs only from a folder that SYSTEM or
//!   Administrators own and nobody else can write (or from the program
//!   folder itself). `stage` copies them into such a folder, the staging
//!   folder beside the program folder, and prints their SHA-256 values to
//!   be compared before install.
//! - Every wait has a limit, and nothing here ever ends a process.
//!
//! Everything that touches the machine goes through [`env::Env`], so each
//! step is a function that tests can drive with a fake service control,
//! folders under the temp directory and fake hooks. The steps live in their
//! own files: `checks` (step 1), `folders` (steps 2 and 3, with `carry`,
//! what is carried over from a data folder set aside), `stop` (step 4),
//! `programs` (step 5), `verify` (steps 6 to 8 and the putting back),
//! `safe_mode` (the registration for Safe Mode, a step of install between 6
//! and 7, and the removal of this app's override values and of that
//! registration in uninstall), `stage` (with `staging`, the staging
//! folder's path and contents), `install`, `uninstall`, `startstop` and
//! `status` (with `status_text` and `status_json`), and `shortcut` (step 9
//! of install, the Start menu's shortcut, which uninstall removes and
//! `status` reports), and `installed_apps` (step 10 of install, the entry
//! under Windows' "Installed apps", which uninstall deletes and `status`
//! compares), and `reload_driver` (the reload of the graphics driver that
//! `uninstall --reload-driver` asks of the running service, and the read of
//! `uninstall --will-reload`). `text` holds the wording they share. `real` builds the one
//! real `Env` (with the registration of deletions at the next restart that
//! `uninstall --at-restart` makes); `winfile` holds the two file calls that need the Windows
//! API directly, and `shell_link` the real Start menu (its judged programs
//! folder and the shell's interfaces that write a shortcut).
//!
//! The window's libraries (`gt_platform::WINDOW_LIBRARY_NAMES`) follow the
//! window through every action: `programs::Build` says what a build holds.

mod carry;
mod checks;
mod cpu_cap_left;
mod env;
mod folders;
mod install;
mod installed_apps;
mod programs;
mod real;
mod reload_driver;
mod safe_mode;
mod shell_link;
mod shortcut;
mod stage;
mod staging;
mod startstop;
mod status;
mod status_json;
mod status_text;
mod stop;
mod text;
mod texts;
mod uninstall;
mod verify;
mod winfile;

#[cfg(test)]
mod tests;

use std::fmt;

use env::Hooks;

/// What `gputuner service` should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Report the registration, the state, the pipe and the folders.
    Status {
        /// Print one JSON object instead of text.
        json: bool,
    },
    /// Copy the five programs (and the window with its libraries, when the
    /// build holds them) into the staging folder and report their SHA-256
    /// values.
    Stage {
        /// Print one JSON object instead of text.
        json: bool,
        /// The folder that holds the build to stage (`--from`); without
        /// it, the folder this program is in. With it, a program that is
        /// already trusted (the installed one) stages a build it only
        /// reads: nothing from that folder runs.
        from: Option<std::path::PathBuf>,
    },
    /// Install, upgrade or put right the service.
    Install,
    /// Remove the service and the installed programs.
    Uninstall {
        /// `--at-restart`: what cannot be deleted because a program runs
        /// from it or holds it is renamed aside and registered with
        /// Windows for deletion at the next restart; the program folder,
        /// when it could not be removed, is registered (not renamed) and
        /// goes at that restart if it is empty then.
        at_restart: bool,
        /// `--reload-driver`: before the service is stopped, where it says
        /// that the graphics driver holds override values of this app's,
        /// it is asked to remove them and to reload the driver, and the end
        /// is waited for. What does not go as meant is a warning, and
        /// uninstall goes on.
        reload_driver: bool,
    },
    /// `uninstall --will-reload`: only reads, and answers by the exit code
    /// whether uninstall with `--reload-driver` would reload the graphics
    /// driver now (0), the driver holds none of this app's values (1), or
    /// it cannot be told or done (2). Needs no rights.
    WillReload,
    /// Start the installed service.
    Start,
    /// Stop the installed service.
    Stop,
}

/// What an action did, one line per step, ending with what is now true.
/// The lines were already shown through [`Hooks::say`] as they happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The lines, in the order they were said.
    pub lines: Vec<String>,
}

/// Why an action did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// The process has no administrator rights. Nothing was touched.
    NeedsRights {
        /// The action that was asked for, as typed.
        action: &'static str,
        /// The exact command to run from an administrator terminal: one
        /// line, or one line per kind of terminal when they differ.
        commands: Vec<String>,
    },
    /// A step failed.
    Failed {
        /// Which step, for example "Step 2 (program folder)".
        step: &'static str,
        /// What went wrong and what to do about it.
        message: String,
        /// What was put back and what is now true, one line each.
        aftermath: Vec<String>,
    },
}

/// The error of [`install::install`]; the other actions share it.
pub type InstallError = ActionError;

impl ActionError {
    /// A failed step with nothing to say about the aftermath.
    fn failed(step: &'static str, message: impl Into<String>) -> Self {
        Self::Failed { step, message: message.into(), aftermath: Vec::new() }
    }

    /// The process exit code: 3 when administrator rights are needed, 1 for
    /// any other failure.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::NeedsRights { .. } => 3,
            Self::Failed { .. } => 1,
        }
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsRights { action, commands } => {
                write!(
                    f,
                    "'gputuner service {action}' needs administrator rights, which this \
                     terminal does not have. Nothing was changed.\n\
                     Open a terminal as administrator and run:"
                )?;
                for command in commands {
                    write!(f, "\n  {command}")?;
                }
                Ok(())
            }
            Self::Failed { step, message, aftermath } => {
                write!(f, "{step} failed. {message}")?;
                for line in aftermath {
                    write!(f, "\n{line}")?;
                }
                Ok(())
            }
        }
    }
}

/// Collects the lines an action says and shows each one as it is said.
struct Progress<'a> {
    hooks: &'a dyn Hooks,
    lines: Vec<String>,
}

impl<'a> Progress<'a> {
    fn new(hooks: &'a dyn Hooks) -> Self {
        Self { hooks, lines: Vec::new() }
    }

    /// Says one line.
    fn say(&mut self, line: impl Into<String>) {
        let line = line.into();
        self.hooks.say(&line);
        self.lines.push(line);
    }

    /// Says a warning: a line about something the action tried, or was
    /// meant to leave in a certain state, and did not, while the action as a
    /// whole goes on ("Quiet success" in `docs/ARCHITECTURE.md`). The first
    /// line begins with [`gt_platform::WARNING_PREFIX`]; each later line of
    /// a text of several lines begins with two spaces, so that the setup and
    /// the remove program, which take a warning to be the prefixed line and
    /// the lines directly after it that begin so, keep the whole text. Each
    /// line is said, and kept in the report, on its own, as `say` does.
    fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        let mut lines = text.split('\n');
        let first = lines.next().unwrap_or_default();
        self.say(format!("{}{first}", gt_platform::WARNING_PREFIX));
        for line in lines {
            if line.starts_with("  ") {
                self.say(line);
            } else {
                self.say(format!("  {line}"));
            }
        }
    }

    fn into_report(self) -> Report {
        Report { lines: self.lines }
    }
}

/// Uninstall with `--at-restart` against this machine, for the service that
/// is left without its other programs: every line, and why it failed when it
/// did, goes to `say` and nothing to standard output. Returns the exit code
/// as [`run`] does. The graphics driver is not reloaded: nobody was asked.
pub fn uninstall_saying(say: &dyn Fn(&str)) -> u8 {
    let control = gt_svcctl::Scm::new(gt_platform::SERVICE_NAME);
    let clock = gt_svcctl::SystemClock::new();
    let hooks = real::SayingHooks { machine: real::RealHooks::quiet(), say };
    let env = real::env(
        &control,
        &hooks,
        &real::RealWaysOut,
        &shell_link::RealStartMenu,
        &real::RealAtRestart,
        &real::RealInstalledApps,
        &clock,
    );
    match uninstall::uninstall_reloading(&env, true, false) {
        Ok(_) => 0,
        Err(error) => {
            error.to_string().lines().for_each(say);
            error.exit_code()
        }
    }
}

/// Runs `action` against this machine and returns the process exit code:
/// 0 done, 1 failed, 3 administrator rights needed. `uninstall
/// --will-reload` has its own three: 0, 1 and 2 as [`Action::WillReload`]
/// says; it never fails otherwise and never asks for rights, so its codes
/// mean only that.
pub fn run(action: &Action) -> u8 {
    let control = gt_svcctl::Scm::new(gt_platform::SERVICE_NAME);
    let clock = gt_svcctl::SystemClock::new();
    // With --json the lines of progress are not printed: the one object is.
    let hooks = match action {
        Action::Stage { json: true, .. } => real::RealHooks::quiet(),
        _ => real::RealHooks::machine(),
    };
    let ways_out = real::RealWaysOut;
    let start_menu = shell_link::RealStartMenu;
    let at_restart = real::RealAtRestart;
    let installed_apps = real::RealInstalledApps;
    let env =
        real::env(&control, &hooks, &ways_out, &start_menu, &at_restart, &installed_apps, &clock);
    let result = match action {
        Action::Status { json } => {
            let report = status::status(&env);
            if *json {
                println!("{}", status_json::to_json_text(&report));
            } else {
                print!("{}", status_text::to_text(&report));
            }
            return 0;
        }
        Action::WillReload => {
            let (code, line) = reload_driver::will_reload(&env);
            println!("{line}");
            return code;
        }
        Action::Stage { json, from } => stage::stage_from(&env, from.as_deref()).map(|staged| {
            if *json {
                let value = stage::to_json(&staged);
                // Serialising a `Value` cannot fail; the fallback keeps this
                // panic-free.
                let text =
                    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
                println!("{text}");
            }
            staged.report
        }),
        Action::Install => install::install(&env),
        Action::Uninstall { at_restart, reload_driver } => {
            uninstall::uninstall_reloading(&env, *at_restart, *reload_driver)
        }
        Action::Start => startstop::start(&env),
        Action::Stop => startstop::stop(&env),
    };
    match result {
        Ok(_) => 0,
        Err(error) => {
            eprintln!("gputuner: {error}");
            error.exit_code()
        }
    }
}

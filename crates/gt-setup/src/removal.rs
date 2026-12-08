//! The remove program's own steps ("The remove program's own steps", under
//! "The setup's second slice" in docs/ARCHITECTURE.md), against traits for
//! everything that touches the machine, as the setup's are: the dialog
//! ([`Dialog`]), the clock ([`Clock`]), the started uninstall ([`Running`])
//! and [`RemoveMachine`]. The real ones are in [`crate::real`] and
//! [`crate::dialog`]; the tests use fakes and folders under the temporary
//! directory.
//!
//! The narrowing of the library search is done by `main` itself, before
//! this runs.
//!
//! 1. Rights, then the setup's lock: a setup and a removal never run
//!    together.
//! 2. The program folder, located as the setup locates it, must pass the
//!    trust check and hold a `gputuner.exe` that passes the file check. No
//!    program folder, or no `gputuner.exe` in it: GPUTuner is not
//!    installed. Anything else wrong: it says what, and ends.
//! 3. The question. Cancel ends it with nothing changed.
//! 4. `"<program folder>\gputuner.exe" service uninstall --at-restart` is
//!    started with no console window, its output kept, and waited for up to
//!    ten minutes; past that it says so and ends no process.
//! 5. The result. Exit code 0 when uninstall's was 0, 1 when it failed (or
//!    nothing was installed), 2 when the person cancelled. The page that
//!    reports success shows of uninstall's output only its warnings
//!    ([`crate::warnings`]), and no "More details" when there are none,
//!    unless the option `--details` was given ([`Removal::details`]); a
//!    failure always has the whole output.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::secure_dir::{self, Trust};
use gt_platform::CLI_EXE_NAME;

use crate::steps::{details, wait, Clock, Dialog, Running, SetupLock, Waited};
use crate::{warnings, words};

/// How long uninstall is waited for: ten minutes, as install.
pub const UNINSTALL_LIMIT: Duration = crate::steps::INSTALL_LIMIT;

/// The remove program's exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveExit {
    /// Uninstall ended with exit code 0.
    Removed,
    /// Uninstall failed, or could not be run, or there was nothing to
    /// remove.
    Failed,
    /// The person cancelled at the question.
    Cancelled,
}

impl RemoveExit {
    /// The process exit code: 0, 1 or 2.
    pub fn code(self) -> u8 {
        match self {
            Self::Removed => 0,
            Self::Failed => 1,
            Self::Cancelled => 2,
        }
    }
}

/// What the remove program's steps ask of the machine besides the folders.
pub trait RemoveMachine {
    /// Whether this process has administrator rights as install defines
    /// them: SYSTEM, or an elevated token with Administrators enabled.
    fn has_administrator_rights(&self) -> bool;
    /// Takes the setup's lock (the same one a running setup holds), and
    /// keeps it until the process ends.
    fn take_setup_lock(&self) -> Result<SetupLock, String>;
    /// The program folder, located as the setup locates it, or why its path
    /// could not be worked out.
    fn program_dir(&self) -> Result<PathBuf, String>;
    /// The data folder, or why its path could not be worked out (only for
    /// the words of the question).
    fn data_dir(&self) -> Result<PathBuf, String>;
    /// Starts `cli service uninstall --at-restart` with no console window,
    /// its output kept.
    fn start_uninstall(&self, cli: &Path) -> Result<Box<dyn Running>, String>;
}

/// Everything the remove program's steps work with.
pub struct Removal<'a> {
    /// Rights, the lock, paths, the started uninstall.
    pub machine: &'a dyn RemoveMachine,
    /// The clock of the wait for uninstall.
    pub clock: &'a dyn Clock,
    /// Who must own the program folder and `gputuner.exe`, and who alone
    /// may write them: the setup's trust.
    pub trust: Trust,
    /// How long uninstall is waited for ([`UNINSTALL_LIMIT`]).
    pub uninstall_limit: Duration,
    /// The pause between two looks at uninstall ([`crate::steps::POLL`]).
    pub poll: Duration,
    /// The option `--details`: uninstall's output under "More details" on
    /// the page that reports success too ([`crate::app::details_option`]).
    pub details: bool,
}

/// Runs the remove program's steps and returns the exit code.
pub fn run(removal: &Removal<'_>, dialog: &mut dyn Dialog) -> RemoveExit {
    // Step 1: rights, then the setup's lock.
    if !removal.machine.has_administrator_rights() {
        dialog.show_end(&words::remove_no_rights());
        return RemoveExit::Failed;
    }
    match removal.machine.take_setup_lock() {
        Ok(SetupLock::Taken) => {}
        Ok(SetupLock::HeldByAnother) => {
            dialog.show_end(&words::remove_already_running());
            return RemoveExit::Failed;
        }
        Err(why) => {
            dialog.show_end(&words::not_removed(format!(
                "Whether a GPUTuner Setup or another removal is running could not be found out: \
                 {why}. Nothing was changed."
            )));
            return RemoveExit::Failed;
        }
    }
    // Step 2: the program folder and the command line program in it.
    let program_dir = match removal.machine.program_dir() {
        Ok(dir) => dir,
        Err(reason) => {
            dialog.show_end(&words::not_removed(format!(
                "The program folder cannot be located: {reason}. Nothing was changed."
            )));
            return RemoveExit::Failed;
        }
    };
    let cli = match installed_cli(&program_dir, &removal.trust) {
        Ok(cli) => cli,
        Err(Refusal::NotInstalled(details)) => {
            dialog.show_end(&words::not_installed(details));
            return RemoveExit::Failed;
        }
        Err(Refusal::Wrong(details)) => {
            dialog.show_end(&words::not_removed(details));
            return RemoveExit::Failed;
        }
    };
    // Step 3: the question.
    let data_dir = removal.machine.data_dir().ok();
    let question = words::remove_question(words::remove_question_details(&program_dir, data_dir.as_deref()));
    if !dialog.ask(&question) {
        return RemoveExit::Cancelled;
    }
    // Step 4.
    dialog.show_working(&words::removing());
    // Step 5.
    match uninstall(removal, &cli) {
        Ok(Uninstalled { output, log }) => {
            // A page that reports success: of the output only what did not
            // go as intended, the whole log only with `--details`.
            let warnings = warnings::warnings(&output);
            dialog.show_end(&words::removed(log, &warnings, removal.details));
            RemoveExit::Removed
        }
        Err(details) => {
            dialog.show_end(&words::not_removed(details));
            RemoveExit::Failed
        }
    }
}

/// Why step 2 stopped.
enum Refusal {
    /// No program folder, or no `gputuner.exe` in it; where it looked.
    NotInstalled(String),
    /// The folder or the program is not as it must be; what is wrong.
    Wrong(String),
}

/// Step 2: the program folder passes the trust check and `gputuner.exe` in
/// it the file check an installed program is held to. Returns its path.
/// Read-only.
fn installed_cli(program_dir: &Path, trust: &Trust) -> Result<PathBuf, Refusal> {
    let shown = program_dir.display();
    let cli = program_dir.join(CLI_EXE_NAME);
    match secure_dir::check_dir(program_dir, trust) {
        Ok(()) => {}
        Err(e) if e.is_not_found() => {
            return Err(Refusal::NotInstalled(format!("There is no program folder {shown}.")))
        }
        Err(e) => {
            return Err(Refusal::Wrong(format!(
                "The program folder {shown} is not trusted: it {e}. Nothing was changed. The \
                 remove program starts nothing from a folder that others could have changed."
            )))
        }
    }
    match secure_dir::check_file(&cli, trust) {
        Ok(_) => Ok(cli),
        Err(e) if e.is_not_found() => Err(Refusal::NotInstalled(format!(
            "There is no {CLI_EXE_NAME} in the program folder {shown}."
        ))),
        Err(e) => Err(Refusal::Wrong(format!(
            "The installed command line program {} does not pass the file check: it {e}. Nothing \
             was changed. The remove program does not start it with administrator rights.",
            cli.display()
        ))),
    }
}

/// What a successful uninstall left for the end page.
struct Uninstalled {
    /// Uninstall's own output.
    output: String,
    /// That output and the remove program's notes.
    log: String,
}

/// Step 4: starts uninstall and waits for it. `Ok` when uninstall ended
/// with exit code 0; otherwise the details of the end page.
fn uninstall(removal: &Removal<'_>, cli: &Path) -> Result<Uninstalled, String> {
    let mut notes: Vec<String> = Vec::new();
    let mut running = match removal.machine.start_uninstall(cli) {
        Ok(running) => running,
        Err(reason) => {
            notes.push(format!(
                "{} service uninstall --at-restart could not be started: {reason}. Nothing was \
                 changed.",
                cli.display()
            ));
            return Err(details("", &notes));
        }
    };
    let code = match wait(&mut *running, removal.clock, removal.uninstall_limit, removal.poll) {
        Waited::Ended(code) => code,
        Waited::Unreadable(reason) => {
            notes.push(format!(
                "Whether uninstall (process {}) has ended could not be read: {reason}. The \
                 remove program did not end it.",
                running.pid()
            ));
            return Err(details(&running.output(), &notes));
        }
        Waited::TimedOut => {
            notes.push(format!(
                "Uninstall has not finished after {} minutes. It is still running as process {}; \
                 the remove program did not end it.",
                removal.uninstall_limit.as_secs() / 60,
                running.pid()
            ));
            return Err(details(&running.output(), &notes));
        }
    };
    let output = running.output();
    drop(running);
    notes.push(format!("Uninstall ended with exit code {code}."));
    let log = details(&output, &notes);
    if code == 0 {
        Ok(Uninstalled { output, log })
    } else {
        Err(log)
    }
}

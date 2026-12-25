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
//!    trust check and hold a program that has uninstall and passes the file
//!    check: `gputuner.exe`, and without a usable one the service program,
//!    which runs the same uninstall ("A removal without gputuner.exe" in
//!    docs/ARCHITECTURE.md). Neither is there: GPUTuner is not installed,
//!    unless its service is still registered; then its files are missing.
//!    Anything else wrong: it says what, and ends.
//! 3. A page that says that the removal is being prepared, since what comes
//!    next can take a while: whether a removal now would reload the graphics
//!    driver ("The removal reloads the graphics driver" in
//!    docs/ARCHITECTURE.md):
//!    `"<program folder>\gputuner.exe" service uninstall --will-reload` is
//!    started as uninstall is and waited for up to thirty seconds. Its exit
//!    code is the answer ([`Reload`]); its output is shown only with
//!    `--details`.
//! 4. The question, with the reload's line and the warning sign when the
//!    answer was that the driver reloads. Cancel ends it with nothing
//!    changed.
//! 5. `"<program folder>\gputuner.exe" service uninstall --at-restart`, with
//!    `--reload-driver` when the question said the driver reloads, is
//!    started with no console window, its output kept, and waited for up to
//!    ten minutes; past that it says so and ends no process.
//! 6. The result. Exit code 0 when uninstall's was 0, 1 when it failed (or
//!    nothing was installed), 2 when the person cancelled. The page that
//!    reports success shows of uninstall's output only its warnings
//!    ([`crate::warnings`]), and no "More details" when there are none,
//!    unless the option `--details` was given ([`Removal::details`]); a
//!    failure always has the whole output. Its line asks for a restart
//!    unless the driver holds nothing of the app's any more.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::secure_dir::{self, Trust};
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME};

use crate::steps::{details, wait, Clock, Dialog, Running, SetupLock, Waited};
use crate::{warnings, words};

/// How long uninstall is waited for: ten minutes, as install.
pub const UNINSTALL_LIMIT: Duration = crate::steps::INSTALL_LIMIT;

/// How long the read of whether the driver would reload is waited for.
pub const WILL_RELOAD_LIMIT: Duration = Duration::from_secs(30);

/// The arguments of the read of whether a removal would reload the
/// graphics driver; it only reads and changes nothing.
pub const WILL_RELOAD_ARGS: &[&str] = &["service", "uninstall", "--will-reload"];

/// The arguments of uninstall when the driver is not reloaded.
pub const UNINSTALL_ARGS: &[&str] = &["service", "uninstall", "--at-restart"];

/// The arguments of uninstall after a yes to a question that said the
/// graphics driver reloads.
pub const UNINSTALL_RELOAD_ARGS: &[&str] =
    &["service", "uninstall", "--at-restart", "--reload-driver"];

/// The answer of the read: what `service uninstall --will-reload`'s exit
/// code says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reload {
    /// Exit code 0: a removal now would reload the graphics driver.
    WillReload,
    /// Exit code 1: the driver holds nothing of the app's to reload.
    NothingHeld,
    /// Anything else, a start that failed or a timeout included: it cannot
    /// be told, so the removal goes on as it did before reloads.
    CannotTell,
}

impl Reload {
    /// The answer an exit code gives. Pure.
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => Self::WillReload,
            1 => Self::NothingHeld,
            _ => Self::CannotTell,
        }
    }
}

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
    /// Whether the app's service is registered with Windows; `true` as well
    /// when that cannot be read, so that nobody is told that nothing is left
    /// on a guess.
    fn service_registered(&self) -> bool;
    /// Starts `cli` with `args` ([`WILL_RELOAD_ARGS`], [`UNINSTALL_ARGS`]
    /// or [`UNINSTALL_RELOAD_ARGS`]) the way uninstall is started: no
    /// console window, the fixed environment, the system folder as its
    /// working folder, its output kept.
    fn start_cli(&self, cli: &Path, args: &[&str]) -> Result<Box<dyn Running>, String>;
}

/// Everything the remove program's steps work with.
pub struct Removal<'a> {
    /// Rights, the lock, paths, the started uninstall.
    pub machine: &'a dyn RemoveMachine,
    /// The clock of the waits for the read and for uninstall.
    pub clock: &'a dyn Clock,
    /// Who must own the program folder and the program that is started, and
    /// who alone may write them: the setup's trust.
    pub trust: Trust,
    /// How long the read of whether the driver would reload is waited for
    /// ([`WILL_RELOAD_LIMIT`]).
    pub will_reload_limit: Duration,
    /// How long uninstall is waited for ([`UNINSTALL_LIMIT`]).
    pub uninstall_limit: Duration,
    /// The pause between two looks at the read or at uninstall
    /// ([`crate::steps::POLL`]).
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
    // Step 2: the program folder and the program in it that has uninstall.
    let program_dir = match removal.machine.program_dir() {
        Ok(dir) => dir,
        Err(reason) => {
            dialog.show_end(&words::not_removed(format!(
                "The program folder cannot be located: {reason}. Nothing was changed."
            )));
            return RemoveExit::Failed;
        }
    };
    let cli = match uninstaller(&program_dir, &removal.trust) {
        Ok(cli) => cli,
        Err(Refusal::NotInstalled(details)) => {
            let registered = removal.machine.service_registered();
            let page = if registered { words::files_missing(details) } else { words::not_installed(details) };
            dialog.show_end(&page);
            return RemoveExit::Failed;
        }
        Err(Refusal::Wrong(details)) => {
            dialog.show_end(&words::not_removed(details));
            return RemoveExit::Failed;
        }
    };
    // Step 3: whether a yes would reload the graphics driver. Only read,
    // and before the question, since the question must say it. A service
    // that does not answer holds the read up, so a page is there meanwhile:
    // without one the removal looks finished, or as if it never began.
    dialog.show_working(&words::preparing());
    let (reload, read) = will_reload(removal, &cli);
    let reloads = reload == Reload::WillReload;
    // Step 4: the question.
    let data_dir = removal.machine.data_dir().ok();
    let details = words::remove_question_details(&program_dir, data_dir.as_deref());
    if !dialog.ask(&words::remove_question(details, reloads)) {
        return RemoveExit::Cancelled;
    }
    // Step 5.
    dialog.show_working(&words::removing());
    let args = if reloads { UNINSTALL_RELOAD_ARGS } else { UNINSTALL_ARGS };
    // With `--details` the read's output and answer stand first on the end
    // page, for testing; otherwise they are shown nowhere.
    let with_read = |log: String| if removal.details { format!("{read}\n\n{log}") } else { log };
    // Step 6.
    match uninstall(removal, &cli, args) {
        Ok(Uninstalled { output, log }) => {
            // A page that reports success: of the output only what did not
            // go as intended, the whole log only with `--details`.
            let warnings = warnings::warnings(&output);
            // "Only the last files are left" is said when the driver holds
            // nothing (there was nothing to reload, or the reload was asked
            // for) and uninstall warned of nothing. A reload that did not
            // end well is said by a warning; and so is a file or the folder
            // that could not be registered for the restart, after which
            // that line would be false (review, 2026-12-08).
            let driver_clear = reload != Reload::CannotTell && warnings.is_empty();
            let page = words::removed(with_read(log), &warnings, removal.details, driver_clear);
            dialog.show_end(&page);
            RemoveExit::Removed
        }
        Err(details) => {
            dialog.show_end(&words::not_removed(with_read(details)));
            RemoveExit::Failed
        }
    }
}

/// The command line as the remove program's notes name it. Pure.
fn command(cli: &Path, args: &[&str]) -> String {
    format!("{} {}", cli.display(), args.join(" "))
}

/// Step 3: starts the read and waits for it up to
/// [`Removal::will_reload_limit`]. Returns the answer and, for
/// `--details`, the read's output and what came of it. A read that cannot
/// be started, cannot be followed or does not end in time counts as
/// [`Reload::CannotTell`]; a process still running is not ended.
fn will_reload(removal: &Removal<'_>, cli: &Path) -> (Reload, String) {
    let shown = command(cli, WILL_RELOAD_ARGS);
    let mut running = match removal.machine.start_cli(cli, WILL_RELOAD_ARGS) {
        Ok(running) => running,
        Err(reason) => {
            let note = format!("{shown} could not be started: {reason}.");
            return (Reload::CannotTell, details("", &[note]));
        }
    };
    let limit = removal.will_reload_limit;
    let (reload, note) = match wait(&mut *running, removal.clock, limit, removal.poll) {
        Waited::Ended(code) => {
            (Reload::from_code(code), format!("{shown} ended with exit code {code}."))
        }
        Waited::Unreadable(reason) => (
            Reload::CannotTell,
            format!(
                "Whether {shown} (process {}) has ended could not be read: {reason}.",
                running.pid()
            ),
        ),
        Waited::TimedOut => (
            Reload::CannotTell,
            format!(
                "{shown} has not ended after {} seconds. It is still running as process {}; the \
                 remove program did not end it.",
                limit.as_secs(),
                running.pid()
            ),
        ),
    };
    (reload, details(&running.output(), &[note]))
}

/// Why step 2 stopped.
enum Refusal {
    /// No program folder, or none of [`UNINSTALLERS`] in it; where it
    /// looked.
    NotInstalled(String),
    /// The folder, or every one of the programs that is there, is not as it
    /// must be; what is wrong.
    Wrong(String),
}

/// The installed programs that have uninstall, in the order they are tried.
/// The service program is there whenever the service runs: Windows does not
/// delete a program that runs.
pub const UNINSTALLERS: [&str; 2] = [CLI_EXE_NAME, SERVICE_EXE_NAME];

/// Step 2: the program folder passes the trust check, and one of
/// [`UNINSTALLERS`] in it the file check an installed program is held to.
/// Returns the first that does. One that fails the check is never started;
/// the next is tried. Read-only.
fn uninstaller(program_dir: &Path, trust: &Trust) -> Result<PathBuf, Refusal> {
    let shown = program_dir.display();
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
    let mut wrong = Vec::new();
    for name in UNINSTALLERS {
        let program = program_dir.join(name);
        match secure_dir::check_file(&program, trust) {
            Ok(_) => return Ok(program),
            Err(e) if e.is_not_found() => {}
            Err(e) => wrong.push(format!(
                "The installed program {} does not pass the file check: it {e}. Nothing was \
                 changed. The remove program does not start it with administrator rights.",
                program.display()
            )),
        }
    }
    if wrong.is_empty() {
        let [first, second] = UNINSTALLERS;
        return Err(Refusal::NotInstalled(format!(
            "There is no {first} and no {second} in the program folder {shown}."
        )));
    }
    Err(Refusal::Wrong(wrong.join("\n")))
}

/// What a successful uninstall left for the end page.
struct Uninstalled {
    /// Uninstall's own output.
    output: String,
    /// That output and the remove program's notes.
    log: String,
}

/// Step 5: starts uninstall with `args` and waits for it. `Ok` when
/// uninstall ended with exit code 0; otherwise the details of the end page.
fn uninstall(removal: &Removal<'_>, cli: &Path, args: &[&str]) -> Result<Uninstalled, String> {
    let mut notes: Vec<String> = Vec::new();
    let mut running = match removal.machine.start_cli(cli, args) {
        Ok(running) => running,
        Err(reason) => {
            notes.push(format!(
                "{} could not be started: {reason}. Nothing was changed.",
                command(cli, args)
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

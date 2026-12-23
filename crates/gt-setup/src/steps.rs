//! The setup's own steps, 1 to 6 as the design numbers them ("The setup's
//! own steps", under "The setup program" in docs/ARCHITECTURE.md), against
//! traits for everything that touches the machine: the dialog, the started
//! install, the program folder's path, the rights, the random digits and
//! the clock. The real ones are in [`crate::real`] and [`crate::dialog`];
//! the tests use fakes and folders under the temporary directory.
//!
//! 1. *Before anything* (the narrowing of the library search is done by
//!    `main` itself, before this runs): rights, checked as install checks
//!    them; the payload's names, the five programs every build holds
//!    (service, command line, remove program) among them. Without rights,
//!    or without a payload, or with one that is not a build, it says so
//!    and ends.
//! 2. *The question.* Cancel ends it with nothing changed.
//! 3. *Unpack.* Every piece of the payload is decompressed and every
//!    file's SHA-256 compared first, still before anything is changed; then
//!    the folders an interrupted setup left are cleared, and the unpack
//!    folder is created new and filled ([`crate::unpack`]).
//! 4. *Install.* The app's open windows are asked to close, as late as
//!    this, and waited for up to ten seconds ([`crate::open_windows`]);
//!    install goes on whether they did or not. Then
//!    `gputuner.exe service install` is started from that
//!    folder, with no console window, its output kept, and waited for up
//!    to ten minutes; past that the setup says so and ends, and ends no
//!    process.
//! 5. *Clear up.* The files it wrote are removed by name, then the folder.
//! 6. *The result.* Exit code 0 when install's was 0, 1 when it failed, 2
//!    when the person cancelled. When install succeeded and the build holds
//!    the window, the end page offers "Open GPUTuner" (the default) beside
//!    Close; that button asks the desktop's shell to open the installed
//!    window ([`Machine::open_window`]), and a failure gets one more end
//!    page. It does not change the exit code. A page that reports success
//!    shows of install's output only its warnings ([`crate::warnings`]),
//!    and no "More details" when there are none, unless the option
//!    `--details` was given ([`Setup::details`]); with the window, the
//!    Start menu's line is looked at
//!    ([`Machine::start_menu_shortcut_exists`]), and a missing shortcut is
//!    said, with the warnings, or the setup's own sentence, as the details.
//!
//!    An app that was open and closed in step 4 is opened again the same
//!    way, without being asked for. The setup then ends without a page when
//!    there is nothing to say: the app is what shows that it went well. A
//!    page that has something to say comes first, with Close alone. After an
//!    install that failed nothing is opened.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::secure_dir::Trust;
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME};

use crate::codec::Decompress;
use crate::payload::Payload;
use crate::unpack;
use crate::warnings;
use crate::words::{self, Installed, Page};

/// How long install is waited for: ten minutes.
pub const INSTALL_LIMIT: Duration = Duration::from_secs(10 * 60);

/// The pause between two looks at whether install has ended.
pub const POLL: Duration = Duration::from_millis(250);

/// How long the app's open windows are waited for after they were asked to
/// close: ten seconds. A window that is there still goes on as the old
/// build and says so itself.
pub const CLOSE_LIMIT: Duration = Duration::from_secs(10);

/// How long, once no window of it is left, the app's programs are waited for
/// to end: three seconds. One that stays behind without a window
/// ([`crate::open_windows`]) counts as closed.
pub const END_LIMIT: Duration = Duration::from_secs(3);

/// What is open of the app at one look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Open {
    /// Its windows on this desktop.
    pub windows: usize,
    /// Its programs that run still, of those that had a window at this look
    /// or an earlier one.
    pub programs: usize,
}

/// The setup's exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Install ended with exit code 0.
    Installed,
    /// Install failed, or the setup could not run it, or ended early.
    Failed,
    /// The person cancelled at the question.
    Cancelled,
}

impl Exit {
    /// The process exit code: 0, 1 or 2.
    pub fn code(self) -> u8 {
        match self {
            Self::Installed => 0,
            Self::Failed => 1,
            Self::Cancelled => 2,
        }
    }
}

/// How the person left an end page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Close, Escape, the title bar's close button, or a dialog that could
    /// not be shown.
    Closed,
    /// "Open GPUTuner", on the one end page that has it.
    Open,
}

/// The setup's one dialog, which moves through its pages.
pub trait Dialog {
    /// Shows the question and waits for the answer: `true` to go ahead.
    fn ask(&mut self, page: &Page) -> bool;
    /// Shows the page that stays while the setup works, and returns at
    /// once. The dialog cannot be closed while it shows.
    fn show_working(&mut self, page: &Page);
    /// Shows an end page and waits until the person closes the dialog;
    /// says which button closed it.
    fn show_end(&mut self, page: &Page) -> Ending;
    /// Ends the dialog while the page that shows during the work is on
    /// screen, without an end page.
    fn finish(&mut self);
}

/// The started install.
pub trait Running {
    /// The process id.
    fn pid(&self) -> u32;
    /// The exit code once the process has ended, `None` while it runs.
    fn exit_code(&mut self) -> Result<Option<i32>, String>;
    /// What the process wrote to its standard output and error, merged in
    /// the order it was written; once it has ended, all of it.
    fn output(&mut self) -> String;
}

/// What taking the setup's lock found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupLock {
    /// This setup holds it now, until it ends.
    Taken,
    /// Another setup holds it.
    HeldByAnother,
}

/// What the steps ask of the machine besides the folders.
pub trait Machine {
    /// Whether this process has administrator rights as install defines
    /// them: SYSTEM, or an elevated token with Administrators enabled.
    fn has_administrator_rights(&self) -> bool;
    /// Takes the lock that only one running setup can hold (a named mutex),
    /// and keeps it until the process ends.
    fn take_setup_lock(&self) -> Result<SetupLock, String>;
    /// The program folder, or why its path could not be worked out.
    fn program_dir(&self) -> Result<PathBuf, String>;
    /// The data folder, or why its path could not be worked out (only for
    /// the words of the question).
    fn data_dir(&self) -> Result<PathBuf, String>;
    /// Sixteen random hexadecimal digits.
    fn random_digits(&self) -> String;
    /// Asks every window of the app that is open on this desktop, from the
    /// program folder `program_dir`, to close, as its own close button
    /// does, and says what is open still. Returns at once, and ends no
    /// process.
    fn ask_windows_to_close(&self, program_dir: &Path) -> Open;
    /// Starts `cli service install` with no console window, its output
    /// kept.
    fn start_install(&self, cli: &Path) -> Result<Box<dyn Running>, String>;
    /// Asks the desktop's own shell, which runs as the signed-in person, to
    /// open the installed window `window`. Never starts it from this
    /// process, which has administrator rights the window must not inherit.
    fn open_window(&self, window: &Path) -> Result<(), String>;
    /// Whether the Start menu's shortcut install writes is there: the file
    /// `START_MENU_SHORTCUT_NAME` in the programs folder for all users. A
    /// folder whose path cannot be worked out counts as not there.
    fn start_menu_shortcut_exists(&self) -> bool;
    /// The path of that shortcut, or why the folder's path could not be
    /// worked out: only for the words of a page that says it is not there.
    fn start_menu_shortcut_path(&self) -> Result<PathBuf, String>;
}

/// The clock the wait for install is measured on.
pub trait Clock {
    /// The time since some fixed moment.
    fn now(&self) -> Duration;
    /// Waits for `duration`.
    fn sleep(&self, duration: Duration);
}

/// Everything the steps work with.
pub struct Setup<'a> {
    /// Rights, paths, random digits, the started install.
    pub machine: &'a dyn Machine,
    /// The clock of the wait for install.
    pub clock: &'a dyn Clock,
    /// The decompression of the payload's pieces.
    pub codec: &'a dyn Decompress,
    /// Who owns the unpack folder and may write it.
    pub trust: Trust,
    /// The payload compiled into the image, when the build has one.
    pub payload: Option<&'a [u8]>,
    /// The setup's version, for the question.
    pub version: &'a str,
    /// How long install is waited for ([`INSTALL_LIMIT`]).
    pub install_limit: Duration,
    /// The pause between two looks at install ([`POLL`]).
    pub poll: Duration,
    /// The option `--details`: install's output under "More details" on
    /// the pages that report success too ([`crate::app::details_option`]).
    pub details: bool,
}

/// Runs the steps and returns the exit code.
pub fn run(setup: &Setup<'_>, dialog: &mut dyn Dialog) -> Exit {
    // Step 1: rights, then the payload's names.
    if !setup.machine.has_administrator_rights() {
        dialog.show_end(&words::no_rights());
        return Exit::Failed;
    }
    // One setup at a time: a second one would take the first one's unpack
    // folder for a leftover.
    match setup.machine.take_setup_lock() {
        Ok(SetupLock::Taken) => {}
        Ok(SetupLock::HeldByAnother) => {
            dialog.show_end(&words::already_running());
            return Exit::Failed;
        }
        Err(why) => {
            dialog.show_end(&words::failed(format!(
                "Whether another GPUTuner Setup is running could not be found out: {why}. \
                 Nothing was changed."
            )));
            return Exit::Failed;
        }
    }
    let Some(bytes) = setup.payload else {
        dialog.show_end(&words::nothing_to_install(setup.version));
        return Exit::Failed;
    };
    let payload = match Payload::parse(bytes) {
        Ok(payload) => payload,
        Err(e) => {
            dialog.show_end(&words::damaged(format!("{}. Nothing was changed.", capital(&e.to_string()))));
            return Exit::Failed;
        }
    };
    let program_dir = match setup.machine.program_dir() {
        Ok(dir) => dir,
        Err(reason) => {
            dialog.show_end(&words::failed(format!(
                "The program folder cannot be located: {reason}. Nothing was changed."
            )));
            return Exit::Failed;
        }
    };
    // Step 2: the question. Whether a service program is installed is only
    // looked at; nothing is changed.
    let update = std::fs::symlink_metadata(program_dir.join(SERVICE_EXE_NAME)).is_ok();
    let data_dir = setup.machine.data_dir().ok();
    let details = words::question_details(&program_dir, data_dir.as_deref());
    if !dialog.ask(&words::question(setup.version, update, details)) {
        return Exit::Cancelled;
    }
    // Steps 3 to 5.
    dialog.show_working(&words::working());
    let window = payload.file(WINDOW_EXE_NAME).is_some();
    // Step 6.
    match unpack_and_install(setup, &payload, &program_dir) {
        Outcome::Installed { output, log, left, reopen } => {
            // Of install's output, a page that reports success shows only
            // what did not go as intended; and of the setup's own work, the
            // unpacked files it could not remove again.
            let mut warnings = warnings::warnings(&output);
            warnings.extend(left);
            // The Start menu's line is looked at, not claimed: install
            // writes the shortcut only with the window, and says so in its
            // output when it could not.
            let installed = if !window {
                Installed::WithoutWindow
            } else if setup.machine.start_menu_shortcut_exists() {
                Installed::WithShortcut
            } else {
                let missing = words::shortcut_not_there(setup.machine.start_menu_shortcut_path());
                Installed::WithoutShortcut { missing }
            };
            let reopen = reopen && window;
            let quiet = warnings.is_empty() && installed == Installed::WithShortcut && !setup.details;
            let ending = if reopen && quiet {
                // The app coming back says it all.
                dialog.finish();
                Ending::Closed
            } else {
                dialog.show_end(&words::done(log.clone(), &warnings, installed, setup.details, reopen))
            };
            // "Open GPUTuner": only the page of a build with the window
            // offers it; an app that was open before comes back without it.
            // The shell opens the installed window; the setup never starts it
            // itself, and a failure is only said.
            if reopen || (window && ending == Ending::Open) {
                let target = program_dir.join(WINDOW_EXE_NAME);
                if let Err(reason) = setup.machine.open_window(&target) {
                    let reason = format!(
                        "{} could not be opened through the desktop's shell: {reason}.",
                        target.display()
                    );
                    let log = setup.details.then_some(log.as_str());
                    dialog.show_end(&words::not_opened(reason, &warnings, log));
                }
            }
            Exit::Installed
        }
        Outcome::Failed(details) => {
            dialog.show_end(&words::failed(details));
            Exit::Failed
        }
        Outcome::Damaged(details) => {
            dialog.show_end(&words::damaged(details));
            Exit::Failed
        }
    }
}

/// How steps 3 to 5 ended, with the details of the end page.
enum Outcome {
    /// Install ended with exit code 0: its own output, the details of the
    /// end page (that output and the setup's notes), and, when the setup
    /// could not remove what it unpacked, the sentence that says so;
    /// `reopen` when the app was open before and every window of it closed.
    Installed { output: String, log: String, left: Option<String>, reopen: bool },
    /// Install failed, or the setup could not run it.
    Failed(String),
    /// The payload failed the full check: nothing was changed.
    Damaged(String),
}

/// `text` with its first letter in upper case.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// How the wait for a started program ended.
pub(crate) enum Waited {
    /// It ended with this exit code.
    Ended(i32),
    /// Whether it has ended could not be read.
    Unreadable(String),
    /// It was still running when the limit was reached; it was not ended.
    TimedOut,
}

/// Waits for `running` to end, looking every `poll`, for up to `limit` on
/// `clock`. Ends no process.
pub(crate) fn wait(
    running: &mut dyn Running,
    clock: &dyn Clock,
    limit: Duration,
    poll: Duration,
) -> Waited {
    let started = clock.now();
    loop {
        match running.exit_code() {
            Ok(Some(code)) => return Waited::Ended(code),
            Ok(None) => {}
            Err(reason) => return Waited::Unreadable(reason),
        }
        if clock.now().saturating_sub(started) >= limit {
            return Waited::TimedOut;
        }
        clock.sleep(poll);
    }
}

/// Asks the app's open windows to close and waits for them, asking again
/// at every look, for up to [`CLOSE_LIMIT`], and then for its programs to
/// end, for up to [`END_LIMIT`]: `None` when none was open, `Some(true)`
/// when all of them closed. Ends no process.
pub(crate) fn close_the_app(
    machine: &dyn Machine,
    clock: &dyn Clock,
    poll: Duration,
    program_dir: &Path,
) -> Option<bool> {
    let mut open = machine.ask_windows_to_close(program_dir);
    if open == Open::default() {
        return None;
    }
    let mut since = clock.now();
    let mut windows_left = open.windows > 0;
    while open.programs > 0 {
        let now = clock.now();
        if windows_left != (open.windows > 0) {
            (windows_left, since) = (open.windows > 0, now);
        }
        if now.saturating_sub(since) >= if windows_left { CLOSE_LIMIT } else { END_LIMIT } {
            return Some(!windows_left);
        }
        clock.sleep(poll);
        open = machine.ask_windows_to_close(program_dir);
    }
    Some(true)
}

/// The details of an end page: the started program's own output, word for
/// word, then what the setup itself has to say, after an empty line.
pub(crate) fn details(output: &str, notes: &[String]) -> String {
    let mut text = output.trim_end().to_owned();
    if !notes.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&notes.join("\n"));
    }
    text
}

/// Steps 3 to 5: how they ended, with the details of the end page.
fn unpack_and_install(setup: &Setup<'_>, payload: &Payload<'_>, program_dir: &Path) -> Outcome {
    let mut notes: Vec<String> = Vec::new();
    // Every piece and every hash, still before anything is changed.
    if let Err(e) = payload.verify(setup.codec) {
        notes.push(format!(
            "{}. Nothing was changed.",
            capital(&e.to_string())
        ));
        return Outcome::Damaged(details("", &notes));
    }
    let leftovers = unpack::clear_leftovers(program_dir, &setup.trust);
    for dir in &leftovers.removed {
        notes.push(format!("Removed {}, which an earlier setup had left.", dir.display()));
    }
    notes.extend(leftovers.left);
    let digits = setup.machine.random_digits();
    let Some(dir) = unpack::unpack_dir(program_dir, &digits) else {
        notes.push(format!(
            "No folder could be named beside the program folder {} (random part '{digits}'). \
             Nothing else was changed.",
            program_dir.display()
        ));
        return Outcome::Failed(details("", &notes));
    };
    if let Err(message) = unpack::create_unpack_dir(&dir, &setup.trust) {
        notes.push(format!("{message} Nothing else was changed."));
        return Outcome::Failed(details("", &notes));
    }
    let mut written = Vec::new();
    if let Err(message) =
        unpack::unpack_files(&dir, payload, setup.codec, &setup.trust, &mut written)
    {
        notes.push(format!("{message} Nothing was installed."));
        notes.push(clear_up_note(&dir, &written));
        return Outcome::Failed(details("", &notes));
    }
    // Step 4. The app is closed only now that everything is ready for the
    // new one.
    let closed = close_the_app(setup.machine, setup.clock, setup.poll, program_dir);
    match closed {
        None => {}
        Some(true) => notes.push("Closed GPUTuner, which was open.".to_owned()),
        Some(false) => notes.push(format!(
            "GPUTuner was open and had not closed after {} seconds. Its window is from before \
             this install until it is restarted.",
            CLOSE_LIMIT.as_secs()
        )),
    }
    let cli = dir.join(CLI_EXE_NAME);
    let mut running = match setup.machine.start_install(&cli) {
        Ok(running) => running,
        Err(reason) => {
            notes.push(format!("{} service install could not be started: {reason}.", cli.display()));
            notes.push(clear_up_note(&dir, &written));
            return Outcome::Failed(details("", &notes));
        }
    };
    let code = match wait(&mut *running, setup.clock, setup.install_limit, setup.poll) {
        Waited::Ended(code) => code,
        Waited::Unreadable(reason) => {
            notes.push(format!(
                "Whether install (process {}) has ended could not be read: {reason}. The \
                 setup did not end it, and left the folder {} for it.",
                running.pid(),
                dir.display()
            ));
            return Outcome::Failed(details(&running.output(), &notes));
        }
        Waited::TimedOut => {
            notes.push(format!(
                "Install has not finished after {} minutes. It is still running as process {}; \
                 the setup did not end it. The folder it runs from, {}, was left for it; a later \
                 setup removes it.",
                setup.install_limit.as_secs() / 60,
                running.pid(),
                dir.display()
            ));
            return Outcome::Failed(details(&running.output(), &notes));
        }
    };
    let output = running.output();
    drop(running);
    notes.push(format!("Install ended with exit code {code}."));
    // Step 5. What could not be removed is kept apart as well: on a page
    // that reports success it is something that did not go as intended.
    let cleared = unpack::clear_up(&dir, &written);
    notes.push(match &cleared {
        Ok(()) => format!("Removed the unpacked files and the folder {}.", dir.display()),
        Err(message) => message.clone(),
    });
    let log = details(&output, &notes);
    if code == 0 {
        Outcome::Installed { output, log, left: cleared.err(), reopen: closed == Some(true) }
    } else {
        Outcome::Failed(log)
    }
}

/// Removes what the setup wrote and says what became of it.
fn clear_up_note(dir: &Path, written: &[PathBuf]) -> String {
    match unpack::clear_up(dir, written) {
        Ok(()) => format!("Removed the unpacked files and the folder {}.", dir.display()),
        Err(message) => message,
    }
}

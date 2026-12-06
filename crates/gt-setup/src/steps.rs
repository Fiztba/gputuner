//! The setup's own steps, 1 to 6 as the design numbers them ("The setup's
//! own steps", under "The setup program" in docs/ARCHITECTURE.md), against
//! traits for everything that touches the machine: the dialog, the started
//! install, the program folder's path, the rights, the random digits and
//! the clock. The real ones are in [`crate::real`] and [`crate::dialog`];
//! the tests use fakes and folders under the temporary directory.
//!
//! 1. *Before anything* (the narrowing of the library search is done by
//!    `main` itself, before this runs): rights, checked as install checks
//!    them; the payload's names. Without rights, or without a payload, or
//!    with one that is not a build, it says so and ends.
//! 2. *The question.* Cancel ends it with nothing changed.
//! 3. *Unpack.* Every piece of the payload is decompressed and every
//!    file's SHA-256 compared first, still before anything is changed; then
//!    the folders an interrupted setup left are cleared, and the unpack
//!    folder is created new and filled ([`crate::unpack`]).
//! 4. *Install.* `gputuner.exe service install` is started from that
//!    folder, with no console window, its output kept, and waited for up
//!    to ten minutes; past that the setup says so and ends, and ends no
//!    process.
//! 5. *Clear up.* The files it wrote are removed by name, then the folder.
//! 6. *The result.* Exit code 0 when install's was 0, 1 when it failed, 2
//!    when the person cancelled.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::secure_dir::Trust;
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME};

use crate::codec::Decompress;
use crate::payload::Payload;
use crate::unpack;
use crate::words::{self, Page};

/// How long install is waited for: ten minutes.
pub const INSTALL_LIMIT: Duration = Duration::from_secs(10 * 60);

/// The pause between two looks at whether install has ended.
pub const POLL: Duration = Duration::from_millis(250);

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

/// The setup's one dialog, which moves through its pages.
pub trait Dialog {
    /// Shows the question and waits for the answer: `true` to go ahead.
    fn ask(&mut self, page: &Page) -> bool;
    /// Shows the page that stays while the setup works, and returns at
    /// once. The dialog cannot be closed while it shows.
    fn show_working(&mut self, page: &Page);
    /// Shows an end page and waits until the person closes the dialog.
    fn show_end(&mut self, page: &Page);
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
    /// Starts `cli service install` with no console window, its output
    /// kept.
    fn start_install(&self, cli: &Path) -> Result<Box<dyn Running>, String>;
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
        Outcome::Installed(details) => {
            dialog.show_end(&words::done(details, window));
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
    /// Install ended with exit code 0.
    Installed(String),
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

/// The details of an end page: install's own output, word for word, then
/// what the setup itself has to say, after an empty line.
fn details(output: &str, notes: &[String]) -> String {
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
    // Step 4.
    let cli = dir.join(CLI_EXE_NAME);
    let mut running = match setup.machine.start_install(&cli) {
        Ok(running) => running,
        Err(reason) => {
            notes.push(format!("{} service install could not be started: {reason}.", cli.display()));
            notes.push(clear_up_note(&dir, &written));
            return Outcome::Failed(details("", &notes));
        }
    };
    let started = setup.clock.now();
    let code = loop {
        match running.exit_code() {
            Ok(Some(code)) => break code,
            Ok(None) => {}
            Err(reason) => {
                notes.push(format!(
                    "Whether install (process {}) has ended could not be read: {reason}. The \
                     setup did not end it, and left the folder {} for it.",
                    running.pid(),
                    dir.display()
                ));
                return Outcome::Failed(details(&running.output(), &notes));
            }
        }
        if setup.clock.now().saturating_sub(started) >= setup.install_limit {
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
        setup.clock.sleep(setup.poll);
    };
    let output = running.output();
    drop(running);
    notes.push(format!("Install ended with exit code {code}."));
    // Step 5.
    notes.push(clear_up_note(&dir, &written));
    let details = details(&output, &notes);
    if code == 0 {
        Outcome::Installed(details)
    } else {
        Outcome::Failed(details)
    }
}

/// Removes what the setup wrote and says what became of it.
fn clear_up_note(dir: &Path, written: &[PathBuf]) -> String {
    match unpack::clear_up(dir, written) {
        Ok(()) => format!("Removed the unpacked files and the folder {}.", dir.display()),
        Err(message) => message,
    }
}

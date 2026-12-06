//! Everything `gputuner service ...` touches on the machine, behind one
//! struct, so that every step can be tested without administrator rights.
//!
//! The real [`Env`] is built in one place (`real.rs`) from `gt-platform` and
//! `gt-svcctl`. Tests build one with a fake service control, folders under
//! the temp directory, `Trust::with_current_user()` and fake hooks.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::pipe_peer::PipePeer;
use gt_platform::secure_dir::Trust;
use gt_platform::token::TokenFacts;
use gt_platform::{SERVICE_DESCRIPTION, SERVICE_DISPLAY_NAME, SERVICE_EXE_NAME, SERVICE_NAME};
use gt_svcctl::{Clock, Desired, FailureAction, FailureActions, ServiceControl};

use super::text;
use crate::ceiling::offline::Removal;

/// Name of the file install holds open in the program folder while it runs,
/// so that two installs cannot interleave. `uninstall`, `start` and `stop`
/// take the same lock.
pub const LOCK_FILE_NAME: &str = "install.lock";

/// How much of the end of the service log is read and shown.
pub const LOG_TAIL_BYTES: u64 = 8 * 1024;

/// The limits of every wait. When one passes, the action stops and reports
/// the state and the process id. Nothing ever ends a process.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// For a stop and for the service's process to exit, together.
    pub stop: Duration,
    /// For the service to reach "running".
    pub running: Duration,
    /// For hardware discovery to finish.
    pub discovery: Duration,
    /// For what follows at once from a state the service has reported: its
    /// pipe being there after "running", the pipe name being free after
    /// "stopped" when the process could not be watched, and Windows taking
    /// a start after "stopped".
    pub settle: Duration,
    /// The pause between two looks at something that is waited for.
    pub poll: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            stop: Duration::from_secs(30),
            running: Duration::from_secs(60),
            discovery: Duration::from_secs(60),
            settle: Duration::from_secs(5),
            poll: Duration::from_millis(250),
        }
    }
}

/// What a look at the service's pipe name found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeState {
    /// No pipe of that name exists.
    Free,
    /// Something serves the pipe; this is its owner and its server process.
    Served(PipePeer),
    /// The name is in use, but who serves it could not be read. The text
    /// says why.
    InUse(String),
}

/// What `hello` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloInfo {
    /// The protocol version the service speaks, when it said.
    pub protocol_version: Option<u64>,
    /// The service's version, when it said.
    pub service_version: Option<String>,
    /// The build identifier, when the build recorded one.
    pub build: Option<String>,
}

/// A process that was opened to wait for its exit. Holding it keeps the
/// process id from being reused.
pub trait Process {
    /// Waits up to `timeout`; `true` when the process has exited.
    fn wait_exit(&self, timeout: Duration) -> bool;
    /// The full path of the program the process runs, when Windows says.
    fn image_path(&self) -> Option<PathBuf>;
}

/// Why no connection to the pipe was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// No pipe of that name exists.
    NoPipe,
    /// The pipe is there and could not be opened. The text says why.
    Failed(String),
}

/// A connection to the service's pipe, opened at the identification level.
/// Opening it writes nothing; the caller checks [`Session::peer`] first.
pub trait Session {
    /// Who owns the pipe and which process serves it, read on the
    /// connected handle. Writes nothing.
    fn peer(&self) -> Result<PipePeer, String>;
    /// Calls `hello`. Fails when no answer arrives within 5 s.
    fn hello(&mut self) -> Result<HelloInfo, String>;
    /// Asks for what hardware discovery found: `None` while the service
    /// still answers `starting`, otherwise one line per GPU. An error means
    /// the connection is no longer usable (no answer within 5 s, or the
    /// service closed it).
    fn discovery(&mut self) -> Result<Option<Vec<String>>, String>;
}

/// The small things the actions ask of the machine besides the service
/// control manager and the two folders.
pub trait Hooks {
    /// Shows one line of progress to the user.
    fn say(&self, line: &str);
    /// The time now, as milliseconds since 1970 (for names of files and
    /// folders that are set aside).
    fn unix_ms(&self) -> u64;
    /// Whether the service's pipe name is in use, and who serves it. The
    /// pipe is opened at the identification level and nothing is written.
    fn pipe(&self) -> PipeState;
    /// Opens process `pid` to wait for its exit.
    fn open_process(&self, pid: u32) -> Result<Box<dyn Process>, String>;
    /// Connects to the service's pipe without writing to it.
    fn connect(&self) -> Result<Box<dyn Session>, ConnectError>;
}

/// The two ways out of a power-ceiling override that install and uninstall
/// touch besides the service itself: the service's registration for Safe
/// Mode (so that it also starts there, where it deletes this app's override
/// values by itself) and the offline removal of those values. The real one
/// (`real.rs`) goes through `gt-platform` and the engine; the methods that
/// say so **WRITE THE REGISTRY**. Tests use a fake.
pub trait WaysOut {
    /// Whether the service is registered for Safe Mode. Read-only.
    fn registered_for_safe_mode(&self) -> Result<bool, String>;
    /// Registers the service for Safe Mode. **WRITES THE REGISTRY.**
    fn register_for_safe_mode(&self) -> Result<(), String>;
    /// Removes the service's Safe Mode registration; one that is not there
    /// is success. **WRITES THE REGISTRY.**
    fn unregister_for_safe_mode(&self) -> Result<(), String>;
    /// The offline removal of this app's own override values (without
    /// `all`) on the data folder `data_dir`, as the engine reports it.
    /// **WRITES THE REGISTRY** and the journals.
    fn remove_own_overrides(&self, data_dir: &Path) -> Removal;
}

/// The file name of the shortcut install writes into the Start menu.
pub const SHORTCUT_NAME: &str = "GPUTuner.lnk";

/// The Start menu entry that install writes (step 9) and uninstall
/// removes: where it goes, and the writing of a shortcut file. Everything
/// else (whether one is there, its removal) is plain file work on that path
/// in `shortcut.rs`. The real one (`shell_link.rs`) asks Windows for the
/// programs folder of the Start menu for all users and writes through the
/// shell's own interfaces; [`StartMenu::write_shortcut`] **WRITES THE FILE
/// IT IS GIVEN**, on a real machine in the Start menu. Tests use a fake
/// whose folder is under the temp directory.
pub trait StartMenu {
    /// The full path of the shortcut, [`SHORTCUT_NAME`] in the programs
    /// folder of the Start menu for all users, or why it cannot be worked
    /// out. Read-only.
    fn shortcut_path(&self) -> Result<PathBuf, String>;
    /// Writes the shortcut file `link`, created or replacing a file of that
    /// name, which starts `target` with `working_dir` as its working
    /// folder.
    fn write_shortcut(&self, link: &Path, target: &Path, working_dir: &Path) -> Result<(), String>;
}

/// Everything an action works with.
pub struct Env<'a> {
    /// The service control manager's view of the one service.
    pub control: &'a dyn ServiceControl,
    /// The pipe, processes, time of day and output.
    pub hooks: &'a dyn Hooks,
    /// The Safe Mode registration and the offline removal.
    pub ways_out: &'a dyn WaysOut,
    /// The Start menu's shortcut.
    pub start_menu: &'a dyn StartMenu,
    /// The clock every wait is measured on.
    pub clock: &'a dyn Clock,
    /// The program folder, or why its path could not be worked out.
    pub program_dir: Result<PathBuf, String>,
    /// The data folder, or why its path could not be worked out.
    pub data_dir: Result<PathBuf, String>,
    /// The full path of this program, or why it is unknown. The folder it
    /// is in is the folder install runs from.
    pub own_exe: Result<PathBuf, String>,
    /// Who may own and write the two folders and what is in them.
    pub trust: Trust,
    /// What this process's token says, or `None` when it could not be read
    /// (which counts as having no rights).
    pub token: Option<TokenFacts>,
    /// The limits of every wait.
    pub limits: Limits,
}

impl Env<'_> {
    /// Whether this process has administrator rights as the contract
    /// defines them: it runs as SYSTEM, or its token is elevated and has
    /// the Administrators group enabled.
    pub fn has_administrator_rights(&self) -> bool {
        self.token.as_ref().is_some_and(|token| {
            token.is_system || (token.is_elevated && token.administrators_enabled)
        })
    }

    /// The folder install runs from: the one this program is in.
    pub fn source_dir(&self) -> Result<&Path, String> {
        let exe = self.own_exe.as_ref().map_err(Clone::clone)?;
        exe.parent().ok_or_else(|| format!("{} has no folder", exe.display()))
    }

    /// The command to type in an administrator terminal for `action`, with
    /// the full path of this program when it is known: one line, or one
    /// line per kind of terminal when the path needs quotes (see
    /// [`text::command_lines`]).
    pub fn command_for(&self, action: &str) -> Vec<String> {
        match &self.own_exe {
            Ok(exe) => text::command_lines(exe, action),
            Err(_) => vec![format!("gputuner service {action}")],
        }
    }
}

/// What install registers for the service program in `program_dir`.
pub fn desired(program_dir: &Path) -> Desired {
    Desired {
        name: SERVICE_NAME.to_owned(),
        display_name: SERVICE_DISPLAY_NAME.to_owned(),
        description: SERVICE_DESCRIPTION.to_owned(),
        program: program_dir.join(SERVICE_EXE_NAME),
    }
}

/// The failure actions install sets as its last step: restart after 5 s,
/// then after 30 s, then every 5 minutes; the count starts again after a
/// day without a failure; they also apply when the service stops itself
/// with an error.
pub fn wanted_failure_actions() -> FailureActions {
    FailureActions {
        reset_period_s: 86_400,
        actions: vec![
            FailureAction::Restart { delay_ms: 5_000 },
            FailureAction::Restart { delay_ms: 30_000 },
            FailureAction::Restart { delay_ms: 300_000 },
        ],
        command: None,
        reboot_message: None,
        on_error_stop: Some(true),
    }
}

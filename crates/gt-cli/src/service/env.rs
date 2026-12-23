//! Everything `gputuner service ...` touches on the machine, behind one
//! struct, so that every step can be tested without administrator rights.
//!
//! The real [`Env`] is built in one place (`real.rs`) from `gt-platform` and
//! `gt-svcctl`. Tests build one with a fake service control, folders under
//! the temp directory, `Trust::with_current_user()` and fake hooks.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::installed_apps::{RegData, UninstallEntry};
use gt_platform::pipe_peer::PipePeer;
use gt_platform::secure_dir::Trust;
use gt_platform::token::TokenFacts;
use gt_platform::{SERVICE_DESCRIPTION, SERVICE_DISPLAY_NAME, SERVICE_EXE_NAME, SERVICE_NAME};
use gt_svcctl::{Clock, Desired, FailureAction, FailureActions, ServiceControl};

use super::text;
use crate::ceiling::offline::Removal;
use crate::ceiling::reload::unload::{Outlook, Unloaded};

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

/// What uninstall's settling of the CPU cap's journal came to, as the
/// engine reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapPutBack {
    /// The report's sentences, ready to print, one per line; empty when there
    /// is no journal or no open entry in it. None of them says what happens
    /// next: that is uninstall's to say.
    pub lines: Vec<String>,
    /// Why it did not finish; `None` when no cap of GPUTuner's is known to
    /// be left in the power plan.
    pub failure: Option<CapFailure>,
}

impl CapPutBack {
    /// Whether it finished.
    pub fn complete(&self) -> bool {
        self.failure.is_none()
    }
}

/// Why uninstall's settling of the CPU cap's journal did not finish. In each
/// case a cap of GPUTuner's may still be in the power plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapFailure {
    /// Windows did not let a value be put back in the plan `plan` (its id);
    /// the entry is kept.
    NotPutBack { plan: String },
    /// The journal file was not valid or failed the file check, and was set
    /// aside as `aside` in the data folder; `why` says what was wrong.
    SetAside { aside: String, why: String },
    /// The journal could not be read and was left as it is (the data folder
    /// fails its check, the file could not be opened, or setting it aside
    /// failed); `why` names the cause.
    Unreadable { why: String },
}

/// The ways out that install and uninstall touch besides the service
/// itself: the service's registration for Safe Mode (so that it also starts
/// there, where it deletes this app's override values by itself), the
/// offline removal of those values, the put-back of a CPU cap the service
/// left in the power plan, and the reload of the graphics driver that
/// `uninstall --reload-driver` asks of the running service. The real one
/// (`real.rs`) goes through `gt-platform`, the engine and the service's
/// pipe; the methods that say so **WRITE THE REGISTRY**, **THE POWER PLAN**
/// or **RELOAD THE GRAPHICS DRIVER**. Tests use a fake.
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
    /// Settles an open entry of the CPU cap's journal in the data folder
    /// `data_dir` by the engine's own code, as the service does at its
    /// start: the values are put back where the plan still holds what this
    /// app wrote, and the entry is closed either way (it stays when the
    /// put-back fails). The folder is judged before anything in it is used.
    /// **WRITES THE POWER PLAN** and the journal.
    fn put_back_cpu_cap(&self, data_dir: &Path) -> CapPutBack;
    /// What a reload of the graphics driver at uninstall would come to now,
    /// from the running service's answers (and whether Windows runs in Safe
    /// Mode). Read-only: the pipe is opened at the identification level and
    /// only reads are asked; no rights are needed.
    fn driver_outlook(&self) -> Outlook;
    /// Has the running service remove this app's override values on the
    /// GPU `gpu` and, while that removal is pending, reload the graphics
    /// driver, and waits for the end (at most ninety seconds), as `gputuner
    /// override remove --now --yes` does. Needs the service's `override`
    /// level. **RELOADS THE GRAPHICS DRIVER** and writes the driver key,
    /// through the service.
    fn unload_driver(&self, gpu: &str) -> Unloaded;
}

/// The file name of the shortcut install writes into the Start menu.
pub const SHORTCUT_NAME: &str = gt_platform::START_MENU_SHORTCUT_NAME;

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

/// The registration of a file or an empty folder with Windows for deletion
/// at the next restart, which `service uninstall --at-restart` makes for
/// what it could not delete and renamed aside. The real one (`real.rs`)
/// calls `MoveFileExW` with `MOVEFILE_DELAY_UNTIL_REBOOT` and no new name
/// and **REGISTERS A DELETION WITH WINDOWS**; no test uses it. Tests use a
/// fake that records.
pub trait AtRestart {
    /// Registers `path` (a file, or a folder Windows removes only when it is
    /// empty then) for deletion at the next restart of Windows. Windows
    /// carries the registrations out in the order they were made.
    fn delete_at_restart(&self, path: &Path) -> Result<(), String>;
}

/// The app's entry under Windows' "Installed apps", which install writes
/// (step 10) and uninstall deletes: one registry key and its values. The
/// real one (`real.rs`) goes through `gt_platform::installed_apps` with
/// `HKEY_LOCAL_MACHINE` and its uninstall key; [`InstalledApps::write`] and
/// [`InstalledApps::remove`] **WRITE THE REGISTRY**. Tests use a fake that
/// keeps the values in memory.
pub trait InstalledApps {
    /// Where the entry is, as Windows writes a key's path, for messages.
    fn key_name(&self) -> String;
    /// Every value of the entry, by name; `None` when there is no entry.
    /// Read-only.
    fn read(&self) -> Result<Option<Vec<(String, RegData)>>, String>;
    /// Writes the entry so that it holds exactly the values of `entry`:
    /// every value written and none kept. **WRITES THE REGISTRY.**
    fn write(&self, entry: &UninstallEntry) -> Result<(), String>;
    /// Deletes the entry; returns whether one was there. One that is not
    /// there is success. **WRITES THE REGISTRY.**
    fn remove(&self) -> Result<bool, String>;
    /// Takes the overlay out of the programs that start when this user signs
    /// in, where the window puts it; returns whether it was there.
    /// **WRITES THE REGISTRY.**
    fn remove_overlay_start(&self) -> Result<bool, String>;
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
    /// The registration of deletions at the next restart.
    pub at_restart: &'a dyn AtRestart,
    /// The entry under "Installed apps".
    pub installed_apps: &'a dyn InstalledApps,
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

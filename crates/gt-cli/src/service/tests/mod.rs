//! Tests of the service actions against a fake machine: a fake service
//! control manager, fake hooks for the pipe and processes, a clock that
//! does not wait, and real folders under the temp directory, created
//! protected for the account the tests run as.
//!
//! Nothing here touches the real service control manager, the real pipe,
//! `\ProgramData`, the Program Files folder or the real Start menu, except
//! the one live test in `status_tests.rs`, which only queries.

mod at_restart_tests;
mod carry_tests;
mod cpu_cap_left_tests;
mod data_folder;
mod early_checks;
mod explorer_tests;
mod fake_control;
mod folder_tests;
mod held_files;
mod install_failures;
mod install_tests;
mod installed_apps_tests;
mod other_actions;
mod reload_driver_tests;
mod remove_program_tests;
mod stage_tests;
mod status_tests;
mod texts_tests;
mod library_tests;
mod shortcut_tests;
mod waits;
mod ways_out;
mod window_tests;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gt_platform::pipe_peer::PipePeer;
use gt_platform::secure_dir::{self, Kind, Trust};
use gt_platform::token::{self, TokenFacts, LOCAL_SYSTEM_SID};
use gt_platform::installed_apps::{RegData, UninstallEntry};
use gt_platform::{
    CLI_EXE_NAME, LICENSE_NAME, LOAD_EXE_NAME, NOTICES_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME,
};
use gt_svcctl::{Clock, State};

use super::env::{
    AtRestart, CapPutBack, ConnectError, Env, HelloInfo, Hooks, InstalledApps, Limits, PipeState,
    Process, Session, StartMenu, WaysOut, SHORTCUT_NAME,
};
use super::ActionError;
use crate::ceiling::offline::Removal;
use crate::ceiling::reload::unload::{Outlook, Unloaded};

pub use fake_control::{status, FakeControl, OnStart, OnStop};

/// The process id the fake service runs in after a start.
pub const NEW_PID: u32 = 4242;
/// The process id of a service that was running before the action.
pub const OLD_PID: u32 = 1000;
/// An account that is neither SYSTEM, Administrators nor the tests' own.
pub const STRANGER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1002";
/// An account outside the trust that `icacls` can give an entry to on every
/// machine (it refuses a SID Windows cannot map, such as [`STRANGER`]): the
/// local Guests group.
pub const OUTSIDER: &str = "S-1-5-32-546";
/// What the programs in the folder install runs from hold.
pub const NEW_SERVICE_BYTES: &[u8] = b"service program, new build";
pub const NEW_CLI_BYTES: &[u8] = b"command line program, new build";
pub const NEW_REMOVE_BYTES: &[u8] = b"remove program, new build";
pub const NEW_LOAD_BYTES: &[u8] = b"load, new build";
pub const NEW_OVERLAY_BYTES: &[u8] = b"overlay, new build";
/// What the remove program of an earlier install holds.
pub const OLD_REMOVE_BYTES: &[u8] = b"remove program, old build";
/// The five programs of every build, as a folder listing sorts them.
pub const PROGRAMS_SORTED: [&str; 5] =
    [LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, CLI_EXE_NAME];
/// Those of an earlier install in these tests: it is from before the load
/// and the overlay.
pub const OLD_PROGRAMS_SORTED: [&str; 3] = [REMOVE_EXE_NAME, SERVICE_EXE_NAME, CLI_EXE_NAME];

/// The parts of a failed step: its name, the message and the aftermath.
pub fn failure(error: ActionError) -> (&'static str, String, Vec<String>) {
    match error {
        ActionError::Failed { step, message, aftermath } => (step, message, aftermath),
        other => panic!("{other:?}"),
    }
}

/// The warnings among `lines`, as the setup and the remove program take them
/// apart: each a line that begins with [`gt_platform::WARNING_PREFIX`] and
/// the lines directly after it that begin with two spaces, in order.
pub fn warnings(lines: &[String]) -> Vec<Vec<String>> {
    let mut found: Vec<Vec<String>> = Vec::new();
    let mut open = false;
    for line in lines {
        if line.starts_with(gt_platform::WARNING_PREFIX) {
            found.push(vec![line.clone()]);
            open = true;
        } else if open && line.starts_with("  ") {
            if let Some(last) = found.last_mut() {
                last.push(line.clone());
            }
        } else {
            open = false;
        }
    }
    found
}

/// What the fakes were asked to do, in order. Only calls that change
/// something (or that the order of matters) are noted, not plain queries.
pub type Events = Rc<RefCell<Vec<String>>>;

/// A clock that moves only when something sleeps on it.
#[derive(Default)]
pub struct FakeClock {
    now: Cell<Duration>,
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&self, duration: Duration) {
        self.now.set(self.now.get() + duration);
    }
}

/// A process the fake hooks hand out.
struct FakeProcess {
    events: Events,
    pid: u32,
    exits: bool,
}

impl Process for FakeProcess {
    fn wait_exit(&self, _timeout: Duration) -> bool {
        self.events.borrow_mut().push(format!("wait_exit({})", self.pid));
        self.exits
    }

    fn image_path(&self) -> Option<PathBuf> {
        Some(PathBuf::from(format!(r"C:\Somewhere\program-{}.exe", self.pid)))
    }
}

/// A connection the fake hooks hand out.
struct FakeSession {
    events: Events,
    peer: Result<PipePeer, String>,
    hello: Result<HelloInfo, String>,
    starting_answers: Rc<Cell<u32>>,
    drops: Rc<Cell<u32>>,
    gpus: Vec<String>,
}

impl Session for FakeSession {
    fn peer(&self) -> Result<PipePeer, String> {
        self.peer.clone()
    }

    fn hello(&mut self) -> Result<HelloInfo, String> {
        self.events.borrow_mut().push("hello".to_owned());
        self.hello.clone()
    }

    fn discovery(&mut self) -> Result<Option<Vec<String>>, String> {
        if self.drops.get() > 0 {
            self.drops.set(self.drops.get() - 1);
            return Err("the service closed the connection".to_owned());
        }
        let left = self.starting_answers.get();
        if left == u32::MAX {
            return Ok(None);
        }
        if left > 0 {
            self.starting_answers.set(left - 1);
            return Ok(None);
        }
        self.events.borrow_mut().push("gpus".to_owned());
        Ok(Some(self.gpus.clone()))
    }
}

/// The pipe, the processes, the time of day and the output, all fake. By
/// default the pipe follows the fake service: served by SYSTEM from the
/// service's process while it runs, free otherwise.
pub struct FakeHooks {
    events: Events,
    control: Rc<FakeControl>,
    /// Every line an action said.
    pub said: RefCell<Vec<String>>,
    pub now_ms: Cell<u64>,
    /// When set, what a look at the pipe name finds, whatever the service
    /// does.
    pub pipe: RefCell<Option<PipeState>>,
    /// When set, how many more looks find what `pipe` says; after that the
    /// pipe follows the service again.
    pub pipe_looks_left: Cell<Option<u32>>,
    /// When set, what takes the pipe name the moment the service is first
    /// seen stopped, and keeps it from then on.
    pub pipe_once_stopped: RefCell<Option<PipeState>>,
    /// When set, who a connection finds at the other end.
    pub session_peer: RefCell<Option<Result<PipePeer, String>>>,
    pub hello: RefCell<Result<HelloInfo, String>>,
    /// How many times the service answers `starting` before discovery has
    /// finished; `u32::MAX` for "never finishes".
    pub starting_answers: Rc<Cell<u32>>,
    /// How many times the service closes the connection on a client that
    /// asks what discovery found, before it answers.
    pub drops: Rc<Cell<u32>>,
    pub gpus: RefCell<Vec<String>>,
    /// Every process that was opened, with the number of events before it.
    pub opened: RefCell<Vec<(u32, usize)>>,
    /// Whether a process can be opened, and whether it is then seen to exit.
    pub process_opens: Cell<bool>,
    pub process_exits: Cell<bool>,
}

impl FakeHooks {
    fn new(events: Events, control: Rc<FakeControl>) -> Self {
        Self {
            events,
            control,
            said: RefCell::new(Vec::new()),
            now_ms: Cell::new(1_794_000_000_123),
            pipe: RefCell::new(None),
            pipe_looks_left: Cell::new(None),
            pipe_once_stopped: RefCell::new(None),
            session_peer: RefCell::new(None),
            hello: RefCell::new(Ok(HelloInfo {
                protocol_version: Some(1),
                service_version: Some("9.9.9".to_owned()),
                build: None,
            })),
            starting_answers: Rc::new(Cell::new(2)),
            drops: Rc::new(Cell::new(0)),
            gpus: RefCell::new(vec!["Example GPU (pci-10de-2860-0100, nvidia backend)".to_owned()]),
            opened: RefCell::new(Vec::new()),
            process_opens: Cell::new(true),
            process_exits: Cell::new(true),
        }
    }

    fn service_peer(&self) -> Option<PipePeer> {
        let pid = self.control.running_pid()?;
        Some(PipePeer { owner_sid: LOCAL_SYSTEM_SID.to_owned(), server_pid: Some(pid) })
    }
}

impl Hooks for FakeHooks {
    fn say(&self, line: &str) {
        self.said.borrow_mut().push(line.to_owned());
    }

    fn unix_ms(&self) -> u64 {
        self.now_ms.get()
    }

    fn pipe(&self) -> PipeState {
        match self.pipe_looks_left.get() {
            Some(0) => {
                self.pipe_looks_left.set(None);
                *self.pipe.borrow_mut() = None;
            }
            Some(left) => self.pipe_looks_left.set(Some(left - 1)),
            None => {}
        }
        if self.control.state() == Some(State::Stopped) {
            if let Some(taken) = self.pipe_once_stopped.borrow_mut().take() {
                *self.pipe.borrow_mut() = Some(taken);
            }
        }
        if let Some(state) = &*self.pipe.borrow() {
            return state.clone();
        }
        self.service_peer().map_or(PipeState::Free, PipeState::Served)
    }

    fn open_process(&self, pid: u32) -> Result<Box<dyn Process>, String> {
        if !self.process_opens.get() {
            return Err("access denied".to_owned());
        }
        // Noted with how many events had happened by then, so that a test
        // can tell that the process was opened before the stop was sent.
        self.opened.borrow_mut().push((pid, self.events.borrow().len()));
        let events = Rc::clone(&self.events);
        Ok(Box::new(FakeProcess { events, pid, exits: self.process_exits.get() }))
    }

    fn connect(&self) -> Result<Box<dyn Session>, ConnectError> {
        let peer = match (&*self.session_peer.borrow(), self.service_peer()) {
            (Some(peer), _) => peer.clone(),
            (None, Some(peer)) => Ok(peer),
            (None, None) => return Err(ConnectError::NoPipe),
        };
        self.events.borrow_mut().push("connect".to_owned());
        Ok(Box::new(FakeSession {
            events: Rc::clone(&self.events),
            peer,
            hello: self.hello.borrow().clone(),
            starting_answers: Rc::clone(&self.starting_answers),
            drops: Rc::clone(&self.drops),
            gpus: self.gpus.borrow().clone(),
        }))
    }
}

/// The Safe Mode registration and the offline removal, both fake: nothing
/// here touches the registry. Each change is noted in the events, with the
/// data folder for a removal.
pub struct FakeWaysOut {
    events: Events,
    /// Whether the service is registered for Safe Mode; `None` for "cannot
    /// be read".
    pub registered: Cell<Option<bool>>,
    /// When set, registering fails with this.
    pub register_fails: RefCell<Option<String>>,
    /// When set, unregistering fails with this.
    pub unregister_fails: RefCell<Option<String>>,
    /// What the removal reports.
    pub removal: RefCell<Removal>,
    /// What settling the CPU cap's journal reports; by default no entry.
    pub cap: RefCell<CapPutBack>,
    /// What the service's answers say a reload of the graphics driver at
    /// uninstall would come to; by default nothing is held.
    pub outlook: RefCell<Outlook>,
    /// What the removal and the reload come to; by default the driver was
    /// reloaded and holds none of the values.
    pub unloaded: RefCell<Unloaded>,
}

impl FakeWaysOut {
    fn new(events: Events) -> Self {
        Self {
            events,
            registered: Cell::new(Some(false)),
            register_fails: RefCell::new(None),
            unregister_fails: RefCell::new(None),
            removal: RefCell::new(Removal {
                lines: vec![
                    "No override journal is open.".to_owned(),
                    "No restart of Windows is needed, because nothing was deleted.".to_owned(),
                ],
                restart_needed: false,
                complete: true,
            }),
            cap: RefCell::new(CapPutBack { lines: Vec::new(), failure: None }),
            outlook: RefCell::new(Outlook::Nothing),
            unloaded: RefCell::new(Unloaded::Reloaded),
        }
    }
}

impl WaysOut for FakeWaysOut {
    fn registered_for_safe_mode(&self) -> Result<bool, String> {
        self.registered.get().ok_or_else(|| "the SafeBoot key cannot be read".to_owned())
    }

    fn register_for_safe_mode(&self) -> Result<(), String> {
        self.events.borrow_mut().push("register_for_safe_mode".to_owned());
        if let Some(why) = self.register_fails.borrow().clone() {
            return Err(why);
        }
        self.registered.set(Some(true));
        Ok(())
    }

    fn unregister_for_safe_mode(&self) -> Result<(), String> {
        self.events.borrow_mut().push("unregister_for_safe_mode".to_owned());
        if let Some(why) = self.unregister_fails.borrow().clone() {
            return Err(why);
        }
        self.registered.set(Some(false));
        Ok(())
    }

    fn remove_own_overrides(&self, data_dir: &Path) -> Removal {
        let name = data_dir.file_name().map(|n| n.to_string_lossy().into_owned());
        self.events.borrow_mut().push(format!("remove_own_overrides({})", name.unwrap_or_default()));
        self.removal.borrow().clone()
    }

    fn put_back_cpu_cap(&self, data_dir: &Path) -> CapPutBack {
        let name = data_dir.file_name().map(|n| n.to_string_lossy().into_owned());
        self.events.borrow_mut().push(format!("put_back_cpu_cap({})", name.unwrap_or_default()));
        self.cap.borrow().clone()
    }

    fn driver_outlook(&self) -> Outlook {
        self.events.borrow_mut().push("driver_outlook".to_owned());
        self.outlook.borrow().clone()
    }

    fn unload_driver(&self, gpu: &str) -> Unloaded {
        self.events.borrow_mut().push(format!("unload_driver({gpu})"));
        self.unloaded.borrow().clone()
    }
}

/// The Start menu, fake: its programs folder is a folder under the
/// machine's temp folder, and a shortcut is a plain file that holds its
/// target and working folder, one per line. Nothing here touches the real
/// Start menu.
pub struct FakeStartMenu {
    /// The folder that stands for the Start menu's programs folder.
    pub dir: PathBuf,
    /// When set, the path cannot be worked out, for this reason.
    pub path_fails: RefCell<Option<String>>,
    /// When set, writing fails with this.
    pub write_fails: RefCell<Option<String>>,
    /// Every shortcut written: the link, its target and its working folder.
    pub written: RefCell<Vec<(PathBuf, PathBuf, PathBuf)>>,
}

impl StartMenu for FakeStartMenu {
    fn shortcut_path(&self) -> Result<PathBuf, String> {
        match self.path_fails.borrow().clone() {
            Some(why) => Err(why),
            None => Ok(self.dir.join(SHORTCUT_NAME)),
        }
    }

    fn write_shortcut(&self, link: &Path, target: &Path, working_dir: &Path) -> Result<(), String> {
        if let Some(why) = self.write_fails.borrow().clone() {
            return Err(why);
        }
        let text = format!("{}\n{}", target.display(), working_dir.display());
        std::fs::write(link, text).map_err(|e| e.to_string())?;
        let written = (link.to_path_buf(), target.to_path_buf(), working_dir.to_path_buf());
        self.written.borrow_mut().push(written);
        Ok(())
    }
}

/// The registration of deletions at the next restart, fake: each path asked
/// for is recorded, in order. Nothing here calls Windows.
#[derive(Default)]
pub struct FakeAtRestart {
    /// Every path registered, in order.
    pub registered: RefCell<Vec<PathBuf>>,
    /// When set, a registration of a path whose file name contains the key
    /// fails with the text.
    pub fails: RefCell<Option<(String, String)>>,
}

impl AtRestart for FakeAtRestart {
    fn delete_at_restart(&self, path: &Path) -> Result<(), String> {
        if let Some((part, why)) = self.fails.borrow().clone() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.contains(&part) {
                return Err(why);
            }
        }
        self.registered.borrow_mut().push(path.to_path_buf());
        Ok(())
    }
}

/// The entry under "Installed apps", fake: its values are kept in memory.
/// Nothing here touches the registry. Writing keeps exactly the values
/// written, as the real one does; each change is noted in the events.
pub struct FakeInstalledApps {
    events: Events,
    /// The entry's values; `None` when there is no entry.
    pub values: RefCell<Option<Vec<(String, RegData)>>>,
    /// When set, reading fails with this.
    pub read_fails: RefCell<Option<String>>,
    /// When set, writing fails with this.
    pub write_fails: RefCell<Option<String>>,
    /// When set, removing fails with this.
    pub remove_fails: RefCell<Option<String>>,
    /// Whether the overlay starts at sign-in, or why that cannot be changed.
    pub overlay_starts: RefCell<Result<bool, String>>,
}

/// The key the fake entry stands for.
pub const FAKE_ENTRY_KEY: &str = r"HKEY_LOCAL_MACHINE\SOFTWARE\Test\Uninstall\GPUTuner2";

impl InstalledApps for FakeInstalledApps {
    fn key_name(&self) -> String {
        FAKE_ENTRY_KEY.to_owned()
    }

    fn read(&self) -> Result<Option<Vec<(String, RegData)>>, String> {
        match self.read_fails.borrow().clone() {
            Some(why) => Err(why),
            None => Ok(self.values.borrow().clone()),
        }
    }

    fn write(&self, entry: &UninstallEntry) -> Result<(), String> {
        self.events.borrow_mut().push("write_installed_apps_entry".to_owned());
        if let Some(why) = self.write_fails.borrow().clone() {
            return Err(why);
        }
        let values = entry.values().into_iter().map(|(name, data)| (name.to_owned(), data));
        *self.values.borrow_mut() = Some(values.collect());
        Ok(())
    }

    fn remove(&self) -> Result<bool, String> {
        self.events.borrow_mut().push("remove_installed_apps_entry".to_owned());
        if let Some(why) = self.remove_fails.borrow().clone() {
            return Err(why);
        }
        Ok(self.values.borrow_mut().take().is_some())
    }

    fn remove_overlay_start(&self) -> Result<bool, String> {
        let mut starts = self.overlay_starts.borrow_mut();
        starts.as_mut().map(std::mem::take).map_err(|why| why.clone())
    }
}

/// A machine for one test: folders under the temp directory, removed when
/// the test ends, and the fakes.
pub struct Machine {
    root: PathBuf,
    pub events: Events,
    pub clock: FakeClock,
    pub control: Rc<FakeControl>,
    pub hooks: FakeHooks,
    pub ways_out: FakeWaysOut,
    pub start_menu: FakeStartMenu,
    pub at_restart: FakeAtRestart,
    pub installed_apps: FakeInstalledApps,
    pub trust: Trust,
    pub token: Option<TokenFacts>,
    /// The folder install runs from, holding the three programs.
    pub source_dir: PathBuf,
    /// Where the program folder goes; not created yet.
    pub program_dir: PathBuf,
    /// Where the data folder goes; not created yet.
    pub data_dir: PathBuf,
    /// The path the action believes it runs from.
    pub own_exe: PathBuf,
}

impl Machine {
    /// A machine on which nothing is installed, seen by an elevated
    /// administrator. `name` keeps the folders of different tests apart.
    pub fn new(name: &str) -> Self {
        let facts = token::current_process_token_facts().unwrap();
        let trust = Trust::with_account(&facts.user_sid).unwrap();
        let root = std::env::temp_dir().join(format!(
            "gt-cli-service-{}-{name}-{}",
            std::process::id(),
            secure_dir::random_suffix()
        ));
        // Created protected, so that what the tests make inside inherits
        // nothing from the temp folder, whatever that grants on this machine.
        let protected = |path: &Path| {
            assert!(secure_dir::create_protected_dir(path, &trust, Kind::Program).unwrap());
        };
        protected(&root);
        let (programs, data, source_dir) =
            (root.join("Program Files"), root.join("ProgramData"), root.join("unpacked"));
        let start_menu = root.join("Start Menu");
        let start_programs = start_menu.join("Programs");
        for dir in [&programs, &data, &source_dir, &start_menu, &start_programs] {
            protected(dir);
        }
        std::fs::write(source_dir.join(SERVICE_EXE_NAME), NEW_SERVICE_BYTES).unwrap();
        std::fs::write(source_dir.join(CLI_EXE_NAME), NEW_CLI_BYTES).unwrap();
        std::fs::write(source_dir.join(REMOVE_EXE_NAME), NEW_REMOVE_BYTES).unwrap();
        std::fs::write(source_dir.join(LOAD_EXE_NAME), NEW_LOAD_BYTES).unwrap();
        std::fs::write(source_dir.join(OVERLAY_EXE_NAME), NEW_OVERLAY_BYTES).unwrap();
        let events: Events = Rc::default();
        let control = Rc::new(FakeControl::new(Rc::clone(&events)));
        let hooks = FakeHooks::new(Rc::clone(&events), Rc::clone(&control));
        let ways_out = FakeWaysOut::new(Rc::clone(&events));
        let installed_apps = FakeInstalledApps {
            events: Rc::clone(&events),
            values: RefCell::new(None),
            read_fails: RefCell::new(None),
            write_fails: RefCell::new(None),
            remove_fails: RefCell::new(None),
            overlay_starts: RefCell::new(Ok(false)),
        };
        Self {
            at_restart: FakeAtRestart::default(),
            installed_apps,
            events,
            clock: FakeClock::default(),
            control,
            hooks,
            ways_out,
            start_menu: FakeStartMenu {
                dir: start_programs,
                path_fails: RefCell::new(None),
                write_fails: RefCell::new(None),
                written: RefCell::new(Vec::new()),
            },
            trust,
            // An elevated administrator, with the tests' real account, so
            // that what they own counts as the caller's.
            token: Some(TokenFacts {
                is_system: false,
                user_sid: facts.user_sid,
                in_administrators_group: true,
                administrators_enabled: true,
                is_elevated: true,
            }),
            own_exe: source_dir.join(CLI_EXE_NAME),
            program_dir: programs.join("GPUTuner2"),
            data_dir: data.join("GPUTuner2"),
            source_dir,
            root,
        }
    }

    /// The token of the same administrator in a terminal that is not
    /// elevated: the Administrators group is listed for deny only.
    pub fn without_rights(mut self) -> Self {
        if let Some(token) = &mut self.token {
            token.is_elevated = false;
            token.administrators_enabled = false;
        }
        self
    }

    pub fn env(&self) -> Env<'_> {
        Env {
            control: &*self.control,
            hooks: &self.hooks,
            ways_out: &self.ways_out,
            start_menu: &self.start_menu,
            at_restart: &self.at_restart,
            installed_apps: &self.installed_apps,
            clock: &self.clock,
            program_dir: Ok(self.program_dir.clone()),
            data_dir: Ok(self.data_dir.clone()),
            own_exe: Ok(self.own_exe.clone()),
            trust: self.trust.clone(),
            token: self.token.clone(),
            limits: Limits::default(),
        }
    }

    /// What the fakes were asked to do so far.
    pub fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }

    /// Every line said so far, joined, for `contains` checks.
    pub fn said(&self) -> String {
        self.hooks.said.borrow().join("\n")
    }

    /// Puts an earlier install in place: the program folder with the three
    /// programs of an old build, the data folder, and a registration as
    /// install writes it, in `state`.
    pub fn with_old_install(self, state: State) -> Self {
        secure_dir::ensure_dir(&self.program_dir, &self.trust, Kind::Program).unwrap();
        std::fs::write(self.program_dir.join(SERVICE_EXE_NAME), b"service program, old build")
            .unwrap();
        std::fs::write(self.program_dir.join(CLI_EXE_NAME), b"command line program, old build")
            .unwrap();
        std::fs::write(self.program_dir.join(REMOVE_EXE_NAME), OLD_REMOVE_BYTES).unwrap();
        secure_dir::ensure_dir(&self.data_dir, &self.trust, Kind::Data).unwrap();
        let pid = (state != State::Stopped).then_some(OLD_PID);
        self.control.install_as_written(&self.program_dir, state, pid);
        // An earlier install of this build registered it for Safe Mode.
        self.ways_out.registered.set(Some(true));
        self
    }

    /// Lets the local Users group change `dir` itself (not what is in it),
    /// which makes it fail the trust check while files made inside still
    /// pass the file check. `icacls` with a SID works in every language.
    pub fn let_users_write(dir: &Path) {
        let done = std::process::Command::new("icacls")
            .arg(dir)
            .args(["/grant", "*S-1-5-32-545:M"])
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
    }

    /// Adds the allow entry `grant` (`icacls` syntax with a SID, such as
    /// `*S-1-5-32-545:M` or `*<sid>:(OI)(CI)F`) to the access list of
    /// `path`, a file or a folder. An inheritable entry does not reach a
    /// file inside that has a protected list (one `secure_dir` wrote), as
    /// File Explorer's does not; a file made the plain way inherits it.
    pub fn grant(path: &Path, grant: &str) {
        let done = std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", grant])
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
    }

    /// Checks that the three programs of the old build are in the program
    /// folder, untouched, and nothing else.
    pub fn old_build_is_still_installed(&self) {
        let installed = |name: &str| std::fs::read(self.program_dir.join(name)).unwrap();
        assert_eq!(installed(SERVICE_EXE_NAME), b"service program, old build");
        assert_eq!(installed(CLI_EXE_NAME), b"command line program, old build");
        assert_eq!(installed(REMOVE_EXE_NAME), OLD_REMOVE_BYTES);
        assert_eq!(Self::names_in(&self.program_dir), OLD_PROGRAMS_SORTED);
    }

    /// The names in `dir`, sorted, without the two texts that every install
    /// writes (`texts_tests` looks at those).
    pub fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| ![LICENSE_NAME, NOTICES_NAME].contains(&name.as_str()))
            .collect();
        names.sort();
        names
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

//! Tests of the setup against fakes: a fake dialog that answers as told, a
//! fake machine whose started install is a fake process, a clock that moves
//! only when something sleeps on it, and real folders under the temporary
//! directory, created protected for the account the tests run as
//! (`Trust::with_current_user()`). No test shows a dialog, runs elevated or
//! runs the real install.

mod leftovers_tests;
mod open_tests;
mod pack_tests;
mod payload_tests;
mod process_tests;
mod removal_tests;
mod steps_tests;
mod unpack_tests;
mod warnings_tests;
mod words_tests;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gt_platform::secure_dir::{self, Kind, Trust};
use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME};

use crate::codec::Cabinet;
use crate::payload::{write_payload, MAGIC};
use crate::sha256;
use crate::steps::{Clock, Dialog, Ending, Machine, Open, Running, SetupLock};
use crate::words::{Page, PageKind};

/// An account outside the trust that `icacls` can give an entry to on every
/// machine: the local Guests group.
pub const OUTSIDER: &str = "S-1-5-32-546";

/// The random part the fake machine hands out.
pub const DIGITS: &str = "0123456789abcdef";

/// Where the fake machine says the Start menu's shortcut would be.
pub const SHORTCUT: &str = r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\GPUTuner.lnk";

/// The version the tests' setup says.
pub const VERSION: &str = "9.8.7";

/// The real Compression API, from cabinet.dll in the system folder.
pub fn cabinet() -> Cabinet {
    Cabinet::load().expect("cabinet.dll")
}

/// Bytes that do not compress to nothing, `len` long, different per `seed`.
pub fn sample_bytes(seed: u8, len: usize) -> Vec<u8> {
    let mut state = u32::from(seed).wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|i| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            if i % 7 == 0 { (state >> 16) as u8 } else { b"GPUTuner "[i % 9] }
        })
        .collect()
}

/// The five programs every build holds, with sample contents.
pub fn required_programs() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (SERVICE_EXE_NAME, sample_bytes(1, 5000)),
        (CLI_EXE_NAME, sample_bytes(2, 2500)),
        (REMOVE_EXE_NAME, sample_bytes(4, 1800)),
        (LOAD_EXE_NAME, sample_bytes(5, 1500)),
        (OVERLAY_EXE_NAME, sample_bytes(7, 1700)),
    ]
}

/// A payload of `files` written by the pack code, in pieces of 1000 bytes.
pub fn payload_of(files: &[(&'static str, Vec<u8>)]) -> Vec<u8> {
    let codec = cabinet();
    let mut readers: Vec<(&'static str, std::io::Cursor<Vec<u8>>)> =
        files.iter().map(|(name, bytes)| (*name, std::io::Cursor::new(bytes.clone()))).collect();
    let mut dyn_readers: Vec<(&'static str, &mut dyn std::io::Read)> = readers
        .iter_mut()
        .map(|(name, reader)| (*name, reader as &mut dyn std::io::Read))
        .collect();
    let mut out = Vec::new();
    write_payload(&mut dyn_readers, &codec, 1000, &mut out).unwrap();
    out
}

/// A payload laid out by hand, with no check of its names: for names the
/// pack code refuses to write.
pub fn raw_payload(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    use crate::codec::Compress;
    let codec = cabinet();
    let mut header = MAGIC.to_vec();
    header.extend_from_slice(&(files.len() as u32).to_le_bytes());
    let mut body = Vec::new();
    for (name, bytes) in files {
        let compressed = codec.compress(bytes).unwrap();
        header.push(name.len() as u8);
        header.extend_from_slice(name.as_bytes());
        header.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        header.extend_from_slice(&sha256::digest(bytes));
        header.extend_from_slice(&1u32.to_le_bytes());
        header.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        header.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        body.extend_from_slice(&compressed);
    }
    header.extend_from_slice(&body);
    header
}

/// A folder under the temporary directory for one test, created protected
/// for the account the tests run as, removed when the test ends.
pub struct Temp {
    pub root: PathBuf,
    pub trust: Trust,
}

impl Temp {
    pub fn new(name: &str) -> Self {
        let trust = Trust::with_current_user().unwrap();
        let root = std::env::temp_dir().join(format!(
            "gt-setup-{}-{name}-{}",
            std::process::id(),
            secure_dir::random_suffix()
        ));
        // Protected, so that what the tests make inside inherits nothing
        // from the temp folder, whatever that grants on this machine.
        assert!(secure_dir::create_protected_dir(&root, &trust, Kind::Program).unwrap());
        Self { root, trust }
    }

    /// A protected folder `name` inside (parts separated by `/`).
    pub fn dir(&self, name: &str) -> PathBuf {
        let path = name.split('/').fold(self.root.clone(), |path, part| path.join(part));
        assert!(secure_dir::create_protected_dir(&path, &self.trust, Kind::Program).unwrap());
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The names in `dir`, sorted.
pub fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Runs `icacls` on `path` with `args`. With SIDs it works in every
/// language.
pub fn icacls(path: &Path, args: &[&str]) {
    let done = std::process::Command::new("icacls").arg(path).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}

/// Makes `link` a directory junction to `target` with Windows' own
/// `mklink /J`, which needs no privilege.
pub fn junction(link: &Path, target: &Path) {
    let done = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}

/// Opens `path` for reading and lets others only read it, as a running
/// program's image is held: it cannot be deleted while this is open.
pub fn hold_open(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_SHARE_READ only (Microsoft Learn, CreateFileW, dwShareMode).
    std::fs::OpenOptions::new().read(true).share_mode(0x1).open(path).unwrap()
}

/// What the fake dialog was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    Asked(Page),
    Working(Page),
    End(Page),
    /// The dialog ended without an end page.
    Finished,
}

/// A dialog that answers the question as told, leaves every end page as
/// told (Close, or Open GPUTuner where the page has it), and notes every
/// page.
pub struct FakeDialog {
    pub answer: bool,
    /// How the person leaves an end page that has Open GPUTuner; every
    /// other end page is closed.
    pub ending: Ending,
    pub shown: Vec<Shown>,
}

impl FakeDialog {
    pub fn answering(answer: bool) -> Self {
        Self { answer, ending: Ending::Closed, shown: Vec::new() }
    }

    /// The end pages shown, in order.
    pub fn ends(&self) -> Vec<&Page> {
        self.shown
            .iter()
            .filter_map(|shown| match shown {
                Shown::End(page) => Some(page),
                _ => None,
            })
            .collect()
    }

    /// The end page shown, the only one.
    pub fn end(&self) -> &Page {
        let ends = self.ends();
        assert_eq!(ends.len(), 1, "{:?}", self.shown);
        ends[0]
    }

    /// The kinds of the pages shown, in order.
    pub fn kinds(&self) -> Vec<PageKind> {
        self.shown
            .iter()
            .filter_map(|shown| match shown {
                Shown::Asked(page) | Shown::Working(page) | Shown::End(page) => Some(page.kind),
                Shown::Finished => None,
            })
            .collect()
    }
}

impl Dialog for FakeDialog {
    fn ask(&mut self, page: &Page) -> bool {
        self.shown.push(Shown::Asked(page.clone()));
        self.answer
    }

    fn show_working(&mut self, page: &Page) {
        self.shown.push(Shown::Working(page.clone()));
    }

    fn show_end(&mut self, page: &Page) -> Ending {
        self.shown.push(Shown::End(page.clone()));
        if page.buttons.iter().any(|button| button.id == crate::words::OPEN) {
            self.ending
        } else {
            Ending::Closed
        }
    }

    fn finish(&mut self) {
        self.shown.push(Shown::Finished);
    }
}

/// A clock that moves only when something sleeps on it.
#[derive(Default)]
pub struct FakeClock {
    pub now: Cell<Duration>,
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&self, duration: Duration) {
        self.now.set(self.now.get() + duration);
    }
}

/// What the fake install does.
#[derive(Debug, Clone)]
pub enum Plan {
    /// Ends with `code` after being looked at `after` times, having written
    /// `output`.
    Ends { code: i32, output: String, after: u32 },
    /// Never ends.
    Never { output: String },
    /// Cannot be started.
    NotStarted(String),
}

/// What the fake install found when it was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtStart {
    /// The program it was started as.
    pub cli: PathBuf,
    /// The folder's names and each file's contents.
    pub files: Vec<(String, Vec<u8>)>,
    /// Whether the folder passed the trust check.
    pub folder_trusted: bool,
    /// Whether every file passed the file check.
    pub files_trusted: bool,
}

/// The fake machine.
pub struct FakeMachine {
    pub rights: bool,
    /// What taking the setup's lock gives.
    pub lock: Result<SetupLock, String>,
    /// Whether the lock was asked for.
    pub lock_taken: Cell<bool>,
    pub program_dir: Result<PathBuf, String>,
    pub trust: Trust,
    pub plan: Plan,
    pub at_start: RefCell<Option<AtStart>>,
    /// What asking the shell to open the window gives.
    pub open_result: Result<(), String>,
    /// Every window the shell was asked to open.
    pub opened: RefCell<Vec<PathBuf>>,
    /// Whether the Start menu's shortcut is there after install.
    pub shortcut: bool,
    /// How often the steps looked for the shortcut.
    pub shortcut_looks: Cell<u32>,
    /// Where the shortcut would be, for the words of a missing one.
    pub shortcut_path: Result<PathBuf, String>,
    /// A file the started install leaves in the folder it runs from, which
    /// the setup did not write and so does not remove.
    pub leaves: Option<&'static str>,
    /// What is open of the app at each asking to close, as windows and
    /// programs; the last answer stays.
    pub open: Vec<(usize, usize)>,
    /// How often the app was asked to close.
    pub asked: Cell<usize>,
    /// How often it had been when install was started.
    pub asked_at_start: Cell<usize>,
}

impl FakeMachine {
    /// An elevated administrator; nothing installed; install ends with 0;
    /// the shell opens what it is asked to; the shortcut is there after.
    pub fn new(temp: &Temp) -> Self {
        let programs = temp.dir("Program Files");
        Self {
            rights: true,
            lock: Ok(SetupLock::Taken),
            lock_taken: Cell::new(false),
            program_dir: Ok(programs.join("GPUTuner2")),
            trust: temp.trust.clone(),
            plan: Plan::Ends { code: 0, output: "install: line one\ninstall: line two\n".into(), after: 3 },
            at_start: RefCell::new(None),
            open_result: Ok(()),
            opened: RefCell::new(Vec::new()),
            shortcut: true,
            shortcut_looks: Cell::new(0),
            shortcut_path: Ok(PathBuf::from(SHORTCUT)),
            leaves: None,
            open: vec![(0, 0)],
            asked: Cell::new(0),
            asked_at_start: Cell::new(0),
        }
    }

    pub fn program_dir(&self) -> PathBuf {
        self.program_dir.clone().unwrap()
    }

    /// The folder the program folder sits in.
    pub fn parent(&self) -> PathBuf {
        self.program_dir().parent().unwrap().to_path_buf()
    }

    /// The unpack folder the setup will name.
    pub fn unpack_dir(&self) -> PathBuf {
        self.parent().join(format!("GPUTuner2-setup.{DIGITS}"))
    }
}

/// The fake started install (or uninstall).
pub struct FakeRunning {
    looks: Rc<Cell<u32>>,
    plan: Plan,
}

impl FakeRunning {
    /// A started program that does as `plan` says.
    pub fn new(plan: Plan) -> Self {
        Self { looks: Rc::default(), plan }
    }
}

impl Running for FakeRunning {
    fn pid(&self) -> u32 {
        4242
    }

    fn exit_code(&mut self) -> Result<Option<i32>, String> {
        self.looks.set(self.looks.get() + 1);
        Ok(match &self.plan {
            Plan::Ends { code, after, .. } if self.looks.get() > *after => Some(*code),
            _ => None,
        })
    }

    fn output(&mut self) -> String {
        match &self.plan {
            Plan::Ends { output, .. } | Plan::Never { output } => output.clone(),
            Plan::NotStarted(_) => String::new(),
        }
    }
}

impl Machine for FakeMachine {
    fn has_administrator_rights(&self) -> bool {
        self.rights
    }

    fn take_setup_lock(&self) -> Result<SetupLock, String> {
        self.lock_taken.set(true);
        self.lock.clone()
    }

    fn program_dir(&self) -> Result<PathBuf, String> {
        self.program_dir.clone()
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from(r"C:\ProgramData\GPUTuner2"))
    }

    fn random_digits(&self) -> String {
        DIGITS.to_owned()
    }

    fn ask_windows_to_close(&self, program_dir: &Path) -> Open {
        assert_eq!(program_dir, self.program_dir());
        let asked = self.asked.replace(self.asked.get() + 1);
        let (windows, programs) = self.open[asked.min(self.open.len() - 1)];
        Open { windows, programs }
    }

    fn start_install(&self, cli: &Path) -> Result<Box<dyn Running>, String> {
        self.asked_at_start.set(self.asked.get());
        let dir = cli.parent().unwrap();
        let mut files = Vec::new();
        let mut files_trusted = true;
        for name in names_in(dir) {
            let path = dir.join(&name);
            files_trusted &= secure_dir::check_file(&path, &self.trust).is_ok();
            files.push((name, std::fs::read(&path).unwrap()));
        }
        *self.at_start.borrow_mut() = Some(AtStart {
            cli: cli.to_path_buf(),
            files,
            folder_trusted: secure_dir::check_dir(dir, &self.trust).is_ok(),
            files_trusted,
        });
        if let Plan::NotStarted(why) = &self.plan {
            return Err(why.clone());
        }
        if let Some(name) = self.leaves {
            std::fs::write(dir.join(name), b"left by install").unwrap();
        }
        Ok(Box::new(FakeRunning::new(self.plan.clone())))
    }

    fn open_window(&self, window: &Path) -> Result<(), String> {
        self.opened.borrow_mut().push(window.to_path_buf());
        self.open_result.clone()
    }

    fn start_menu_shortcut_exists(&self) -> bool {
        self.shortcut_looks.set(self.shortcut_looks.get() + 1);
        self.shortcut
    }

    fn start_menu_shortcut_path(&self) -> Result<PathBuf, String> {
        self.shortcut_path.clone()
    }
}

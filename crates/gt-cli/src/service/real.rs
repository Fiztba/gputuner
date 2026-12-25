//! The real [`Env`]: the one place where `gputuner service` is wired to
//! this machine, through `gt-platform` (folders, trust rule, token, pipe
//! peer, processes) and `gt-svcctl` (the service control manager).
//!
//! No path comes from an environment variable: the two folders come from
//! `gt_platform::dirs`, and this program's own path from Windows.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gt_ipc::{ErrorCode, Method};
use gt_platform::installed_apps::{self, RegData, Root, UninstallEntry};
use gt_platform::pipe_peer::PipePeer;
use gt_platform::process::ProcessWatch;
use gt_platform::secure_dir::Trust;
use gt_platform::{dirs, token};
use gt_svcctl::{Clock, ServiceControl};
use serde_json::{json, Value};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};

use super::env::{
    AtRestart, CapPutBack, ConnectError, Env, HelloInfo, Hooks, InstalledApps, Limits, PipeState,
    Process, Session, StartMenu, WaysOut,
};
use super::{cpu_cap_left, text};
use crate::ceiling::offline::{real::remove_own_overrides, Removal};
use crate::ceiling::reload::unload::{self, Outlook, Unloaded};
use crate::ceiling::reload::wait;
use crate::pipe;
use crate::source::{CliError, Source};

/// How long an answer on the pipe is waited for.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// Builds the [`Env`] for this machine. Read-only: the folders' paths are
/// worked out and the process token is read; nothing is created. The Start
/// menu is `shell_link::RealStartMenu` for the real machine, the other two
/// [`RealAtRestart`] and [`RealInstalledApps`].
pub fn env<'a>(
    control: &'a dyn ServiceControl,
    hooks: &'a dyn Hooks,
    ways_out: &'a dyn WaysOut,
    start_menu: &'a dyn StartMenu,
    at_restart: &'a dyn AtRestart,
    installed_apps: &'a dyn InstalledApps,
    clock: &'a dyn Clock,
) -> Env<'a> {
    Env {
        control,
        hooks,
        ways_out,
        start_menu,
        at_restart,
        installed_apps,
        clock,
        program_dir: dirs::program_dir().map_err(|e| e.to_string()),
        data_dir: dirs::machine_data_dir().map_err(|e| e.to_string()),
        own_exe: std::env::current_exe().map_err(|e| e.to_string()),
        trust: Trust::machine(),
        token: token::current_process_token_facts().ok(),
        limits: Limits::default(),
    }
}

/// The Safe Mode registration of the service `GPUTuner2Service` through
/// `gt-platform`, the engine's offline removal, and the engine's put-back of
/// a CPU cap left in the power plan. Registering, unregistering and the
/// removal **WRITE THE REGISTRY**; the put-back **WRITES THE POWER PLAN**
/// and the journal. No test uses this.
pub struct RealWaysOut;

impl WaysOut for RealWaysOut {
    fn registered_for_safe_mode(&self) -> Result<bool, String> {
        gt_platform::registered_for_safe_mode(gt_platform::SERVICE_NAME).map_err(|e| e.to_string())
    }

    fn register_for_safe_mode(&self) -> Result<(), String> {
        gt_platform::register_for_safe_mode(gt_platform::SERVICE_NAME).map_err(|e| e.to_string())
    }

    fn unregister_for_safe_mode(&self) -> Result<(), String> {
        gt_platform::unregister_for_safe_mode(gt_platform::SERVICE_NAME).map_err(|e| e.to_string())
    }

    fn remove_own_overrides(&self, data_dir: &std::path::Path) -> Removal {
        remove_own_overrides(data_dir)
    }

    /// **WRITES THE POWER PLAN** and the journal: the engine's settling of a
    /// left-behind entry, with the plan that writes, on the data folder
    /// judged against the machine's trust (SYSTEM and Administrators), as
    /// the offline removal judges it.
    fn put_back_cpu_cap(&self, data_dir: &Path) -> CapPutBack {
        let plan = gt_engine::PlatformPowerPlan::writing();
        cpu_cap_left::from_engine(gt_engine::cpu_cap::settle_left_behind(
            data_dir,
            &Trust::machine(),
            &plan,
        ))
    }

    /// Only reads: Safe Mode from Windows, then `get_system` and
    /// `get_override` on the service's pipe at the identification level.
    fn driver_outlook(&self) -> Outlook {
        unload::outlook(gt_platform::is_safe_mode(), || {
            Ok(Box::new(pipe::Service::connect(pipe::Level::Identification)?))
        })
    }

    /// **RELOADS THE GRAPHICS DRIVER**, through the service: the removal and
    /// the reload of `override remove --now --yes`, on a connection at the
    /// impersonation level, which the `override` level needs.
    ///
    /// The service is asked on a thread of its own and waited for no longer
    /// than [`UNLOAD_LIMIT`]: a read of the pipe has no limit of its own, and
    /// a service that never answers must not hold uninstall before the stop
    /// (review, 2026-12-08). A thread left behind ends with the pipe, when
    /// the service is stopped, or with this process.
    fn unload_driver(&self, gpu: &str) -> Unloaded {
        let gpu = gpu.to_owned();
        let (tell, told) = std::sync::mpsc::channel();
        let asked = std::thread::Builder::new().name("unload-driver".to_owned()).spawn(move || {
            let connect = || -> Result<Box<dyn Source>, CliError> {
                Ok(Box::new(pipe::Service::connect(pipe::Level::Impersonation)?))
            };
            // Nobody listens any more once the limit has passed.
            let _ = tell.send(unload::unload(connect, &mut Unseen(wait::Service::new()), &gpu));
        });
        if let Err(error) = asked {
            return Unloaded::NotDone { why: format!("the request could not be begun ({error})") };
        }
        match told.recv_timeout(UNLOAD_LIMIT) {
            Ok(unloaded) => unloaded,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Unloaded::NotDone {
                why: format!("the service did not answer within {} s", UNLOAD_LIMIT.as_secs()),
            },
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Unloaded::NotDone { why: "the request ended without an answer".to_owned() }
            }
        }
    }
}

/// The longest uninstall waits for the removal and the reload through the
/// service: the two requests, the wait for the reload's end
/// ([`wait::WAIT_LIMIT`], ninety seconds) and the connections in between.
const UNLOAD_LIMIT: Duration = Duration::from_secs(150);

/// The world of the wait for a reload, without its note on standard error:
/// uninstall says what came of the reload in one line, and that line is
/// all it says of it.
struct Unseen(wait::Service);

impl wait::World for Unseen {
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError> {
        self.0.connect()
    }

    fn now(&self) -> Duration {
        self.0.now()
    }

    fn sleep(&mut self, pause: Duration) {
        self.0.sleep(pause);
    }

    fn note(&mut self, _line: &str) {}
}

/// The registration of deletions at the next restart, through Windows
/// itself. **REGISTERS A DELETION WITH WINDOWS**: `MoveFileExW` with no new
/// name and `MOVEFILE_DELAY_UNTIL_REBOOT` (Microsoft Learn, "MoveFileExW
/// function": the file is deleted when Windows restarts, the entries are
/// carried out in the order given, a folder is removed only if it is empty
/// then, and the call needs administrator rights). No test uses this.
pub struct RealAtRestart;

impl AtRestart for RealAtRestart {
    fn delete_at_restart(&self, path: &Path) -> Result<(), String> {
        let wide = HSTRING::from(path.as_os_str());
        // SAFETY: `wide` is a NUL-terminated string that outlives the call,
        // which only reads it; a null new name means "delete".
        unsafe { MoveFileExW(&wide, PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) }
            .map_err(|e| e.message().to_string())
    }
}

/// The entry under "Installed apps" in `HKEY_LOCAL_MACHINE`, through
/// `gt_platform::installed_apps` with its uninstall key. Writing and
/// removing **WRITE THE REGISTRY**; no test uses this.
pub struct RealInstalledApps;

impl InstalledApps for RealInstalledApps {
    fn key_name(&self) -> String {
        format!(r"{}\{}", Root::LocalMachine.name(), installed_apps::UNINSTALL_KEY_PATH)
    }

    fn read(&self) -> Result<Option<Vec<(String, RegData)>>, String> {
        installed_apps::read_values(Root::LocalMachine, installed_apps::UNINSTALL_KEY_PATH)
            .map_err(|e| e.to_string())
    }

    fn write(&self, entry: &UninstallEntry) -> Result<(), String> {
        let values = entry.values();
        installed_apps::write_values(Root::LocalMachine, installed_apps::UNINSTALL_KEY_PATH, &values)
            .map_err(|e| e.to_string())
    }

    fn remove(&self) -> Result<bool, String> {
        installed_apps::delete_key(Root::LocalMachine, installed_apps::UNINSTALL_KEY_PATH)
            .map_err(|e| e.to_string())
    }

    fn remove_overlay_start(&self) -> Result<bool, String> {
        let (path, name) = (installed_apps::RUN_KEY_PATH, gt_platform::OVERLAY_RUN_VALUE);
        installed_apps::delete_value(Root::CurrentUser, path, name).map_err(|e| e.to_string())
    }
}

/// The hooks against the real machine.
pub struct RealHooks {
    /// The pipe the service listens on.
    pipe_name: String,
    /// How long an answer on the pipe is waited for.
    answer_limit: Duration,
    /// Whether the lines of progress are printed (not when the action's
    /// output is one JSON object).
    print: bool,
}

impl RealHooks {
    /// The hooks for this machine: the service's own pipe name, and 5 s for
    /// an answer on it.
    pub fn machine() -> Self {
        Self { pipe_name: gt_ipc::PIPE_NAME.to_owned(), answer_limit: ANSWER_LIMIT, print: true }
    }

    /// [`RealHooks::machine`] that prints no lines of progress, for an
    /// action whose output is one JSON object.
    pub fn quiet() -> Self {
        Self { print: false, ..Self::machine() }
    }

    /// Opens the pipe at the identification level, which is enough for
    /// everything `gputuner service` asks. Nothing is written.
    fn open_pipe(&self) -> std::io::Result<File> {
        pipe::open_named(&self.pipe_name, pipe::Level::Identification)
    }
}

impl Process for ProcessWatch {
    fn wait_exit(&self, timeout: Duration) -> bool {
        ProcessWatch::wait_exit(self, timeout)
    }

    fn image_path(&self) -> Option<PathBuf> {
        ProcessWatch::image_path(self)
    }
}

impl Hooks for RealHooks {
    fn say(&self, line: &str) {
        if self.print {
            // Not `println!`, which ends the process when the line cannot be
            // written: the program that started an install or an uninstall
            // and reads its output may be gone (the remove program's limit
            // passed and its page was closed), and an action that has begun
            // is finished rather than left half done (review, 2026-12-08).
            use std::io::Write as _;
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    }

    fn unix_ms(&self) -> u64 {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    }

    fn pipe(&self) -> PipeState {
        match self.open_pipe() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => PipeState::Free,
            Err(e) => PipeState::InUse(e.to_string()),
            // The connection is closed again at once; nothing is written.
            Ok(connection) => match pipe::peer_of(&connection) {
                Ok(peer) => PipeState::Served(peer),
                Err(reason) => PipeState::InUse(reason),
            },
        }
    }

    fn open_process(&self, pid: u32) -> Result<Box<dyn Process>, String> {
        match ProcessWatch::open(pid) {
            Ok(watch) => Ok(Box::new(watch)),
            Err(e) => Err(e.to_string()),
        }
    }

    fn connect(&self) -> Result<Box<dyn Session>, ConnectError> {
        match self.open_pipe() {
            Ok(connection) => Ok(Box::new(RealSession {
                pipe: connection,
                next_id: 1,
                answer_limit: self.answer_limit,
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ConnectError::NoPipe),
            Err(e) => Err(ConnectError::Failed(e.to_string())),
        }
    }
}

/// [`RealHooks`] whose lines of progress go to `say` instead of standard
/// output: for a removal nobody watches, whose lines belong in the log.
pub struct SayingHooks<'a> {
    /// Everything but the lines.
    pub machine: RealHooks,
    /// Where each line goes.
    pub say: &'a dyn Fn(&str),
}

impl Hooks for SayingHooks<'_> {
    fn say(&self, line: &str) {
        (self.say)(line);
    }

    fn unix_ms(&self) -> u64 {
        self.machine.unix_ms()
    }

    fn pipe(&self) -> PipeState {
        self.machine.pipe()
    }

    fn open_process(&self, pid: u32) -> Result<Box<dyn Process>, String> {
        self.machine.open_process(pid)
    }

    fn connect(&self) -> Result<Box<dyn Session>, ConnectError> {
        self.machine.connect()
    }
}

/// A connection to the service's pipe at the identification level.
struct RealSession {
    pipe: File,
    next_id: u64,
    answer_limit: Duration,
}

/// What one call gave: the result, the service's own refusal, or why there
/// was no answer.
enum Answer {
    Result(Value),
    Refused(ErrorCode, String),
    Lost(String),
}

/// A limit for a message: whole seconds as "5 s", anything else in
/// milliseconds.
fn limit_text(limit: Duration) -> String {
    if limit.subsec_nanos() == 0 {
        format!("{} s", limit.as_secs())
    } else {
        format!("{} ms", limit.as_millis())
    }
}

impl RealSession {
    /// Sends one request and waits at most the answer limit for its
    /// response. A blocking pipe read cannot time out, so a helper thread
    /// does the exchange and this one watches the clock. A helper that got
    /// no answer stays blocked until the pipe closes or this program ends,
    /// which it does soon; the connection is not used again after that.
    fn call(&mut self, method: Method, params: Value) -> Answer {
        let id = self.next_id;
        self.next_id += 1;
        let mut connection = match self.pipe.try_clone() {
            Ok(connection) => connection,
            Err(e) => return Answer::Lost(e.to_string()),
        };
        let (tx, rx) = mpsc::channel();
        let helper = std::thread::Builder::new().name("gt-service-call".into()).spawn(move || {
            let _ = tx.send(pipe::exchange(&mut connection, id, method, params));
        });
        if let Err(e) = helper {
            return Answer::Lost(format!("a thread for the call could not be started: {e}"));
        }
        match rx.recv_timeout(self.answer_limit) {
            Ok(Ok(Ok(result))) => Answer::Result(result),
            Ok(Ok(Err(refusal))) => Answer::Refused(refusal.code, refusal.message),
            Ok(Err(e)) => Answer::Lost(e.to_string()),
            Err(_) => Answer::Lost(format!(
                "no answer to '{}' within {}",
                method.name(),
                limit_text(self.answer_limit)
            )),
        }
    }
}

/// A text the service sent, made safe to print; `None` when it sent none.
fn sent_text(value: &Value) -> Option<String> {
    value.as_str().map(text::printable)
}

/// One line for a GPU of a `get_system` result: its name, id and backend.
/// A GPU whose driver reports no name is listed by its id.
fn gpu_line(gpu: &Value) -> String {
    let shown = |value: &Value| sent_text(value).unwrap_or_else(|| "unknown".to_owned());
    let (id, backend) = (shown(&gpu["identity"]["id"]), shown(&gpu["backend"]));
    match sent_text(&gpu["identity"]["name"]) {
        Some(name) => format!("{name} ({id}, {backend} backend)"),
        None => format!("a GPU that reports no name ({id}, {backend} backend)"),
    }
}

/// What a `hello` result says about the service.
fn hello_info(result: &Value) -> HelloInfo {
    HelloInfo {
        protocol_version: result["protocol_version"].as_u64(),
        service_version: sent_text(&result["service_version"]),
        build: sent_text(&result["build"]),
    }
}

/// One line per GPU of a `get_system` result.
fn gpu_lines(result: &Value) -> Vec<String> {
    result["gpus"].as_array().map_or(&[][..], Vec::as_slice).iter().map(gpu_line).collect()
}

/// A refusal by the service, for a message.
fn refusal(method: Method, message: &str) -> String {
    format!("the service refused '{}': {}", method.name(), text::printable(message))
}

impl Session for RealSession {
    fn peer(&self) -> Result<PipePeer, String> {
        pipe::peer_of(&self.pipe)
    }

    fn hello(&mut self) -> Result<HelloInfo, String> {
        // The name is for the service's log: this is install checking it.
        let params = json!({
            "protocol_version": gt_ipc::PROTOCOL_VERSION,
            "client": concat!("gputuner-cli ", env!("CARGO_PKG_VERSION"), " (service install)"),
        });
        match self.call(Method::Hello, params) {
            Answer::Result(result) => Ok(hello_info(&result)),
            Answer::Refused(_, message) => Err(refusal(Method::Hello, &message)),
            Answer::Lost(reason) => Err(reason),
        }
    }

    fn discovery(&mut self) -> Result<Option<Vec<String>>, String> {
        match self.call(Method::GetSystem, json!({})) {
            Answer::Result(result) => Ok(Some(gpu_lines(&result))),
            Answer::Refused(ErrorCode::Starting, _) => Ok(None),
            Answer::Refused(_, message) => Err(refusal(Method::GetSystem, &message)),
            Answer::Lost(reason) => Err(reason),
        }
    }
}

#[cfg(test)]
mod tests;

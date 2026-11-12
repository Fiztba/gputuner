//! The values this crate reads from and writes to the service control
//! manager, as plain Rust types.
//!
//! References (Microsoft Learn):
//! - `SERVICE_STATUS_PROCESS`: states, exit codes, and when the process id is
//!   valid.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_status_process>
//! - `QUERY_SERVICE_CONFIGW`: service types, start types, error control.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-query_service_configw>
//! - `SERVICE_FAILURE_ACTIONSW` and `SC_ACTION`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_failure_actionsw>
//! - `CreateServiceW`: the binary path must be quoted when it holds a space;
//!   service names take no slash or backslash and at most 256 characters.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-createservicew>

use std::fmt;
use std::path::{Path, PathBuf};

use crate::error::SvcError;

/// `SERVICE_WIN32_OWN_PROCESS`: a service that runs in a process of its own.
pub const TYPE_OWN_PROCESS: u32 = 0x10;
/// `SERVICE_INTERACTIVE_PROCESS`: a flag that can accompany the type.
pub const TYPE_INTERACTIVE_FLAG: u32 = 0x100;
/// `SERVICE_ERROR_NORMAL`: a failed start at boot is logged and boot goes on.
pub const ERROR_CONTROL_NORMAL: u32 = 1;
/// The account name Windows reports for a service that runs as LocalSystem.
pub const LOCAL_SYSTEM_ACCOUNT: &str = "LocalSystem";

/// The longest service name and display name Windows takes, in UTF-16 units.
const MAX_NAME_UNITS: usize = 256;

/// What a service is doing (`dwCurrentState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// `SERVICE_STOPPED`
    Stopped,
    /// `SERVICE_START_PENDING`
    StartPending,
    /// `SERVICE_STOP_PENDING`
    StopPending,
    /// `SERVICE_RUNNING`
    Running,
    /// `SERVICE_CONTINUE_PENDING`
    ContinuePending,
    /// `SERVICE_PAUSE_PENDING`
    PausePending,
    /// `SERVICE_PAUSED`
    Paused,
    /// A value Windows does not document; kept as read.
    Other(u32),
}

impl State {
    /// The state for a `dwCurrentState` value.
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            1 => Self::Stopped,
            2 => Self::StartPending,
            3 => Self::StopPending,
            4 => Self::Running,
            5 => Self::ContinuePending,
            6 => Self::PausePending,
            7 => Self::Paused,
            other => Self::Other(other),
        }
    }

    /// The `dwCurrentState` value of this state.
    pub fn raw(self) -> u32 {
        match self {
            Self::Stopped => 1,
            Self::StartPending => 2,
            Self::StopPending => 3,
            Self::Running => 4,
            Self::ContinuePending => 5,
            Self::PausePending => 6,
            Self::Paused => 7,
            Self::Other(raw) => raw,
        }
    }

    /// Whether Windows promises that the process id it reports is the
    /// service's: only while running, pausing, paused or continuing.
    pub fn process_id_is_valid(self) -> bool {
        matches!(self, Self::Running | Self::PausePending | Self::Paused | Self::ContinuePending)
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("stopped"),
            Self::StartPending => f.write_str("start pending"),
            Self::StopPending => f.write_str("stop pending"),
            Self::Running => f.write_str("running"),
            Self::ContinuePending => f.write_str("continue pending"),
            Self::PausePending => f.write_str("pause pending"),
            Self::Paused => f.write_str("paused"),
            Self::Other(raw) => write!(f, "in the unknown state {raw}"),
        }
    }
}

/// The run-time status of a service (`SERVICE_STATUS_PROCESS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// What the service is doing.
    pub state: State,
    /// The service's process, present only in a state where Windows promises
    /// the number is valid (see [`State::process_id_is_valid`]) and it is
    /// not zero. Use this one to open or compare a process.
    pub process_id: Option<u32>,
    /// The process id Windows reports while a start or stop is pending. It
    /// "may not be valid" then, so it is for messages only (a start that
    /// never finishes is reported with it) and never for acting on a
    /// process. `None` in every other state.
    pub pending_process_id: Option<u32>,
    /// `dwWin32ExitCode`: 0 for no error, 1066 when the service gave a code
    /// of its own, 1077 when it never ran since Windows started.
    pub win32_exit_code: u32,
    /// `dwServiceSpecificExitCode`: the service's own code. It means
    /// something only when `win32_exit_code` is 1066.
    pub service_exit_code: u32,
    /// `dwCheckPoint`: rises while a pending start or stop makes progress.
    pub checkpoint: u32,
    /// `dwWaitHint`: how long the service expects a pending step to take.
    pub wait_hint_ms: u32,
}

impl fmt::Display for Status {
    /// The state and, where one is known, the process id: "running, process
    /// id 1234" or "start pending, process id 1234 as last reported".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.state)?;
        match (self.process_id, self.pending_process_id) {
            (Some(id), _) => write!(f, ", process id {id}"),
            (None, Some(id)) => write!(f, ", process id {id} as last reported"),
            (None, None) => Ok(()),
        }
    }
}

/// When a service is started (`dwStartType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartType {
    /// `SERVICE_BOOT_START` (drivers only).
    Boot,
    /// `SERVICE_SYSTEM_START` (drivers only).
    System,
    /// `SERVICE_AUTO_START`: started with Windows.
    Automatic,
    /// `SERVICE_DEMAND_START`: started when asked.
    Manual,
    /// `SERVICE_DISABLED`: cannot be started.
    Disabled,
    /// A value Windows does not document; kept as read.
    Other(u32),
}

impl StartType {
    /// The start type for a `dwStartType` value.
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Boot,
            1 => Self::System,
            2 => Self::Automatic,
            3 => Self::Manual,
            4 => Self::Disabled,
            other => Self::Other(other),
        }
    }

    /// The `dwStartType` value of this start type.
    pub fn raw(self) -> u32 {
        match self {
            Self::Boot => 0,
            Self::System => 1,
            Self::Automatic => 2,
            Self::Manual => 3,
            Self::Disabled => 4,
            Self::Other(raw) => raw,
        }
    }
}

impl fmt::Display for StartType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boot => f.write_str("boot"),
            Self::System => f.write_str("system"),
            Self::Automatic => f.write_str("automatic"),
            Self::Manual => f.write_str("manual"),
            Self::Disabled => f.write_str("disabled"),
            Self::Other(raw) => write!(f, "unknown ({raw})"),
        }
    }
}

/// One step of what Windows does when a service fails (`SC_ACTION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureAction {
    /// `SC_ACTION_NONE`: do nothing.
    None,
    /// `SC_ACTION_RESTART`: start the service again after the delay.
    Restart {
        /// Delay before the restart.
        delay_ms: u32,
    },
    /// `SC_ACTION_REBOOT`: restart Windows. Read for `status`; never written.
    Reboot {
        /// Delay before the restart of Windows.
        delay_ms: u32,
    },
    /// `SC_ACTION_RUN_COMMAND`: run the failure command. Read for `status`;
    /// never written.
    RunCommand {
        /// Delay before the command runs.
        delay_ms: u32,
    },
    /// An action type this crate does not know; kept as read so that
    /// `status` can show it. Never written.
    Other {
        /// The `SC_ACTION_TYPE` value.
        kind: u32,
        /// The delay stored with it.
        delay_ms: u32,
    },
}

impl fmt::Display for FailureAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("do nothing"),
            Self::Restart { delay_ms } => write!(f, "restart after {}", Delay(*delay_ms)),
            Self::Reboot { delay_ms } => write!(f, "restart Windows after {}", Delay(*delay_ms)),
            Self::RunCommand { delay_ms } => {
                write!(f, "run the failure command after {}", Delay(*delay_ms))
            }
            Self::Other { kind, delay_ms } => {
                write!(f, "unknown action {kind} after {}", Delay(*delay_ms))
            }
        }
    }
}

/// A delay in milliseconds, written as whole seconds where it is one.
struct Delay(u32);

impl fmt::Display for Delay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_multiple_of(1000) {
            write!(f, "{} s", self.0 / 1000)
        } else {
            write!(f, "{} ms", self.0)
        }
    }
}

/// What Windows does when a service fails (`SERVICE_FAILURE_ACTIONSW` plus
/// `SERVICE_FAILURE_ACTIONS_FLAG`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureActions {
    /// Seconds without a failure after which the failure count starts again
    /// at zero.
    pub reset_period_s: u32,
    /// The action for the first, second, ... failure. The last one repeats.
    pub actions: Vec<FailureAction>,
    /// The command a `RunCommand` action runs, when one is stored.
    pub command: Option<String>,
    /// The message shown before a `Reboot` action, when one is stored.
    pub reboot_message: Option<String>,
    /// Whether the actions also apply when the service stops itself with an
    /// error code, not only when its process dies. As read: `None` when
    /// Windows would not say. As a request to write: `None` leaves the
    /// setting as it is.
    pub on_error_stop: Option<bool>,
}

impl FailureActions {
    /// No failure actions at all: what a registration holds after they were
    /// cleared.
    pub fn none() -> Self {
        Self {
            reset_period_s: 0,
            actions: Vec::new(),
            command: None,
            reboot_message: None,
            on_error_stop: Some(false),
        }
    }
}

/// A service's registration as the service control manager stores it. It is
/// what the service will use at its next start, which is not necessarily
/// what the running process was started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// `dwServiceType` as stored.
    pub service_type: u32,
    /// Whether the type, the interactive flag aside, is exactly "a service
    /// with a process of its own".
    pub own_process: bool,
    /// When the service is started.
    pub start_type: StartType,
    /// Whether an automatic start is delayed. `None` when Windows would not
    /// say.
    pub delayed_start: Option<bool>,
    /// `dwErrorControl` as stored (1 is normal).
    pub error_control: u32,
    /// The program path exactly as stored, with its quotes and arguments.
    pub binary_path: String,
    /// The account the service runs as ("LocalSystem" for LocalSystem).
    pub account: String,
    /// The display name.
    pub display_name: String,
    /// The description, when there is one and it could be read.
    pub description: Option<String>,
    /// Services and groups (prefixed with `+`) that must start first.
    pub dependencies: Vec<String>,
    /// The load-order group; empty for none.
    pub load_order_group: String,
    /// How many triggers the service has. `None` when Windows would not say.
    pub trigger_count: Option<u32>,
    /// The failure actions. `None` when they could not be read; a service
    /// without any reads as `Some` with an empty list.
    pub failure_actions: Option<FailureActions>,
}

/// What install writes: the service's name, display name, description and
/// the program it runs. Every other field of the registration is fixed (see
/// [`Desired::registration`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desired {
    /// The service name (the key, not the display name).
    pub name: String,
    /// The display name.
    pub display_name: String,
    /// The description; empty for none.
    pub description: String,
    /// Full path of the installed service program.
    pub program: PathBuf,
}

impl Desired {
    /// The registration install writes for this request: own process;
    /// automatic start, not delayed; error control normal; LocalSystem; the
    /// quoted program path and no arguments; no load-order group; no
    /// dependencies; no triggers; the display name and description; no
    /// failure actions, command or reboot message (install sets the failure
    /// actions later, as its last step).
    pub fn registration(&self) -> Registration {
        Registration {
            service_type: TYPE_OWN_PROCESS,
            own_process: true,
            start_type: StartType::Automatic,
            delayed_start: Some(false),
            error_control: ERROR_CONTROL_NORMAL,
            binary_path: quote_program_path(&self.program),
            account: LOCAL_SYSTEM_ACCOUNT.to_string(),
            display_name: self.display_name.clone(),
            description: (!self.description.is_empty()).then(|| self.description.clone()),
            dependencies: Vec::new(),
            load_order_group: String::new(),
            trigger_count: Some(0),
            failure_actions: Some(FailureActions::none()),
        }
    }

    /// Refuses a request Windows would misread: an empty or over-long name,
    /// a name with a slash or backslash, text with a NUL character, a
    /// program path that is not a full path or that holds a quote (which
    /// would end the quoting and turn the rest into arguments).
    pub fn validate(&self) -> Result<(), SvcError> {
        let invalid = |what| Err(SvcError::InvalidInput { what });
        let units = |text: &str| text.encode_utf16().count();
        if self.name.is_empty()
            || units(&self.name) > MAX_NAME_UNITS
            || self.name.contains(['/', '\\', '\0'])
        {
            return invalid(
                "The service name is empty, longer than 256 characters, or holds a slash, \
                 a backslash or a NUL character.",
            );
        }
        if self.display_name.is_empty()
            || units(&self.display_name) > MAX_NAME_UNITS
            || self.display_name.contains('\0')
        {
            return invalid(
                "The display name is empty, longer than 256 characters, or holds a NUL \
                 character.",
            );
        }
        if self.description.contains('\0') {
            return invalid("The description holds a NUL character.");
        }
        let program = self.program.as_os_str().to_string_lossy();
        if !self.program.is_absolute() {
            return invalid("The service program must be given as a full path.");
        }
        if program.contains(['"', '\0']) {
            return invalid("The path of the service program holds a quote or a NUL character.");
        }
        Ok(())
    }
}

/// The program path as it is registered: always inside double quotes, with
/// no arguments. The quotes keep Windows from reading a path with a space
/// as a shorter program plus arguments.
pub fn quote_program_path(path: &Path) -> String {
    format!("\"{}\"", path.as_os_str().to_string_lossy())
}

/// Whether `account` names LocalSystem the way Windows stores it.
pub(crate) fn is_local_system(account: &str) -> bool {
    account.eq_ignore_ascii_case(LOCAL_SYSTEM_ACCOUNT)
        || account.eq_ignore_ascii_case(".\\LocalSystem")
}

/// Whether a `dwServiceType` value, the interactive flag aside, is exactly
/// "a service with a process of its own".
pub(crate) fn is_own_process(service_type: u32) -> bool {
    service_type & !TYPE_INTERACTIVE_FLAG == TYPE_OWN_PROCESS
}

#[cfg(test)]
mod tests;

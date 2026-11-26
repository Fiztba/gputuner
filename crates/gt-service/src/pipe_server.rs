//! Named-pipe server: accepts local clients on [`gt_ipc::PIPE_NAME`], reads
//! length-prefixed JSON requests and answers them from the engine in the
//! [`EngineSlot`].
//!
//! - `security`: who owns the pipe and who may connect.
//! - `pipe`: one instance of the pipe, with every wait bounded.
//! - `accept`: claiming the name, and the loop that hands clients to
//!   sessions without ever being without an instance of the pipe.
//! - `session`: one client: who it is, its requests, its event stream.
//! - `dispatch`: what each method answers.
//! - `tuning`: the four tuning methods, and the log line of every apply and
//!   revert.
//! - `profiles`: the four profile methods, and the log line of every profile
//!   stored, deleted and kept.
//! - `power`: `get_power_policies`, which reads the power policies afresh.
//! - `ceiling`: `get_override`, `plan_override`, `put_firmware_image`,
//!   which takes a firmware image in pieces (put together in `image`) and
//!   hands it to the engine, `apply_override`, `remove_override` and
//!   `remove_foreign_override`, which write the GPU's driver key through
//!   the engine, `keep_override` and `set_allow_unvalidated_overrides`.
//! - `cpu_cap`: `get_cpu_cap`, and `set_cpu_cap` and `clear_cpu_cap`,
//!   which write the power plan through the engine.
//! - `budget`: `get_budget`, and `start_calibration` and
//!   `cancel_calibration`, which keep every core busy and write the power
//!   plan through the engine, `set_budget_enabled`, which writes the power
//!   plan when it switches the budget off, and `set_system_reserve` and
//!   `set_total_draw_limit`.
//! - `history`: fitting history results into one frame, and turning what
//!   the engine publishes into events.
//!
//! Two methods change hardware, `apply` and `revert`, and three the
//! registry, `apply_override`, `remove_override` and
//! `remove_foreign_override` (the GPU's driver key, for `override` clients
//! only), and two the power plan, `set_cpu_cap` and `clear_cpu_cap` (the
//! mains cap on the processor's frequency, for `tune` clients), and two
//! keep every core busy and the power plan's cap at its floor for a while,
//! `start_calibration` and `cancel_calibration` (for `configure` clients),
//! and one switches the adapter power budget on or off,
//! `set_budget_enabled` (for `configure` clients; switching off takes the
//! budget's cap away), and only through the engine in use, which
//! validates, journals or saves first and reads back. Nine
//! change the service's own files and nothing else: `set_adapter_rating`
//! (the settings), `set_system_reserve` and `set_total_draw_limit` (the
//! budget's numbers), `put_profile`, `delete_profile` and `keep` (the
//! profiles), and, for `override` clients only, `put_firmware_image` (the
//! app's copy of a firmware image), `keep_override` (the override journal)
//! and `set_allow_unvalidated_overrides` (the settings). The service's own
//! watch also writes the power limit while a power ceiling is in force
//! (the hold, see [`crate::applied`]), and the power plan when it moves or
//! puts back the cap, and when the adapter power budget's clamp moves its
//! cap. Every other method only reads. Before a
//! connection's first request is answered the client's token is read (see
//! [`crate::access`]); each method is then allowed or refused by the access
//! level it needs.
//!
//! While it runs the server always holds one listening instance of the
//! pipe, so the name never becomes free for another process to take: the
//! next instance is created before a connected one is handed to its
//! session, and at the client limit the listening instance itself answers
//! `busy` and listens again.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

use crate::slot::EngineSlot;
use crate::stop::Stop;

mod accept;
mod budget;
mod ceiling;
mod cpu_cap;
mod dispatch;
mod history;
mod image;
mod pipe;
mod power;
mod profiles;
mod security;
mod session;
mod tuning;

#[cfg(test)]
pub use accept::claim_with;
pub use accept::{claim, ClaimError, Listener};
#[cfg(test)]
pub use pipe::Pipe;
#[cfg(test)]
pub use security::{pipe_sddl, Descriptor};
pub use session::{live_identify, Identify};
/// The request `reload_driver` without a session, for the supervisor's tests.
#[cfg(test)]
pub(crate) use ceiling::reload::reload_driver;

/// How often blocked waits wake up to look at the stop flag, in
/// milliseconds. Also the pace of the accept loop's tick.
pub const POLL_MS: u32 = 200;
/// Kernel buffer size requested for each direction of the pipe.
const PIPE_BUFFER_BYTES: u32 = 64 * 1024;

/// What every method but `hello` answers until the first hardware discovery
/// has finished (the text of `schemas/error.starting.response.json`).
pub const STARTING_MESSAGE: &str = "the service is still finding the hardware; try again shortly";
/// What a connection beyond the client limit is answered (the text of
/// `schemas/error.busy.response.json`).
pub const BUSY_MESSAGE: &str = "every client slot of the service is taken; try again shortly";

/// The limits the server keeps. [`Limits::default`] is the contract; tests
/// shorten the waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Clients served at any one time. A connection beyond it is answered
    /// `busy` and closed.
    pub max_clients: u32,
    /// How long a client has to send its first request after connecting.
    pub first_request: Duration,
    /// How long a client without a subscription may send nothing after
    /// that.
    pub idle: Duration,
    /// How long one write may wait for the client to read.
    pub write: Duration,
    /// How long a connection that is being closed waits for the client to
    /// take the last answer.
    pub linger: Duration,
    /// How long a pipe name held by another process is tried for at start.
    pub claim_wait: Duration,
    /// How long sessions get to leave when the service stops.
    pub sessions_leave: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_clients: 16,
            first_request: Duration::from_secs(5),
            idle: Duration::from_secs(120),
            write: Duration::from_secs(5),
            linger: Duration::from_secs(1),
            claim_wait: Duration::from_secs(10),
            sessions_leave: Duration::from_secs(2),
        }
    }
}

/// The sessions of one server: how many are live, and the means to make
/// all of them leave.
#[derive(Debug, Default)]
pub struct Sessions {
    live: AtomicU32,
    /// Moves on whenever every session is told to leave. A session belongs
    /// to the epoch in which its client connected.
    epoch: AtomicU64,
}

impl Sessions {
    /// No sessions.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many sessions are live: from the moment a client is handed to
    /// its thread until that thread has closed its pipe instance.
    pub fn live(&self) -> u32 {
        self.live.load(Ordering::Acquire)
    }

    /// The current epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    /// Tells every connected client's session to leave. Clients that
    /// connect afterwards are not affected. Used when the engine is
    /// replaced, so that clients reconnect and read the system again.
    pub fn disconnect_all(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Waits until no session is live, at most `limit`. Returns whether
    /// they have all gone.
    pub fn wait_until_empty(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if self.live() == 0 {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// One of the client places, given back when dropped.
struct LiveSlot(Arc<Sessions>);

impl LiveSlot {
    fn take(sessions: &Arc<Sessions>) -> Self {
        sessions.live.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(sessions))
    }
}

impl Drop for LiveSlot {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What the accept loop and every session share.
pub struct Context {
    /// Where the engine in use is found.
    pub slot: Arc<EngineSlot>,
    /// The service's stop state.
    pub stop: Arc<Stop>,
    /// The live sessions.
    pub sessions: Arc<Sessions>,
    /// Says who a client is.
    pub identify: Arc<Identify>,
    /// The limits in force.
    pub limits: Limits,
    /// The watch over the display adapters, through which `reload_driver`
    /// restarts one.
    pub adapters: Arc<crate::adapters::Adapters>,
}

/// Why the server could not start or keep accepting clients.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// The security descriptor for the pipe could not be built.
    #[error("could not build the pipe security descriptor: {0}")]
    Security(#[source] windows::core::Error),
    /// The account this process runs as could not be read, so the pipe's
    /// security descriptor cannot be decided.
    #[error("could not read the account the service runs as: {0}")]
    Account(String),
    /// A pipe instance could not be created.
    #[error("could not create an instance of pipe {name}: {source}")]
    CreatePipe {
        /// The pipe name.
        name: String,
        /// The OS error.
        #[source]
        source: windows::core::Error,
    },
    /// Waiting for a client kept failing on the listening instance.
    #[error("waiting for a client on pipe {name} keeps failing: {source}")]
    Accept {
        /// The pipe name.
        name: String,
        /// The newest OS error.
        #[source]
        source: windows::core::Error,
    },
}

impl ServerError {
    /// Whether creating the first instance failed because the name is in
    /// use: with `FILE_FLAG_FIRST_PIPE_INSTANCE` Windows answers "access
    /// denied" when another process already has an instance of the pipe
    /// (and "pipe busy" when that pipe is at its instance limit).
    pub fn is_name_held(&self) -> bool {
        match self {
            Self::CreatePipe { source, .. } => [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY]
                .iter()
                .any(|code| source.code() == code.to_hresult()),
            _ => false,
        }
    }
}

#[cfg(test)]
mod budget_clamp_tests;
#[cfg(test)]
mod budget_guard_tests;
#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod cpu_cap_tests;
#[cfg(test)]
mod limit_tests;
#[cfg(test)]
mod power_tests;
#[cfg(test)]
mod profile_fault_tests;
#[cfg(test)]
mod profile_tests;
#[cfg(test)]
mod system_tests;
#[cfg(test)]
mod swap_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod tuning_current_tests;
#[cfg(test)]
mod tuning_fault_tests;
#[cfg(test)]
mod tuning_power_tests;
#[cfg(test)]
mod tuning_raised_tests;
#[cfg(test)]
mod tuning_tests;
#[cfg(test)]
pub(crate) mod wire_tests;

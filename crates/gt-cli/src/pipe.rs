//! Client side of the service pipe: length-prefixed JSON over a byte stream.
//!
//! Any local process may create the pipe name while the service is not
//! running. So the client decides how much of its identity the server may
//! use, and looks at who serves the pipe before it writes anything:
//!
//! - The pipe is opened at the identification level: the server can see who
//!   the client is and cannot act as it. Only a command that changes the
//!   service's settings (`adapter set`, `adapter clear`) or a GPU's settings
//!   (`tune set`, `tune revert`) opens it at the impersonation level, which
//!   the service needs to decide whether the caller may configure or tune.
//! - Before the first write the pipe's owner is read on the connected
//!   handle. It must be SYSTEM, Administrators or this user's own account;
//!   otherwise the pipe is closed and nothing is sent.
//!
//! References (Microsoft Learn):
//! - Impersonation levels; `SECURITY_SQOS_PRESENT`, `SECURITY_IDENTIFICATION`
//!   and `SECURITY_IMPERSONATION` in `CreateFileW` (std's
//!   `security_qos_flags` adds the first).
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/impersonation-levels>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsHandle;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gt_ipc::{
    ErrorCode, Method, Request, ServerMessage, PIPE_NAME, SYSTEM_TELEMETRY_EVENT, TELEMETRY_EVENT,
};
use gt_platform::pipe_peer::{is_trusted_pipe_owner, pipe_peer, PipePeer};
use serde_json::{json, Value};

use crate::source::{CliError, OnSample, Sampled, Source};

/// Win32 `ERROR_PIPE_BUSY`: every pipe instance is serving another client.
const ERROR_PIPE_BUSY: i32 = 231;
/// `SECURITY_IDENTIFICATION`: the server may learn who the client is.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
/// `SECURITY_IMPERSONATION`: the server may act as the client on this
/// computer.
const SECURITY_IMPERSONATION: u32 = 0x0002_0000;

/// How often a call is repeated while the service answers `starting`.
pub const STARTING_RETRY: Duration = Duration::from_millis(250);
/// How long a call waits in all for a service that answers `starting`.
pub const STARTING_LIMIT: Duration = Duration::from_secs(30);

/// How much of its identity the client offers the pipe's server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The server can see who the client is. Enough for everything that
    /// only reads.
    Identification,
    /// The server can act as the client on this computer, which the service
    /// needs for a method of the `configure` or the `tune` level.
    Impersonation,
}

/// Opens the client end of the service's pipe at `level`. Nothing is
/// written. A missing pipe is `ErrorKind::NotFound`. While every instance is
/// busy the open is repeated for up to two seconds.
pub fn open(level: Level) -> std::io::Result<File> {
    open_named(PIPE_NAME, level)
}

/// [`open`] for the pipe called `name`.
pub fn open_named(name: &str, level: Level) -> std::io::Result<File> {
    let flags = match level {
        Level::Identification => SECURITY_IDENTIFICATION,
        Level::Impersonation => SECURITY_IMPERSONATION,
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match OpenOptions::new().read(true).write(true).security_qos_flags(flags).open(name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

/// Who owns the pipe behind `pipe` and which process serves it, read on the
/// connected handle without writing to it.
pub fn peer_of(pipe: &File) -> Result<PipePeer, String> {
    pipe_peer(pipe.as_handle()).map_err(|e| e.to_string())
}

/// The process id of a pipe's server for a message.
pub fn server_text(peer: &PipePeer) -> String {
    peer.server_pid.map_or_else(|| "an unknown process".to_owned(), |pid| format!("process {pid}"))
}

/// Refuses a pipe whose owner is not SYSTEM, Administrators or `own_sid`.
/// Pure.
fn judge_peer(peer: &PipePeer, own_sid: &str) -> Result<(), CliError> {
    if is_trusted_pipe_owner(&peer.owner_sid, own_sid) {
        return Ok(());
    }
    Err(CliError::UntrustedPipe { owner: peer.owner_sid.clone(), server: server_text(peer) })
}

/// Repeats `attempt` while the service answers `starting`, pausing
/// [`STARTING_RETRY`] between tries through `sleep`, for at most
/// [`STARTING_LIMIT`] in all. `busy` and a `starting` that outlasts the
/// limit become plain errors; everything else is returned as it is.
fn retry_while_starting(
    mut attempt: impl FnMut() -> Result<Value, ServiceFailure>,
    mut sleep: impl FnMut(Duration),
    method: Method,
) -> Result<Value, CliError> {
    let mut waited = Duration::ZERO;
    loop {
        match attempt() {
            Ok(value) => return Ok(value),
            Err(ServiceFailure::Refused { code: ErrorCode::Starting, .. }) => {
                if waited >= STARTING_LIMIT {
                    return Err(CliError::ServiceStarting);
                }
                sleep(STARTING_RETRY);
                waited += STARTING_RETRY;
            }
            Err(failure) => return Err(failure_error(failure, method)),
        }
    }
}

/// What a failed exchange of `method` is to the caller: `busy` is said
/// plainly; any other refusal is the service's, with its code and sentence
/// (`starting` included); a pipe failure stays what it was.
fn failure_error(failure: ServiceFailure, method: Method) -> CliError {
    match failure {
        ServiceFailure::Refused { code: ErrorCode::Busy, message } => {
            // The service says which of its limits was met; an answer
            // without a sentence gets the usual one.
            let said = gt_core::text::one_line(message.trim());
            CliError::ServiceBusy(if said.is_empty() {
                "every client slot is taken; try again shortly".to_owned()
            } else {
                said
            })
        }
        ServiceFailure::Refused { code, message } => CliError::Service {
            method: method.name().to_owned(),
            code: json!(code).as_str().unwrap_or("unknown").to_owned(),
            message,
        },
        ServiceFailure::Pipe(error) => error,
    }
}

/// Why one exchange with the service did not give a result.
enum ServiceFailure {
    /// The service answered with an error.
    Refused { code: ErrorCode, message: String },
    /// The pipe itself failed.
    Pipe(CliError),
}

/// A connection to the running service.
pub struct Service {
    pipe: File,
    next_id: u64,
}

impl Service {
    /// Connects at `level`, checks who serves the pipe before anything is
    /// written, and then checks the protocol version.
    pub fn connect(level: Level) -> Result<Self, CliError> {
        let pipe = match open(level) {
            Ok(pipe) => pipe,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CliError::ServiceNotRunning)
            }
            Err(e) => return Err(CliError::Pipe(e.to_string())),
        };
        let peer = peer_of(&pipe).map_err(|reason| {
            CliError::Pipe(format!(
                "who serves the pipe could not be read, so nothing was sent to it ({reason})"
            ))
        })?;
        // An account that cannot be read is nobody's own: then only SYSTEM
        // and Administrators count as owners. The same holds for an
        // elevated command line: a pipe of its own account is one that a
        // program without elevation could have put there.
        let own_sid = gt_platform::token::current_process_token_facts()
            .map(|facts| if facts.is_elevated { String::new() } else { facts.user_sid })
            .unwrap_or_default();
        // On refusal `pipe` is dropped here, closed without a byte written.
        judge_peer(&peer, &own_sid)?;
        let mut service = Self { pipe, next_id: 1 };
        let params = json!({
            "protocol_version": gt_ipc::PROTOCOL_VERSION,
            "client": concat!("gputuner-cli ", env!("CARGO_PKG_VERSION")),
        });
        let hello = service.call(Method::Hello, params)?;
        let theirs = hello.get("protocol_version").and_then(Value::as_u64);
        if theirs != Some(u64::from(gt_ipc::PROTOCOL_VERSION)) {
            return Err(CliError::Pipe(format!(
                "protocol mismatch: the service speaks version {}, this client version {}",
                theirs.map_or_else(|| "unknown".to_owned(), |v| v.to_string()),
                gt_ipc::PROTOCOL_VERSION
            )));
        }
        Ok(service)
    }

    /// Sends one request and reads its response.
    fn exchange(&mut self, method: Method, params: Value) -> Result<Value, ServiceFailure> {
        let id = self.next_id;
        self.next_id += 1;
        // A request that could not be written did not reach the service;
        // one whose answer could not be read did, and what it did is not
        // known.
        gt_ipc::write_message(&mut self.pipe, &Request::new(id, method.name(), params))
            .map_err(|e| ServiceFailure::Pipe(CliError::Unsent(e.to_string())))?;
        loop {
            let message = gt_ipc::read_message(&mut self.pipe)
                .map_err(|e| ServiceFailure::Pipe(CliError::Pipe(e.to_string())))?;
            if let ServerMessage::Response(response) = message {
                if response.id == id {
                    return response.outcome.map_err(|error| ServiceFailure::Refused {
                        code: error.code,
                        message: error.message,
                    });
                }
            }
        }
    }
}

/// Writes the request `id` to `pipe` and reads until its response arrives.
/// Events and responses to other requests that arrive in between are
/// skipped. The outer error is the pipe failing; the inner one is the
/// service's own refusal.
pub fn exchange(
    pipe: &mut File,
    id: u64,
    method: Method,
    params: Value,
) -> Result<Result<Value, gt_ipc::ErrorBody>, gt_ipc::FrameError> {
    gt_ipc::write_message(pipe, &Request::new(id, method.name(), params))?;
    loop {
        if let ServerMessage::Response(response) = gt_ipc::read_message(pipe)? {
            if response.id == id {
                return Ok(response.outcome);
            }
        }
    }
}

fn pipe_error(e: gt_ipc::FrameError) -> CliError {
    CliError::Pipe(e.to_string())
}

impl Source for Service {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        retry_while_starting(|| self.exchange(method, params.clone()), std::thread::sleep, method)
    }

    fn call_once(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        self.exchange(method, params).map_err(|failure| failure_error(failure, method))
    }

    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError> {
        let subscribed = self.call(Method::Subscribe, json!({}))?;
        let interval = subscribed.get("interval_ms").and_then(Value::as_u64).unwrap_or(0);
        // A blocking pipe read cannot time out, so a helper thread reads and
        // this one watches the clock. The helper ends when the pipe closes.
        let mut reader = self.pipe.try_clone().map_err(|e| CliError::Pipe(e.to_string()))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || loop {
            let message = gt_ipc::read_message::<_, ServerMessage>(&mut reader);
            let failed = message.is_err();
            if tx.send(message).is_err() || failed {
                break;
            }
        });
        let end = Instant::now() + duration;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(Ok(ServerMessage::Event(event))) if event.event == TELEMETRY_EVENT => {
                    let gpu = event.data.get("gpu").and_then(Value::as_str).unwrap_or("unknown");
                    on_sample(Sampled::Gpu(gpu, &event.data["sample"]));
                }
                Ok(Ok(ServerMessage::Event(event))) if event.event == SYSTEM_TELEMETRY_EVENT => {
                    on_sample(Sampled::System(&event.data["sample"]));
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(pipe_error(e)),
                Err(_) => break,
            }
        }
        Ok(interval)
    }
}

#[cfg(test)]
pub(crate) mod tests;

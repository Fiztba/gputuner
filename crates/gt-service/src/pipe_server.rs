//! Named-pipe server: accepts local clients on [`gt_ipc::PIPE_NAME`], reads
//! length-prefixed JSON requests and answers them from the [`Engine`].
//!
//! Every pipe instance is opened for overlapped I/O so that one thread can
//! wait for the next request while another streams telemetry events to the
//! same client.
//!
//! Every method is read-only toward hardware. One, `set_adapter_rating`,
//! changes the service's own settings file. Before a connection's first
//! request is answered the client's token is read (see [`crate::access`]);
//! each method is then allowed or refused by the access level it needs.

use std::io::{self, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_core::BatteryAssistStats;
use gt_engine::{Engine, SampleEvent, SetAdapterRatingError};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Event, FrameError, Method, MethodSpec, Request, Response, ServerMessage};
use serde_json::Value;
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_INVALID_SID, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, TokenUser,
    WinBuiltinAdministratorsSid, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use crate::access::{self, Caller, Identification};

/// How often blocked waits wake up to look at the stop flag.
const POLL_MS: u32 = 200;
/// Kernel buffer size requested for each direction of the pipe.
const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
/// Default and upper bound for `get_history` when the client names no limit.
const MAX_HISTORY_SAMPLES: usize = 4096;
/// SDDL name of LocalSystem, which the fixed part of the DACL already covers.
const SYSTEM_SID: &str = "S-1-5-18";

/// DACL of the pipe: full control for LocalSystem and administrators, read and
/// write (connect and talk) for authenticated users. Their mask is spelled
/// out because generic write includes bit 0x4, FILE_CREATE_PIPE_INSTANCE,
/// which would let any user serve this pipe name. Remote clients are
/// rejected separately by `PIPE_REJECT_REMOTE_CLIENTS`, and the network logon
/// group is denied outright.
///
/// `owner` is the string SID of the account the server runs as when the fixed
/// entries do not already give it full control (a console run without
/// elevation holds the administrators group as deny-only). Without its own
/// entry the server could create the first instance of its pipe but no
/// further one. Anything that is not a plain `S-1-...` SID is ignored, so the
/// string can never smuggle extra entries into the descriptor.
fn pipe_sddl(owner: Option<&str>) -> String {
    let mut sddl = String::from("D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)");
    if let Some(sid) = owner.map(str::trim).filter(|sid| is_plain_sid(sid)) {
        if !sid.eq_ignore_ascii_case(SYSTEM_SID) {
            sddl.push_str("(A;;GA;;;");
            sddl.push_str(sid);
            sddl.push(')');
        }
    }
    sddl.push_str("(A;;0x12019b;;;AU)");
    sddl
}

/// True for `S-1-` followed by dash-separated decimal numbers and nothing else.
fn is_plain_sid(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-").or_else(|| sid.strip_prefix("s-1-")) else {
        return false;
    };
    rest.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Why the server could not start or keep accepting clients.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// The security descriptor for the pipe could not be built.
    #[error("could not build the pipe security descriptor: {0}")]
    Security(#[source] windows::core::Error),
    /// A pipe instance could not be created (is another service running?).
    #[error("could not create pipe {name}: {source}")]
    CreatePipe {
        /// The pipe name.
        name: String,
        /// The OS error.
        #[source]
        source: windows::core::Error,
    },
}

/// An owned kernel handle, closed on drop.
struct Owned(HANDLE);

// SAFETY: a kernel handle is a process-wide token; the pipe and event handles
// held here may be used from any thread, and every pipe operation goes through
// its own OVERLAPPED structure.
unsafe impl Send for Owned {}
// SAFETY: as above; no interior state is shared besides the kernel object.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned solely by this value.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn new_event() -> windows::core::Result<Owned> {
    // SAFETY: plain call; manual-reset, initially unsignalled, unnamed event.
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(Owned)
}

/// A security descriptor allocated by the OS, freed on drop.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn for_pipe() -> Result<Self, ServerError> {
        let owner = process_owner_sid().map_err(ServerError::Security)?;
        let sddl = HSTRING::from(pipe_sddl(owner.as_deref()));
        let mut raw = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is a NUL-terminated string that outlives the call and
        // `raw` is a valid out pointer; on success the OS hands us a
        // LocalAlloc block.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut raw,
                None,
            )
        }
        .map_err(ServerError::Security)?;
        Ok(Self(raw))
    }
}

/// The string SID of the account this process runs as, or `None` when the
/// process holds the administrators group enabled (elevated, or LocalSystem)
/// and so is already covered by the fixed part of the DACL. Read-only.
fn process_owner_sid() -> windows::core::Result<Option<String>> {
    // 68 bytes is the largest possible SID; u64 storage keeps it aligned.
    let mut admins = [0u64; 16];
    let mut admins_len = size_of_val(&admins) as u32;
    let admins_sid = PSID(admins.as_mut_ptr().cast());
    let mut is_admin = BOOL::default();
    // SAFETY: `admins` is writable, aligned and `admins_len` bytes long; the
    // SID written into it stays alive for the membership check, and
    // `is_admin` is a valid out pointer.
    unsafe {
        CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(admins_sid), &mut admins_len)?;
        CheckTokenMembership(None, admins_sid, &mut is_admin)?;
    }
    if is_admin.as_bool() {
        return Ok(None);
    }
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle of the current process is always valid and
    // `token` is a valid out pointer.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }?;
    let token = Owned(token);
    // TOKEN_USER is a pointer pair followed by the SID it points to.
    let mut user = [0u64; 32];
    let mut used = 0u32;
    // SAFETY: `user` is writable, aligned for TOKEN_USER and as long as the
    // length passed; `used` is a valid out pointer.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(user.as_mut_ptr().cast()),
            size_of_val(&user) as u32,
            &mut used,
        )
    }?;
    // SAFETY: the call succeeded, so the buffer starts with a TOKEN_USER
    // whose SID pointer refers into the same, still live, buffer.
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text = PWSTR::null();
    // SAFETY: `sid` is the valid SID read above and `text` a valid out
    // pointer; on success the OS hands us a NUL-terminated LocalAlloc string.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }?;
    // SAFETY: `text` is the NUL-terminated string from the call above; it is
    // read once and then freed exactly once.
    let owner = unsafe {
        let owner = text.to_string();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        owner
    };
    owner.map(Some).map_err(|_| windows::core::Error::from(ERROR_INVALID_SID))
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: the block came from LocalAlloc inside the conversion call
        // and is freed exactly once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// One server end of the pipe, opened for overlapped I/O.
struct Pipe {
    handle: Owned,
    read_event: Owned,
    write_event: Owned,
    /// Serialises readers; held for one `read` call.
    read_lock: Mutex<()>,
    /// Serialises writers; held for one whole frame.
    write_lock: Mutex<()>,
    /// Set when the server is stopping.
    stop: Arc<AtomicBool>,
    /// Set when this client must be dropped: a write timed out or was
    /// abandoned, or the client sat idle without a subscription.
    dead: AtomicBool,
    /// True while a subscription is active; such a client may stay silent.
    subscribed: AtomicBool,
}

/// How long one write may wait for the client to read.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a client without a subscription may send nothing.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Server instances of the pipe, and so clients, at any one time.
const MAX_CLIENTS: u32 = 16;

/// What bounds the wait for an overlapped operation besides server stop.
#[derive(Clone, Copy)]
enum Limit<'a> {
    None,
    /// [`WRITE_TIMEOUT`], or earlier when the flag is set.
    Write(Option<&'a AtomicBool>),
    /// [`IDLE_TIMEOUT`], unless the client holds a subscription.
    IdleRead,
}

impl Pipe {
    fn create(
        pipe_name: &str,
        first: bool,
        sd: &Descriptor,
        stop: Arc<AtomicBool>,
    ) -> Result<Self, ServerError> {
        let create_error = |source| ServerError::CreatePipe { name: pipe_name.to_owned(), source };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0 .0,
            bInheritHandle: false.into(),
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            // Fail instead of joining a pipe somebody else already created.
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let name = HSTRING::from(pipe_name);
        // SAFETY: `name` and `attributes` (with the descriptor it points to)
        // outlive the call; the remaining arguments are plain values.
        let handle = unsafe {
            CreateNamedPipeW(
                &name,
                FILE_FLAGS_AND_ATTRIBUTES(open_mode.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_CLIENTS,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                0,
                Some(&attributes),
            )
        };
        if handle.is_invalid() {
            return Err(create_error(windows::core::Error::from_thread()));
        }
        let handle = Owned(handle);
        Ok(Self {
            handle,
            read_event: new_event().map_err(create_error)?,
            write_event: new_event().map_err(create_error)?,
            read_lock: Mutex::new(()),
            write_lock: Mutex::new(()),
            stop,
            dead: AtomicBool::new(false),
            subscribed: AtomicBool::new(false),
        })
    }

    /// True when the server is stopping or this client is being dropped.
    fn gone(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.dead.load(Ordering::Relaxed)
    }

    /// Waits for an overlapped operation that was just started, waking up
    /// regularly to honour the stop flag. Returns the bytes transferred.
    fn finish(
        &self,
        started: windows::core::Result<()>,
        overlapped: &OVERLAPPED,
        event: &Owned,
        limit: Limit<'_>,
    ) -> windows::core::Result<u32> {
        if let Err(error) = started {
            if error.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(error);
            }
        }
        let begun = Instant::now();
        loop {
            // SAFETY: the event handle is valid for the life of `self`.
            let wait = unsafe { WaitForSingleObject(event.0, POLL_MS) };
            if wait == WAIT_OBJECT_0 {
                break;
            }
            // Giving up on a client mid-operation leaves the byte stream in
            // an unknown state, so the client is dropped (`dead`).
            let expired = match limit {
                Limit::None => false,
                Limit::Write(cancel) => {
                    begun.elapsed() >= WRITE_TIMEOUT
                        || cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                }
                Limit::IdleRead => {
                    !self.subscribed.load(Ordering::Relaxed) && begun.elapsed() >= IDLE_TIMEOUT
                }
            };
            if expired {
                self.dead.store(true, Ordering::Relaxed);
            }
            // A failed wait is treated like a stop request so the operation
            // is always reaped before its buffer can go away.
            if wait != WAIT_TIMEOUT || expired || self.gone() {
                // SAFETY: cancels only the operation owning `overlapped`; the
                // blocking GetOverlappedResult below then reaps it.
                let _ = unsafe { CancelIoEx(self.handle.0, Some(overlapped)) };
                break;
            }
        }
        let mut transferred = 0u32;
        // SAFETY: `overlapped` belongs to the operation started on this
        // handle; waiting here guarantees the kernel is done with it and with
        // the caller's buffer before either goes out of scope.
        unsafe { GetOverlappedResult(self.handle.0, overlapped, &mut transferred, true) }?;
        Ok(transferred)
    }

    fn overlapped(event: &Owned) -> OVERLAPPED {
        OVERLAPPED { hEvent: event.0, ..Default::default() }
    }

    /// Waits for a client. `Ok(false)` means the server was asked to stop.
    fn connect(&self) -> windows::core::Result<bool> {
        let mut overlapped = Self::overlapped(&self.read_event);
        // SAFETY: `overlapped` lives until `finish` has reaped the operation.
        let started = unsafe { ConnectNamedPipe(self.handle.0, Some(&mut overlapped)) };
        match started {
            // The client got in between CreateNamedPipe and ConnectNamedPipe.
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(true),
            started => match self.finish(started, &overlapped, &self.read_event, Limit::None) {
                Ok(_) => Ok(true),
                Err(_) if self.stop.load(Ordering::Relaxed) => Ok(false),
                Err(error) => Err(error),
            },
        }
    }

    fn read_some(&self, buf: &mut [u8]) -> io::Result<usize> {
        let _guard = self.read_lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut overlapped = Self::overlapped(&self.read_event);
        // SAFETY: `buf` and `overlapped` outlive the operation because
        // `finish` blocks until the kernel has completed or cancelled it.
        let started = unsafe { ReadFile(self.handle.0, Some(buf), None, Some(&mut overlapped)) };
        // A broken pipe surfaces as an error; the frame reader reports it.
        Ok(self.finish(started, &overlapped, &self.read_event, Limit::IdleRead)? as usize)
    }

    /// Writes one complete frame; frames from different threads never mix.
    ///
    /// A client that does not read for [`WRITE_TIMEOUT`], or a set `cancel`
    /// flag, abandons the write and marks the client to be dropped.
    fn write_frame_bytes(&self, mut bytes: &[u8], cancel: Option<&AtomicBool>) -> io::Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(PoisonError::into_inner);
        let limit = Limit::Write(cancel);
        while !bytes.is_empty() {
            if self.gone() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let mut overlapped = Self::overlapped(&self.write_event);
            // SAFETY: as in `read_some`; the buffer is only read by the OS.
            let started =
                unsafe { WriteFile(self.handle.0, Some(bytes), None, Some(&mut overlapped)) };
            let written = self.finish(started, &overlapped, &self.write_event, limit)? as usize;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[written..];
        }
        Ok(())
    }

    /// Lets the client drain what was sent, then drops the connection.
    fn disconnect(&self) {
        // SAFETY: both calls only take the valid pipe handle.
        unsafe {
            // Flushing waits for the client to read, so skip it on shutdown
            // and for a client that already stopped reading.
            if !self.gone() {
                let _ = FlushFileBuffers(self.handle.0);
            }
            let _ = DisconnectNamedPipe(self.handle.0);
        }
    }
}

impl Read for &Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.read_some(buf) {
            // The client closing its end is a clean end of stream.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            other => other,
        }
    }
}

/// Says who the client of a pipe is, once a request from it has been read.
/// A seam so tests can stand in for clients this machine cannot produce
/// (another user, a failed revert); the service always uses [`live_identify`].
type Identify = dyn Fn(&Pipe) -> Identification + Send + Sync;

/// Reads each client's token from the pipe. The account the service itself
/// runs as is read once, here.
fn live_identify() -> Arc<Identify> {
    let service_user = access::service_user_sid();
    Arc::new(move |pipe: &Pipe| {
        access::identify_pipe_client(pipe.handle.0, service_user.as_deref())
    })
}

/// Runs the accept loop until `stop` is set. Each client gets its own thread;
/// a failing client never affects the others or the loop.
pub fn run(engine: Arc<Engine>, stop: Arc<AtomicBool>) -> Result<(), ServerError> {
    run_on(gt_ipc::PIPE_NAME, engine, stop, live_identify())
}

/// How many clients with an unreadable token pass between two log lines (the
/// first is always logged), so a client cannot flood the log by reconnecting.
const UNIDENTIFIED_LOG_EVERY: u32 = 50;

/// Works out who the client is, on the thread that serves this client only.
/// `Err` means the connection must be dropped at once, with nothing served.
fn identify_client(pipe: &Pipe, identify: &Identify) -> Result<Option<Caller>, ()> {
    static UNIDENTIFIED: AtomicU32 = AtomicU32::new(0);
    match identify(pipe) {
        Identification::Known(caller) => Ok(Some(caller)),
        // Fail closed: the client is served, at the lowest level.
        Identification::Unknown(why) => {
            if UNIDENTIFIED.fetch_add(1, Ordering::Relaxed) % UNIDENTIFIED_LOG_EVERY == 0 {
                eprintln!(
                    "gputuner-service: a client's token could not be read ({why}); \
                     it gets read access only"
                );
            }
            Ok(None)
        }
        Identification::Unsafe(error) => {
            eprintln!(
                "gputuner-service: could not stop impersonating a client ({error}); \
                     dropping the connection"
            );
            Err(())
        }
    }
}

/// How many consecutive failed attempts pass between two log lines (the
/// first failure of a streak is always logged).
const CREATE_LOG_EVERY: u32 = 50;

/// [`run`] on a pipe of the given name. Only failing to create the first
/// instance is an error; later failures are logged and retried until they
/// pass or the server is stopped, so connected clients keep being served.
fn run_on(
    pipe_name: &str,
    engine: Arc<Engine>,
    stop: Arc<AtomicBool>,
    identify: Arc<Identify>,
) -> Result<(), ServerError> {
    let descriptor = Descriptor::for_pipe()?;
    let mut first = true;
    let mut failures = 0u32;
    let live = Arc::new(AtomicU32::new(0));
    while !stop.load(Ordering::Relaxed) {
        // Every instance of the pipe is in use: accept nobody until a client
        // leaves. Idle clients are dropped after `IDLE_TIMEOUT`.
        if live.load(Ordering::Acquire) >= MAX_CLIENTS {
            thread::sleep(Duration::from_millis(u64::from(POLL_MS)));
            continue;
        }
        let pipe = match Pipe::create(pipe_name, first, &descriptor, Arc::clone(&stop)) {
            Ok(pipe) => pipe,
            // Nobody is being served yet and the name may belong to another
            // process: report it instead of spinning.
            Err(error) if first => return Err(error),
            Err(error) => {
                if failures % CREATE_LOG_EVERY == 0 {
                    eprintln!("gputuner-service: {error}; retrying");
                }
                failures = failures.saturating_add(1);
                thread::sleep(Duration::from_millis(u64::from(POLL_MS)));
                continue;
            }
        };
        first = false;
        failures = 0;
        match pipe.connect() {
            Ok(true) => {}
            Ok(false) => break,
            Err(error) => {
                eprintln!("gputuner-service: accepting a client failed: {error}");
                thread::sleep(Duration::from_millis(u64::from(POLL_MS)));
                continue;
            }
        }
        let engine = Arc::clone(&engine);
        let identify = Arc::clone(&identify);
        // Counted from here until the session and its pipe handle are gone,
        // also when the thread cannot be started or panics.
        let slot = LiveSlot::take(&live);
        let spawned = thread::Builder::new().name("gt-pipe-client".into()).spawn(move || {
            let _slot = slot;
            Session::new(Arc::new(pipe), engine, identify).serve();
        });
        if let Err(error) = spawned {
            // The pipe was moved into the closure and is closed with it.
            eprintln!("gputuner-service: could not start a client thread: {error}");
        }
    }
    Ok(())
}

/// One of the [`MAX_CLIENTS`] places, given back when dropped.
struct LiveSlot(Arc<AtomicU32>);

impl LiveSlot {
    fn take(live: &Arc<AtomicU32>) -> Self {
        live.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(live))
    }
}

impl Drop for LiveSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A running telemetry stream for one client.
struct Subscription {
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Subscription {
    fn end(self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

/// One connected client.
struct Session {
    pipe: Arc<Pipe>,
    engine: Arc<Engine>,
    identify: Arc<Identify>,
    /// Who the client is, read from its token and never taken from what a
    /// request says. `None` until [`Session::identify`] has run, and after
    /// it when the token could not be read: read access only either way.
    caller: Option<Caller>,
    /// Whether [`Session::identify`] has run.
    identified: bool,
    subscription: Option<Subscription>,
}

/// A failed request: the error code and a message for the client.
type Failure = (ErrorCode, String);

fn send(
    pipe: &Pipe,
    message: &ServerMessage,
    cancel: Option<&AtomicBool>,
) -> Result<(), FrameError> {
    let mut bytes = Vec::new();
    gt_ipc::write_message(&mut bytes, message)?;
    Ok(pipe.write_frame_bytes(&bytes, cancel)?)
}

/// Room left in a frame for the response envelope around a history result.
const HISTORY_ENVELOPE_BYTES: usize = 4096;

/// A history result that can shed its oldest samples to fit one frame.
trait Trim {
    /// Bytes of the result as JSON.
    fn encoded_len(&self) -> usize;
    /// Samples it holds.
    fn sample_count(&self) -> usize;
    /// Drops the `count` oldest samples and marks the result truncated.
    /// Anything derived from the samples is derived again.
    fn drop_oldest(&mut self, count: usize);
}

impl Trim for m::GetHistoryResult {
    fn encoded_len(&self) -> usize {
        serde_json::to_vec(self).map_or(0, |bytes| bytes.len())
    }

    fn sample_count(&self) -> usize {
        self.samples.len()
    }

    fn drop_oldest(&mut self, count: usize) {
        self.samples.drain(..count);
        self.truncated = true;
    }
}

impl Trim for m::GetSystemHistoryResult {
    fn encoded_len(&self) -> usize {
        serde_json::to_vec(self).map_or(0, |bytes| bytes.len())
    }

    fn sample_count(&self) -> usize {
        self.samples.len()
    }

    fn drop_oldest(&mut self, count: usize) {
        self.samples.drain(..count);
        self.truncated = true;
        // The count always covers exactly the samples that are returned.
        self.battery_assist = BatteryAssistStats::from_samples(&self.samples);
    }
}

/// Drops the oldest samples until the result fits one frame, setting
/// `truncated` when any were dropped. The newest samples are kept.
fn fit_history<R: Trim>(mut result: R) -> R {
    let budget = gt_ipc::MAX_FRAME_LEN - HISTORY_ENVELOPE_BYTES;
    loop {
        let size = result.encoded_len();
        let count = result.sample_count();
        if size <= budget || count == 0 {
            return result;
        }
        // Keep a share in proportion to the overshoot, less a margin, and
        // always at least one sample fewer so the loop ends.
        let keep = (count * budget / size * 9 / 10).min(count - 1);
        result.drop_oldest(count - keep);
    }
}

/// How many samples a history call returns at most: what the client asked
/// for, at least one, and never more than [`MAX_HISTORY_SAMPLES`].
fn history_cap(max_samples: Option<u32>) -> usize {
    max_samples.map_or(MAX_HISTORY_SAMPLES, |n| n as usize).clamp(1, MAX_HISTORY_SAMPLES)
}

/// The event a subscriber is sent for one sample, or `None` when it is a
/// sample of a GPU the client did not ask for. `filter` only narrows the GPU
/// events: the system sample of every pass goes to every subscriber.
fn event_for(sample: SampleEvent, filter: Option<&[gt_core::GpuId]>) -> Option<Event> {
    let (name, data) = match sample {
        SampleEvent::Gpu { gpu, sample } => {
            if filter.is_some_and(|wanted| !wanted.contains(&gpu)) {
                return None;
            }
            (gt_ipc::TELEMETRY_EVENT, serde_json::to_value(m::TelemetryEvent { gpu, sample }))
        }
        SampleEvent::System { sample } => (
            gt_ipc::SYSTEM_TELEMETRY_EVENT,
            serde_json::to_value(m::SystemTelemetryEvent { sample }),
        ),
    };
    Some(Event::new(name, data.ok()?))
}

/// Decodes the params of method `S`; a missing `params` means no arguments.
fn parse<S: MethodSpec>(params: Value) -> Result<S::Params, Failure> {
    let params = if params.is_null() { Value::Object(Default::default()) } else { params };
    serde_json::from_value(params).map_err(|e| (ErrorCode::InvalidParams, e.to_string()))
}

/// Encodes the result of method `S`.
fn reply<S: MethodSpec>(result: S::Result) -> Result<Value, Failure> {
    serde_json::to_value(result).map_err(|e| (ErrorCode::Internal, e.to_string()))
}

impl Session {
    fn new(pipe: Arc<Pipe>, engine: Arc<Engine>, identify: Arc<Identify>) -> Self {
        Self { pipe, engine, identify, caller: None, identified: false, subscription: None }
    }

    /// Reads who the client is, once per connection; `false` means the
    /// connection must be dropped.
    ///
    /// This runs when the first request has been read and before it is
    /// answered, not straight after the client connected: Windows refuses to
    /// impersonate a pipe client until data from it has been read
    /// (`ERROR_CANNOT_IMPERSONATE`). It runs on this thread, which serves
    /// this client only, never on the accept loop. If the thread could not
    /// stop impersonating it answers nothing: the session closes the
    /// connection and the thread ends, and the borrowed identity with it.
    fn identify(&mut self) -> bool {
        match identify_client(&self.pipe, &*self.identify) {
            Ok(caller) => {
                self.caller = caller;
                self.identified = true;
                true
            }
            Err(()) => {
                self.pipe.dead.store(true, Ordering::Relaxed);
                false
            }
        }
    }

    /// Serves requests until the client leaves or the server stops.
    fn serve(mut self) {
        loop {
            let text = match gt_ipc::read_frame(&mut &*self.pipe) {
                Ok(text) => text,
                Err(error @ FrameError::Oversize { .. }) => {
                    // The stream cannot be resynchronised after this.
                    self.respond(Response::error(0, ErrorCode::TooLarge, error.to_string()));
                    break;
                }
                Err(FrameError::Closed | FrameError::Io(_)) => break,
                Err(error) => {
                    self.respond(Response::error(0, ErrorCode::InvalidRequest, error.to_string()));
                    break;
                }
            };
            if !self.identified && !self.identify() {
                break;
            }
            let response = self.answer(&text);
            if !self.respond(response) {
                break;
            }
        }
        if let Some(subscription) = self.subscription.take() {
            subscription.end();
        }
        self.pipe.disconnect();
    }

    /// Sends a response; `false` means the client is gone.
    ///
    /// A response too large for one frame is replaced by a `TooLarge` error
    /// with the same id, and the session carries on: nothing was written, so
    /// the stream is still in step.
    fn respond(&self, response: Response) -> bool {
        let id = response.id;
        match send(&self.pipe, &ServerMessage::Response(response), None) {
            Ok(()) => true,
            Err(error @ FrameError::Oversize { .. }) => {
                let message = format!("the response does not fit one frame: {error}");
                let error = Response::error(id, ErrorCode::TooLarge, message);
                send(&self.pipe, &ServerMessage::Response(error), None).is_ok()
            }
            Err(_) => false,
        }
    }

    /// Turns one frame into exactly one response, whatever the frame holds.
    fn answer(&mut self, text: &str) -> Response {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(error) => {
                return Response::error(0, ErrorCode::InvalidRequest, format!("not JSON: {error}"))
            }
        };
        // Echo the id when it is readable even if the rest is not.
        let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
        let request: Request = match serde_json::from_value(value) {
            Ok(request) => request,
            Err(error) => {
                return Response::error(id, ErrorCode::InvalidRequest, error.to_string());
            }
        };
        let Some(method) = Method::from_name(&request.method) else {
            let message = format!("unknown method `{}`", request.method);
            return Response::error(id, ErrorCode::UnknownMethod, message);
        };
        // Decided before the params are even looked at. A refusal is an
        // ordinary response: the connection stays up for what is allowed.
        if let Err(refusal) = access::decide(self.caller, method.access()) {
            return Response::error(id, ErrorCode::AccessDenied, refusal.to_string());
        }
        // A panic while answering must cost this request only.
        let outcome = catch_unwind(AssertUnwindSafe(|| self.dispatch(method, request.params)));
        match outcome {
            Ok(Ok(result)) => Response::ok(id, result),
            Ok(Err((code, message))) => Response::error(id, code, message),
            Err(_) => Response::error(id, ErrorCode::Internal, "internal error in the service"),
        }
    }
}

impl Session {
    fn known_gpu(&self, gpu: &gt_core::GpuId) -> Result<(), Failure> {
        match self.engine.system().gpu(gpu) {
            Some(_) => Ok(()),
            None => Err((ErrorCode::NotFound, format!("no GPU with id `{}`", gpu.as_str()))),
        }
    }

    fn interval_ms(&self) -> u32 {
        u32::try_from(self.engine.sampler_config().interval_ms()).unwrap_or(u32::MAX)
    }

    fn dispatch(&mut self, method: Method, params: Value) -> Result<Value, Failure> {
        let engine = Arc::clone(&self.engine);
        match method {
            Method::Hello => {
                let p = parse::<m::Hello>(params)?;
                if p.protocol_version != gt_ipc::PROTOCOL_VERSION {
                    let message = format!(
                        "client speaks protocol {}, this service speaks {}",
                        p.protocol_version,
                        gt_ipc::PROTOCOL_VERSION
                    );
                    return Err((ErrorCode::UnsupportedProtocol, message));
                }
                let build = if cfg!(debug_assertions) { "debug" } else { "release" };
                reply::<m::Hello>(m::HelloResult {
                    protocol_version: gt_ipc::PROTOCOL_VERSION,
                    service_version: env!("CARGO_PKG_VERSION").to_owned(),
                    build: Some(build.to_owned()),
                })
            }
            Method::GetSystem => {
                parse::<m::GetSystem>(params)?;
                let system = engine.system();
                // Backend names and capabilities come from the report, which
                // asks each backend with read-only queries.
                let report = engine.report(env!("CARGO_PKG_VERSION"));
                let gpus = report
                    .gpus
                    .into_iter()
                    .map(|g| m::SystemGpu {
                        identity: g.identity,
                        backend: g.backend,
                        capabilities: g.capabilities,
                    })
                    .collect();
                reply::<m::GetSystem>(m::GetSystemResult {
                    machine: system.machine.clone(),
                    cpu: system.cpu.clone(),
                    // From the newest system sample: the value read at start
                    // goes stale when the adapter is unplugged.
                    power_source: engine.power_source_now(),
                    gpus,
                    system_capabilities: report.system_capabilities,
                })
            }
            Method::GetBaseline => {
                let p = parse::<m::GetBaseline>(params)?;
                self.known_gpu(&p.gpu)?;
                let baseline = engine.baseline(&p.gpu);
                reply::<m::GetBaseline>(m::GetBaselineResult { gpu: p.gpu, baseline })
            }
            Method::GetTelemetry => {
                let p = parse::<m::GetTelemetry>(params)?;
                let ids: Vec<gt_core::GpuId> = match p.gpu {
                    Some(gpu) => {
                        self.known_gpu(&gpu)?;
                        vec![gpu]
                    }
                    None => engine.system().gpus.iter().map(|g| g.id.clone()).collect(),
                };
                let gpus = ids
                    .into_iter()
                    .map(|gpu| m::GpuTelemetry { sample: engine.latest(&gpu), gpu })
                    .collect();
                // `null` before the first sampling pass, never a made-up sample.
                let system = engine.latest_system();
                reply::<m::GetTelemetry>(m::GetTelemetryResult { gpus, system })
            }
            Method::GetHistory => {
                let p = parse::<m::GetHistory>(params)?;
                self.known_gpu(&p.gpu)?;
                let max = history_cap(p.max_samples);
                // Ask for one extra sample to learn whether more exist.
                let mut samples = engine.history(&p.gpu, p.since_ms, max + 1);
                let truncated = samples.len() > max;
                if truncated {
                    // Keep the newest `max`; samples arrive oldest first.
                    samples.drain(..samples.len() - max);
                }
                reply::<m::GetHistory>(fit_history(m::GetHistoryResult {
                    gpu: p.gpu,
                    interval_ms: self.interval_ms(),
                    samples,
                    truncated,
                }))
            }
            Method::Subscribe => {
                let p = parse::<m::Subscribe>(params)?;
                for gpu in p.gpus.iter().flatten() {
                    self.known_gpu(gpu)?;
                }
                self.start_stream(p.gpus)?;
                reply::<m::Subscribe>(m::SubscribeResult {
                    event: gt_ipc::TELEMETRY_EVENT.to_owned(),
                    interval_ms: self.interval_ms(),
                })
            }
            Method::Unsubscribe => {
                parse::<m::Unsubscribe>(params)?;
                let was_subscribed = match self.subscription.take() {
                    Some(subscription) => {
                        subscription.end();
                        self.pipe.subscribed.store(false, Ordering::Relaxed);
                        true
                    }
                    None => false,
                };
                reply::<m::Unsubscribe>(m::UnsubscribeResult { was_subscribed })
            }
            Method::GetReport => {
                parse::<m::GetReport>(params)?;
                let report = engine.report(env!("CARGO_PKG_VERSION"));
                reply::<m::GetReport>(m::GetReportResult { report })
            }
            Method::GetSystemHistory => {
                let p = parse::<m::GetSystemHistory>(params)?;
                let max = history_cap(p.max_samples);
                // Ask for one extra sample to learn whether more exist.
                let mut samples = engine.system_history(p.since_ms, max + 1).samples;
                let truncated = samples.len() > max;
                if truncated {
                    // Keep the newest `max`; samples arrive oldest first.
                    samples.drain(..samples.len() - max);
                }
                reply::<m::GetSystemHistory>(fit_history(m::GetSystemHistoryResult {
                    interval_ms: self.interval_ms(),
                    // Counted over exactly the samples that are returned.
                    battery_assist: BatteryAssistStats::from_samples(&samples),
                    samples,
                    truncated,
                }))
            }
            Method::GetSettings => {
                parse::<m::GetSettings>(params)?;
                reply::<m::GetSettings>(m::GetSettingsResult { settings: engine.settings() })
            }
            // Reached only by a client `answer` found to hold `configure`.
            // Writes the service's own settings file and nothing else.
            Method::SetAdapterRating => {
                let p = parse::<m::SetAdapterRating>(params)?;
                match engine.set_adapter_rating(p.rating_mw) {
                    Ok(settings) => {
                        reply::<m::SetAdapterRating>(m::SetAdapterRatingResult { settings })
                    }
                    // Out of the accepted input range: nothing was changed.
                    Err(error @ SetAdapterRatingError::Refused(_)) => {
                        Err((ErrorCode::InvalidParams, error.to_string()))
                    }
                    // Not saved, so not taken into use either. The technical
                    // cause goes to the service log; a service that merely
                    // lacks administrator rights says that and nothing more.
                    Err(SetAdapterRatingError::NotSaved(cause)) => {
                        eprintln!("gputuner-service: set_adapter_rating: not saved: {cause}");
                        let service = access::service_token_facts();
                        match access::save_blocked_by_rights(&cause, service.as_ref()) {
                            Some(blocked) => {
                                eprintln!("gputuner-service: set_adapter_rating: {blocked}");
                                Err((ErrorCode::ServiceNotElevated, blocked.to_string()))
                            }
                            None => Err((
                                ErrorCode::Internal,
                                SetAdapterRatingError::NotSaved(cause).to_string(),
                            )),
                        }
                    }
                }
            }
        }
    }
}

impl Session {
    /// Starts (or replaces) this client's telemetry stream. `filter` limits
    /// the GPU events to the listed GPUs; `None` means all of them. The
    /// system event of every sampling pass is sent whatever the filter.
    fn start_stream(&mut self, filter: Option<Vec<gt_core::GpuId>>) -> Result<(), Failure> {
        if let Some(previous) = self.subscription.take() {
            previous.end();
        }
        self.pipe.subscribed.store(false, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        let samples = self.engine.subscribe();
        let pipe = Arc::clone(&self.pipe);
        let cancelled = Arc::clone(&cancel);
        let poll = Duration::from_millis(u64::from(POLL_MS));
        let stream = move || loop {
            if cancelled.load(Ordering::Relaxed) || pipe.gone() {
                break;
            }
            // The engine's queue for this subscriber is bounded: a client
            // that reads too slowly misses samples, GPU and system alike.
            let sample = match samples.recv_timeout(poll) {
                Ok(sample) => sample,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            // Per-GPU `telemetry` events, then the pass's `system_telemetry`.
            let Some(event) = event_for(sample, filter.as_deref()) else { continue };
            // A write the client does not take within the deadline, or one
            // still pending when the stream is cancelled, drops the client;
            // its session thread notices through `Pipe::gone`.
            if send(&pipe, &ServerMessage::Event(event), Some(&cancelled)).is_err() {
                break;
            }
        };
        let thread = thread::Builder::new()
            .name("gt-pipe-stream".into())
            .spawn(stream)
            .map_err(|e| (ErrorCode::Internal, format!("could not start the stream: {e}")))?;
        self.subscription = Some(Subscription { cancel, thread });
        self.pipe.subscribed.store(true, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod system_tests;
#[cfg(test)]
mod wire_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::telemetry::FanReading;
    use gt_core::{GpuId, TelemetrySample};

    /// A sample about as large as one can get: every fan slot, widest numbers.
    fn big_sample(timestamp_ms: u64) -> TelemetrySample {
        let mut sample = TelemetrySample::empty(timestamp_ms);
        sample.gpu_util_percent = Some(u32::MAX);
        sample.memory_util_percent = Some(u32::MAX);
        sample.memory_used_bytes = Some(u64::MAX);
        sample.memory_total_bytes = Some(u64::MAX);
        sample.fans = (0..16)
            .map(|index| FanReading {
                index,
                speed_rpm: Some(u32::MAX),
                duty_percent: Some(u32::MAX),
            })
            .collect();
        sample
    }

    fn history(count: u64) -> m::GetHistoryResult {
        m::GetHistoryResult {
            gpu: GpuId::new("g0"),
            interval_ms: 1_000,
            samples: (0..count).map(big_sample).collect(),
            truncated: false,
        }
    }

    #[test]
    fn a_full_history_of_large_samples_is_trimmed_to_one_frame() {
        let full = history(MAX_HISTORY_SAMPLES as u64);
        assert!(serde_json::to_vec(&full).unwrap().len() > gt_ipc::MAX_FRAME_LEN);
        let fitted = fit_history(full);
        assert!(fitted.truncated);
        assert!(!fitted.samples.is_empty());
        // The newest sample survives; the oldest ones were dropped.
        assert_eq!(fitted.samples.last().unwrap().timestamp_ms, MAX_HISTORY_SAMPLES as u64 - 1);
        let value = reply::<m::GetHistory>(fitted).unwrap();
        let response = ServerMessage::Response(Response::ok(7, value));
        let mut frame = Vec::new();
        gt_ipc::write_message(&mut frame, &response).expect("fits one frame");
    }

    #[test]
    fn a_small_history_is_left_alone() {
        let fitted = fit_history(history(10));
        assert!(!fitted.truncated);
        assert_eq!(fitted.samples.len(), 10);
    }

    #[test]
    fn users_cannot_create_pipe_instances() {
        let sddl = pipe_sddl(Some("S-1-5-21-1-2-3-1001"));
        let ace = sddl.split('(').find(|a| a.ends_with(";AU)")).unwrap();
        let mask = ace.split(';').nth(2).unwrap().trim_start_matches("0x");
        let mask = u32::from_str_radix(mask, 16).unwrap();
        assert_eq!(mask & 0x4, 0, "FILE_CREATE_PIPE_INSTANCE must not be granted");
        assert_eq!(mask & 0x3, 0x3, "read and write data are needed to talk");
        assert!(Descriptor::for_pipe().is_ok());
    }

    #[test]
    fn sddl_adds_the_owner_between_the_fixed_entries() {
        const FIXED: &str = "D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;AU)";
        assert_eq!(pipe_sddl(None), FIXED);
        assert_eq!(pipe_sddl(Some("S-1-5-18")), FIXED, "LocalSystem is already covered");
        assert_eq!(
            pipe_sddl(Some("S-1-5-21-10-20-30-1001")),
            FIXED.replace("(A;;0x", "(A;;GA;;;S-1-5-21-10-20-30-1001)(A;;0x")
        );
        for bad in ["", "WD", "S-1-5-", "S-1-1-0)(A;;GA;;;WD", "S-1-5-21-x"] {
            assert_eq!(pipe_sddl(Some(bad)), FIXED, "{bad:?} must be ignored");
        }
    }

    #[test]
    fn owner_sid_is_readable() {
        if let Some(sid) = process_owner_sid().unwrap() {
            assert!(is_plain_sid(&sid), "{sid}");
        }
    }

    pub(super) fn open_client(name: &str) -> std::fs::File {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // Not found or busy until the server has its next instance up.
            match std::fs::OpenOptions::new().read(true).write(true).open(name) {
                Ok(file) => return file,
                Err(error) if Instant::now() >= deadline => panic!("cannot connect: {error}"),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn hello(client: &mut std::fs::File, id: u64) {
        let params = serde_json::json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION });
        let request = Request::new(id, m::Hello::NAME, params);
        gt_ipc::write_frame(client, &serde_json::to_string(&request).unwrap()).unwrap();
        let text = gt_ipc::read_frame(client).unwrap();
        let response: Response = serde_json::from_str(&text).unwrap();
        assert_eq!(response.id, id);
        assert!(response.is_ok(), "{text}");
    }

    /// Regression: an unelevated server could not create a second instance of
    /// its own pipe, so it died after the first client.
    #[test]
    fn serves_clients_one_after_another_and_side_by_side() {
        let name = format!(r"\\.\pipe\GPUTuner2.Test.{}.accept", std::process::id());
        // No GPUs: nothing is sampled and no baseline is written.
        let mut discovery = gt_engine::discovery::discover();
        discovery.gpus.clear();
        discovery.system.gpus.clear();
        let config = gt_engine::SamplerConfig::default();
        let engine = Arc::new(Engine::from_parts(discovery, Vec::new(), config).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let (name, stop) = (name.clone(), Arc::clone(&stop));
            thread::spawn(move || run_on(&name, engine, stop, live_identify()))
        };

        let mut one = open_client(&name);
        hello(&mut one, 1);
        drop(one);
        let mut two = open_client(&name);
        hello(&mut two, 2);
        let mut three = open_client(&name);
        hello(&mut three, 3);
        hello(&mut two, 4);
        drop((two, three));

        stop.store(true, Ordering::Relaxed);
        server.join().unwrap().unwrap();
    }
}

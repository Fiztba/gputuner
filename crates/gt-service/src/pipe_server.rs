//! Named-pipe server: accepts local clients on [`gt_ipc::PIPE_NAME`], reads
//! length-prefixed JSON requests and answers them from the [`Engine`].
//!
//! Every pipe instance is opened for overlapped I/O so that one thread can
//! wait for the next request while another streams telemetry events to the
//! same client. All methods served here are read-only.

use std::io::{self, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_engine::Engine;
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Event, FrameError, Method, MethodSpec, Request, Response, ServerMessage};
use serde_json::Value;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// How often blocked waits wake up to look at the stop flag.
const POLL_MS: u32 = 200;
/// Kernel buffer size requested for each direction of the pipe.
const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
/// Default and upper bound for `get_history` when the client names no limit.
const MAX_HISTORY_SAMPLES: usize = 4096;
/// DACL of the pipe: full control for LocalSystem and administrators, read and
/// write (connect and talk) for authenticated users. Their mask is spelled
/// out because generic write includes bit 0x4, FILE_CREATE_PIPE_INSTANCE,
/// which would let any user serve this pipe name. Remote clients are
/// rejected separately by `PIPE_REJECT_REMOTE_CLIENTS`, and the network logon
/// group is denied outright.
const PIPE_SDDL: PCWSTR = w!("D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;AU)");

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
        name: &'static str,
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
        let mut raw = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the SDDL string is a NUL-terminated literal and `raw` is a
        // valid out pointer; on success the OS hands us a LocalAlloc block.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PIPE_SDDL,
                SDDL_REVISION_1,
                &mut raw,
                None,
            )
        }
        .map_err(ServerError::Security)?;
        Ok(Self(raw))
    }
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
    fn create(first: bool, sd: &Descriptor, stop: Arc<AtomicBool>) -> Result<Self, ServerError> {
        let create_error = |source| ServerError::CreatePipe { name: gt_ipc::PIPE_NAME, source };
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
        let name = HSTRING::from(gt_ipc::PIPE_NAME);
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

/// Runs the accept loop until `stop` is set. Each client gets its own thread;
/// a failing client never affects the others or the loop.
pub fn run(engine: Arc<Engine>, stop: Arc<AtomicBool>) -> Result<(), ServerError> {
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
        let pipe = match Pipe::create(first, &descriptor, Arc::clone(&stop)) {
            Ok(pipe) => pipe,
            // Later instances can fail transiently (for example when memory is
            // short); retry a few times before giving up.
            Err(error) if first || failures >= 20 => return Err(error),
            Err(_) => {
                failures += 1;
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
        // Counted from here until the session and its pipe handle are gone,
        // also when the thread cannot be started or panics.
        let slot = LiveSlot::take(&live);
        let spawned = thread::Builder::new().name("gt-pipe-client".into()).spawn(move || {
            let _slot = slot;
            Session::new(Arc::new(pipe), engine).serve();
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

/// Drops the oldest samples until the result fits one frame, setting
/// `truncated` when any were dropped. The newest samples are kept.
fn fit_history(mut result: m::GetHistoryResult) -> m::GetHistoryResult {
    let budget = gt_ipc::MAX_FRAME_LEN - HISTORY_ENVELOPE_BYTES;
    loop {
        let size = serde_json::to_vec(&result).map_or(0, |bytes| bytes.len());
        let count = result.samples.len();
        if size <= budget || count == 0 {
            return result;
        }
        // Keep a share in proportion to the overshoot, less a margin, and
        // always at least one sample fewer so the loop ends.
        let keep = (count * budget / size * 9 / 10).min(count - 1);
        result.samples.drain(..count - keep);
        result.truncated = true;
    }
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
    fn new(pipe: Arc<Pipe>, engine: Arc<Engine>) -> Self {
        Self { pipe, engine, subscription: None }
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
                    power_source: system.power_source.clone(),
                    gpus,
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
                reply::<m::GetTelemetry>(m::GetTelemetryResult { gpus })
            }
            Method::GetHistory => {
                let p = parse::<m::GetHistory>(params)?;
                self.known_gpu(&p.gpu)?;
                let wanted = p.max_samples.map_or(MAX_HISTORY_SAMPLES, |n| n as usize);
                let max = wanted.clamp(1, MAX_HISTORY_SAMPLES);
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
        }
    }
}

impl Session {
    /// Starts (or replaces) this client's telemetry stream. `filter` limits
    /// the stream to the listed GPUs; `None` means all of them.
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
            let sample = match samples.recv_timeout(poll) {
                Ok(sample) => sample,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if filter.as_ref().is_some_and(|wanted| !wanted.contains(&sample.gpu)) {
                continue;
            }
            let data = m::TelemetryEvent { gpu: sample.gpu, sample: sample.sample };
            let Ok(data) = serde_json::to_value(data) else { continue };
            let event = Event::new(gt_ipc::TELEMETRY_EVENT, data);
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
        // SAFETY: PIPE_SDDL is a valid NUL-terminated wide string constant.
        let sddl = unsafe { PIPE_SDDL.to_string() }.unwrap();
        let ace = sddl.split('(').find(|a| a.ends_with(";AU)")).unwrap();
        let mask = ace.split(';').nth(2).unwrap().trim_start_matches("0x");
        let mask = u32::from_str_radix(mask, 16).unwrap();
        assert_eq!(mask & 0x4, 0, "FILE_CREATE_PIPE_INSTANCE must not be granted");
        assert_eq!(mask & 0x3, 0x3, "read and write data are needed to talk");
        assert!(Descriptor::for_pipe().is_ok());
    }
}

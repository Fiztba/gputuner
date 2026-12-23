//! One server instance of the pipe, opened for overlapped I/O so that one
//! thread can wait for the next request while another streams telemetry
//! events to the same client, and so that every wait can be given up.
//!
//! References (Microsoft Learn):
//! - `CreateNamedPipeW`: with `FILE_FLAG_FIRST_PIPE_INSTANCE` the call fails
//!   with `ERROR_ACCESS_DENIED` when an instance of the name already exists;
//!   `nMaxInstances` is fixed by the first instance; an instance is deleted
//!   when its last handle is closed.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createnamedpipew>
//! - `ConnectNamedPipe` (overlapped), `DisconnectNamedPipe` (the instance
//!   can then be connected again).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-connectnamedpipe>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-disconnectnamedpipe>
//! - `CancelIoEx` and `GetOverlappedResult`: a cancelled operation is reaped
//!   before its buffer goes away.
//!   <https://learn.microsoft.com/en-us/windows/win32/fileio/cancelioex-func>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-getoverlappedresult>

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
    PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::security::Descriptor;
use super::{Limits, ServerError, Sessions, PIPE_BUFFER_BYTES, POLL_MS};

/// An owned kernel handle, closed on drop.
pub struct Owned(pub HANDLE);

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

/// What bounds the wait for an overlapped operation.
pub enum Limit<'a> {
    /// Waiting for a client to connect: until the server stops. The
    /// function runs on every wake-up (the accept loop's tick).
    Connect(&'a mut dyn FnMut()),
    /// A write: the write limit, or earlier when the flag is set.
    Write(Option<&'a AtomicBool>),
    /// A read of a request: the first-request limit until the client's first
    /// request has arrived, the idle limit after it unless the client holds
    /// a subscription.
    Request,
    /// A read that only waits for the client to hang up: until this moment.
    Until(Instant),
}

/// One server end of the pipe.
pub struct Pipe {
    handle: Owned,
    read_event: Owned,
    write_event: Owned,
    /// Serialises readers; held for one `read` call.
    read_lock: Mutex<()>,
    /// Serialises writers; held for one whole frame.
    write_lock: Mutex<()>,
    /// Set when the server is stopping.
    stop: Arc<AtomicBool>,
    /// The sessions of the server; all of them leave when its epoch moves.
    sessions: Arc<Sessions>,
    /// The epoch at which this instance's client connected.
    epoch: AtomicU64,
    /// Set when this client must be dropped: a write timed out or was
    /// abandoned, the client sent no request in time, or sat idle without a
    /// subscription.
    dead: AtomicBool,
    /// True while a subscription is active; such a client may stay silent.
    subscribed: AtomicBool,
    /// Set once the client's first request has arrived whole.
    asked: AtomicBool,
    /// Set while the listening instance turns a client away: every wait
    /// then has the turn-away limit.
    turning_away: AtomicBool,
    /// When the client connected.
    connected_at: Mutex<Instant>,
    /// When the client's last request arrived whole, or its answer was
    /// sent; the idle limit counts from here.
    last_request: Mutex<Instant>,
    limits: Limits,
}

impl Pipe {
    /// Creates one more instance of the pipe `pipe_name`. `first` must be
    /// set whenever the server holds no other instance of the name: the call
    /// then fails instead of joining a pipe that somebody else created.
    pub fn create(
        pipe_name: &str,
        first: bool,
        descriptor: &Descriptor,
        stop: Arc<AtomicBool>,
        sessions: Arc<Sessions>,
        limits: Limits,
    ) -> Result<Self, ServerError> {
        let create_error = |source| ServerError::CreatePipe { name: pipe_name.to_owned(), source };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.as_ptr(),
            bInheritHandle: false.into(),
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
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
                // One instance per client and one that listens.
                limits.max_clients + 1,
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
            epoch: AtomicU64::new(sessions.epoch()),
            sessions,
            dead: AtomicBool::new(false),
            subscribed: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            turning_away: AtomicBool::new(false),
            connected_at: Mutex::new(Instant::now()),
            last_request: Mutex::new(Instant::now()),
            limits,
        })
    }

    /// The raw handle of the instance, for the call that reads the client's
    /// token.
    pub fn raw_handle(&self) -> HANDLE {
        self.handle.0
    }

    /// The Windows session of the connected client, or `None` when Windows
    /// would not say.
    pub fn client_session(&self) -> Option<u32> {
        let mut session = 0;
        // SAFETY: the handle is this instance's; `session` is a writable
        // u32 that outlives the call.
        unsafe { GetNamedPipeClientSessionId(self.handle.0, &mut session) }.ok()?;
        Some(session)
    }

    /// True when the server is stopping, this client is being dropped, or
    /// every session was told to leave after this client connected.
    pub fn gone(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
            || self.dead.load(Ordering::Relaxed)
            || self.sessions.epoch() != self.epoch.load(Ordering::Relaxed)
    }

    /// Marks this client to be dropped.
    pub fn drop_client(&self) {
        self.dead.store(true, Ordering::Relaxed);
    }

    /// Notes that a request of the client has arrived whole, or that its
    /// answer has been sent: from now on the idle limit applies instead of
    /// the first-request limit, and it counts from this moment. Bytes that
    /// arrive without making a whole request do not count.
    pub fn note_request(&self) {
        *self.last_request.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        self.asked.store(true, Ordering::Relaxed);
    }

    /// Notes whether the client holds a subscription and may stay silent.
    pub fn set_subscribed(&self, subscribed: bool) {
        self.subscribed.store(subscribed, Ordering::Relaxed);
    }

    /// Gives every wait for the client now connected to this instance the
    /// turn-away limit ([`Limits::turn_away`]) until [`Pipe::recycle`]: its
    /// request, the write of the answer, and the wait for it to hang up.
    pub fn begin_turn_away(&self) {
        self.turning_away.store(true, Ordering::Relaxed);
    }

    fn turning_away(&self) -> bool {
        self.turning_away.load(Ordering::Relaxed)
    }

    /// Whether the client has waited too long to send a request: its first
    /// within the first-request limit (the turn-away limit for a client
    /// being turned away), each one after it within the idle limit of the
    /// one before, unless it holds a subscription.
    fn request_overdue(&self) -> bool {
        if self.turning_away() || !self.asked.load(Ordering::Relaxed) {
            let connected = *self.connected_at.lock().unwrap_or_else(PoisonError::into_inner);
            let limit =
                if self.turning_away() { self.limits.turn_away } else { self.limits.first_request };
            return connected.elapsed() >= limit;
        }
        let last = *self.last_request.lock().unwrap_or_else(PoisonError::into_inner);
        !self.subscribed.load(Ordering::Relaxed) && last.elapsed() >= self.limits.idle
    }

    /// Waits for an overlapped operation that was just started, waking up
    /// regularly to see whether it must be given up. Returns the bytes
    /// transferred.
    fn finish(
        &self,
        started: windows::core::Result<()>,
        overlapped: &OVERLAPPED,
        event: &Owned,
        mut limit: Limit<'_>,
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
            let give_up = match &mut limit {
                Limit::Connect(tick) => {
                    tick();
                    self.stop.load(Ordering::Relaxed)
                }
                // Giving up on a client mid-operation leaves the byte stream
                // in an unknown state, so the client is dropped.
                Limit::Write(cancel) => {
                    let most =
                        if self.turning_away() { self.limits.turn_away } else { self.limits.write };
                    let overdue = begun.elapsed() >= most
                        || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
                    if overdue {
                        self.drop_client();
                    }
                    overdue || self.gone()
                }
                Limit::Request => {
                    let overdue = self.request_overdue();
                    if overdue {
                        self.drop_client();
                    }
                    overdue || self.gone()
                }
                Limit::Until(end) => Instant::now() >= *end || self.stop.load(Ordering::Relaxed),
            };
            // A failed wait is treated like a stop request so the operation
            // is always reaped before its buffer can go away.
            if wait != WAIT_TIMEOUT || give_up {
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

    /// Waits for a client, calling `tick` about every [`POLL_MS`]
    /// milliseconds. `Ok(false)` means the server was asked to stop.
    pub fn connect(&self, tick: &mut dyn FnMut()) -> windows::core::Result<bool> {
        let mut overlapped = Self::overlapped(&self.read_event);
        // SAFETY: `overlapped` lives until `finish` has reaped the operation.
        let started = unsafe { ConnectNamedPipe(self.handle.0, Some(&mut overlapped)) };
        let connected = match started {
            // The client got in between CreateNamedPipe and ConnectNamedPipe.
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => true,
            started => {
                match self.finish(started, &overlapped, &self.read_event, Limit::Connect(tick)) {
                    Ok(_) => true,
                    Err(_) if self.stop.load(Ordering::Relaxed) => false,
                    Err(error) => return Err(error),
                }
            }
        };
        if connected {
            let now = Instant::now();
            *self.connected_at.lock().unwrap_or_else(PoisonError::into_inner) = now;
            *self.last_request.lock().unwrap_or_else(PoisonError::into_inner) = now;
            self.epoch.store(self.sessions.epoch(), Ordering::Relaxed);
        }
        Ok(connected)
    }

    fn read_some(&self, buf: &mut [u8], limit: Limit<'_>) -> io::Result<usize> {
        let _guard = self.read_lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut overlapped = Self::overlapped(&self.read_event);
        // SAFETY: `buf` and `overlapped` outlive the operation because
        // `finish` blocks until the kernel has completed or cancelled it.
        let started = unsafe { ReadFile(self.handle.0, Some(buf), None, Some(&mut overlapped)) };
        // A broken pipe surfaces as an error; the frame reader reports it.
        Ok(self.finish(started, &overlapped, &self.read_event, limit)? as usize)
    }

    /// Writes one complete frame; frames from different threads never mix.
    ///
    /// A client that does not read within the write limit, or a set `cancel`
    /// flag, abandons the write and marks the client to be dropped.
    pub fn write_frame_bytes(
        &self,
        mut bytes: &[u8],
        cancel: Option<&AtomicBool>,
    ) -> io::Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(PoisonError::into_inner);
        while !bytes.is_empty() {
            if self.gone() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let mut overlapped = Self::overlapped(&self.write_event);
            // SAFETY: as in `read_some`; the buffer is only read by the OS.
            let started =
                unsafe { WriteFile(self.handle.0, Some(bytes), None, Some(&mut overlapped)) };
            let limit = Limit::Write(cancel);
            let written = self.finish(started, &overlapped, &self.write_event, limit)? as usize;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[written..];
        }
        Ok(())
    }

    /// Gives the client a moment to take what was sent to it. Dropping the
    /// connection discards what the client has not read yet, so this waits
    /// until the client hangs up, at most the linger limit. Anything the
    /// client still sends is thrown away. Skipped when the server stops or
    /// the client already stopped reading. The wait always ends: unlike
    /// flushing the pipe, it does not depend on the client ever reading.
    /// A client being turned away gets the turn-away limit instead.
    fn linger(&self) {
        if self.gone() {
            return;
        }
        let most = if self.turning_away() { self.limits.turn_away } else { self.limits.linger };
        let end = Instant::now() + most;
        let mut scratch = [0u8; 256];
        while Instant::now() < end {
            match self.read_some(&mut scratch, Limit::Until(end)) {
                Ok(read) if read > 0 => {}
                _ => break,
            }
        }
    }

    /// Lets the client take what was sent, then drops the connection. The
    /// instance stays usable: see [`Pipe::recycle`].
    pub fn disconnect(&self) {
        self.linger();
        // SAFETY: the call only takes the valid pipe handle.
        let _ = unsafe { DisconnectNamedPipe(self.handle.0) };
    }

    /// Drops the connection and makes the instance ready to be connected to
    /// by the next client, without ever closing it.
    pub fn recycle(&self) {
        self.disconnect();
        self.dead.store(false, Ordering::Relaxed);
        self.asked.store(false, Ordering::Relaxed);
        self.subscribed.store(false, Ordering::Relaxed);
        self.turning_away.store(false, Ordering::Relaxed);
    }
}

impl Read for &Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Looked at before every read as well, not only while one waits: a
        // client that sends a byte now and then completes every read before
        // the wait would look.
        if self.request_overdue() {
            self.drop_client();
            return Err(io::ErrorKind::TimedOut.into());
        }
        match self.read_some(buf, Limit::Request) {
            // The client closing its end is a clean end of stream.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            other => other,
        }
    }
}

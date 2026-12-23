//! The presents of every program, as Windows' event tracing reports them
//! ("Milestone 5: the overlay" in `docs/ARCHITECTURE.md`). Changes nothing
//! but one event tracing session of this app's own name, which exists while
//! a [`PresentTrace`] does. Needs administrator rights or LocalSystem.
//!
//! Two providers are asked, each for its present events alone:
//!
//! - `Microsoft-Windows-DXGI`, events 42 and 55: a program's call of
//!   `Present`, with its swap chain;
//! - `Microsoft-Windows-DxgKrnl`, event 184: a present that reached the
//!   graphics kernel, with its window, whatever interface the program used.
//!
//! What the events hold is read from Windows' own description of the two
//! providers (`wevtutil get-publisher`).
//!
//! References (Microsoft Learn): `StartTraceW`, `EVENT_TRACE_PROPERTIES`
//! ("Your component should clean up the orphaned session"), "Logging Mode
//! Constants", `EnableTraceEx2`, `EVENT_FILTER_DESCRIPTOR` and
//! `EVENT_FILTER_EVENT_ID`, `OpenTraceW`, `EVENT_TRACE_LOGFILEW`,
//! `ProcessTrace`, `CloseTrace`, `ControlTraceW`, `EVENT_RECORD`.

use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::thread::JoinHandle;

use gt_core::frames::{Present, PresentFrom};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_NO_SYSTEM_RESOURCES, ERROR_SUCCESS,
    WIN32_ERROR,
};
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_FILTER_DESCRIPTOR, EVENT_FILTER_TYPE_EVENT_ID,
    EVENT_HEADER_FLAG_32_BIT_HEADER, EVENT_RECORD, EVENT_TRACE_CONTROL, EVENT_TRACE_CONTROL_FLUSH,
    EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW,
    EVENT_TRACE_NO_PER_PROCESSOR_BUFFERING, EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE,
    PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME,
    WNODE_FLAG_TRACED_GUID,
};

/// The name of the service's session. One name for good, so that a session
/// that was left behind is found and ended.
pub const SESSION_NAME: &str = "GPUTuner2 frame times";

const DXGI: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
const DXGI_KEYWORDS: u64 = 0x2;
const DXGI_PRESENT: u16 = 42;
const DXGI_PRESENT_PLANES: u16 = 55;
/// `DXGI_PRESENT_TEST`: a question whether to draw, with no picture.
const DXGI_TEST_FLAG: u32 = 1;

const KERNEL: GUID = GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d);
const KERNEL_KEYWORDS: u64 = 0x800_0000;
const KERNEL_PRESENT: u16 = 184;

/// `TRACE_LEVEL_INFORMATION`. The events asked for are of level 0, which
/// every level lets through.
const LEVEL: u8 = 4;
/// What `OpenTraceW` gives when it fails.
const INVALID_TRACE: u64 = u64::MAX;

/// Small buffers: the events are small, and few thousand a second at most.
const BUFFER_KB: u32 = 16;
const BUFFERS: (u32, u32) = (4, 32);

/// Takes each present, on the trace's own thread.
pub type Sink = Box<dyn Fn(Present) + Send + Sync>;

/// Why there are no presents.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TraceError {
    /// The program has not the rights.
    #[error("Windows lets only an administrator trace presents")]
    NoRights,
    /// Every session Windows allows is taken.
    #[error("every event tracing session Windows allows is in use by other programs")]
    NoneFree,
    /// Another call failed.
    #[error("Windows' event tracing: {call} failed with code {code}")]
    Failed {
        /// The function that failed.
        call: &'static str,
        /// Its error code.
        code: u32,
    },
}

fn failed(call: &'static str, error: WIN32_ERROR) -> TraceError {
    match error {
        ERROR_ACCESS_DENIED => TraceError::NoRights,
        ERROR_NO_SYSTEM_RESOURCES => TraceError::NoneFree,
        WIN32_ERROR(code) => TraceError::Failed { call, code },
    }
}

/// The properties of a session with room for its name behind them, as the
/// calls want it. In units of 8 bytes for the alignment.
struct Properties(Vec<u64>);

impl Properties {
    fn new(name: &HSTRING) -> Self {
        let head = size_of::<EVENT_TRACE_PROPERTIES>();
        let bytes = head + (name.len() + 1) * size_of::<u16>();
        let mut memory = Self(vec![0; bytes.div_ceil(size_of::<u64>())]);
        // SAFETY: the memory is at least as large as the structure, aligned
        // for it, and zero is a valid value of each of its fields.
        let p = unsafe { &mut *memory.ptr() };
        // Neither can pass 32 bits: the names are this file's callers'.
        p.Wnode.BufferSize = bytes as u32;
        p.LoggerNameOffset = head as u32;
        p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        // Stamped by the performance counter.
        p.Wnode.ClientContext = 1;
        p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_NO_PER_PROCESSOR_BUFFERING;
        p.BufferSize = BUFFER_KB;
        (p.MinimumBuffers, p.MaximumBuffers) = BUFFERS;
        // The shortest there is; whoever needs them sooner calls `flush`.
        p.FlushTimer = 1;
        memory
    }

    fn ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
        self.0.as_mut_ptr().cast()
    }
}

/// Tells the session called `name` to do something; its counts come back.
fn control(name: &HSTRING, what: EVENT_TRACE_CONTROL) -> (WIN32_ERROR, Properties) {
    let mut properties = Properties::new(name);
    // SAFETY: a zero handle means "by name"; the name and the properties,
    // with room for the name, live until the call returns.
    let error =
        unsafe { ControlTraceW(CONTROLTRACE_HANDLE::default(), name, properties.ptr(), what) };
    (error, properties)
}

/// Ends a session of `name` that a program left behind. `true` when there
/// was one.
pub fn end_left_behind(name: &str) -> bool {
    control(&HSTRING::from(name), EVENT_TRACE_CONTROL_STOP).0 == ERROR_SUCCESS
}

/// The present an event reports, or `None` for one that is not a picture.
/// `narrow` for a program of 32 bits, whose pointers have four bytes. Pure.
fn present_of(provider: &GUID, id: u16, narrow: bool, data: &[u8]) -> Option<(PresentFrom, u64)> {
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let pointer = |at: usize| {
        if narrow {
            word(at).map(u64::from)
        } else {
            Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
        }
    };
    let wide = if narrow { 4 } else { 8 };
    if *provider == DXGI && (id == DXGI_PRESENT || id == DXGI_PRESENT_PLANES) {
        // The swap chain, then the flags.
        let test = word(wide).is_some_and(|flags| flags & DXGI_TEST_FLAG != 0);
        return (!test).then(|| (PresentFrom::Dxgi, pointer(0).unwrap_or(0)));
    }
    if *provider == KERNEL && id == KERNEL_PRESENT {
        // Context, window, source, interval, flags, then the outcome, which
        // is negative for a present that failed.
        let refused = word(4 + wide + 12).is_some_and(|status| (status as i32) < 0);
        return (!refused).then(|| (PresentFrom::Kernel, pointer(4).unwrap_or(0)));
    }
    None
}

/// Called by Windows for each event, on the thread in `ProcessTrace`.
unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    // SAFETY: Windows gives a valid record for the length of the call.
    let Some(record) = (unsafe { record.as_ref() }) else { return };
    // SAFETY: the context is the sink `PresentTrace::start` made, which is
    // freed only after the thread this runs on has ended.
    let Some(sink) = (unsafe { record.UserContext.cast::<Sink>().as_ref() }) else { return };
    let data: &[u8] = if record.UserData.is_null() {
        &[]
    } else {
        // SAFETY: Windows gives that many bytes behind the pointer.
        unsafe {
            std::slice::from_raw_parts(record.UserData.cast(), usize::from(record.UserDataLength))
        }
    };
    let header = &record.EventHeader;
    let narrow = u32::from(header.Flags) & EVENT_HEADER_FLAG_32_BIT_HEADER != 0;
    let seen = present_of(&header.ProviderId, header.EventDescriptor.Id, narrow, data);
    let Some((from, picture)) = seen else { return };
    let at = u64::try_from(header.TimeStamp).unwrap_or(0);
    // A panic must not reach Windows' code.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        sink(Present { pid: header.ProcessId, from, picture, at });
    }));
}

/// A running session with its reader. Both end when it is dropped.
pub struct PresentTrace {
    name: HSTRING,
    reader: PROCESSTRACE_HANDLE,
    thread: Option<JoinHandle<()>>,
    sink: *mut Sink,
}

// SAFETY: the handle and the pointer are not tied to a thread; the pointer
// is used again only to free the sink, in `drop`, and the sink is `Send`
// and `Sync`.
unsafe impl Send for PresentTrace {}

/// Asks one provider for the events `ids` alone.
fn enable(
    session: CONTROLTRACE_HANDLE,
    provider: &GUID,
    keywords: u64,
    ids: &[u16],
) -> Result<(), TraceError> {
    // EVENT_FILTER_EVENT_ID: FilterIn (a byte), a reserved byte, the count,
    // the ids.
    let mut filter: Vec<u16> = vec![1, ids.len() as u16];
    filter.extend_from_slice(ids);
    let mut descriptor = EVENT_FILTER_DESCRIPTOR {
        Ptr: filter.as_ptr() as u64,
        Size: std::mem::size_of_val(filter.as_slice()) as u32,
        Type: EVENT_FILTER_TYPE_EVENT_ID,
    };
    let parameters = ENABLE_TRACE_PARAMETERS {
        Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
        EnableFilterDesc: &mut descriptor,
        FilterDescCount: 1,
        ..Default::default()
    };
    // SAFETY: the session is open; every pointer is to a local that lives
    // until the call returns.
    let error = unsafe {
        EnableTraceEx2(
            session,
            provider,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
            LEVEL,
            keywords,
            0,
            0,
            Some(&parameters),
        )
    };
    if error == ERROR_SUCCESS { Ok(()) } else { Err(failed("EnableTraceEx2", error)) }
}

impl PresentTrace {
    /// Starts the session `name`, ending one of that name that was left
    /// behind, and gives every present to `sink`.
    pub fn start(name: &str, sink: Sink) -> Result<Self, TraceError> {
        let name = HSTRING::from(name);
        let mut session = CONTROLTRACE_HANDLE::default();
        let mut begin = || {
            let mut properties = Properties::new(&name);
            // SAFETY: every pointer is to memory that lives until the call
            // returns, the properties with room for the name.
            unsafe { StartTraceW(&mut session, &name, properties.ptr()) }
        };
        let mut error = begin();
        if error == ERROR_ALREADY_EXISTS {
            let _ = control(&name, EVENT_TRACE_CONTROL_STOP);
            error = begin();
        }
        if error != ERROR_SUCCESS {
            return Err(failed("StartTraceW", error));
        }
        // From here on the session is ended by `drop`, on every way out.
        let mut trace = Self {
            name,
            reader: PROCESSTRACE_HANDLE { Value: INVALID_TRACE },
            thread: None,
            sink: Box::into_raw(Box::new(sink)),
        };
        enable(session, &KERNEL, KERNEL_KEYWORDS, &[KERNEL_PRESENT])?;
        enable(session, &DXGI, DXGI_KEYWORDS, &[DXGI_PRESENT, DXGI_PRESENT_PLANES])?;
        trace.read()?;
        Ok(trace)
    }

    /// Opens the session for reading and starts the thread that reads.
    fn read(&mut self) -> Result<(), TraceError> {
        let mut log = EVENT_TRACE_LOGFILEW {
            LoggerName: PWSTR(PCWSTR(self.name.as_ptr()).0.cast_mut()),
            Context: self.sink.cast::<c_void>(),
            ..Default::default()
        };
        log.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        log.Anonymous2.EventRecordCallback = Some(on_event);
        // SAFETY: the structure and the name in it live until the call
        // returns; the sink lives until the reader has ended (`drop`).
        self.reader = unsafe { OpenTraceW(&mut log) };
        if self.reader.Value == INVALID_TRACE {
            // The last error, as the call says.
            let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return Err(failed("OpenTraceW", WIN32_ERROR(error as u32)));
        }
        let reader = self.reader;
        let work = move || {
            // SAFETY: the handle is open; it is closed by `drop`, which
            // makes this call return.
            let _ = unsafe { ProcessTrace(&[reader], None, None) };
        };
        let thread = std::thread::Builder::new().name("gt-present-trace".into()).spawn(work);
        self.thread = Some(thread.map_err(|e| {
            failed("CreateThread", WIN32_ERROR(e.raw_os_error().unwrap_or(0) as u32))
        })?);
        Ok(())
    }

    /// Has what Windows holds back delivered now.
    pub fn flush(&self) {
        let _ = control(&self.name, EVENT_TRACE_CONTROL_FLUSH);
    }

    /// How many events were lost since the start; `None` when the session
    /// is gone (another program ended it).
    pub fn lost(&self) -> Option<u64> {
        let (error, mut properties) = control(&self.name, EVENT_TRACE_CONTROL_QUERY);
        // SAFETY: the memory holds the structure, which the call filled.
        let p = unsafe { &*properties.ptr() };
        (error == ERROR_SUCCESS).then(|| u64::from(p.EventsLost) + u64::from(p.RealTimeBuffersLost))
    }
}

impl Drop for PresentTrace {
    fn drop(&mut self) {
        if self.reader.Value != INVALID_TRACE {
            // SAFETY: opened by `read`, closed once, here. The reading
            // thread returns once it has handled what it has.
            let _ = unsafe { CloseTrace(self.reader) };
        }
        let _ = control(&self.name, EVENT_TRACE_CONTROL_STOP);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // SAFETY: made by `Box::into_raw` in `start` and freed once, here,
        // after the only thread that used it has ended.
        drop(unsafe { Box::from_raw(self.sink) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    #[test]
    fn a_programs_present_names_its_swap_chain_and_a_question_is_no_picture() {
        let wide = bytes(&[0x1000, 0x7f, 0, 1, 0, 0]);
        let chain = Some((PresentFrom::Dxgi, 0x7f_0000_1000));
        assert_eq!(present_of(&DXGI, 42, false, &wide), chain);
        assert_eq!(present_of(&DXGI, 55, false, &wide), chain);
        let narrow = bytes(&[0x1000, 0, 1, 0, 0]);
        assert_eq!(present_of(&DXGI, 42, true, &narrow), Some((PresentFrom::Dxgi, 0x1000)));
        assert_eq!(present_of(&DXGI, 42, false, &bytes(&[0x1000, 0, 1, 0, 0, 0])), None);
        assert_eq!(present_of(&DXGI, 42, true, &bytes(&[0x1000, 1, 0, 0, 0])), None);
        assert_eq!(present_of(&DXGI, 43, false, &wide), None, "the end of the call");
    }

    #[test]
    fn the_kernels_present_names_its_window_and_one_that_failed_is_no_picture() {
        // Context, window, source, interval, flags, status, allocations.
        let good = bytes(&[9, 0x20a, 0, 0, 1, 0, 0, 1, 0, 2, 0]);
        assert_eq!(present_of(&KERNEL, 184, false, &good), Some((PresentFrom::Kernel, 0x20a)));
        let bad = bytes(&[9, 0x20a, 0, 0, 1, 0, 0xc01e_0001, 1, 0, 2, 0]);
        assert_eq!(present_of(&KERNEL, 184, false, &bad), None);
        let narrow = bytes(&[9, 0x20a, 0, 1, 0, 0, 1, 2]);
        assert_eq!(present_of(&KERNEL, 184, true, &narrow), Some((PresentFrom::Kernel, 0x20a)));
        assert_eq!(present_of(&KERNEL, 168, false, &good), None);
        assert_eq!(present_of(&DXGI, 184, false, &good), None);
    }

    #[test]
    fn an_event_that_is_too_short_is_still_a_present() {
        assert_eq!(present_of(&KERNEL, 184, false, &[1, 2]), Some((PresentFrom::Kernel, 0)));
        assert_eq!(present_of(&DXGI, 42, false, &[]), Some((PresentFrom::Dxgi, 0)));
    }

    #[test]
    fn the_properties_have_room_for_the_name() {
        let name = HSTRING::from(SESSION_NAME);
        let mut properties = Properties::new(&name);
        let bytes = properties.0.len() * 8;
        // SAFETY: made just now, large enough and aligned.
        let p = unsafe { &*properties.ptr() };
        let end = p.LoggerNameOffset as usize + (name.len() + 1) * 2;
        assert!(end <= p.Wnode.BufferSize as usize && p.Wnode.BufferSize as usize <= bytes);
        assert_eq!(p.LogFileNameOffset, 0, "no file is ever written");
    }

    #[test]
    fn a_session_starts_for_an_administrator_and_is_refused_in_words_to_others() {
        // A name of this test's own, never the service's.
        let name = format!("GPUTuner2 test {}", std::process::id());
        match PresentTrace::start(&name, Box::new(|_| {})) {
            Ok(trace) => {
                trace.flush();
                assert!(trace.lost().is_some());
                drop(trace);
                assert!(!end_left_behind(&name), "nothing is left of it");
            }
            Err(error) => {
                assert_eq!(error, TraceError::NoRights);
                assert!(error.to_string().contains("administrator"));
            }
        }
    }
}

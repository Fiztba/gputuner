//! AMD's ADLX library (`amdadlx64.dll`), read only.
//!
//! The library comes with AMD's graphics driver. It is loaded at run time
//! from the system directory by its full path, and never linked or bundled.
//! What is here is written from the headers and the documentation AMD
//! publishes. <https://gpuopen.com/manuals/adlx/>
//!
//! ADLX hands out interfaces: objects that begin with a pointer to a table
//! of functions, called by their position in it. The first three are the
//! same for all: take a reference, give one back, ask for another interface.
//! **A wrong position calls another function**, and some of those switch the
//! GPU off. The positions below are what a C compiler gives AMD's headers
//! (`tests/library`).
//!
//! [`MetricsLibrary`] is the seam: the backend talks to it, and tests put
//! their own in its place.

use std::ffi::{c_char, c_void, CStr};
use std::ptr::NonNull;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::library::{Again, LibraryError};
use gt_core::GpuError;
use gt_gpu_generic::Luid;
use gt_platform::process::{current_process_id, session_of, somebody_is_signed_in};
use windows::core::{w, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, ERROR_MOD_NOT_FOUND, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

/// What every read of a closed backend says.
pub const ADAPTER_RESTARTING: &str =
    "the graphics adapter is restarting, so AMD's library is closed until it is back";

/// The interface this app was written for: `ADLX_FULL_VERSION` of 2.0.0.125.
const APP_VERSION: u64 = 2 << 48 | 125;

/// Names of `ADLX_RESULT`, by its value.
const RESULTS: [&str; 19] = [
    "OK",
    "ALREADY_ENABLED",
    "ALREADY_INITIALIZED",
    "FAIL",
    "INVALID_ARGS",
    "BAD_VER",
    "UNKNOWN_INTERFACE",
    "TERMINATED",
    "ADL_INIT_ERROR",
    "NOT_FOUND",
    "INVALID_OBJECT",
    "ORPHAN_OBJECTS",
    "NOT_SUPPORTED",
    "PENDING_OPERATION",
    "GPU_INACTIVE",
    "GPU_IN_USE",
    "TIMEOUT_OPERATION",
    "NOT_ACTIVE",
    "RESET_NEEDED",
];
/// The last value that is no failure.
const ALREADY_INITIALIZED: i32 = 2;
/// The answer of every call once the user has signed out.
const ORPHAN_OBJECTS: i32 = 11;

/// Why the library gave no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdlxError {
    /// There is no such library: no AMD driver, or an old one.
    #[error("the installed graphics driver has no ADLX library from AMD")]
    NotInstalled,
    /// The library is there and Windows did not load it.
    #[error("AMD's library did not load ({0:#010x})")]
    NotLoaded(u32),
    /// The library is from before the version this app needs.
    #[error("the installed graphics driver is too old: this needs AMD's ADLX library 1.4 or newer")]
    TooOld,
    /// The library started and does not list the GPU.
    #[error("AMD's library does not list this GPU")]
    NotListed,
    /// Nobody is signed in, and this is a service.
    #[error("AMD's driver answers only while somebody is signed in to Windows")]
    SignedOut,
    /// A call failed.
    #[error("AMD's library answered {call} with {}", name_of(*code))]
    Code {
        /// The function that was called.
        call: &'static str,
        /// Its answer.
        code: i32,
    },
    /// A call succeeded and gave nothing.
    #[error("AMD's library gave nothing for {0}")]
    Nothing(&'static str),
    /// The library was closed because the adapter is about to stop.
    #[error("{ADAPTER_RESTARTING}")]
    Closed,
}

/// The name of a result, with its number.
fn name_of(code: i32) -> String {
    let name = usize::try_from(code).ok().and_then(|code| RESULTS.get(code));
    name.map_or_else(|| code.to_string(), |name| format!("{name} ({code})"))
}

impl AdlxError {
    /// True when this is no fault: the library does not serve this GPU, is
    /// not there or waits for a user, and that is all there is to say.
    pub fn is_not_offered(&self) -> bool {
        matches!(self, Self::NotInstalled | Self::TooOld | Self::NotListed | Self::SignedOut)
    }
}

impl LibraryError for AdlxError {
    fn closed() -> Self {
        Self::Closed
    }

    fn again(&self) -> Again {
        match self {
            Self::NotInstalled | Self::TooOld | Self::Closed => Again::Never,
            Self::SignedOut => Again::NextPass,
            _ => Again::Later,
        }
    }
}

impl From<AdlxError> for GpuError {
    fn from(error: AdlxError) -> Self {
        GpuError::other(error.to_string())
    }
}

/// Turns the answer of `call` into a result.
fn check(call: &'static str, code: i32) -> Result<(), AdlxError> {
    match code {
        0..=ALREADY_INITIALIZED => Ok(()),
        ORPHAN_OBJECTS => Err(AdlxError::SignedOut),
        _ => Err(AdlxError::Code { call, code }),
    }
}

/// What can be read of a GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    /// Percent.
    Usage,
    /// Megahertz, of the chip.
    Clock,
    /// Megahertz.
    MemoryClock,
    /// Degrees Celsius, at the edge of the chip.
    Temperature,
    /// Degrees Celsius, the highest on the chip.
    Hotspot,
    /// Watts. AMD does not say of what more than "the GPU".
    ChipPower,
    /// Watts, everything on the board.
    BoardPower,
    /// Turns a minute.
    FanSpeed,
    /// Millivolts.
    Voltage,
    /// Degrees Celsius.
    MemoryTemperature,
    /// Percent.
    FanDuty,
}

/// Which version of the interfaces has a metric: each has all of those
/// before it as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Since {
    /// `IADLXGPUMetricsSupport` and `IADLXGPUMetrics`.
    First,
    /// `...Support1` and `...Metrics1`.
    Version1,
    /// `...Support3` and `...Metrics3`.
    Version3,
}

/// Where one metric is.
struct Place {
    metric: Metric,
    since: Since,
    /// Position of the function that says whether it is supported.
    supported: usize,
    /// Position of the function that reads it.
    value: usize,
    /// Read as a whole number, else as a `double`.
    whole: bool,
}

const fn place(metric: Metric, since: Since, supported: usize, value: usize, whole: bool) -> Place {
    Place { metric, since, supported, value, whole }
}

const COUNT: usize = 11;
/// Every metric, in the order of [`Metric`].
const PLACES: [Place; COUNT] = [
    place(Metric::Usage, Since::First, 3, 4, false),
    place(Metric::Clock, Since::First, 4, 5, true),
    place(Metric::MemoryClock, Since::First, 5, 6, true),
    place(Metric::Temperature, Since::First, 6, 7, false),
    place(Metric::Hotspot, Since::First, 7, 8, false),
    place(Metric::ChipPower, Since::First, 8, 9, false),
    place(Metric::BoardPower, Since::First, 9, 10, false),
    place(Metric::FanSpeed, Since::First, 10, 11, true),
    place(Metric::Voltage, Since::First, 12, 13, true),
    place(Metric::MemoryTemperature, Since::Version1, 25, 15, false),
    place(Metric::FanDuty, Since::Version3, 33, 19, true),
];

/// Positions in the tables that are no metric.
mod at {
    pub const RELEASE: usize = 1;
    pub const QUERY_INTERFACE: usize = 2;
    /// `IADLXSystem`.
    pub const SYSTEM_GPUS: usize = 1;
    pub const SYSTEM_MONITORING: usize = 9;
    /// `IADLXGPUList`.
    pub const LIST_SIZE: usize = 3;
    pub const LIST_AT: usize = 11;
    /// `IADLXGPU`, and `IADLXGPU2` for the LUID.
    pub const GPU_TYPE: usize = 5;
    pub const GPU_LUID: usize = 34;
    /// `IADLXPerformanceMonitoringServices`.
    pub const MONITORING_CURRENT: usize = 18;
    pub const MONITORING_SUPPORTED: usize = 21;
}

/// The metrics the library says a GPU supports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Supported([bool; COUNT]);

impl Supported {
    /// Whether `metric` is among them.
    pub fn has(&self, metric: Metric) -> bool {
        self.0[metric as usize]
    }

    /// Adds `metric`.
    pub fn with(mut self, metric: Metric) -> Self {
        self.0[metric as usize] = true;
        self
    }
}

/// One reading: what was supported and answered.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Metrics([Option<f64>; COUNT]);

impl Metrics {
    /// The value of `metric`, in the unit it is documented in.
    pub fn get(&self, metric: Metric) -> Option<f64> {
        self.0[metric as usize]
    }

    /// Sets `metric` to `value`.
    pub fn with(mut self, metric: Metric, value: f64) -> Self {
        self.0[metric as usize] = Some(value);
        self
    }
}

/// One GPU as the library lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adapter {
    /// The adapter's LUID: what Windows lists it by as well.
    pub luid: Luid,
    /// True for a card of its own, false for a processor's graphics and
    /// where the library does not say.
    pub card: bool,
    /// What can be read of it.
    pub supported: Supported,
}

/// The library, started. Dropping it ends it.
pub trait MetricsLibrary: Send {
    /// The library's version, for example `1.4`.
    fn version(&self) -> String;
    /// The GPUs it lists.
    fn adapters(&self) -> &[Adapter];
    /// One reading of the GPU at this position of [`Self::adapters`].
    fn metrics(&self, adapter: usize) -> Result<Metrics, AdlxError>;
}

/// An interface as the library hands it out: it begins with the pointer to
/// its table.
type Raw = *mut *const *const c_void;

/// The function at `position` of an interface's table.
///
/// # Safety
/// `this` is a live interface whose table has the function type `F` there.
unsafe fn function<F: Copy>(this: NonNull<*const *const c_void>, position: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
    // SAFETY: the caller's promise; a function pointer is as large as any.
    unsafe {
        let entry = this.as_ref().add(position);
        std::mem::transmute_copy::<*const c_void, F>(&*entry)
    }
}

/// An interface that something else keeps: an [`Object`], or the running
/// library itself, whose system interface is not counted.
#[derive(Clone, Copy)]
struct Interface(NonNull<*const *const c_void>);

type GetFn<T> = unsafe extern "system" fn(Raw, *mut T) -> i32;
type MakeFn = unsafe extern "system" fn(Raw, *mut Raw) -> i32;
type MakeOfFn = unsafe extern "system" fn(Raw, Raw, *mut Raw) -> i32;
type MakeAtFn = unsafe extern "system" fn(Raw, u32, *mut Raw) -> i32;
type QueryFn = unsafe extern "system" fn(Raw, PCWSTR, *mut Raw) -> i32;
type SizeFn = unsafe extern "system" fn(Raw) -> u32;
type ReleaseFn = unsafe extern "system" fn(Raw) -> i32;

impl Interface {
    fn raw(self) -> Raw {
        self.0.as_ptr()
    }

    /// Asks the function at `position` for one value.
    ///
    /// # Safety
    /// The table has a function there that writes one `T`, for which zero is
    /// a value.
    unsafe fn get<T: Default>(self, position: usize, call: &'static str) -> Result<T, AdlxError> {
        let mut value = T::default();
        // SAFETY: the caller's promise; `value` outlives the call.
        let code = unsafe { function::<GetFn<T>>(self.0, position)(self.raw(), &mut value) };
        check(call, code).map(|()| value)
    }

    /// Takes what a call with a place for an interface gave.
    fn made(call: &'static str, code: i32, made: Raw) -> Result<Object, AdlxError> {
        check(call, code)?;
        NonNull::new(made).map(|made| Object(Interface(made))).ok_or(AdlxError::Nothing(call))
    }

    /// The same object by another of its interfaces. `None` when the library
    /// does not have that one.
    ///
    /// # Safety
    /// This is a counted interface, so that what it gives is ours to give
    /// back, and `id` ends with a NUL.
    unsafe fn query(self, id: PCWSTR) -> Result<Option<Object>, AdlxError> {
        let mut made: Raw = std::ptr::null_mut();
        // SAFETY: every counted interface has this function.
        let code = unsafe {
            function::<QueryFn>(self.0, at::QUERY_INTERFACE)(self.raw(), id, &mut made)
        };
        match Self::made("QueryInterface", code, made) {
            Ok(object) => Ok(Some(object)),
            // Everybody has signed out: no word about the interface.
            Err(AdlxError::SignedOut) => Err(AdlxError::SignedOut),
            Err(_) => Ok(None),
        }
    }
}

/// One reference to an interface. Dropping it gives the reference back.
struct Object(Interface);

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: the reference is ours and is given back once.
        unsafe { function::<ReleaseFn>(self.0 .0, at::RELEASE)(self.0.raw()) };
    }
}

type InitFn = unsafe extern "C" fn(u64, *mut Raw) -> i32;
type VersionFn = unsafe extern "C" fn(*mut *const c_char) -> i32;
type EndFn = unsafe extern "C" fn() -> i32;
type RawFn = unsafe extern "system" fn() -> isize;

/// The functions looked up.
#[derive(Clone, Copy)]
struct Functions {
    init: InitFn,
    version: VersionFn,
    end: EndFn,
}

/// The loaded module. Dropping it frees it.
struct Module(HMODULE);

impl Module {
    /// Loads the library from the system directory.
    fn load() -> Result<Self, AdlxError> {
        let mut dir = [0u16; 512];
        // SAFETY: the slice is a valid writable buffer, and at most its
        // length is written.
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() {
            return Err(AdlxError::NotInstalled);
        }
        let mut path = dir[..len].to_vec();
        path.extend("\\amdadlx64.dll\0".encode_utf16());
        Self::load_from(&path)
    }

    /// Loads the library at `path`, an absolute path with a NUL at its end.
    fn load_from(path: &[u16]) -> Result<Self, AdlxError> {
        assert_eq!(path.last(), Some(&0));
        // SAFETY: `path` is NUL-terminated and outlives the call; what the
        // library imports is looked for in the system directory only.
        let loaded =
            unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
        match loaded {
            Ok(module) => Ok(Self(module)),
            Err(error) if error.code() == HRESULT::from(ERROR_MOD_NOT_FOUND) => {
                Err(AdlxError::NotInstalled)
            }
            Err(error) => Err(AdlxError::NotLoaded(error.code().0 as u32)),
        }
    }

    fn function(&self, name: &'static CStr) -> Result<RawFn, AdlxError> {
        // SAFETY: the module is loaded and the name is NUL-terminated.
        unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) }.ok_or(AdlxError::TooOld)
    }

    fn functions(&self) -> Result<Functions, AdlxError> {
        let init = self.function(c"ADLXInitialize")?;
        let version = self.function(c"ADLXQueryVersion")?;
        let end = self.function(c"ADLXTerminate")?;
        // SAFETY: each is the function of that name, and the types above are
        // the signatures of the published header.
        unsafe {
            Ok(Functions {
                init: std::mem::transmute::<RawFn, InitFn>(init),
                version: std::mem::transmute::<RawFn, VersionFn>(version),
                end: std::mem::transmute::<RawFn, EndFn>(end),
            })
        }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the handle came from `LoadLibraryExW` and is freed once.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

/// The real library, started. There must be one in the process at a time:
/// see [`Shared`].
struct Adlx {
    functions: Functions,
    version: String,
    monitoring: Option<Object>,
    adapters: Vec<Adapter>,
    /// One for each of `adapters`.
    gpus: Vec<Object>,
    /// Freed last: `Drop` below calls into it first.
    _module: Option<Module>,
}

// SAFETY: the interfaces belong to the process. AMD's documentation names no
// thread they are bound to, and its service sample starts the library on one
// thread and reads on another. All calls are made under one lock.
unsafe impl Send for Adlx {}

impl Adlx {
    /// Loads and starts the library and lists its GPUs.
    fn start() -> Result<Self, AdlxError> {
        let module = Module::load()?;
        Self::begin(module.functions()?, Some(module))
    }

    fn begin(functions: Functions, module: Option<Module>) -> Result<Self, AdlxError> {
        let mut system: Raw = std::ptr::null_mut();
        // SAFETY: `system` outlives the call.
        check("ADLXInitialize", unsafe { (functions.init)(APP_VERSION, &mut system) })?;
        // From here on dropping it ends the library.
        let mut started = Self {
            functions,
            version: String::new(),
            monitoring: None,
            adapters: Vec::new(),
            gpus: Vec::new(),
            _module: module,
        };
        started.version = started.query_version();
        let system = Interface(NonNull::new(system).ok_or(AdlxError::Nothing("ADLXInitialize"))?);
        started.list(system)?;
        Ok(started)
    }

    /// The library's version; empty when it does not say.
    fn query_version(&self) -> String {
        let mut text: *const c_char = std::ptr::null();
        // SAFETY: `text` outlives the call.
        let code = unsafe { (self.functions.version)(&mut text) };
        if check("ADLXQueryVersion", code).is_err() || text.is_null() {
            return String::new();
        }
        // SAFETY: on success this is a NUL-terminated text of the library's.
        unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
    }

    /// Fills in the GPUs and what each supports.
    fn list(&mut self, system: Interface) -> Result<(), AdlxError> {
        let make = |position, call| {
            let mut made: Raw = std::ptr::null_mut();
            // SAFETY: both functions of the system interface that this is
            // used for take a place for an interface and nothing else.
            let code =
                unsafe { function::<MakeFn>(system.0, position)(system.raw(), &mut made) };
            Interface::made(call, code, made)
        };
        let monitoring = make(at::SYSTEM_MONITORING, "GetPerformanceMonitoringServices")?;
        let monitoring = self.monitoring.insert(monitoring).0;
        let list = make(at::SYSTEM_GPUS, "GetGPUs")?;
        // SAFETY: `list` is an `IADLXGPUList`.
        let size = unsafe { function::<SizeFn>(list.0 .0, at::LIST_SIZE)(list.0.raw()) };
        let mut failed = None;
        for position in 0..size {
            match adapter(monitoring, list.0, position) {
                Ok((adapter, gpu)) => {
                    self.adapters.push(adapter);
                    self.gpus.push(gpu);
                }
                Err(error) => failed = Some(error),
            }
        }
        match failed {
            Some(AdlxError::SignedOut) => Err(AdlxError::SignedOut),
            Some(error) if self.adapters.is_empty() => Err(error),
            _ => Ok(()),
        }
    }
}

/// The GPU at `position` of `list`, as an `IADLXGPU2`.
fn adapter(
    monitoring: Interface,
    list: Interface,
    position: u32,
) -> Result<(Adapter, Object), AdlxError> {
    let mut made: Raw = std::ptr::null_mut();
    // SAFETY: `list` is an `IADLXGPUList`, and `position` is below its size.
    let code = unsafe { function::<MakeAtFn>(list.0, at::LIST_AT)(list.raw(), position, &mut made) };
    let first = Interface::made("At_GPUList", code, made)?;
    // SAFETY: a GPU is counted, so what it gives is ours to give back.
    let gpu = unsafe { first.0.query(w!("IADLXGPU2")) }?.ok_or(AdlxError::TooOld)?;
    // SAFETY: these are the functions of `IADLXGPU2` at those positions.
    let (luid, kind) = unsafe {
        (gpu.0.get::<[u32; 2]>(at::GPU_LUID, "LUID")?, gpu.0.get::<i32>(at::GPU_TYPE, "Type")?)
    };
    let adapter = Adapter {
        luid: Luid { low: luid[0], high: luid[1] as i32 },
        card: kind == 2,
        supported: supported(monitoring, gpu.0)?,
    };
    Ok((adapter, gpu))
}

/// Calls the function of the monitoring interface at `position`, which gives
/// something about `gpu`.
fn about(
    monitoring: Interface,
    position: usize,
    gpu: Interface,
    call: &'static str,
) -> Result<Object, AdlxError> {
    let mut made: Raw = std::ptr::null_mut();
    // SAFETY: both functions this is used for take a GPU and a place for an
    // interface; a pointer to an `IADLXGPU2` is one to its `IADLXGPU`.
    let code =
        unsafe { function::<MakeOfFn>(monitoring.0, position)(monitoring.raw(), gpu.raw(), &mut made) };
    Interface::made(call, code, made)
}

/// One object of the library's by each of the versions of its interface.
struct Versions([Option<Object>; 3]);

impl Versions {
    /// `first` and its successors, by the names the header gives them.
    fn of(first: Object, version1: PCWSTR, version3: PCWSTR) -> Result<Self, AdlxError> {
        // SAFETY: both kinds of object this is used for are counted.
        let (version1, version3) = unsafe { (first.0.query(version1)?, first.0.query(version3)?) };
        Ok(Self([Some(first), version1, version3]))
    }

    fn by(&self, since: Since) -> Option<Interface> {
        self.0[since as usize].as_ref().map(|object| object.0)
    }
}

/// What the library says it can read of `gpu`.
fn supported(monitoring: Interface, gpu: Interface) -> Result<Supported, AdlxError> {
    let first = about(monitoring, at::MONITORING_SUPPORTED, gpu, "GetSupportedGPUMetrics")?;
    let support =
        Versions::of(first, w!("IADLXGPUMetricsSupport1"), w!("IADLXGPUMetricsSupport3"))?;
    let mut found = Supported::default();
    for place in &PLACES {
        let Some(interface) = support.by(place.since) else { continue };
        // SAFETY: the function at this position of this version of the
        // interface writes one `adlx_bool`, a byte.
        match unsafe { interface.get::<u8>(place.supported, "IsSupported") } {
            Ok(0) => {}
            Ok(_) => found = found.with(place.metric),
            Err(AdlxError::SignedOut) => return Err(AdlxError::SignedOut),
            Err(_) => {}
        }
    }
    Ok(found)
}

impl MetricsLibrary for Adlx {
    fn version(&self) -> String {
        self.version.clone()
    }

    fn adapters(&self) -> &[Adapter] {
        &self.adapters
    }

    fn metrics(&self, adapter: usize) -> Result<Metrics, AdlxError> {
        let (Some(listed), Some(gpu), Some(monitoring)) =
            (self.adapters.get(adapter), self.gpus.get(adapter), &self.monitoring)
        else {
            return Err(AdlxError::NotListed);
        };
        let first = about(monitoring.0, at::MONITORING_CURRENT, gpu.0, "GetCurrentGPUMetrics")?;
        let current = Versions::of(first, w!("IADLXGPUMetrics1"), w!("IADLXGPUMetrics3"))?;
        let mut read = Metrics::default();
        let mut failed = None;
        for place in PLACES.iter().filter(|place| listed.supported.has(place.metric)) {
            let Some(interface) = current.by(place.since) else { continue };
            // SAFETY: the function at this position of this version of the
            // interface writes one `adlx_int` or one `double`, as the table
            // of places says.
            let value = unsafe {
                if place.whole {
                    interface.get::<i32>(place.value, "GPUMetrics").map(f64::from)
                } else {
                    interface.get::<f64>(place.value, "GPUMetrics")
                }
            };
            match value {
                Ok(value) => read = read.with(place.metric, value),
                Err(AdlxError::SignedOut) => return Err(AdlxError::SignedOut),
                Err(error) => failed = Some(error),
            }
        }
        match failed {
            Some(error) if read == Metrics::default() => Err(error),
            _ => Ok(read),
        }
    }
}

impl Drop for Adlx {
    fn drop(&mut self) {
        // Every interface goes back before the library is ended.
        self.gpus.clear();
        self.monitoring = None;
        // SAFETY: the library was started, and nothing of it is held. The
        // module is freed after this.
        let _ = unsafe { (self.functions.end)() };
    }
}

/// The library of this process, with how many use it.
///
/// ADLX is started and ended for the whole process, and a repeated discovery
/// has a second set of backends alive beside the engine's: the one that goes
/// must not end the library under the other.
static RUNNING: Mutex<Option<(usize, Adlx)>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<(usize, Adlx)>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One user of the process's library. The last one that goes ends it.
pub struct Shared {
    version: String,
    adapters: Vec<Adapter>,
}

impl Shared {
    /// Starts the library, or joins the one that is running. In a service
    /// only while somebody is signed in.
    pub fn start() -> Result<Self, AdlxError> {
        let session = session_of(current_process_id());
        if has_to_wait(session, somebody_is_signed_in) {
            return Err(AdlxError::SignedOut);
        }
        Self::join(Adlx::start)
    }

    fn join(start: impl FnOnce() -> Result<Adlx, AdlxError>) -> Result<Self, AdlxError> {
        let mut running = running();
        let (users, library) = match running.take() {
            Some((users, library)) => (users + 1, library),
            None => (1, start()?),
        };
        let joined = Self { version: library.version(), adapters: library.adapters.clone() };
        *running = Some((users, library));
        Ok(joined)
    }
}

/// Whether a process in `session` has to wait for somebody to sign in:
/// services run in session 0, and only they do.
fn has_to_wait(session: Option<u32>, signed_in: impl FnOnce() -> bool) -> bool {
    session == Some(0) && !signed_in()
}

impl MetricsLibrary for Shared {
    fn version(&self) -> String {
        self.version.clone()
    }

    fn adapters(&self) -> &[Adapter] {
        &self.adapters
    }

    fn metrics(&self, adapter: usize) -> Result<Metrics, AdlxError> {
        let running = running();
        let (_, library) = running.as_ref().ok_or(AdlxError::NotListed)?;
        library.metrics(adapter)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let mut running = running();
        if let Some((users, library)) = running.take() {
            if users > 1 {
                *running = Some((users - 1, library));
            }
            // Else it is dropped here, still under the lock, so that nobody
            // starts it while it ends.
        }
    }
}

#[cfg(test)]
mod tests;

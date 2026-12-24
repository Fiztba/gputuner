//! Intel's control library (`ControlLib.dll`), read only.
//!
//! The library comes with Intel's graphics driver. It is loaded at run time
//! from the system directory by its full path, and never linked or bundled.
//! The structures and codes here are written from the header and the
//! documentation Intel publishes; the library itself was not taken apart.
//! Five functions are looked up, and none of them sets anything.
//! <https://intel.github.io/drivers.gpu.control-library/>
//!
//! [`ControlLibrary`] is the seam: the backend talks to it, and tests put
//! their own in its place.

use std::ffi::{c_void, CStr};

use gt_core::library::{Again, LibraryError};
use gt_core::GpuError;
use gt_gpu_generic::Luid;
use windows::core::{HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, ERROR_MOD_NOT_FOUND, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

/// What every read of a closed backend says.
pub const ADAPTER_RESTARTING: &str =
    "the graphics adapter is restarting, so Intel's control library is closed until it is back";

/// `CTL_RESULT_SUCCESS`.
const SUCCESS: u32 = 0;
/// The codes that say the library does not serve this machine or this GPU:
/// unsupported version, unsupported feature, not implemented, platform not
/// supported, application not allowed.
const NOT_OFFERED: [u32; 5] = [0x4000_0009, 0x4000_000A, 0x4000_0015, 0x4000_0020, 0x4001_0002];

/// Why the library gave no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IgclError {
    /// There is no such library: no Intel driver, or an old one.
    #[error("the installed graphics driver has no Intel control library")]
    NotInstalled,
    /// The library is there and Windows did not load it.
    #[error("Intel's control library did not load ({0:#010x})")]
    NotLoaded(u32),
    /// The library lacks a function this app needs.
    #[error("Intel's control library has no {0}")]
    NoFunction(&'static str),
    /// The library started and does not list the GPU.
    #[error("Intel's control library does not list this GPU")]
    NotListed,
    /// A call answered with this code.
    #[error("Intel's control library answered {call} with {code:#010x}")]
    Code {
        /// The function that was called.
        call: &'static str,
        /// Its answer.
        code: u32,
    },
    /// The library was closed because the adapter is about to stop.
    #[error("{ADAPTER_RESTARTING}")]
    Closed,
}

impl IgclError {
    /// True when this is no fault: the library does not serve this GPU or is
    /// not there, and that is all there is to say.
    pub fn is_not_offered(&self) -> bool {
        match self {
            Self::NotInstalled | Self::NoFunction(_) | Self::NotListed => true,
            Self::Code { code, .. } => NOT_OFFERED.contains(code),
            Self::NotLoaded(_) | Self::Closed => false,
        }
    }
}

impl LibraryError for IgclError {
    fn closed() -> Self {
        Self::Closed
    }

    fn again(&self) -> Again {
        match self {
            Self::NotInstalled | Self::Closed => Again::Never,
            _ => Again::Later,
        }
    }
}

impl From<IgclError> for GpuError {
    fn from(error: IgclError) -> Self {
        GpuError::other(error.to_string())
    }
}

/// Turns the answer of `call` into a result.
fn check(call: &'static str, code: u32) -> Result<(), IgclError> {
    if code == SUCCESS {
        Ok(())
    } else {
        Err(IgclError::Code { call, code })
    }
}

/// One adapter as the library lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adapter {
    /// The adapter's LUID: what Windows lists it by as well.
    pub luid: Luid,
    /// True for a processor's own graphics.
    pub integrated: bool,
}

/// The library, started. Dropping it closes it.
pub trait ControlLibrary: Send {
    /// The version of the interface it speaks, for example `1.1`.
    fn version(&self) -> String;
    /// The adapters it lists.
    fn adapters(&self) -> &[Adapter];
    /// One reading of the adapter at this position of [`Self::adapters`].
    fn telemetry(&self, adapter: usize) -> Result<Telemetry, IgclError>;
}

/// `ctl_oc_telemetry_item_t`: one value with its unit and type.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Item {
    /// Not zero when the value is there.
    pub supported: u8,
    /// `ctl_units_t`.
    pub units: u32,
    /// `ctl_data_type_t`.
    pub kind: u32,
    /// The union of all types, as its eight bytes.
    pub value: u64,
}

/// `ctl_psu_info_t`: one power connector. Not read, only its size counts.
#[allow(dead_code)]
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Connector {
    supported: u8,
    kind: u32,
    energy: Item,
    voltage: Item,
}

/// `ctl_power_telemetry_t`: one reading of everything.
#[allow(dead_code)]
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Telemetry {
    pub(crate) size: u32,
    pub(crate) version: u8,
    /// When the counters were read, in seconds.
    pub time: Item,
    /// Energy the chip has used.
    pub chip_energy: Item,
    /// Voltage of the chip.
    pub voltage: Item,
    /// Clock of the chip.
    pub clock: Item,
    /// Highest temperature of the chip.
    pub temperature: Item,
    /// Time any engine was busy.
    pub busy: Item,
    pub(crate) render_busy: Item,
    pub(crate) media_busy: Item,
    /// Held down by power, temperature, current, voltage, and by little to
    /// do. Nothing says whether the driver fills these in.
    pub limited: [u8; 5],
    pub(crate) memory_energy: Item,
    pub(crate) memory_voltage: Item,
    /// Clock of the memory.
    pub memory_clock: Item,
    pub(crate) memory_rate: Item,
    pub(crate) memory_read: Item,
    pub(crate) memory_write: Item,
    /// Highest temperature of the memory.
    pub memory_temperature: Item,
    pub(crate) memory_limited: [u8; 5],
    /// Energy the whole card has used.
    pub card_energy: Item,
    pub(crate) connectors: [Connector; 5],
    /// The fans' speeds.
    pub fans: [Item; 5],
    pub(crate) since_version_1: [Item; 9],
}

/// `ctl_init_args_t`.
#[allow(dead_code)]
#[repr(C)]
#[derive(Default)]
struct InitArgs {
    size: u32,
    version: u8,
    app_version: u32,
    flags: u32,
    supported_version: u32,
    application: [u32; 4],
}

/// `ctl_device_adapter_properties_t`. Most of it is not read.
#[allow(dead_code)]
#[repr(C)]
struct Properties {
    size: u32,
    version: u8,
    device_id: *mut c_void,
    device_id_size: u32,
    device_type: u32,
    functions: u32,
    driver_version: u64,
    firmware_version: [u64; 3],
    pci: [u32; 3],
    units: [u32; 3],
    name: [u8; 100],
    flags: u32,
    frequency: u32,
    subsystem: [u16; 2],
    place: [u8; 3],
    cores: u32,
    reserved: [u8; 108],
}

// The sizes a C compiler gives the header's structures on 64-bit Windows.
const _: () = assert!(size_of::<Item>() == 24 && size_of::<Connector>() == 56);
const _: () = assert!(size_of::<Telemetry>() == 1024 && size_of::<Properties>() == 320);
const _: () = assert!(size_of::<InitArgs>() == 36);

/// The interface this app was written for: 1.1.
const APP_VERSION: u32 = 0x0001_0001;
/// `CTL_INIT_FLAG_USE_LEVEL_ZERO`.
const USE_LEVEL_ZERO: u32 = 1;
/// `CTL_ADAPTER_PROPERTIES_FLAG_INTEGRATED`.
const INTEGRATED: u32 = 1;
/// More adapters than any machine has: a longer list is not believed.
const MOST_ADAPTERS: u32 = 32;

type Handle = *mut c_void;
type RawFn = unsafe extern "system" fn() -> isize;
type InitFn = unsafe extern "C" fn(*mut InitArgs, *mut Handle) -> u32;
type CloseFn = unsafe extern "C" fn(Handle) -> u32;
type ListFn = unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> u32;
type PropertiesFn = unsafe extern "C" fn(Handle, *mut Properties) -> u32;
type TelemetryFn = unsafe extern "C" fn(Handle, *mut Telemetry) -> u32;

/// The functions looked up.
struct Functions {
    init: InitFn,
    close: CloseFn,
    list: ListFn,
    properties: PropertiesFn,
    telemetry: TelemetryFn,
}

/// The loaded module. Dropping it frees it.
struct Module(HMODULE);

impl Module {
    /// Loads the library from the system directory.
    fn load() -> Result<Self, IgclError> {
        let mut dir = [0u16; 512];
        // SAFETY: the slice is a valid writable buffer, and at most its
        // length is written.
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() {
            return Err(IgclError::NotInstalled);
        }
        let mut path = dir[..len].to_vec();
        path.extend("\\ControlLib.dll\0".encode_utf16());
        // SAFETY: `path` is a NUL-terminated absolute path that outlives the
        // call; what the library imports is looked for in the system
        // directory only.
        let loaded =
            unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
        match loaded {
            Ok(module) => Ok(Self(module)),
            Err(error) if error.code() == HRESULT::from(ERROR_MOD_NOT_FOUND) => {
                Err(IgclError::NotInstalled)
            }
            Err(error) => Err(IgclError::NotLoaded(error.code().0 as u32)),
        }
    }

    fn function(&self, name: &'static CStr) -> Result<RawFn, IgclError> {
        // SAFETY: the module is loaded and the name is NUL-terminated.
        unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) }
            .ok_or(IgclError::NoFunction(name.to_str().unwrap_or_default()))
    }

    fn functions(&self) -> Result<Functions, IgclError> {
        let init = self.function(c"ctlInit")?;
        let close = self.function(c"ctlClose")?;
        let list = self.function(c"ctlEnumerateDevices")?;
        let properties = self.function(c"ctlGetDeviceProperties")?;
        let telemetry = self.function(c"ctlPowerTelemetryGet")?;
        // SAFETY: each is the function of that name, and the types above are
        // the signatures of the published header.
        unsafe {
            Ok(Functions {
                init: std::mem::transmute::<RawFn, InitFn>(init),
                close: std::mem::transmute::<RawFn, CloseFn>(close),
                list: std::mem::transmute::<RawFn, ListFn>(list),
                properties: std::mem::transmute::<RawFn, PropertiesFn>(properties),
                telemetry: std::mem::transmute::<RawFn, TelemetryFn>(telemetry),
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

/// The real library, started.
pub struct Igcl {
    handle: Handle,
    functions: Functions,
    version: u32,
    adapters: Vec<Adapter>,
    /// One for each of `adapters`.
    handles: Vec<Handle>,
    /// Freed last: `Drop` below calls into it first.
    _module: Module,
}

// SAFETY: the handles belong to the process and not to the thread that got
// them (seen on hardware: started on one thread, read on a second, closed on
// a third). The backend keeps the library behind one lock, so its calls never
// overlap.
unsafe impl Send for Igcl {}

impl Igcl {
    /// Loads and starts the library and lists its adapters. `level_zero`
    /// has it start Intel's Level Zero as well.
    pub fn start(level_zero: bool) -> Result<Self, IgclError> {
        let module = Module::load()?;
        let functions = module.functions()?;
        let mut args = InitArgs {
            size: size_of::<InitArgs>() as u32,
            app_version: APP_VERSION,
            flags: if level_zero { USE_LEVEL_ZERO } else { 0 },
            ..InitArgs::default()
        };
        let mut handle: Handle = std::ptr::null_mut();
        // SAFETY: both pointers are valid for the call and `size` is right.
        check("ctlInit", unsafe { (functions.init)(&mut args, &mut handle) })?;
        let (adapters, handles) = (Vec::new(), Vec::new());
        let version = args.supported_version;
        // From here on dropping it closes the library.
        let mut started = Self { handle, functions, version, adapters, handles, _module: module };
        started.list()?;
        Ok(started)
    }

    /// Fills in the adapters. The handles answer nothing unless the library
    /// was first asked for their count.
    fn list(&mut self) -> Result<(), IgclError> {
        let mut count = 0u32;
        // SAFETY: the handle is live; a null list asks for the count alone.
        let code = unsafe { (self.functions.list)(self.handle, &mut count, std::ptr::null_mut()) };
        check("ctlEnumerateDevices", code)?;
        let mut found: Vec<Handle> = vec![std::ptr::null_mut(); count.min(MOST_ADAPTERS) as usize];
        if found.is_empty() {
            return Ok(());
        }
        count = found.len() as u32;
        // SAFETY: the list has room for `count` handles.
        let code = unsafe { (self.functions.list)(self.handle, &mut count, found.as_mut_ptr()) };
        check("ctlEnumerateDevices", code)?;
        found.truncate(count as usize);
        let mut failed = None;
        for handle in found.into_iter().filter(|handle| !handle.is_null()) {
            match self.properties(handle) {
                Ok(adapter) => {
                    self.adapters.push(adapter);
                    self.handles.push(handle);
                }
                Err(error) => failed = Some(error),
            }
        }
        match failed {
            Some(error) if self.adapters.is_empty() => Err(error),
            _ => Ok(()),
        }
    }

    fn properties(&self, handle: Handle) -> Result<Adapter, IgclError> {
        let mut luid = [0u8; 8];
        // SAFETY: every field is a number, an array of numbers or a pointer,
        // for all of which zero is a value.
        let mut out: Properties = unsafe { std::mem::zeroed() };
        out.size = size_of::<Properties>() as u32;
        out.version = 2;
        out.device_id = luid.as_mut_ptr().cast();
        out.device_id_size = luid.len() as u32;
        // SAFETY: the handle is live, `out` has the header's layout, and the
        // id it points to outlives the call.
        check("ctlGetDeviceProperties", unsafe { (self.functions.properties)(handle, &mut out) })?;
        let [a, b, c, d, e, f, g, h] = luid;
        Ok(Adapter {
            luid: Luid {
                low: u32::from_le_bytes([a, b, c, d]),
                high: i32::from_le_bytes([e, f, g, h]),
            },
            integrated: out.flags & INTEGRATED != 0,
        })
    }
}

impl ControlLibrary for Igcl {
    fn version(&self) -> String {
        format!("{}.{}", self.version >> 16, self.version & 0xFFFF)
    }

    fn adapters(&self) -> &[Adapter] {
        &self.adapters
    }

    fn telemetry(&self, adapter: usize) -> Result<Telemetry, IgclError> {
        let handle = *self.handles.get(adapter).ok_or(IgclError::NotListed)?;
        let mut out =
            Telemetry { size: size_of::<Telemetry>() as u32, version: 1, ..Telemetry::default() };
        // SAFETY: the handle is live and `out` has the header's layout.
        check("ctlPowerTelemetryGet", unsafe { (self.functions.telemetry)(handle, &mut out) })?;
        Ok(out)
    }
}

impl Drop for Igcl {
    fn drop(&mut self) {
        // SAFETY: the handle came from `ctlInit` and is closed once; the
        // module is freed after this.
        let _ = unsafe { (self.functions.close)(self.handle) };
    }
}

/// Starts the library as this machine needs it: without Level Zero, which
/// takes far more memory, and anew with it where one of the adapters is a
/// card of its own. `start` is told whether to use Level Zero.
pub fn start_as_needed<L: ControlLibrary>(
    start: impl Fn(bool) -> Result<L, IgclError>,
) -> Result<L, IgclError> {
    let plain = start(false)?;
    if plain.adapters().iter().all(|adapter| adapter.integrated) {
        return Ok(plain);
    }
    drop(plain);
    start(true).or_else(|_| start(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_layouts_are_the_headers() {
        // Offsets a C compiler gives the published header.
        assert_eq!(std::mem::offset_of!(Item, value), 16);
        let telemetry = [
            std::mem::offset_of!(Telemetry, time),
            std::mem::offset_of!(Telemetry, limited),
            std::mem::offset_of!(Telemetry, memory_energy),
            std::mem::offset_of!(Telemetry, memory_limited),
            std::mem::offset_of!(Telemetry, card_energy),
            std::mem::offset_of!(Telemetry, connectors),
            std::mem::offset_of!(Telemetry, fans),
            std::mem::offset_of!(Telemetry, since_version_1),
        ];
        assert_eq!(telemetry, [8, 200, 208, 376, 384, 408, 688, 808]);
        let properties = [
            std::mem::offset_of!(Properties, device_id),
            std::mem::offset_of!(Properties, driver_version),
            std::mem::offset_of!(Properties, pci),
            std::mem::offset_of!(Properties, name),
            std::mem::offset_of!(Properties, flags),
            std::mem::offset_of!(Properties, subsystem),
            std::mem::offset_of!(Properties, place),
            std::mem::offset_of!(Properties, cores),
        ];
        assert_eq!(properties, [8, 32, 64, 88, 188, 196, 200, 204]);
        assert_eq!(std::mem::offset_of!(InitArgs, application), 20);
    }

    #[test]
    fn what_is_not_offered_is_told_from_a_fault() {
        let code = |code| IgclError::Code { call: "ctlInit", code };
        for quiet in [IgclError::NotInstalled, IgclError::NotListed, code(0x4000_0009), code(0x4000_0020)] {
            assert!(quiet.is_not_offered(), "{quiet}");
        }
        for fault in [IgclError::NotLoaded(5), IgclError::Closed, code(0x4000_0001), code(0x4000_0003)] {
            assert!(!fault.is_not_offered(), "{fault}");
        }
        assert_eq!(check("ctlInit", 0), Ok(()));
        let failed = check("ctlInit", 0x4000_0001).unwrap_err();
        assert_eq!(failed.to_string(), "Intel's control library answered ctlInit with 0x40000001");
        assert!(IgclError::Closed.to_string().contains("the graphics adapter is restarting"));
    }

    struct Started(Vec<Adapter>);
    impl ControlLibrary for Started {
        fn version(&self) -> String {
            "1.1".into()
        }
        fn adapters(&self) -> &[Adapter] {
            &self.0
        }
        fn telemetry(&self, _adapter: usize) -> Result<Telemetry, IgclError> {
            Err(IgclError::NotListed)
        }
    }

    #[test]
    fn level_zero_is_started_for_a_card_only() {
        let adapter =
            |integrated| Adapter { luid: Luid { high: 0, low: 1 }, integrated };
        let starts = |adapters: Vec<Adapter>, level_zero_works: bool| {
            let asked = RefCell::new(Vec::new());
            let started = start_as_needed(|level_zero| {
                asked.borrow_mut().push(level_zero);
                if level_zero && !level_zero_works {
                    return Err(IgclError::NotLoaded(1));
                }
                Ok(Started(adapters.clone()))
            });
            assert!(started.is_ok());
            asked.into_inner()
        };
        assert_eq!(starts(vec![adapter(true)], true), [false]);
        assert_eq!(starts(Vec::new(), true), [false]);
        assert_eq!(starts(vec![adapter(true), adapter(false)], true), [false, true]);
        // Where Level Zero does not start, the readings without it remain.
        assert_eq!(starts(vec![adapter(false)], false), [false, true, false]);
        assert!(start_as_needed::<Started>(|_| Err(IgclError::NotInstalled)).is_err());
    }
}

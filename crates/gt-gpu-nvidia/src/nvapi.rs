//! NVAPI access: identity queries here, sensor queries in [`sensors`], the
//! power policy queries in [`power`] with the call that sets a policy's
//! limit in [`power::write`], the platform power controller's client in
//! [`platform`], the call that sets the GPU temperature limit in
//! [`tuning`], the call that sets the offsets of the V/F curve in
//! [`vf_write`] (the curve's get calls are in [`crate::vf_curve`]), and the
//! call that hands over the driver's copy of the firmware image in
//! [`image`].
//!
//! `nvapi64.dll` is loaded at runtime from the System32 directory by full path;
//! it is never linked. Functions are resolved through the exported
//! `nvapi_QueryInterface` using ids from the project's verified table. Only
//! get/query entries are resolved here, in [`sensors`] and in the policy
//! queries of [`power`]: nothing in them changes device or driver state.
//! The firmware image read in [`image`] sets nothing either, but it wakes a
//! sleeping GPU, so it is resolved and called there alone, only when a user
//! asks for the read; anywhere else its id is only looked up, to say whether
//! the read can be asked for.
//! Four entries change driver state, and each is resolved and called in one
//! place and nowhere else: the one that sets the GPU temperature limit, in
//! [`tuning`]; the one that sets a power policy's limit, in
//! [`power::write`]; the one that sets the offsets of the V/F curve, in
//! [`vf_write`]; and the one that sets the platform controller's packet,
//! in [`platform`], which also opens and closes the library's
//! platform-controller client and reads through it. (The crate's three other
//! calls that change driver state are NVML's, in [`crate::nvml::write`]:
//! the memory clock offset and the fans.)
//!
//! Besides those, the library's own initialise and its inverse, the unload,
//! are called: the first in [`Nvapi::load`], the second when the last share
//! of the loaded library goes (see `Library`). Neither changes anything on
//! the GPU.
//!
//! The library is loaded with `LOAD_LIBRARY_SEARCH_SYSTEM32`: whatever it
//! imports is then looked for in the system directory only, never in the
//! program folder, the current directory or the `PATH`.
//! <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>

use std::ffi::c_void;
use std::sync::Arc;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

// Function ids (read/get entries only).
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const ID_GET_FULL_NAME: u32 = 0xCEEE_8E9F;
const ID_GET_VBIOS_VERSION: u32 = 0xA561_FD7D;
const ID_GET_PCI_IDENTIFIERS: u32 = 0x2DDF_B66E;
const ID_GET_BUS_ID: u32 = 0x1BE0_B8E5;
const ID_GET_DRIVER_VERSION: u32 = 0x2926_AAAD;
/// The library's unload: the inverse of [`ID_INITIALIZE`], no arguments.
/// It is in both id tables of the library this project examined
/// (`local/analysis/nvapi-621.14/shim_idtable.tsv` and `impl_idtable.tsv`),
/// and the reload probe of 2026-11-20 called it three times with status 0
/// and loaded the library again afterwards. It changes nothing on the GPU.
const ID_UNLOAD: u32 = 0xD22B_DD7E;

/// Length of an NVAPI short string buffer, terminator included (NVAPI SDK).
pub const SHORT_STRING_LEN: usize = 64;
/// Maximum number of physical GPU handles NVAPI returns (NVAPI SDK).
pub const MAX_PHYSICAL_GPUS: usize = 64;

// NVAPI status codes used by the mapping (values from the NVAPI SDK).
const NVAPI_OK: i32 = 0;
const NVAPI_NO_IMPLEMENTATION: i32 = -3;
const NVAPI_API_NOT_INITIALIZED: i32 = -4;
const NVAPI_NVIDIA_DEVICE_NOT_FOUND: i32 = -6;
const NVAPI_NOT_SUPPORTED: i32 = -104;
const NVAPI_INVALID_USER_PRIVILEGE: i32 = -137;

/// Errors from the NVAPI wrapper.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NvapiError {
    /// `nvapi64.dll` is missing, could not be loaded, or lacks its entry point.
    #[error("nvapi64.dll is not available")]
    LibraryUnavailable,
    /// The query interface returned null for this function (other driver).
    #[error("NVAPI function `{0}` is not available in this driver")]
    FunctionUnavailable(&'static str),
    /// The device or driver does not support this query.
    #[error("not supported by this device")]
    NotSupported,
    /// The caller lacks the rights for this query.
    #[error("no permission")]
    NoPermission,
    /// No NVIDIA GPU is present.
    #[error("device not found")]
    DeviceNotFound,
    /// NVAPI reported success but returned data that failed validation.
    #[error("NVAPI returned malformed data")]
    MalformedData,
    /// The driver refused the version word of the named buffer: it does not
    /// know that buffer in the version this build does. Asking again gives
    /// the same answer until the driver changes.
    #[error("this driver refused the version of the `{0}` buffer that this build knows")]
    VersionRefused(&'static str),
    /// A temperature to write has no exact form in the driver's fixed-point
    /// format. Nothing was called.
    #[error("{0} milli-degrees C cannot be written exactly in the driver's fixed-point format")]
    UnencodableTemperature(i32),
    /// A change to the platform controller's packet was refused, and nothing
    /// was sent. The refusal says why.
    #[error(transparent)]
    PacketRefused(#[from] platform::PacketRefusal),
    /// A power policy limit to write was refused, and nothing was sent. The
    /// refusal says why.
    #[error(transparent)]
    PolicyLimitRefused(#[from] power::PolicyLimitRefusal),
    /// A V/F table buffer to send was refused, and nothing was sent. The
    /// refusal says why.
    #[error(transparent)]
    VfTableRefused(#[from] vf_write::VfTableRefusal),
    /// The firmware image read answered that the image does not fit, or
    /// gave a length that cannot be; nothing of the image is used.
    #[error(transparent)]
    FirmwareImage(#[from] image::ImageReadError),
    /// The libraries were closed because the graphics adapter is
    /// restarting, and nothing was called. What a closed backend answers.
    #[error("{}", crate::backend::ADAPTER_RESTARTING)]
    AdapterRestarting,
    /// Any other NVAPI status.
    #[error("NVAPI status {0}")]
    Other(i32),
}

/// Result alias for NVAPI queries.
pub type NvapiResult<T> = Result<T, NvapiError>;

/// Maps a raw NVAPI status to `Ok(())` or a typed error.
pub fn map_status(status: i32) -> NvapiResult<()> {
    match status {
        NVAPI_OK => Ok(()),
        NVAPI_NO_IMPLEMENTATION | NVAPI_NOT_SUPPORTED => Err(NvapiError::NotSupported),
        NVAPI_INVALID_USER_PRIVILEGE => Err(NvapiError::NoPermission),
        NVAPI_NVIDIA_DEVICE_NOT_FOUND => Err(NvapiError::DeviceNotFound),
        NVAPI_API_NOT_INITIALIZED => Err(NvapiError::LibraryUnavailable),
        other => Err(NvapiError::Other(other)),
    }
}

/// Decodes a NUL-terminated NVAPI short string. A buffer with no terminator
/// or with non-ASCII bytes is rejected; surrounding whitespace is trimmed.
pub fn decode_short_string(buf: &[u8]) -> NvapiResult<String> {
    let end = buf.iter().position(|&b| b == 0).ok_or(NvapiError::MalformedData)?;
    let text = &buf[..end];
    if !text.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return Err(NvapiError::MalformedData);
    }
    let s = std::str::from_utf8(text).map_err(|_| NvapiError::MalformedData)?;
    Ok(s.trim().to_owned())
}

/// Splits the packed driver version (`major * 100 + minor`, e.g. 56094)
/// into `(major, minor)`.
pub fn split_driver_version(packed: u32) -> (u32, u32) {
    (packed / 100, packed % 100)
}

/// Formats the packed driver version the way NVIDIA prints it, e.g. `560.94`.
pub fn format_driver_version(packed: u32) -> String {
    let (major, minor) = split_driver_version(packed);
    format!("{major}.{minor:02}")
}

/// Validates the handle count reported by the enumeration call.
fn checked_gpu_count(count: u32) -> NvapiResult<usize> {
    let n = usize::try_from(count).map_err(|_| NvapiError::MalformedData)?;
    if n > MAX_PHYSICAL_GPUS {
        return Err(NvapiError::MalformedData);
    }
    Ok(n)
}

/// Builds the full path of `nvapi64.dll` inside the given system directory,
/// as a NUL-terminated UTF-16 string.
fn nvapi_path_wide(system_dir: &[u16]) -> Vec<u16> {
    let mut path: Vec<u16> = system_dir.to_vec();
    if path.last() != Some(&0x5C_u16) {
        path.push(0x5C_u16);
    }
    path.extend("nvapi64.dll".encode_utf16());
    path.push(0);
    path
}

/// PCI identifiers of a physical GPU, exactly as NVAPI reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciIdentifiers {
    /// Combined device and vendor id (device id in the high 16 bits).
    pub device_id: u32,
    /// Combined subsystem and subsystem-vendor id.
    pub subsystem_id: u32,
    /// Revision id.
    pub revision_id: u32,
    /// Extended device id.
    pub ext_device_id: u32,
}

/// Driver version and build branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverVersion {
    /// Packed version, `major * 100 + minor`.
    pub packed: u32,
    /// Build branch string, e.g. `r560_88`.
    pub branch: String,
}

type RawGpu = *mut c_void;
type RawFn = unsafe extern "system" fn() -> isize;
type QueryFn = unsafe extern "C" fn(u32) -> *mut c_void;
type FnInit = unsafe extern "C" fn() -> i32;
type FnEnum = unsafe extern "C" fn(*mut RawGpu, *mut u32) -> i32;
type FnGpuStr = unsafe extern "C" fn(RawGpu, *mut u8) -> i32;
type FnGpuPci = unsafe extern "C" fn(RawGpu, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type FnGpuU32 = unsafe extern "C" fn(RawGpu, *mut u32) -> i32;
type FnDriver = unsafe extern "C" fn(*mut u32, *mut u8) -> i32;

/// A loaded and initialised NVAPI library. Dropping it unloads the library
/// (its unload call, then the module is freed) once nothing opened through
/// it is left: the platform controller's client keeps the library loaded
/// until it has been closed (see `Library`).
pub struct Nvapi {
    library: Arc<Library>,
}

/// The module of one [`Nvapi`] and its query entry point, with the one
/// successful initialise that came with it.
///
/// It is shared by the [`Nvapi`] value and by every platform controller's
/// client opened through it, and goes when the last of them goes. A client
/// gives back its use of the platform-controller mode in its own `drop`,
/// before its share of the library is let go, so **the client is always
/// closed before the library is unloaded**, whichever of the two is dropped
/// first.
///
/// Dropping it calls the library's unload (the inverse of the initialise in
/// [`Nvapi::load`]) and then frees the module, in the order the reload
/// probe of 2026-11-20 used and that worked. Nothing resolved through the
/// library is called afterwards: every pointer resolved through it is
/// either called at once and not kept, or kept inside a value that holds a
/// share of this `Library` (the client).
pub(crate) struct Library {
    query: QueryFn,
    module: HMODULE,
}

// SAFETY: the module handle and the query entry point are process-wide and
// not tied to the thread that loaded the library, and NVAPI accepts calls
// from any thread (see the `SAFETY` comment on `Libs` in `backend`). A
// `Library` is never changed after it is built; its one action, the unload
// in `drop`, runs once, when the last share of it goes, and is serialised
// with the platform controller's calls of the process.
unsafe impl Send for Library {}
// SAFETY: as for `Send`: through a shared reference only the query entry
// point is called, which only looks an id up.
unsafe impl Sync for Library {}

impl Library {
    /// Resolves a function id; null means the function is unavailable.
    fn resolve(&self, id: u32, name: &'static str) -> NvapiResult<*mut c_void> {
        // SAFETY: `query` is the library's query entry point, valid while
        // this `Library` exists (the module is freed only in its `drop`); it
        // only looks the id up and returns a pointer or null.
        let p = unsafe { (self.query)(id) };
        if p.is_null() {
            return Err(NvapiError::FunctionUnavailable(name));
        }
        Ok(p)
    }
}

impl Drop for Library {
    /// Unloads the library, then frees the module. A library whose unload
    /// is not offered, or answers anything but success, is not freed: it
    /// may still be initialised, and freeing an initialised vendor library
    /// is not safe. It is then left loaded, as every library was before it
    /// could be unloaded; nothing calls into it any more either way.
    fn drop(&mut self) {
        // Serialised with the platform controller's calls of the process,
        // so that no client of another set of libraries is opened, read or
        // closed while this one unloads.
        let _one = platform::one_call_at_a_time();
        let Ok(unload) = self.resolve(ID_UNLOAD, "Unload") else { return };
        // SAFETY: non-null; the id maps to `int ()` in both id tables.
        let unload: FnInit = unsafe { std::mem::transmute::<*mut c_void, FnInit>(unload) };
        // SAFETY: the library is loaded and the signature matches. The call
        // takes no argument and pairs with the one initialise that
        // succeeded in `Nvapi::load` for this `Library`; it runs once, here.
        if map_status(unsafe { unload() }).is_ok() {
            // SAFETY: `module` came from `LoadLibraryExW` in `Nvapi::load`
            // and is released exactly once, here, after the unload, with no
            // pointer resolved through it left to be called.
            let _ = unsafe { FreeLibrary(self.module) };
        }
    }
}

/// Handle of one physical GPU, valid while its [`Nvapi`] is alive.
#[derive(Clone, Copy)]
pub struct PhysicalGpu<'a> {
    api: &'a Nvapi,
    raw: RawGpu,
}

/// A [`PhysicalGpu`] kept between two holds of the lock of the libraries,
/// without a share of its library: the library still goes when it is
/// closed. It is used again only through [`Nvapi::gpu_again`], on the very
/// library it came from, which the caller has seen not to be closed under
/// the lock it holds then. It holds the handle and the library's address,
/// and calls nothing.
#[derive(Clone, Copy)]
pub(crate) struct KeptGpu {
    library: *const Library,
    raw: RawGpu,
}

impl PhysicalGpu<'_> {
    /// This handle, to be used again after the lock was let go of.
    pub(crate) fn keep(&self) -> KeptGpu {
        KeptGpu { library: Arc::as_ptr(&self.api.library), raw: self.raw }
    }
}

impl Nvapi {
    /// The GPU `kept` names, when it came from this very library; `None`
    /// otherwise. Calls nothing: the handle is the one the library gave,
    /// and it is valid while the library is loaded, which it is as long as
    /// this `Nvapi` is.
    pub(crate) fn gpu_again(&self, kept: KeptGpu) -> Option<PhysicalGpu<'_>> {
        (Arc::as_ptr(&self.library) == kept.library).then_some(PhysicalGpu { api: self, raw: kept.raw })
    }
}

impl Nvapi {
    /// Loads `nvapi64.dll` from System32 and initialises it.
    ///
    /// A missing library or entry point is the ordinary
    /// [`NvapiError::LibraryUnavailable`].
    pub fn load() -> NvapiResult<Self> {
        let mut dir = [0u16; 512];
        // SAFETY: the slice is a valid writable buffer; the API writes at most
        // its length and returns the number of characters written.
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() {
            return Err(NvapiError::LibraryUnavailable);
        }
        let path = nvapi_path_wide(&dir[..len]);
        // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the
        // call. It is an absolute path, so the library itself is not searched
        // for; LOAD_LIBRARY_SEARCH_SYSTEM32 makes Windows look for whatever
        // the library imports in the system directory only (see the module
        // documentation).
        let module =
            unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|_| NvapiError::LibraryUnavailable)?;
        if module.is_invalid() {
            return Err(NvapiError::LibraryUnavailable);
        }
        // SAFETY: `module` is a live module handle and the name is a
        // NUL-terminated byte string literal.
        let entry: RawFn =
            unsafe { GetProcAddress(module, PCSTR(b"nvapi_QueryInterface\0".as_ptr())) }
                .ok_or(NvapiError::LibraryUnavailable)?;
        // SAFETY: the export is a cdecl function taking a 32-bit function id
        // and returning a function pointer or null.
        let query: QueryFn = unsafe { std::mem::transmute::<RawFn, QueryFn>(entry) };
        // SAFETY: `query` is the entry point just resolved from the loaded
        // module; it only looks the id up and returns a pointer or null.
        let init = unsafe { query(ID_INITIALIZE) };
        if init.is_null() {
            return Err(NvapiError::FunctionUnavailable("Initialize"));
        }
        // SAFETY: non-null; the id maps to `int ()` in the verified table.
        let init: FnInit = unsafe { std::mem::transmute::<*mut c_void, FnInit>(init) };
        // SAFETY: the library is loaded and the signature matches.
        map_status(unsafe { init() })?;
        // Only an initialise that succeeded makes a `Library`, whose drop
        // unloads. A library that did not initialise is left loaded, as
        // before: nothing is known about freeing one in that state.
        Ok(Self { library: Arc::new(Library { query, module }) })
    }

    /// Resolves a function id; null means the function is unavailable.
    /// `name` is only what the error calls the function.
    pub(crate) fn resolve(&self, id: u32, name: &'static str) -> NvapiResult<*mut c_void> {
        self.library.resolve(id, name)
    }

    /// A share of the library, for a value that keeps pointers resolved
    /// through it (the platform controller's client): the library stays
    /// loaded while that value exists.
    pub(crate) fn library(&self) -> Arc<Library> {
        Arc::clone(&self.library)
    }

    /// Enumerates the physical GPU handles.
    pub fn physical_gpus(&self) -> NvapiResult<Vec<PhysicalGpu<'_>>> {
        let p = self.resolve(ID_ENUM_PHYSICAL_GPUS, "EnumPhysicalGPUs")?;
        // SAFETY: non-null; the id maps to `int (handles[64], out count)`.
        let f: FnEnum = unsafe { std::mem::transmute::<*mut c_void, FnEnum>(p) };
        let mut handles: [RawGpu; MAX_PHYSICAL_GPUS] = [std::ptr::null_mut(); MAX_PHYSICAL_GPUS];
        let mut count = 0u32;
        // SAFETY: the array holds the documented maximum of 64 handles and
        // both pointers are valid for writes during the call.
        map_status(unsafe { f(handles.as_mut_ptr(), &mut count) })?;
        let n = checked_gpu_count(count)?;
        let gpus = handles[..n].iter().filter(|h| !h.is_null());
        Ok(gpus.map(|&raw| PhysicalGpu { api: self, raw }).collect())
    }

    /// Reads the driver version and build branch.
    pub fn driver_version(&self) -> NvapiResult<DriverVersion> {
        let p = self.resolve(ID_GET_DRIVER_VERSION, "GetDriverVersion")?;
        // SAFETY: non-null; the id maps to `int (out u32, short string)`.
        let f: FnDriver = unsafe { std::mem::transmute::<*mut c_void, FnDriver>(p) };
        let mut packed = 0u32;
        let mut buf = [0u8; SHORT_STRING_LEN];
        // SAFETY: `buf` is a full short-string buffer and both pointers are
        // valid for writes during the call.
        map_status(unsafe { f(&mut packed, buf.as_mut_ptr()) })?;
        Ok(DriverVersion { packed, branch: decode_short_string(&buf)? })
    }
}

impl PhysicalGpu<'_> {
    /// Runs one `(hGpu, buffer)` get call on a buffer the caller prepared
    /// with its version word. Must only be given ids of get functions.
    pub(crate) fn get_into(&self, id: u32, name: &'static str, buf: &mut [u8]) -> NvapiResult<()> {
        type FnGpuBytes = unsafe extern "C" fn(RawGpu, *mut u8) -> i32;
        let p = self.api.resolve(id, name)?;
        // SAFETY: non-null; the id maps to `int (hGpu, pBuffer)`.
        let f: FnGpuBytes = unsafe { std::mem::transmute::<*mut c_void, FnGpuBytes>(p) };
        // SAFETY: the handle came from enumeration on this library; `buf` is
        // writable for its whole length, which is the size the caller
        // encoded in the version word at offset 0.
        map_status(unsafe { f(self.raw, buf.as_mut_ptr()) })
    }

    fn q_string(&self, id: u32, name: &'static str) -> NvapiResult<String> {
        let p = self.api.resolve(id, name)?;
        // SAFETY: non-null; the id maps to `int (hGpu, short string)`.
        let f: FnGpuStr = unsafe { std::mem::transmute::<*mut c_void, FnGpuStr>(p) };
        let mut buf = [0u8; SHORT_STRING_LEN];
        // SAFETY: the handle came from enumeration on this library and `buf`
        // is a full short-string buffer valid for writes.
        map_status(unsafe { f(self.raw, buf.as_mut_ptr()) })?;
        decode_short_string(&buf)
    }

    /// Marketing name, e.g. `NVIDIA GeForce RTX 4080 Laptop GPU`.
    pub fn full_name(&self) -> NvapiResult<String> {
        self.q_string(ID_GET_FULL_NAME, "GetFullName")
    }

    /// VBIOS version string in `XX.XX.XX.XX.XX` form.
    pub fn vbios_version(&self) -> NvapiResult<String> {
        self.q_string(ID_GET_VBIOS_VERSION, "GetVbiosVersion")
    }

    /// PCI identifiers.
    pub fn pci_identifiers(&self) -> NvapiResult<PciIdentifiers> {
        let p = self.api.resolve(ID_GET_PCI_IDENTIFIERS, "GetPCIIdentifiers")?;
        // SAFETY: non-null; the id maps to `int (hGpu, out u32 x4)`.
        let f: FnGpuPci = unsafe { std::mem::transmute::<*mut c_void, FnGpuPci>(p) };
        let (mut dev, mut sub, mut rev, mut ext) = (0u32, 0u32, 0u32, 0u32);
        // SAFETY: the handle came from enumeration on this library and all
        // four pointers are valid for writes during the call.
        map_status(unsafe { f(self.raw, &mut dev, &mut sub, &mut rev, &mut ext) })?;
        Ok(PciIdentifiers { device_id: dev, subsystem_id: sub, revision_id: rev, ext_device_id: ext })
    }

    /// PCI bus number.
    pub fn bus_id(&self) -> NvapiResult<u32> {
        let p = self.api.resolve(ID_GET_BUS_ID, "GetBusId")?;
        // SAFETY: non-null; the id maps to `int (hGpu, out u32)`.
        let f: FnGpuU32 = unsafe { std::mem::transmute::<*mut c_void, FnGpuU32>(p) };
        let mut bus = 0u32;
        // SAFETY: the handle came from enumeration on this library and the
        // pointer is valid for writes during the call.
        map_status(unsafe { f(self.raw, &mut bus) })?;
        Ok(bus)
    }
}

/// Read-only sensor queries on a [`PhysicalGpu`].
#[path = "nvapi_sensors.rs"]
pub mod sensors;

/// Power policy queries on a [`PhysicalGpu`], and the call that sets a
/// policy's limit ([`power::write`]).
#[path = "nvapi_power.rs"]
pub mod power;

/// The platform power controller's client: opening it, reading its packet,
/// and the call that sets the packet's envelope.
#[path = "nvapi_platform.rs"]
pub mod platform;

/// The NVAPI call that sets the GPU temperature limit.
#[path = "nvapi_tuning.rs"]
pub mod tuning;

/// The NVAPI call that hands over the driver's copy of the firmware image.
#[path = "nvapi_image.rs"]
pub mod image;

/// The NVAPI call that sets the offsets of the V/F curve.
#[path = "vf_curve_write.rs"]
pub mod vf_write;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping() {
        assert_eq!(map_status(0), Ok(()));
        assert_eq!(map_status(-104), Err(NvapiError::NotSupported));
        assert_eq!(map_status(-3), Err(NvapiError::NotSupported));
        assert_eq!(map_status(-6), Err(NvapiError::DeviceNotFound));
        assert_eq!(map_status(-137), Err(NvapiError::NoPermission));
        assert_eq!(map_status(-1), Err(NvapiError::Other(-1)));
    }

    #[test]
    fn short_string_decoding() {
        let mut buf = [0u8; SHORT_STRING_LEN];
        buf[..9].copy_from_slice(b" RTX 4080");
        assert_eq!(decode_short_string(&buf).unwrap(), "RTX 4080");
        assert_eq!(decode_short_string(&[0u8; 4]).unwrap(), "");
        assert_eq!(decode_short_string(&[b'a'; 64]), Err(NvapiError::MalformedData));
        assert_eq!(decode_short_string(&[0xFF, 0]), Err(NvapiError::MalformedData));
        assert_eq!(decode_short_string(&[]), Err(NvapiError::MalformedData));
    }

    #[test]
    fn driver_version_and_count_and_path() {
        assert_eq!(split_driver_version(56094), (560, 94));
        assert_eq!(format_driver_version(57202), "572.02");
        assert_eq!(checked_gpu_count(2), Ok(2));
        assert_eq!(checked_gpu_count(65), Err(NvapiError::MalformedData));
        let dir: Vec<u16> = "C:/Sys".replace('/', "\\").encode_utf16().collect();
        let path = String::from_utf16(&nvapi_path_wide(&dir)).unwrap();
        assert_eq!(path.replace('\\', "/"), "C:/Sys/nvapi64.dll\0");
    }
}

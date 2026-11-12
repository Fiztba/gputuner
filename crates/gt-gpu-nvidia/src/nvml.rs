//! Read-only NVML access.
//!
//! `nvml.dll` is loaded at runtime from the System32 directory by full path; it
//! is never linked. Only query functions from NVIDIA's published NVML reference
//! are resolved here. Nothing in this module changes device state.
//!
//! The library is loaded with `LOAD_LIBRARY_SEARCH_SYSTEM32`: whatever it
//! imports is then looked for in the system directory only, never in the
//! program folder, the current directory or the `PATH`.
//! <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>

use std::ffi::{c_char, c_void, CString};

use gt_core::decode::{read_u32_le, read_u64_le};
use gt_core::BusLocation;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

/// NVML return codes used by the mapping (values from the NVML reference).
const NVML_SUCCESS: u32 = 0;
const NVML_ERROR_NOT_SUPPORTED: u32 = 3;
const NVML_ERROR_NO_PERMISSION: u32 = 4;
const NVML_ERROR_NOT_FOUND: u32 = 6;
const NVML_ERROR_FUNCTION_NOT_FOUND: u32 = 13;
const NVML_ERROR_GPU_IS_LOST: u32 = 15;

/// `NVML_TEMPERATURE_GPU`: the on-die GPU temperature sensor.
const NVML_TEMPERATURE_GPU: u32 = 0;

/// Errors from the NVML wrapper.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NvmlError {
    /// `nvml.dll` is not present or could not be loaded (no NVIDIA driver).
    #[error("nvml.dll is not available")]
    LibraryUnavailable,
    /// The loaded library does not export this function (older driver).
    #[error("NVML function `{0}` is not available in this driver")]
    FunctionUnavailable(&'static str),
    /// The device or driver does not support this query.
    #[error("not supported by this device")]
    NotSupported,
    /// The caller lacks the rights for this query.
    #[error("no permission")]
    NoPermission,
    /// No device matched the requested bus id or index.
    #[error("device not found")]
    DeviceNotFound,
    /// The GPU fell off the bus or is otherwise inaccessible.
    #[error("GPU is lost")]
    GpuLost,
    /// NVML reported success but returned data that failed validation.
    #[error("NVML returned malformed data")]
    MalformedData,
    /// Any other NVML return code.
    #[error("NVML error code {0}")]
    Other(u32),
}

/// Result alias for NVML queries.
pub type NvmlResult<T> = Result<T, NvmlError>;

/// Maps a raw NVML return code to `Ok(())` or a typed error.
pub fn map_return_code(code: u32) -> NvmlResult<()> {
    match code {
        NVML_SUCCESS => Ok(()),
        NVML_ERROR_NOT_SUPPORTED => Err(NvmlError::NotSupported),
        NVML_ERROR_NO_PERMISSION => Err(NvmlError::NoPermission),
        NVML_ERROR_NOT_FOUND => Err(NvmlError::DeviceNotFound),
        NVML_ERROR_GPU_IS_LOST => Err(NvmlError::GpuLost),
        NVML_ERROR_FUNCTION_NOT_FOUND => Err(NvmlError::NotSupported),
        other => Err(NvmlError::Other(other)),
    }
}

/// Formats a bus location the way NVML expects it for
/// `nvmlDeviceGetHandleByPciBusId_v2`: `dddddddd:bb:dd.f` in upper-case hex.
pub fn format_pci_bus_id(loc: &BusLocation) -> String {
    format!(
        "{:08X}:{:02X}:{:02X}.{:X}",
        loc.domain, loc.bus, loc.device, loc.function
    )
}

/// Opaque NVML device handle (`nvmlDevice_t`).
type RawDevice = *mut c_void;
/// An exported function before it is cast to its real signature.
type RawFn = unsafe extern "system" fn() -> isize;

type FnNoArgs = unsafe extern "C" fn() -> u32;
type FnByBusId = unsafe extern "C" fn(*const c_char, *mut RawDevice) -> u32;
type FnByIndex = unsafe extern "C" fn(u32, *mut RawDevice) -> u32;
type FnU32 = unsafe extern "C" fn(RawDevice, *mut u32) -> u32;
type FnU32Pair = unsafe extern "C" fn(RawDevice, *mut u32, *mut u32) -> u32;
type FnArgU32 = unsafe extern "C" fn(RawDevice, u32, *mut u32) -> u32;
type FnU64 = unsafe extern "C" fn(RawDevice, *mut u64) -> u32;
type FnBuf = unsafe extern "C" fn(RawDevice, *mut c_void) -> u32;
type FnString = unsafe extern "C" fn(RawDevice, *mut c_char, u32) -> u32;

/// Zeroed, 8-byte-aligned scratch space for NVML output structures.
#[repr(C, align(8))]
struct OutBuf<const N: usize>([u8; N]);

/// Builds the full path of `nvml.dll` inside the given system directory, as a
/// NUL-terminated UTF-16 string.
fn nvml_path_wide(system_dir: &[u16]) -> Vec<u16> {
    let mut path: Vec<u16> = system_dir.to_vec();
    if path.last() != Some(&0x5C_u16) {
        path.push(0x5C_u16);
    }
    path.extend("nvml.dll".encode_utf16());
    path.push(0);
    path
}

/// A loaded and initialised NVML library. `nvmlShutdown` runs on drop.
pub struct Nvml {
    module: HMODULE,
}

impl Nvml {
    /// Loads `nvml.dll` from System32 and calls `nvmlInit_v2`.
    ///
    /// A missing library is the ordinary [`NvmlError::LibraryUnavailable`].
    pub fn load() -> NvmlResult<Self> {
        let mut dir = [0u16; 512];
        // SAFETY: the slice is a valid writable buffer; the API writes at most
        // its length and returns the number of characters written.
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() {
            return Err(NvmlError::LibraryUnavailable);
        }
        let path = nvml_path_wide(&dir[..len]);
        // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the
        // call. It is an absolute path, so the library itself is not searched
        // for; LOAD_LIBRARY_SEARCH_SYSTEM32 makes Windows look for whatever
        // the library imports in the system directory only (see the module
        // documentation).
        let module =
            unsafe { LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|_| NvmlError::LibraryUnavailable)?;
        if module.is_invalid() {
            return Err(NvmlError::LibraryUnavailable);
        }
        let init = match raw_symbol(module, "nvmlInit_v2") {
            Ok(f) => f,
            Err(e) => {
                free_module(module);
                return Err(e);
            }
        };
        // SAFETY: `nvmlInit_v2` is documented as `nvmlReturn_t nvmlInit_v2(void)`.
        let init: FnNoArgs = unsafe { std::mem::transmute::<RawFn, FnNoArgs>(init) };
        // SAFETY: the library is loaded and the signature matches.
        let code = unsafe { init() };
        if let Err(e) = map_return_code(code) {
            free_module(module);
            return Err(e);
        }
        Ok(Self { module })
    }

    fn symbol(&self, name: &'static str) -> NvmlResult<RawFn> {
        raw_symbol(self.module, name)
    }
}

/// Resolves an export, reporting a missing one as `FunctionUnavailable`.
fn raw_symbol(module: HMODULE, name: &'static str) -> NvmlResult<RawFn> {
    let c_name = CString::new(name).map_err(|_| NvmlError::FunctionUnavailable(name))?;
    // SAFETY: `module` is a live module handle and `c_name` is NUL-terminated.
    unsafe { GetProcAddress(module, PCSTR(c_name.as_ptr().cast())) }
        .ok_or(NvmlError::FunctionUnavailable(name))
}

fn free_module(module: HMODULE) {
    // SAFETY: `module` came from LoadLibraryExW and is released exactly once.
    let _ = unsafe { FreeLibrary(module) };
}

impl Drop for Nvml {
    fn drop(&mut self) {
        if let Ok(f) = self.symbol("nvmlShutdown") {
            // SAFETY: documented as `nvmlReturn_t nvmlShutdown(void)`.
            let shutdown: FnNoArgs = unsafe { std::mem::transmute::<RawFn, FnNoArgs>(f) };
            // SAFETY: pairs with the successful nvmlInit_v2 in `load`.
            let _ = unsafe { shutdown() };
        }
        free_module(self.module);
    }
}

/// GPU and memory-controller utilisation over the last sample period, percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utilization {
    /// Percent of time the GPU was busy.
    pub gpu_percent: u32,
    /// Percent of time device memory was being read or written.
    pub memory_percent: u32,
}

/// Device memory figures in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Total installed device memory.
    pub total_bytes: u64,
    /// Unallocated device memory.
    pub free_bytes: u64,
    /// Allocated device memory.
    pub used_bytes: u64,
}

/// Decodes an `nvmlUtilization_t` (two `u32`: gpu, memory).
fn decode_utilization(buf: &[u8]) -> NvmlResult<Utilization> {
    let gpu_percent = read_u32_le(buf, 0).ok_or(NvmlError::MalformedData)?;
    let memory_percent = read_u32_le(buf, 4).ok_or(NvmlError::MalformedData)?;
    if gpu_percent > 100 || memory_percent > 100 {
        return Err(NvmlError::MalformedData);
    }
    Ok(Utilization { gpu_percent, memory_percent })
}

/// Decodes an `nvmlMemory_t` (three `u64`: total, free, used).
fn decode_memory(buf: &[u8]) -> NvmlResult<MemoryInfo> {
    let total_bytes = read_u64_le(buf, 0).ok_or(NvmlError::MalformedData)?;
    let free_bytes = read_u64_le(buf, 8).ok_or(NvmlError::MalformedData)?;
    let used_bytes = read_u64_le(buf, 16).ok_or(NvmlError::MalformedData)?;
    if free_bytes > total_bytes || used_bytes > total_bytes {
        return Err(NvmlError::MalformedData);
    }
    Ok(MemoryInfo { total_bytes, free_bytes, used_bytes })
}

/// A device handle. It borrows the [`Nvml`] instance, so it cannot outlive it.
pub struct Device<'a> {
    nvml: &'a Nvml,
    raw: RawDevice,
}

impl Nvml {
    /// Finds a device by PCI bus location. `fallback_index` is used only when
    /// no bus location is known: with a known location a failed lookup is an
    /// error, never a guess at another GPU.
    pub fn device(&self, bus: Option<&BusLocation>, fallback_index: u32) -> NvmlResult<Device<'_>> {
        match bus {
            Some(loc) => self.device_by_bus_id(&format_pci_bus_id(loc)),
            None => self.device_by_index(fallback_index),
        }
    }

    /// Finds a device by its NVML PCI bus id string (`dddddddd:bb:dd.f`).
    pub fn device_by_bus_id(&self, bus_id: &str) -> NvmlResult<Device<'_>> {
        let f = self.symbol("nvmlDeviceGetHandleByPciBusId_v2")?;
        let c_id = CString::new(bus_id).map_err(|_| NvmlError::DeviceNotFound)?;
        let mut raw: RawDevice = std::ptr::null_mut();
        // SAFETY: documented signature is (const char*, nvmlDevice_t*).
        let f: FnByBusId = unsafe { std::mem::transmute::<RawFn, FnByBusId>(f) };
        // SAFETY: `c_id` is NUL-terminated and `raw` is a valid out pointer.
        let code = unsafe { f(c_id.as_ptr(), &mut raw) };
        self.finish_handle(code, raw)
    }

    /// Finds a device by NVML enumeration index.
    pub fn device_by_index(&self, index: u32) -> NvmlResult<Device<'_>> {
        let f = self.symbol("nvmlDeviceGetHandleByIndex_v2")?;
        let mut raw: RawDevice = std::ptr::null_mut();
        // SAFETY: documented signature is (unsigned int, nvmlDevice_t*).
        let f: FnByIndex = unsafe { std::mem::transmute::<RawFn, FnByIndex>(f) };
        // SAFETY: `raw` is a valid out pointer for the duration of the call.
        let code = unsafe { f(index, &mut raw) };
        self.finish_handle(code, raw)
    }

    fn finish_handle(&self, code: u32, raw: RawDevice) -> NvmlResult<Device<'_>> {
        map_return_code(code)?;
        if raw.is_null() {
            return Err(NvmlError::DeviceNotFound);
        }
        Ok(Device { nvml: self, raw })
    }
}

impl Device<'_> {
    fn q_u32(&self, name: &'static str) -> NvmlResult<u32> {
        let f = self.nvml.symbol(name)?;
        let mut out = 0u32;
        // SAFETY: every caller names a function documented as (device, unsigned int*).
        let f: FnU32 = unsafe { std::mem::transmute::<RawFn, FnU32>(f) };
        // SAFETY: the handle is live while `self.nvml` is; `out` is a valid out pointer.
        map_return_code(unsafe { f(self.raw, &mut out) })?;
        Ok(out)
    }

    fn q_u32_pair(&self, name: &'static str) -> NvmlResult<(u32, u32)> {
        let f = self.nvml.symbol(name)?;
        let (mut a, mut b) = (0u32, 0u32);
        // SAFETY: callers name functions documented as (device, unsigned int*, unsigned int*).
        let f: FnU32Pair = unsafe { std::mem::transmute::<RawFn, FnU32Pair>(f) };
        // SAFETY: live handle; both out pointers are valid for the call.
        map_return_code(unsafe { f(self.raw, &mut a, &mut b) })?;
        Ok((a, b))
    }

    fn q_arg_u32(&self, name: &'static str, arg: u32) -> NvmlResult<u32> {
        let f = self.nvml.symbol(name)?;
        let mut out = 0u32;
        // SAFETY: callers name functions documented as (device, unsigned int, unsigned int*).
        let f: FnArgU32 = unsafe { std::mem::transmute::<RawFn, FnArgU32>(f) };
        // SAFETY: live handle; `out` is a valid out pointer.
        map_return_code(unsafe { f(self.raw, arg, &mut out) })?;
        Ok(out)
    }

    fn q_u64(&self, name: &'static str) -> NvmlResult<u64> {
        let f = self.nvml.symbol(name)?;
        let mut out = 0u64;
        // SAFETY: callers name functions documented as (device, unsigned long long*).
        let f: FnU64 = unsafe { std::mem::transmute::<RawFn, FnU64>(f) };
        // SAFETY: live handle; `out` is a valid out pointer.
        map_return_code(unsafe { f(self.raw, &mut out) })?;
        Ok(out)
    }

    /// Calls a (device, struct*) query into an `N`-byte aligned buffer. `N`
    /// must be the documented size of the output structure.
    fn q_buf<const N: usize>(&self, name: &'static str) -> NvmlResult<OutBuf<N>> {
        let f = self.nvml.symbol(name)?;
        let mut out = OutBuf([0u8; N]);
        // SAFETY: callers name functions documented as (device, struct*).
        let f: FnBuf = unsafe { std::mem::transmute::<RawFn, FnBuf>(f) };
        // SAFETY: live handle; `out` is 8-aligned and exactly as large as the
        // structure the named function writes.
        map_return_code(unsafe { f(self.raw, (&raw mut out).cast()) })?;
        Ok(out)
    }

    /// Calls a (device, char*, length) query and returns the trimmed text.
    fn q_string(&self, name: &'static str) -> NvmlResult<String> {
        let f = self.nvml.symbol(name)?;
        let mut buf = [0u8; 96];
        // SAFETY: callers name functions documented as (device, char*, unsigned int).
        let f: FnString = unsafe { std::mem::transmute::<RawFn, FnString>(f) };
        // SAFETY: live handle; the pointer is valid for `buf.len()` bytes,
        // which is the length passed.
        map_return_code(unsafe { f(self.raw, buf.as_mut_ptr().cast(), buf.len() as u32) })?;
        let end = buf.iter().position(|b| *b == 0).ok_or(NvmlError::MalformedData)?;
        let text = std::str::from_utf8(&buf[..end]).map_err(|_| NvmlError::MalformedData)?;
        Ok(text.trim().to_owned())
    }

    /// Product name of the device.
    pub fn name(&self) -> NvmlResult<String> {
        self.q_string("nvmlDeviceGetName")
    }

    /// VBIOS version string.
    pub fn vbios_version(&self) -> NvmlResult<String> {
        self.q_string("nvmlDeviceGetVbiosVersion")
    }

    /// Current board power draw in milliwatts.
    pub fn power_usage_mw(&self) -> NvmlResult<u32> {
        self.q_u32("nvmlDeviceGetPowerUsage")
    }

    /// Power management limit currently in effect, in milliwatts.
    pub fn power_limit_mw(&self) -> NvmlResult<u32> {
        self.q_u32("nvmlDeviceGetPowerManagementLimit")
    }

    /// Allowed `(min, max)` power management limit, in milliwatts.
    pub fn power_limit_constraints_mw(&self) -> NvmlResult<(u32, u32)> {
        let (min, max) = self.q_u32_pair("nvmlDeviceGetPowerManagementLimitConstraints")?;
        if min > max {
            return Err(NvmlError::MalformedData);
        }
        Ok((min, max))
    }

    /// Factory default power management limit, in milliwatts.
    pub fn power_limit_default_mw(&self) -> NvmlResult<u32> {
        self.q_u32("nvmlDeviceGetPowerManagementDefaultLimit")
    }

    /// GPU sensor temperature in degrees Celsius.
    pub fn temperature_c(&self) -> NvmlResult<u32> {
        self.q_arg_u32("nvmlDeviceGetTemperature", NVML_TEMPERATURE_GPU)
    }

    /// GPU and memory utilisation rates.
    pub fn utilization(&self) -> NvmlResult<Utilization> {
        let buf = self.q_buf::<8>("nvmlDeviceGetUtilizationRates")?;
        decode_utilization(&buf.0)
    }

    /// Device memory totals (the original, unversioned `nvmlMemory_t`).
    pub fn memory_info(&self) -> NvmlResult<MemoryInfo> {
        let buf = self.q_buf::<24>("nvmlDeviceGetMemoryInfo")?;
        decode_memory(&buf.0)
    }
}

impl Device<'_> {
    /// Bit mask of the reasons the clocks are currently being held down.
    ///
    /// Tries `nvmlDeviceGetCurrentClocksEventReasons` and falls back to the
    /// older `nvmlDeviceGetCurrentClocksThrottleReasons` name on drivers that
    /// predate the rename.
    pub fn clocks_event_reasons(&self) -> NvmlResult<u64> {
        match self.q_u64("nvmlDeviceGetCurrentClocksEventReasons") {
            Err(NvmlError::FunctionUnavailable(_)) => {
                self.q_u64("nvmlDeviceGetCurrentClocksThrottleReasons")
            }
            other => other,
        }
    }

    /// Number of fans on the device.
    pub fn fan_count(&self) -> NvmlResult<u32> {
        self.q_u32("nvmlDeviceGetNumFans")
    }

    /// Intended speed of fan `fan` as a percentage of its maximum.
    pub fn fan_speed_percent(&self, fan: u32) -> NvmlResult<u32> {
        self.q_arg_u32("nvmlDeviceGetFanSpeed_v2", fan)
    }

    /// Allowed `(min, max)` fan speed, in percent.
    pub fn fan_speed_range_percent(&self) -> NvmlResult<(u32, u32)> {
        let (min, max) = self.q_u32_pair("nvmlDeviceGetMinMaxFanSpeed")?;
        if min > max {
            return Err(NvmlError::MalformedData);
        }
        Ok((min, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_id_is_zero_padded_upper_hex() {
        let loc = BusLocation { domain: 0, bus: 1, device: 0, function: 0 };
        assert_eq!(format_pci_bus_id(&loc), "00000000:01:00.0");
        let loc = BusLocation { domain: 0x1_abcd, bus: 0xaf, device: 0x1f, function: 7 };
        assert_eq!(format_pci_bus_id(&loc), "0001ABCD:AF:1F.7");
    }

    #[test]
    fn return_codes_map_to_typed_errors() {
        assert_eq!(map_return_code(0), Ok(()));
        assert_eq!(map_return_code(3), Err(NvmlError::NotSupported));
        assert_eq!(map_return_code(4), Err(NvmlError::NoPermission));
        assert_eq!(map_return_code(6), Err(NvmlError::DeviceNotFound));
        assert_eq!(map_return_code(13), Err(NvmlError::NotSupported));
        assert_eq!(map_return_code(15), Err(NvmlError::GpuLost));
        assert_eq!(map_return_code(1), Err(NvmlError::Other(1)));
        assert_eq!(map_return_code(999), Err(NvmlError::Other(999)));
    }

    #[test]
    fn nvml_path_adds_one_separator_and_terminator() {
        let w = |s: &str| -> Vec<u16> {
            let mut v: Vec<u16> = s.encode_utf16().collect();
            v.iter_mut().filter(|c| **c == 0x7C).for_each(|c| *c = 0x5C);
            v
        };
        let mut expect = w("C:|Windows|System32|nvml.dll");
        expect.push(0);
        let dir = w("C:|Windows|System32");
        assert_eq!(nvml_path_wide(&dir), expect);
        let dir = w("C:|Windows|System32|");
        assert_eq!(nvml_path_wide(&dir), expect);
    }

    #[test]
    fn utilization_decodes_and_rejects_bad_input() {
        let mut buf = [0u8; 8];
        buf[0] = 42;
        buf[4] = 7;
        let u = decode_utilization(&buf).unwrap();
        assert_eq!((u.gpu_percent, u.memory_percent), (42, 7));
        assert_eq!(decode_utilization(&buf[..7]), Err(NvmlError::MalformedData));
        buf[0] = 101;
        assert_eq!(decode_utilization(&buf), Err(NvmlError::MalformedData));
    }

    #[test]
    fn memory_decodes_and_rejects_bad_input() {
        let mut buf = [0u8; 24];
        buf[..8].copy_from_slice(&1000u64.to_le_bytes());
        buf[8..16].copy_from_slice(&400u64.to_le_bytes());
        buf[16..].copy_from_slice(&600u64.to_le_bytes());
        let m = decode_memory(&buf).unwrap();
        assert_eq!((m.total_bytes, m.free_bytes, m.used_bytes), (1000, 400, 600));
        assert_eq!(decode_memory(&buf[..23]), Err(NvmlError::MalformedData));
        buf[16..].copy_from_slice(&1001u64.to_le_bytes());
        assert_eq!(decode_memory(&buf), Err(NvmlError::MalformedData));
    }

    /// Loading must never panic: with no NVIDIA driver it is just unavailable.
    #[test]
    fn load_does_not_panic() {
        if let Ok(nvml) = Nvml::load() {
            if let Ok(dev) = nvml.device(None, 0) {
                let _ = dev.power_usage_mw();
                let _ = dev.fan_count();
            }
        }
    }
}

//! The battery's voltage, from Windows' documented battery interface. **It
//! only reads:** it opens each battery device for reading and asks two
//! questions of it; it needs no rights and writes nothing.
//!
//! References (Microsoft Learn, "Battery Information" and the battery IOCTL
//! pages):
//! - The batteries are the present device interfaces of the battery class
//!   `GUID_DEVCLASS_BATTERY`, listed with `SetupDiGetClassDevsW`
//!   (`DIGCF_PRESENT | DIGCF_DEVICEINTERFACE`), `SetupDiEnumDeviceInterfaces`
//!   and `SetupDiGetDeviceInterfaceDetailW`, and opened with `CreateFileW` on
//!   the interface's path.
//! - `IOCTL_BATTERY_QUERY_TAG` gives the battery's current tag (0 is no
//!   battery); every other query names it, and a query with a tag that is no
//!   longer the battery's fails: the battery was withdrawn or replaced.
//! - `IOCTL_BATTERY_QUERY_STATUS`, with a `BATTERY_WAIT_STATUS` that names
//!   the tag and waits for nothing, answers a `BATTERY_STATUS` whose
//!   `Voltage` is in millivolts, `BATTERY_UNKNOWN_VOLTAGE` (`0xFFFFFFFF`)
//!   when the battery does not know it.
//!
//! A reader ([`BatteryVoltage`]) is opened once and keeps its handles and
//! tags. When a battery's tag has changed or a handle fails (some laptops
//! withdraw and announce their battery anew as a matter of routine), the
//! reader lists and opens the batteries again, at most once per
//! [`REOPEN_PACE`]; a reading during those seconds is none, never an error,
//! and the reader stays usable.
//!
//! The rules for one reading ([`voltage_reading_mv`]) and for choosing among
//! several batteries ([`lowest_voltage`]) are pure, so that they can be
//! tested on plain values.

use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    GUID_DEVCLASS_BATTERY, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Power::{
    BATTERY_STATUS, BATTERY_UNKNOWN_VOLTAGE, BATTERY_WAIT_STATUS, IOCTL_BATTERY_QUERY_STATUS,
    IOCTL_BATTERY_QUERY_TAG,
};
use windows::Win32::System::IO::DeviceIoControl;

/// The highest voltage taken for a reading, in millivolts. An input sanity
/// bound, not a hardware value: no laptop battery is anywhere near 100 V, so
/// anything above it is a broken reading.
pub const VOLTAGE_SANITY_LIMIT_MV: u32 = 100_000;

/// The least time between two listings of the batteries after the first,
/// while a battery cannot be read.
pub const REOPEN_PACE: Duration = Duration::from_secs(2);

/// Why there is no reader: the machine shows no battery.
pub const NO_BATTERY: &str = "this machine shows no battery to Windows";

/// One battery's voltage as Windows gave it, in millivolts, or `None` when
/// it is not a reading: the "unknown" value, 0, or above
/// [`VOLTAGE_SANITY_LIMIT_MV`]. Pure.
pub fn voltage_reading_mv(raw: u32) -> Option<u32> {
    (raw != BATTERY_UNKNOWN_VOLTAGE && raw != 0 && raw <= VOLTAGE_SANITY_LIMIT_MV).then_some(raw)
}

/// The voltage of a machine with these batteries' readings: the lowest, so
/// that a battery that sags is not hidden by one that does not. `None` when
/// there is no battery, or when any battery gave no reading (the one not read
/// might be the lowest). Pure.
pub fn lowest_voltage(readings: &[Option<u32>]) -> Option<u32> {
    if readings.is_empty() {
        return None;
    }
    readings.iter().try_fold(u32::MAX, |lowest, reading| Some(lowest.min((*reading)?)))
}

/// One battery, open.
struct Battery {
    handle: HANDLE,
    tag: u32,
}

impl Drop for Battery {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateFileW, is owned by this value
        // alone and is closed once, here.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

// SAFETY: a file handle may be used and closed from any thread; the reader
// is used by one thread at a time (`&mut self`).
unsafe impl Send for Battery {}

/// The reader of the battery's voltage: the batteries, open. **Only reads.**
pub struct BatteryVoltage {
    batteries: Vec<Battery>,
    listed: Instant,
}

impl BatteryVoltage {
    /// Lists and opens every present battery. `Err` with [`NO_BATTERY`] when
    /// there is none, or with the reason when the list cannot be read.
    pub fn open() -> Result<Self, String> {
        let batteries = open_batteries()?;
        if batteries.is_empty() {
            return Err(NO_BATTERY.to_owned());
        }
        Ok(Self { batteries, listed: Instant::now() })
    }

    /// The voltage now, in millivolts: with more than one battery the
    /// lowest ([`lowest_voltage`]). `None` when it cannot be read now; when a
    /// battery's tag changed or a handle failed, the batteries are listed and
    /// opened again (at most once per [`REOPEN_PACE`]) and read once more.
    pub fn voltage_mv(&mut self) -> Option<u32> {
        if let Some(mv) = self.read_all() {
            return Some(mv);
        }
        if self.listed.elapsed() < REOPEN_PACE {
            return None;
        }
        self.listed = Instant::now();
        // The old handles are closed before new ones are opened.
        self.batteries.clear();
        self.batteries = open_batteries().unwrap_or_default();
        self.read_all()
    }

    /// One reading of every battery held.
    fn read_all(&self) -> Option<u32> {
        let readings: Vec<Option<u32>> = self.batteries.iter().map(read_voltage).collect();
        lowest_voltage(&readings)
    }
}

/// One battery's voltage, or `None` when the query fails (its tag is gone,
/// the handle failed) or gives no reading.
fn read_voltage(battery: &Battery) -> Option<u32> {
    let wait = BATTERY_WAIT_STATUS { BatteryTag: battery.tag, ..Default::default() };
    let mut status = BATTERY_STATUS::default();
    let mut returned = 0u32;
    // SAFETY: the handle is open; the input and output buffers are local
    // values of the documented types, with their exact sizes passed; no
    // OVERLAPPED is given, so the call completes before it returns.
    let asked = unsafe {
        DeviceIoControl(
            battery.handle,
            IOCTL_BATTERY_QUERY_STATUS,
            Some(std::ptr::from_ref(&wait).cast()),
            size_of::<BATTERY_WAIT_STATUS>() as u32,
            Some(std::ptr::from_mut(&mut status).cast()),
            size_of::<BATTERY_STATUS>() as u32,
            Some(&mut returned),
            None,
        )
    };
    if asked.is_err() || returned as usize != size_of::<BATTERY_STATUS>() {
        return None;
    }
    voltage_reading_mv(status.Voltage)
}

/// Lists the present batteries and opens each that answers with a tag. A
/// battery that cannot be opened or gives no tag is left out.
fn open_batteries() -> Result<Vec<Battery>, String> {
    // SAFETY: the class GUID is a constant; no enumerator or window is
    // given; the flags are documented ones.
    let set = unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_BATTERY),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }
    .map_err(|error| format!("Windows did not list the batteries: {error}"))?;
    let mut batteries = Vec::new();
    for index in 0.. {
        let mut data = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the set is valid until it is destroyed below; `data` has
        // its size set as the call requires.
        if unsafe { SetupDiEnumDeviceInterfaces(set, None, &GUID_DEVCLASS_BATTERY, index, &mut data) }
            .is_err()
        {
            break;
        }
        if let Some(path) = interface_path(set, &data) {
            if let Some(battery) = open_battery(&path) {
                batteries.push(battery);
            }
        }
    }
    // SAFETY: the set came from SetupDiGetClassDevsW and is destroyed once.
    let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
    Ok(batteries)
}

/// The path of one battery interface, as a wide string with its ending
/// zero; `None` when Windows does not give it.
fn interface_path(
    set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    data: &SP_DEVICE_INTERFACE_DATA,
) -> Option<Vec<u16>> {
    let mut needed = 0u32;
    // SAFETY: asking for the size only: no buffer and a size of zero; the
    // call fails with "insufficient buffer" and writes the size needed.
    let _ = unsafe { SetupDiGetDeviceInterfaceDetailW(set, data, None, 0, Some(&mut needed), None) };
    let header = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    if (needed as usize) < header || needed > 64 * 1024 {
        return None;
    }
    // A buffer of u64s is aligned for the structure.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let detail = buffer.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    // SAFETY: the buffer is at least `needed` bytes, aligned for the
    // structure, and its `cbSize` is set to the structure's own size, as the
    // call requires.
    unsafe { (*detail).cbSize = header as u32 };
    // SAFETY: as above; the buffer's size is passed.
    unsafe { SetupDiGetDeviceInterfaceDetailW(set, data, Some(detail), needed, None, None) }.ok()?;
    let offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
    let chars = (needed as usize - offset) / 2;
    // SAFETY: the path starts at `offset` within the buffer and holds at
    // most `chars` UTF-16 units, all inside the buffer Windows filled.
    let wide = unsafe {
        std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>().add(offset).cast::<u16>(), chars)
    };
    let end = wide.iter().position(|&unit| unit == 0)?;
    let mut path = wide[..end].to_vec();
    path.push(0);
    Some(path)
}

/// Opens one battery for reading and asks its tag; `None` when it cannot be
/// opened or has no battery in it now.
fn open_battery(path: &[u16]) -> Option<Battery> {
    // SAFETY: `path` ends with a zero; reading access only, shared with
    // everyone; no security attributes or template.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok()?;
    // Owned from here: closed on every way out.
    let mut battery = Battery { handle, tag: 0 };
    let wait = 0u32;
    let mut tag = 0u32;
    let mut returned = 0u32;
    // SAFETY: the handle is open; the input is a u32 time to wait (none),
    // the output a u32 tag, with their sizes; no OVERLAPPED.
    let asked = unsafe {
        DeviceIoControl(
            battery.handle,
            IOCTL_BATTERY_QUERY_TAG,
            Some(std::ptr::from_ref(&wait).cast()),
            4,
            Some(std::ptr::from_mut(&mut tag).cast()),
            4,
            Some(&mut returned),
            None,
        )
    };
    if asked.is_err() || returned != 4 || tag == 0 {
        return None;
    }
    battery.tag = tag;
    Some(battery)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_is_a_voltage_a_battery_can_have() {
        assert_eq!(voltage_reading_mv(16_255), Some(16_255));
        assert_eq!(voltage_reading_mv(1), Some(1));
        assert_eq!(voltage_reading_mv(100_000), Some(100_000));
        assert_eq!(voltage_reading_mv(100_001), None);
        assert_eq!(voltage_reading_mv(0), None);
        assert_eq!(voltage_reading_mv(0xFFFF_FFFF), None);
    }

    #[test]
    fn with_several_batteries_the_lowest_counts_and_one_unread_is_none() {
        assert_eq!(lowest_voltage(&[]), None);
        assert_eq!(lowest_voltage(&[Some(16_255)]), Some(16_255));
        assert_eq!(lowest_voltage(&[Some(16_255), Some(15_974)]), Some(15_974));
        assert_eq!(lowest_voltage(&[Some(16_255), None]), None);
        assert_eq!(lowest_voltage(&[None]), None);
    }

    /// Opens the real reader and reads once: a machine with no battery says
    /// so; one with a battery gives a figure within the bounds, or none for
    /// this moment. Only reads.
    #[test]
    fn the_real_reader_opens_and_reads_once() {
        match BatteryVoltage::open() {
            Err(why) => assert!(!why.is_empty()),
            Ok(mut reader) => {
                if let Some(mv) = reader.voltage_mv() {
                    assert!(mv > 0 && mv <= VOLTAGE_SANITY_LIMIT_MV, "{mv}");
                    eprintln!("battery voltage read: {mv} mV");
                }
            }
        }
    }
}

//! This crate's three NVML writes:
//!
//! - `nvmlDeviceSetClockOffsets`, which sets the offset of one clock domain
//!   at one performance state. It is used for the memory clock offset alone
//!   (the memory clock at performance state 0).
//! - `nvmlDeviceSetFanSpeed_v2`, which sets one fan's speed in percent and
//!   puts that fan under manual control.
//! - `nvmlDeviceSetDefaultFanSpeed_v2`, which gives one fan back to the
//!   driver's own control.
//!
//! **They change device state: the memory clock offset the driver applies,
//! and the speed and control of the fans.** Who may call them: the NVIDIA
//! backend's `write_controls` (`backend/controls.rs`, through
//! `backend/mem_clock.rs` and `backend/fans.rs`), for the engine's apply and
//! its put-backs; and, for the fan speed alone, the backend's
//! `set_fan_speed` (through `backend/fans.rs`), for the engine's fan loop.
//! Nothing else. They cannot be reached from outside this
//! crate, and no test or example calls them: the tests of the writes go
//! through the backend's fakes of these calls. `nvmlDeviceSetFanControlPolicy`
//! is never resolved.
//!
//! The clock offset's write is a read-modify-write (hard rule 4 of `docs/ARCHITECTURE.md`):
//! it takes the structure the get call ([`super::clock_offsets`]) filled
//! immediately before and hands it back exactly as it was filled, with only
//! `clockOffsetMHz` changed ([`clock_offsets_to_send`]). What the set call
//! does with the two range fields it is handed is not known, so they go
//! back as the library gave them.
//!
//! Nothing here judges whether a value is allowed, and nothing is read back:
//! the backend checks the value against the range just read, and the
//! engine's apply validates first, writes its journal, and reads the
//! control back afterwards. The reference says the functions of its
//! "Device Commands" chapter need administrator rights; without them the
//! answer is [`NvmlError::NoPermission`].

use std::ffi::c_void;

use super::clock_offsets::{ClockOffsets, CLOCK_OFFSET_LEN, PRESENT_OFFSET};
use super::{map_return_code, Device, FnBuf, FnSetArg, FnSetArgU32, NvmlResult, OutBuf, RawFn};

/// The name of the clock offsets' set call, as the library exports it: one
/// of the three NVML functions this crate resolves that change anything.
pub const SET_CLOCK_OFFSETS: &str = "nvmlDeviceSetClockOffsets";
/// The name of the call that sets a fan's speed and puts it under manual
/// control.
pub const SET_FAN_SPEED: &str = "nvmlDeviceSetFanSpeed_v2";
/// The name of the call that gives a fan back to the driver's control.
pub const SET_DEFAULT_FAN_SPEED: &str = "nvmlDeviceSetDefaultFanSpeed_v2";

/// The structure to hand the set call: `read`, exactly as the get call
/// filled it, with the present offset replaced by `offset_mhz`. Only the
/// four bytes of `clockOffsetMHz` can differ from what was read. Pure.
pub fn clock_offsets_to_send(read: &ClockOffsets, offset_mhz: i32) -> [u8; CLOCK_OFFSET_LEN] {
    let mut send = *read.as_bytes();
    send[PRESENT_OFFSET..PRESENT_OFFSET + 4].copy_from_slice(&offset_mhz.to_le_bytes());
    send
}

impl Device<'_> {
    /// Whether the library exports the set call. Only looks the function
    /// up; nothing is called or changed.
    pub fn can_set_clock_offsets(&self) -> bool {
        self.nvml.symbol(SET_CLOCK_OFFSETS).is_ok()
    }

    /// Sets the present offset of the clock domain and performance state
    /// that `read` is about to `offset_mhz`. **Writes to the driver.**
    ///
    /// `read` must be what [`Device::clock_offsets`] answered immediately
    /// before: it goes back as it was filled, with only the present offset
    /// changed. No range is checked here and nothing is read back: both are
    /// the caller's. Only the backend's `write_controls` calls this.
    pub(crate) fn set_clock_offsets(&self, read: &ClockOffsets, offset_mhz: i32) -> NvmlResult<()> {
        let f = self.nvml.symbol(SET_CLOCK_OFFSETS)?;
        let mut send = OutBuf(clock_offsets_to_send(read, offset_mhz));
        // SAFETY: the reference documents the call as
        // `nvmlReturn_t (nvmlDevice_t, nvmlClockOffset_t*)`, the signature of
        // the get call for the same structure.
        let f: FnBuf = unsafe { std::mem::transmute::<RawFn, FnBuf>(f) };
        // SAFETY: live handle; `send` is 8-aligned and exactly the 24 bytes
        // of `nvmlClockOffset_v1_t`, whose version word (as the get call
        // accepted it) says that size, so the library reads inside it.
        map_return_code(unsafe { f(self.raw, (&raw mut send).cast::<c_void>()) })
    }

    /// Whether the library exports the call that sets a fan's speed. Only
    /// looks the function up; nothing is called or changed.
    pub fn can_set_fan_speed(&self) -> bool {
        self.nvml.symbol(SET_FAN_SPEED).is_ok()
    }

    /// Whether the library exports the call that gives a fan back to the
    /// driver. Only looks the function up; nothing is called or changed.
    pub fn can_set_default_fan_speed(&self) -> bool {
        self.nvml.symbol(SET_DEFAULT_FAN_SPEED).is_ok()
    }

    /// Sets fan `fan` to `percent` of its maximum speed and puts it under
    /// manual control. **Writes to the driver.** No range is checked here
    /// and nothing is read back: both are the caller's. Only the backend's
    /// `write_controls` and `set_fan_speed` call this.
    pub(crate) fn set_fan_speed(&self, fan: u32, percent: u32) -> NvmlResult<()> {
        let f = self.nvml.symbol(SET_FAN_SPEED)?;
        // SAFETY: the reference documents the call as
        // `nvmlReturn_t (nvmlDevice_t, unsigned int fan, unsigned int speed)`.
        let f: FnSetArgU32 = unsafe { std::mem::transmute::<RawFn, FnSetArgU32>(f) };
        // SAFETY: live handle; both arguments are passed by value.
        map_return_code(unsafe { f(self.raw, fan, percent) })
    }

    /// Gives fan `fan` back to the driver's own control. **Writes to the
    /// driver.** Nothing is read back here. Only the backend's
    /// `write_controls` calls this.
    pub(crate) fn set_default_fan_speed(&self, fan: u32) -> NvmlResult<()> {
        let f = self.nvml.symbol(SET_DEFAULT_FAN_SPEED)?;
        // SAFETY: the reference documents the call as
        // `nvmlReturn_t (nvmlDevice_t, unsigned int fan)`.
        let f: FnSetArg = unsafe { std::mem::transmute::<RawFn, FnSetArg>(f) };
        // SAFETY: live handle; the argument is passed by value.
        map_return_code(unsafe { f(self.raw, fan) })
    }
}

#[cfg(test)]
mod tests {
    use super::super::clock_offsets::{
        clock_offset_request, decode_clock_offsets, NVML_CLOCK_MEM, NVML_PSTATE_0,
    };
    use super::*;

    fn differing(a: &[u8], b: &[u8]) -> Vec<usize> {
        (0..a.len()).filter(|&i| a[i] != b[i]).collect()
    }

    #[test]
    fn only_the_present_offset_differs_from_what_was_read() {
        let mut raw = clock_offset_request(NVML_CLOCK_MEM, NVML_PSTATE_0);
        raw[16..20].copy_from_slice(&(-2000_i32).to_le_bytes());
        raw[20..24].copy_from_slice(&6000_i32.to_le_bytes());
        let read = decode_clock_offsets(&raw, NVML_CLOCK_MEM, NVML_PSTATE_0).unwrap();
        for offset_mhz in [150, -200, 6000, -2000, 1] {
            let send = clock_offsets_to_send(&read, offset_mhz);
            assert!(differing(&raw, &send).iter().all(|i| (12..16).contains(i)), "{offset_mhz}");
            assert_eq!(&send[12..16], &offset_mhz.to_le_bytes());
            assert_eq!(send[..12], raw[..12]);
            assert_eq!(send[16..], raw[16..]);
        }
        // The value that is there goes back unchanged.
        assert_eq!(clock_offsets_to_send(&read, 0), raw);
    }
}

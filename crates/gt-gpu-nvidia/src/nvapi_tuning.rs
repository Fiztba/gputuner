//! The NVAPI call that sets the GPU temperature limit.
//!
//! This file holds one of the four NVAPI function ids of this crate that
//! change driver state, `ThermalPoliciesSetLimit`; the others set a power
//! policy's limit (see [`crate::nvapi::power::write`]), the offsets of the
//! V/F curve (see [`crate::nvapi::vf_write`]) and the platform power
//! controller's packet (see [`crate::nvapi::platform`]). The crate's NVML
//! writes, the memory clock offset and the fans, are in
//! [`crate::nvml::write`]. It takes the
//! same buffer the get call `ThermalPoliciesGetLimit` returns (see
//! [`crate::nvapi::sensors`]).
//!
//! The write is a read-modify-write (hard rule 4 of `docs/ARCHITECTURE.md`):
//! the limit buffer is read with the get call immediately before, the four
//! bytes of the limit field are replaced, and that same buffer is sent to
//! the set call. Every other byte goes back exactly as it was read, so
//! fields this app does not know keep whatever the driver put in them.
//!
//! Nothing here judges whether a value is allowed. The engine's apply does
//! that: it validates against the range read at that moment and the
//! reduce-only rule, writes its journal first, and reads the limit back
//! afterwards. Nothing else calls [`PhysicalGpu::set_thermal_policy_limit_mc`],
//! and no test or example does.

use std::ffi::c_void;

use gt_core::decode::{mc_to_q8_8, read_u32_le};

use super::sensors::{POLICY_LIMIT_LEN, POLICY_LIMIT_VERSION};
use super::{map_status, NvapiError, NvapiResult, PhysicalGpu, RawGpu};

/// The function id that writes: the only one in this file, and one of the
/// four NVAPI ones in this crate.
const ID_THERMAL_POLICIES_SET_LIMIT: u32 = 0x34C0_B13D;
/// The name used for it in errors.
const SET_LIMIT_NAME: &str = "ThermalPoliciesSetLimit";

/// Offset of the number of policy entries in the limit buffer.
const POLICY_COUNT_OFFSET: usize = 4;
/// Offset of the limit of the first policy entry: degrees C in signed Q8.8.
pub const POLICY_LIMIT_VALUE_OFFSET: usize = 12;

/// Builds the buffer to send to the set call from the buffer the get call
/// returned, with the limit replaced by `value_mc`. Pure.
///
/// Only the four bytes of the limit field differ from `read`. The buffer is
/// refused, and nothing may then be sent, when it is not exactly the limit
/// buffer this build knows (its length and its version word), when it holds
/// no policy entry, or when `value_mc` has no exact Q8.8 form.
pub fn policy_limit_to_send(read: &[u8], value_mc: i32) -> NvapiResult<[u8; POLICY_LIMIT_LEN]> {
    let raw = mc_to_q8_8(value_mc).ok_or(NvapiError::UnencodableTemperature(value_mc))?;
    let mut send: [u8; POLICY_LIMIT_LEN] = read.try_into().map_err(|_| NvapiError::MalformedData)?;
    if read_u32_le(&send, 0) != Some(POLICY_LIMIT_VERSION) {
        return Err(NvapiError::MalformedData);
    }
    if read_u32_le(&send, POLICY_COUNT_OFFSET).is_none_or(|count| count < 1) {
        return Err(NvapiError::MalformedData);
    }
    let field = send
        .get_mut(POLICY_LIMIT_VALUE_OFFSET..POLICY_LIMIT_VALUE_OFFSET + 4)
        .ok_or(NvapiError::MalformedData)?;
    field.copy_from_slice(&raw.to_le_bytes());
    Ok(send)
}

type FnGpuBuf = unsafe extern "C" fn(RawGpu, *mut u8) -> i32;

impl PhysicalGpu<'_> {
    /// Whether this driver offers the call that sets the GPU temperature
    /// limit. Only looks the function up; nothing is called or changed.
    pub fn can_set_thermal_policy_limit(&self) -> bool {
        self.api.resolve(ID_THERMAL_POLICIES_SET_LIMIT, SET_LIMIT_NAME).is_ok()
    }

    /// Sets the GPU temperature limit to `value_mc` milli-degrees C.
    /// **Writes to the driver.**
    ///
    /// A value with no exact Q8.8 form is refused before anything is called.
    /// The limit buffer is then read with the get call, only its limit field
    /// is replaced ([`policy_limit_to_send`]), and that buffer is sent to
    /// the set call. No range is checked here, and the limit is not read
    /// back: both are the caller's job (the engine's apply).
    pub fn set_thermal_policy_limit_mc(&self, value_mc: i32) -> NvapiResult<()> {
        if mc_to_q8_8(value_mc).is_none() {
            return Err(NvapiError::UnencodableTemperature(value_mc));
        }
        let p = self.api.resolve(ID_THERMAL_POLICIES_SET_LIMIT, SET_LIMIT_NAME)?;
        // Read immediately before the write, so that whatever the driver
        // holds in the fields this app does not own is what goes back.
        let read = self.thermal_policy_limit_buffer()?;
        let mut send = policy_limit_to_send(&read, value_mc)?;
        // SAFETY: non-null; the id maps to `int (hGpu, pBuffer)` in the
        // verified table, the same signature as the get call for this buffer.
        let f: FnGpuBuf = unsafe { std::mem::transmute::<*mut c_void, FnGpuBuf>(p) };
        // SAFETY: the handle came from enumeration on this library. `send`
        // is a live, writable buffer of `POLICY_LIMIT_LEN` bytes, which is
        // the size encoded in the version word at its offset 0
        // (`policy_limit_to_send` checked both), so the driver reads and
        // writes inside it.
        map_status(unsafe { f(self.raw, send.as_mut_ptr()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nvapi::sensors::decode_policy_limit;

    /// The limit buffer `ThermalPoliciesGetLimit` returned on the
    /// development laptop (RTX 4090 Laptop GPU), recorded on 2026-11-11 with
    /// the probe example: the version word, one policy entry, and its limit
    /// of 87 C (0x5700 in Q8.8) at offset 12.
    #[rustfmt::skip]
    const RECORDED: [u8; POLICY_LIMIT_LEN] = [
        0x38, 0x00, 0x02, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x57, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    fn differing(a: &[u8], b: &[u8]) -> Vec<usize> {
        assert_eq!(a.len(), b.len());
        (0..a.len()).filter(|&i| a[i] != b[i]).collect()
    }

    #[test]
    fn only_the_limit_field_differs_from_what_was_read() {
        assert_eq!(decode_policy_limit(&RECORDED), Ok(87_000));
        let send = policy_limit_to_send(&RECORDED, 80_000).unwrap();
        assert_eq!(decode_policy_limit(&send), Ok(80_000));
        // 87 C is 0x5700 and 80 C is 0x5000 in Q8.8: one byte of the field
        // changes, and nothing outside bytes 12..16 does.
        assert_eq!(differing(&RECORDED, &send), [POLICY_LIMIT_VALUE_OFFSET + 1]);
        assert_eq!(&send[12..16], &[0x00, 0x50, 0x00, 0x00]);
        for value_mc in [75_000, 79_000, 86_000, 87_000, 87_500, 0, -5_000] {
            let send = policy_limit_to_send(&RECORDED, value_mc).unwrap();
            assert_eq!(decode_policy_limit(&send), Ok(value_mc));
            assert!(differing(&RECORDED, &send).iter().all(|i| (12..16).contains(i)), "{value_mc}");
            assert_eq!(send[..12], RECORDED[..12]);
            assert_eq!(send[16..], RECORDED[16..]);
        }
    }

    #[test]
    fn writing_the_value_that_is_there_sends_the_buffer_unchanged() {
        assert_eq!(policy_limit_to_send(&RECORDED, 87_000), Ok(RECORDED));
    }

    #[test]
    fn unknown_fields_go_back_exactly_as_they_were_read() {
        // Whatever a driver puts in the bytes this app does not know.
        let mut read = RECORDED;
        for (i, byte) in read.iter_mut().enumerate().skip(16) {
            *byte = 0xA0 ^ (i as u8);
        }
        read[8..12].copy_from_slice(&0xDEAD_BEEF_u32.to_le_bytes());
        let send = policy_limit_to_send(&read, 76_000).unwrap();
        assert_eq!(send[..12], read[..12]);
        assert_eq!(send[16..], read[16..]);
        assert_eq!(&send[12..16], &(76 * 256_i32).to_le_bytes());
    }

    #[test]
    fn a_buffer_that_is_not_the_one_this_build_knows_is_refused() {
        let bad = Err(NvapiError::MalformedData);
        // No policy entry.
        let mut empty = RECORDED;
        empty[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(policy_limit_to_send(&empty, 80_000), bad);
        // The wrong length, either way.
        assert_eq!(policy_limit_to_send(&RECORDED[..POLICY_LIMIT_LEN - 1], 80_000), bad);
        let mut longer = RECORDED.to_vec();
        longer.push(0);
        assert_eq!(policy_limit_to_send(&longer, 80_000), bad);
        assert_eq!(policy_limit_to_send(&[], 80_000), bad);
        // Another structure version.
        let mut other = RECORDED;
        other[2] = 3;
        assert_eq!(policy_limit_to_send(&other, 80_000), bad);
        let mut resized = RECORDED;
        resized[0] = 0x3C;
        assert_eq!(policy_limit_to_send(&resized, 80_000), bad);
    }

    #[test]
    fn a_value_with_no_exact_form_is_refused_before_the_buffer_is_looked_at() {
        for value_mc in [80_001, 87_300, 79_999] {
            let refused = Err(NvapiError::UnencodableTemperature(value_mc));
            assert_eq!(policy_limit_to_send(&RECORDED, value_mc), refused);
            // Even with a buffer that would be refused for its own reasons.
            assert_eq!(policy_limit_to_send(&[], value_mc), refused);
        }
        let text = NvapiError::UnencodableTemperature(80_001).to_string();
        assert!(text.contains("80001") && text.contains("cannot be written exactly"), "{text}");
    }
}

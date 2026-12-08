//! The get calls of the fans that the fan control needs beside the reads in
//! the parent module: the speed a fan is being driven to, who controls it,
//! and its speed in revolutions per minute. Queries: nothing here changes
//! device state. The two set calls live in [`super::write`].

use std::ffi::c_void;

use gt_core::decode::read_u32_le;

use super::{map_return_code, Device, FnBuf, NvmlError, NvmlResult, OutBuf, RawFn};

/// The name of the call that reads the speed a fan is driven to.
pub const GET_TARGET_FAN_SPEED: &str = "nvmlDeviceGetTargetFanSpeed";
/// The name of the call that reads who controls a fan.
pub const GET_FAN_CONTROL_POLICY: &str = "nvmlDeviceGetFanControlPolicy_v2";
/// The name of the call that reads a fan's speed in RPM.
pub const GET_FAN_SPEED_RPM: &str = "nvmlDeviceGetFanSpeedRPM";

/// The size of `nvmlFanSpeedInfo_t`: `version`, `fan`, `speed`, three
/// `unsigned int`.
pub const FAN_SPEED_INFO_LEN: usize = 12;
/// Its version word: the size in the low 24 bits, the version, 1, in the
/// top byte.
pub const FAN_SPEED_INFO_VERSION: u32 = (1 << 24) | FAN_SPEED_INFO_LEN as u32;
/// The buffer handed to the RPM call: larger than the structure, so that a
/// library that writes more than expected cannot write outside it.
pub const FAN_SPEED_INFO_BUFFER: usize = 64;

/// The buffer the caller hands the RPM call for fan `fan`: the version word
/// and the index at its start, every other byte zero. Pure.
pub fn fan_speed_rpm_request(fan: u32) -> [u8; FAN_SPEED_INFO_BUFFER] {
    let mut raw = [0u8; FAN_SPEED_INFO_BUFFER];
    raw[..4].copy_from_slice(&FAN_SPEED_INFO_VERSION.to_le_bytes());
    raw[4..8].copy_from_slice(&fan.to_le_bytes());
    raw
}

/// Reads the speed, in RPM, from what the RPM call filled in for `fan`.
/// A buffer whose version word or fan index is no longer what was asked
/// for is refused as malformed. Pure.
pub fn decode_fan_speed_rpm(buf: &[u8], fan: u32) -> NvmlResult<u32> {
    let word = |offset| read_u32_le(buf, offset).ok_or(NvmlError::MalformedData);
    if word(0)? != FAN_SPEED_INFO_VERSION || word(4)? != fan {
        return Err(NvmlError::MalformedData);
    }
    word(8)
}

impl Device<'_> {
    /// The speed fan `fan` is being driven to, in percent of its maximum:
    /// the read-back of a set.
    pub fn fan_target_speed_percent(&self, fan: u32) -> NvmlResult<u32> {
        self.q_arg_u32(GET_TARGET_FAN_SPEED, fan)
    }

    /// The raw control policy of fan `fan`: 0 the driver controls it by
    /// temperature, 1 manual; other numbers are kept as they are.
    pub fn fan_control_policy(&self, fan: u32) -> NvmlResult<u32> {
        self.q_arg_u32(GET_FAN_CONTROL_POLICY, fan)
    }

    /// The speed of fan `fan` in revolutions per minute.
    pub fn fan_speed_rpm(&self, fan: u32) -> NvmlResult<u32> {
        let f = self.nvml.symbol(GET_FAN_SPEED_RPM)?;
        let mut buf = OutBuf(fan_speed_rpm_request(fan));
        // SAFETY: the reference documents the call as
        // `nvmlReturn_t (nvmlDevice_t, nvmlFanSpeedInfo_t*)`.
        let f: FnBuf = unsafe { std::mem::transmute::<RawFn, FnBuf>(f) };
        // SAFETY: live handle; `buf` is 8-aligned and 64 bytes, larger than
        // the 12 of the structure its version word names.
        map_return_code(unsafe { f(self.raw, (&raw mut buf).cast::<c_void>()) })?;
        decode_fan_speed_rpm(&buf.0, fan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rpm_request_is_the_version_word_and_the_fan_in_a_zeroed_buffer() {
        assert_eq!(FAN_SPEED_INFO_VERSION, 0x0100_000C);
        let raw = fan_speed_rpm_request(2);
        assert_eq!(&raw[..8], &[0x0C, 0, 0, 0x01, 2, 0, 0, 0]);
        assert!(raw[8..].iter().all(|b| *b == 0));
        assert_eq!(raw.len(), 64);
    }

    #[test]
    fn the_rpm_answer_is_read_from_the_third_word_and_checked() {
        let mut raw = fan_speed_rpm_request(1);
        raw[8..12].copy_from_slice(&2150_u32.to_le_bytes());
        assert_eq!(decode_fan_speed_rpm(&raw, 1), Ok(2150));
        assert_eq!(decode_fan_speed_rpm(&raw, 0), Err(NvmlError::MalformedData));
        let mut other = raw;
        other[3] = 2;
        assert_eq!(decode_fan_speed_rpm(&other, 1), Err(NvmlError::MalformedData));
        assert_eq!(decode_fan_speed_rpm(&raw[..10], 1), Err(NvmlError::MalformedData));
    }

    /// For the lead to run by hand on a machine with an NVIDIA GPU:
    /// `cargo test -p gt-gpu-nvidia this_machines_fans -- --ignored --nocapture`.
    /// It opens the real library and, for each NVIDIA GPU it enumerates,
    /// prints the number of fans, their range, and per fan the control
    /// policy, the target speed, the intended speed and the RPM, or each
    /// call's error. Get calls only, and a look-up (no call) of whether the
    /// two set calls are exported. No set function is ever called.
    #[test]
    #[ignore = "reads the real NVIDIA library; run by hand"]
    fn this_machines_fans_are_read_and_printed() {
        let nvml = match super::super::Nvml::load() {
            Ok(nvml) => nvml,
            Err(error) => {
                println!("NVML did not load: {error}");
                return;
            }
        };
        let shown = |read: NvmlResult<u32>| match read {
            Ok(value) => value.to_string(),
            Err(error) => format!("({error})"),
        };
        for index in 0..16 {
            let Ok(dev) = nvml.device_by_index(index) else { break };
            let name = dev.name().unwrap_or_else(|error| format!("(name not read: {error})"));
            let range = match dev.fan_speed_range_percent() {
                Ok((min, max)) => format!("{min} % to {max} %"),
                Err(error) => format!("(range not read: {error})"),
            };
            println!(
                "GPU {index} ({name}): fans {}, range {range}; set calls exported: speed {}, \
                 default {}",
                shown(dev.fan_count()),
                dev.can_set_fan_speed(),
                dev.can_set_default_fan_speed()
            );
            let count = dev.fan_count().unwrap_or(0).min(16);
            for fan in 0..count {
                println!(
                    "  fan {fan}: policy {}, target {} %, intended {} %, {} RPM",
                    shown(dev.fan_control_policy(fan)),
                    shown(dev.fan_target_speed_percent(fan)),
                    shown(dev.fan_speed_percent(fan)),
                    shown(dev.fan_speed_rpm(fan))
                );
            }
        }
    }
}

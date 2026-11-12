//! Read-only NVAPI sensor queries (temperatures, clocks, voltage, thermal
//! policy bounds and current limit).
//!
//! Every call here is a get/query entry of the project's verified table. Each
//! takes a zeroed, versioned byte buffer; results are decoded by the pure
//! functions below, which bounds-check every read. Nothing here writes; the
//! one call that does is in [`crate::nvapi::tuning`].

use std::ffi::c_void;

use gt_core::decode::{q8_8_to_mc, read_i32_le, read_u32_le};

use super::{map_status, NvapiError, NvapiResult, PhysicalGpu, RawGpu};

// Function ids (read/get entries only).
const ID_GET_THERMAL_SETTINGS: u32 = 0xE364_0A56;
const ID_QUERY_THERMAL_SENSORS: u32 = 0x65FE_3AAD;
const ID_GET_ALL_CLOCK_FREQUENCIES: u32 = 0xDCB6_16C3;
const ID_GET_CURRENT_VOLTAGE: u32 = 0x465F_9BCF;
const ID_THERMAL_POLICIES_GET_INFO: u32 = 0x0D25_8BB5;
const ID_THERMAL_POLICIES_GET_LIMIT: u32 = 0xE9C4_25A1;

/// Thermal settings buffer size and version.
pub const THERMAL_SETTINGS_LEN: usize = 68;
const THERMAL_SETTINGS_VERSION: u32 = 0x0002_0044;
/// Sensor index meaning "all sensors".
const THERMAL_SENSOR_ALL: u32 = 15;
/// Thermal sensors (hotspot) buffer size and version.
pub const THERMAL_SENSORS_LEN: usize = 0xA8;
const THERMAL_SENSORS_VERSION: u32 = 0x0002_00A8;
/// Clock frequencies buffer size and version.
pub const CLOCKS_LEN: usize = 0x108;
const CLOCKS_VERSION: u32 = 0x0002_0108;
/// Current voltage buffer size and version.
pub const VOLTAGE_LEN: usize = 0x4C;
const VOLTAGE_VERSION: u32 = 0x0001_004C;
/// Thermal policy info buffer size and version.
pub const POLICY_INFO_LEN: usize = 0x68;
const POLICY_INFO_VERSION: u32 = 0x0002_0068;
/// Thermal policy limit buffer size and version.
pub const POLICY_LIMIT_LEN: usize = 0x38;
pub(crate) const POLICY_LIMIT_VERSION: u32 = 0x0002_0038;

/// Plausible hotspot range in millidegrees C (5..=145 C).
const HOTSPOT_MIN_MC: i32 = 5_000;
const HOTSPOT_MAX_MC: i32 = 145_000;
/// Plausible core voltage range in microvolts.
const VOLTAGE_MIN_UV: u32 = 200_000;
const VOLTAGE_MAX_UV: u32 = 2_000_000;
/// Plausible core temperature range in degrees C.
const CORE_TEMP_MIN_C: i32 = -40;
const CORE_TEMP_MAX_C: i32 = 150;

/// Current clocks; a domain the driver marks absent is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockFrequencies {
    /// Graphics (core) clock in kHz.
    pub graphics_khz: Option<u32>,
    /// Memory clock in kHz.
    pub memory_khz: Option<u32>,
}

/// Bounds of the GPU temperature limit, millidegrees C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThermalPolicyInfo {
    /// Lowest settable limit.
    pub min_mc: i32,
    /// Factory default limit.
    pub default_mc: i32,
    /// Highest settable limit.
    pub max_mc: i32,
}

fn u32_at(buf: &[u8], offset: usize) -> NvapiResult<u32> {
    read_u32_le(buf, offset).ok_or(NvapiError::MalformedData)
}

fn i32_at(buf: &[u8], offset: usize) -> NvapiResult<i32> {
    read_i32_le(buf, offset).ok_or(NvapiError::MalformedData)
}

/// Returns a zeroed buffer of `N` bytes with `version` at offset 0.
fn versioned<const N: usize>(version: u32) -> [u8; N] {
    let mut buf = [0u8; N];
    if let Some(head) = buf.get_mut(..4) {
        head.copy_from_slice(&version.to_le_bytes());
    }
    buf
}

/// Sensor mask selecting the first `count` thermal sensors.
pub fn sensor_mask(count: u32) -> u32 {
    1u32.checked_shl(count).map_or(u32::MAX, |v| v - 1)
}

/// Decodes the core temperature (millidegrees C) from a thermal settings buffer.
pub fn decode_thermal_settings(buf: &[u8]) -> NvapiResult<i32> {
    if buf.len() < THERMAL_SETTINGS_LEN || u32_at(buf, 4)? == 0 {
        return Err(NvapiError::MalformedData);
    }
    let c = i32_at(buf, 20)?;
    if !(CORE_TEMP_MIN_C..=CORE_TEMP_MAX_C).contains(&c) {
        return Err(NvapiError::MalformedData);
    }
    Ok(c * 1000)
}

/// Decodes the hotspot (millidegrees C): the highest of the 32 Q8.8 sensor
/// values that lies within 5..=145 C. `None` when no value is plausible.
pub fn decode_hotspot(buf: &[u8]) -> NvapiResult<Option<i32>> {
    if buf.len() < THERMAL_SENSORS_LEN {
        return Err(NvapiError::MalformedData);
    }
    let mut best: Option<i32> = None;
    for i in 0..32usize {
        let mc = q8_8_to_mc(i32_at(buf, 0x28 + i * 4)?);
        if (HOTSPOT_MIN_MC..=HOTSPOT_MAX_MC).contains(&mc) && best.is_none_or(|b| mc > b) {
            best = Some(mc);
        }
    }
    Ok(best)
}

/// Decodes the current graphics and memory clocks.
pub fn decode_clock_frequencies(buf: &[u8]) -> NvapiResult<ClockFrequencies> {
    if buf.len() < CLOCKS_LEN {
        return Err(NvapiError::MalformedData);
    }
    let domain = |present: usize, khz: usize| -> NvapiResult<Option<u32>> {
        // Only bit 0 of the flags word is the "present" bit.
        let on = u32_at(buf, present)? & 1 == 1;
        let value = u32_at(buf, khz)?;
        Ok((on && value != 0).then_some(value))
    };
    Ok(ClockFrequencies { graphics_khz: domain(8, 12)?, memory_khz: domain(40, 44)? })
}

/// Decodes the core voltage in microvolts; `None` when outside 0.2..=2.0 V.
pub fn decode_voltage(buf: &[u8]) -> NvapiResult<Option<u32>> {
    if buf.len() < VOLTAGE_LEN {
        return Err(NvapiError::MalformedData);
    }
    let uv = u32_at(buf, 0x28)?;
    Ok((VOLTAGE_MIN_UV..=VOLTAGE_MAX_UV).contains(&uv).then_some(uv))
}

/// Decodes the temperature-limit bounds; requires at least one policy entry
/// and `min <= default <= max`.
pub fn decode_policy_info(buf: &[u8]) -> NvapiResult<ThermalPolicyInfo> {
    if buf.len() < POLICY_INFO_LEN || u32_at(buf, 4)? < 1 {
        return Err(NvapiError::MalformedData);
    }
    let info = ThermalPolicyInfo {
        min_mc: q8_8_to_mc(i32_at(buf, 16)?),
        default_mc: q8_8_to_mc(i32_at(buf, 20)?),
        max_mc: q8_8_to_mc(i32_at(buf, 24)?),
    };
    if info.min_mc > info.default_mc || info.default_mc > info.max_mc {
        return Err(NvapiError::MalformedData);
    }
    Ok(info)
}

/// Decodes the current temperature limit (millidegrees C).
pub fn decode_policy_limit(buf: &[u8]) -> NvapiResult<i32> {
    if buf.len() < POLICY_LIMIT_LEN || u32_at(buf, 4)? < 1 {
        return Err(NvapiError::MalformedData);
    }
    Ok(q8_8_to_mc(i32_at(buf, 12)?))
}

type FnGpuBuf = unsafe extern "C" fn(RawGpu, *mut u8) -> i32;
type FnGpuIdxBuf = unsafe extern "C" fn(RawGpu, u32, *mut u8) -> i32;

impl PhysicalGpu<'_> {
    /// Runs one `(hGpu, buffer)` get call on a prepared buffer.
    fn q_buf(&self, id: u32, name: &'static str, buf: &mut [u8]) -> NvapiResult<()> {
        let p = self.api.resolve(id, name)?;
        // SAFETY: non-null; the id maps to `int (hGpu, pBuffer)` in the
        // verified table.
        let f: FnGpuBuf = unsafe { std::mem::transmute::<*mut c_void, FnGpuBuf>(p) };
        // SAFETY: the handle came from enumeration on this library; `buf` is
        // writable for its whole length, which is the size encoded in the
        // version word the caller wrote at offset 0.
        map_status(unsafe { f(self.raw, buf.as_mut_ptr()) })
    }

    /// Core temperature in millidegrees C.
    pub fn core_temperature_mc(&self) -> NvapiResult<i32> {
        let p = self.api.resolve(ID_GET_THERMAL_SETTINGS, "GetThermalSettings")?;
        // SAFETY: non-null; the id maps to `int (hGpu, sensorIndex, pBuffer)`.
        let f: FnGpuIdxBuf = unsafe { std::mem::transmute::<*mut c_void, FnGpuIdxBuf>(p) };
        let mut buf = versioned::<THERMAL_SETTINGS_LEN>(THERMAL_SETTINGS_VERSION);
        // SAFETY: valid handle; `buf` is a full versioned thermal settings
        // buffer valid for writes.
        map_status(unsafe { f(self.raw, THERMAL_SENSOR_ALL, buf.as_mut_ptr()) })?;
        decode_thermal_settings(&buf)
    }

    /// Die hotspot in millidegrees C; `None` when no sensor value is plausible.
    ///
    /// Tries sensor masks for 8 down to 2 sensors until the driver accepts one.
    pub fn hotspot_mc(&self) -> NvapiResult<Option<i32>> {
        let mut last = NvapiError::NotSupported;
        for count in (2..=8u32).rev() {
            let mut buf = versioned::<THERMAL_SENSORS_LEN>(THERMAL_SENSORS_VERSION);
            buf[4..8].copy_from_slice(&sensor_mask(count).to_le_bytes());
            match self.q_buf(ID_QUERY_THERMAL_SENSORS, "QueryThermalSensors", &mut buf) {
                Ok(()) => return decode_hotspot(&buf),
                // A missing function will not appear for a smaller mask.
                Err(e @ NvapiError::FunctionUnavailable(_)) => return Err(e),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Current graphics and memory clocks.
    pub fn clock_frequencies(&self) -> NvapiResult<ClockFrequencies> {
        // Clock type 0 (current) at +4 is already zero.
        let mut buf = versioned::<CLOCKS_LEN>(CLOCKS_VERSION);
        self.q_buf(ID_GET_ALL_CLOCK_FREQUENCIES, "GetAllClockFrequencies", &mut buf)?;
        decode_clock_frequencies(&buf)
    }

    /// Current core voltage in microvolts; `None` when implausible.
    pub fn core_voltage_uv(&self) -> NvapiResult<Option<u32>> {
        let mut buf = versioned::<VOLTAGE_LEN>(VOLTAGE_VERSION);
        self.q_buf(ID_GET_CURRENT_VOLTAGE, "GetCurrentVoltage", &mut buf)?;
        decode_voltage(&buf)
    }

    /// Bounds and default of the GPU temperature limit.
    pub fn thermal_policy_info(&self) -> NvapiResult<ThermalPolicyInfo> {
        let mut buf = versioned::<POLICY_INFO_LEN>(POLICY_INFO_VERSION);
        self.q_buf(ID_THERMAL_POLICIES_GET_INFO, "ThermalPoliciesGetInfo", &mut buf)?;
        decode_policy_info(&buf)
    }

    /// The thermal policy limit buffer exactly as the driver returns it
    /// (read only). The write path changes one field of this buffer and
    /// sends the rest back untouched; see [`crate::nvapi::tuning`].
    pub fn thermal_policy_limit_buffer(&self) -> NvapiResult<[u8; POLICY_LIMIT_LEN]> {
        let mut buf = versioned::<POLICY_LIMIT_LEN>(POLICY_LIMIT_VERSION);
        self.q_buf(ID_THERMAL_POLICIES_GET_LIMIT, "ThermalPoliciesGetLimit", &mut buf)?;
        Ok(buf)
    }

    /// Current GPU temperature limit in millidegrees C (read only).
    pub fn thermal_policy_limit_mc(&self) -> NvapiResult<i32> {
        decode_policy_limit(&self.thermal_policy_limit_buffer()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(buf: &mut [u8], offset: usize, value: u32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn versioned_buffer_has_version_and_zeroes() {
        let buf = versioned::<VOLTAGE_LEN>(VOLTAGE_VERSION);
        assert_eq!(&buf[..4], &[0x4C, 0x00, 0x01, 0x00]);
        assert!(buf[4..].iter().all(|&b| b == 0));
    }

    #[test]
    fn sensor_masks() {
        assert_eq!(sensor_mask(8), 0xFF);
        assert_eq!(sensor_mask(2), 0b11);
        assert_eq!(sensor_mask(32), u32::MAX);
    }

    #[test]
    fn thermal_settings() {
        let mut buf = versioned::<THERMAL_SETTINGS_LEN>(THERMAL_SETTINGS_VERSION);
        assert_eq!(decode_thermal_settings(&buf), Err(NvapiError::MalformedData));
        put(&mut buf, 4, 1);
        put(&mut buf, 20, 67);
        assert_eq!(decode_thermal_settings(&buf), Ok(67_000));
        put(&mut buf, 20, 4000);
        assert_eq!(decode_thermal_settings(&buf), Err(NvapiError::MalformedData));
        assert_eq!(decode_thermal_settings(&buf[..67]), Err(NvapiError::MalformedData));
    }

    #[test]
    fn hotspot_is_highest_plausible_value() {
        let mut buf = versioned::<THERMAL_SENSORS_LEN>(THERMAL_SENSORS_VERSION);
        assert_eq!(decode_hotspot(&buf), Ok(None));
        put(&mut buf, 0x28, 70 << 8);
        put(&mut buf, 0x2C, (82 << 8) | 0x80);
        put(&mut buf, 0x30, 200 << 8); // too hot to be real
        put(&mut buf, 0x34, 3 << 8); // too cold to be real
        put(&mut buf, 0x28 + 31 * 4, 0xFFFF_FF00); // negative
        assert_eq!(decode_hotspot(&buf), Ok(Some(82_500)));
        assert_eq!(decode_hotspot(&buf[..0xA7]), Err(NvapiError::MalformedData));
    }

    #[test]
    fn clocks() {
        let mut buf = versioned::<CLOCKS_LEN>(CLOCKS_VERSION);
        put(&mut buf, 8, 1);
        put(&mut buf, 12, 2_415_000);
        put(&mut buf, 44, 9_000_000); // memory not marked present
        let c = decode_clock_frequencies(&buf).unwrap();
        assert_eq!(c, ClockFrequencies { graphics_khz: Some(2_415_000), memory_khz: None });
        put(&mut buf, 40, 1);
        assert_eq!(decode_clock_frequencies(&buf).unwrap().memory_khz, Some(9_000_000));
        assert_eq!(decode_clock_frequencies(&buf[..100]), Err(NvapiError::MalformedData));
    }

    #[test]
    fn voltage_range() {
        let mut buf = versioned::<VOLTAGE_LEN>(VOLTAGE_VERSION);
        assert_eq!(decode_voltage(&buf), Ok(None));
        put(&mut buf, 0x28, 943_750);
        assert_eq!(decode_voltage(&buf), Ok(Some(943_750)));
        put(&mut buf, 0x28, 2_000_001);
        assert_eq!(decode_voltage(&buf), Ok(None));
        assert_eq!(decode_voltage(&[0u8; 8]), Err(NvapiError::MalformedData));
    }

    #[test]
    fn policy_info_and_limit() {
        let mut info = versioned::<POLICY_INFO_LEN>(POLICY_INFO_VERSION);
        assert_eq!(decode_policy_info(&info), Err(NvapiError::MalformedData));
        put(&mut info, 4, 1);
        put(&mut info, 16, 65 << 8);
        put(&mut info, 20, 87 << 8);
        put(&mut info, 24, 90 << 8);
        let want = ThermalPolicyInfo { min_mc: 65_000, default_mc: 87_000, max_mc: 90_000 };
        assert_eq!(decode_policy_info(&info), Ok(want));
        put(&mut info, 16, 95 << 8); // min above default
        assert_eq!(decode_policy_info(&info), Err(NvapiError::MalformedData));

        let mut limit = versioned::<POLICY_LIMIT_LEN>(POLICY_LIMIT_VERSION);
        assert_eq!(decode_policy_limit(&limit), Err(NvapiError::MalformedData));
        put(&mut limit, 4, 1);
        put(&mut limit, 12, (87 << 8) | 0x40);
        assert_eq!(decode_policy_limit(&limit), Ok(87_250));
        assert_eq!(decode_policy_limit(&limit[..12]), Err(NvapiError::MalformedData));
    }
}

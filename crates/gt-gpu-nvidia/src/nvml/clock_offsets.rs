//! The get call of a clock offset: `nvmlDeviceGetClockOffsets`. A query:
//! nothing here changes device state.
//!
//! The call takes an `nvmlClockOffset_v1_t` whose `version`, `type` (the
//! clock domain) and `pstate` (the performance state) the caller fills, and
//! fills in the lowest, the highest and the present offset of that clock at
//! that state, in MHz. The structure is six 32-bit fields in this order:
//! `unsigned int version`, `type`, `pstate`, `int clockOffsetMHz`,
//! `int minClockOffsetMHz`, `int maxClockOffsetMHz`; 24 bytes. The version
//! word holds the structure's size in its low 24 bits and the version, 1, in
//! its top byte.
//!
//! The structure is kept exactly as the call filled it ([`ClockOffsets`]):
//! the set call in [`super::write`] hands it back with only the present
//! offset changed, because what the set call does with the two range fields
//! it is handed is not known.

use std::ffi::c_void;

use gt_core::decode::read_u32_le;

use super::{map_return_code, Device, FnBuf, NvmlError, NvmlResult, OutBuf, RawFn};

/// The size of `nvmlClockOffset_v1_t`, in bytes.
pub const CLOCK_OFFSET_LEN: usize = 24;
/// The version word of `nvmlClockOffset_v1_t`: the size in the low 24 bits
/// and the version, 1, in the top byte.
pub const CLOCK_OFFSET_VERSION: u32 = (1 << 24) | CLOCK_OFFSET_LEN as u32;
/// `NVML_CLOCK_GRAPHICS`: the graphics clock domain. Only read: its range
/// bounds the offsets of the V/F curve, and its present offset is shown
/// beside them. This app never sets it.
pub const NVML_CLOCK_GRAPHICS: u32 = 0;
/// `NVML_CLOCK_MEM`: the memory clock domain.
pub const NVML_CLOCK_MEM: u32 = 2;
/// `NVML_PSTATE_0`: performance state 0, "maximum performance".
pub const NVML_PSTATE_0: u32 = 0;

/// Offset of `type` in the structure.
const TYPE_OFFSET: usize = 4;
/// Offset of `pstate` in the structure.
const PSTATE_OFFSET: usize = 8;
/// Offset of `clockOffsetMHz`, the present offset: the one field this app
/// changes.
pub(super) const PRESENT_OFFSET: usize = 12;
/// Offset of `minClockOffsetMHz`.
const MIN_OFFSET: usize = 16;
/// Offset of `maxClockOffsetMHz`.
const MAX_OFFSET: usize = 20;

/// The name of the get call, as the library exports it.
pub const GET_CLOCK_OFFSETS: &str = "nvmlDeviceGetClockOffsets";

/// What the get call answered for one clock domain at one performance
/// state: the structure exactly as it was filled, and its three numbers.
/// Made only from a structure that passed [`decode_clock_offsets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockOffsets {
    raw: [u8; CLOCK_OFFSET_LEN],
    /// The offset in force, in MHz.
    pub current_mhz: i32,
    /// The lowest offset the library reports, in MHz.
    pub min_mhz: i32,
    /// The highest offset the library reports, in MHz.
    pub max_mhz: i32,
}

impl ClockOffsets {
    /// The structure exactly as the get call filled it.
    pub fn as_bytes(&self) -> &[u8; CLOCK_OFFSET_LEN] {
        &self.raw
    }
}

/// The structure the caller hands the get call: the version word, the
/// clock domain and the performance state filled, the rest zero. Pure.
pub fn clock_offset_request(clock_type: u32, pstate: u32) -> [u8; CLOCK_OFFSET_LEN] {
    let mut raw = [0u8; CLOCK_OFFSET_LEN];
    raw[..4].copy_from_slice(&CLOCK_OFFSET_VERSION.to_le_bytes());
    raw[TYPE_OFFSET..TYPE_OFFSET + 4].copy_from_slice(&clock_type.to_le_bytes());
    raw[PSTATE_OFFSET..PSTATE_OFFSET + 4].copy_from_slice(&pstate.to_le_bytes());
    raw
}

fn read_i32(buf: &[u8], offset: usize) -> NvmlResult<i32> {
    read_u32_le(buf, offset).map(|v| v as i32).ok_or(NvmlError::MalformedData)
}

/// Reads what the get call filled in for `clock_type` at `pstate`. Pure.
///
/// Refused as malformed: a buffer that is not exactly the structure's size,
/// one whose version word, clock domain or performance state is no longer
/// what was asked for, and one whose lowest offset lies above its highest.
/// A present offset outside the range is taken as it is: it is what the
/// hardware holds.
pub fn decode_clock_offsets(buf: &[u8], clock_type: u32, pstate: u32) -> NvmlResult<ClockOffsets> {
    let raw: [u8; CLOCK_OFFSET_LEN] = buf.try_into().map_err(|_| NvmlError::MalformedData)?;
    let asked = clock_offset_request(clock_type, pstate);
    if raw[..PRESENT_OFFSET] != asked[..PRESENT_OFFSET] {
        return Err(NvmlError::MalformedData);
    }
    let current_mhz = read_i32(&raw, PRESENT_OFFSET)?;
    let min_mhz = read_i32(&raw, MIN_OFFSET)?;
    let max_mhz = read_i32(&raw, MAX_OFFSET)?;
    if min_mhz > max_mhz {
        return Err(NvmlError::MalformedData);
    }
    Ok(ClockOffsets { raw, current_mhz, min_mhz, max_mhz })
}

impl Device<'_> {
    /// The lowest, the highest and the present offset of the clock
    /// `clock_type` at the performance state `pstate`, from
    /// `nvmlDeviceGetClockOffsets`. A query: nothing is changed. A library
    /// that does not export the call answers
    /// [`NvmlError::FunctionUnavailable`].
    pub fn clock_offsets(&self, clock_type: u32, pstate: u32) -> NvmlResult<ClockOffsets> {
        let f = self.nvml.symbol(GET_CLOCK_OFFSETS)?;
        let mut buf = OutBuf(clock_offset_request(clock_type, pstate));
        // SAFETY: the reference documents the call as
        // `nvmlReturn_t (nvmlDevice_t, nvmlClockOffset_t*)`.
        let f: FnBuf = unsafe { std::mem::transmute::<RawFn, FnBuf>(f) };
        // SAFETY: live handle; `buf` is 8-aligned, exactly the 24 bytes of
        // `nvmlClockOffset_v1_t`, and its version word says that size, so
        // the library reads and writes inside it.
        map_return_code(unsafe { f(self.raw, (&raw mut buf).cast::<c_void>()) })?;
        decode_clock_offsets(&buf.0, clock_type, pstate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the development laptop (RTX 4090 Laptop GPU) answered for the
    /// memory clock at state 0 on 2026-12-08: -2000 to +6000 MHz, now 0.
    fn laptop() -> [u8; CLOCK_OFFSET_LEN] {
        let mut raw = clock_offset_request(NVML_CLOCK_MEM, NVML_PSTATE_0);
        raw[16..20].copy_from_slice(&(-2000_i32).to_le_bytes());
        raw[20..24].copy_from_slice(&6000_i32.to_le_bytes());
        raw
    }

    #[test]
    fn the_request_is_the_version_word_the_domain_and_the_state() {
        assert_eq!(CLOCK_OFFSET_VERSION, 0x0100_0018);
        let raw = clock_offset_request(NVML_CLOCK_MEM, NVML_PSTATE_0);
        assert_eq!(&raw[..4], &[0x18, 0x00, 0x00, 0x01]);
        assert_eq!(&raw[4..8], &[2, 0, 0, 0]);
        assert_eq!(&raw[8..], &[0u8; 16]);
        let other = clock_offset_request(1, 15);
        assert_eq!((other[4], other[8]), (1, 15));
    }

    #[test]
    fn the_answer_decodes_into_signed_mhz_and_keeps_the_structure() {
        let raw = laptop();
        let read = decode_clock_offsets(&raw, NVML_CLOCK_MEM, NVML_PSTATE_0).unwrap();
        assert_eq!((read.min_mhz, read.max_mhz, read.current_mhz), (-2000, 6000, 0));
        assert_eq!(read.as_bytes(), &raw);
        let mut lowered = raw;
        lowered[12..16].copy_from_slice(&(-200_i32).to_le_bytes());
        let read = decode_clock_offsets(&lowered, NVML_CLOCK_MEM, NVML_PSTATE_0).unwrap();
        assert_eq!(read.current_mhz, -200);
        // A present offset outside the range is what the hardware holds.
        lowered[12..16].copy_from_slice(&7000_i32.to_le_bytes());
        let read = decode_clock_offsets(&lowered, NVML_CLOCK_MEM, NVML_PSTATE_0).unwrap();
        assert_eq!(read.current_mhz, 7000);
    }

    /// For the lead to run by hand on a machine with an NVIDIA GPU:
    /// `cargo test -p gt-gpu-nvidia this_machines_memory_clock_offset -- --ignored --nocapture`.
    /// It opens the real library and, for each NVIDIA GPU it enumerates,
    /// prints the memory clock offset's range and present value at state 0.
    /// It only reads: the get call, the device handle and name queries, and
    /// a look-up (no call) of whether the set call is exported. The set
    /// function is never called.
    #[test]
    #[ignore = "reads the real NVIDIA library; run by hand"]
    fn this_machines_memory_clock_offset_is_read_and_printed() {
        let nvml = match super::super::Nvml::load() {
            Ok(nvml) => nvml,
            Err(error) => {
                println!("NVML did not load: {error}");
                return;
            }
        };
        for index in 0..16 {
            let Ok(dev) = nvml.device_by_index(index) else { break };
            let name = dev.name().unwrap_or_else(|error| format!("(name not read: {error})"));
            let exported = dev.can_set_clock_offsets();
            match dev.clock_offsets(NVML_CLOCK_MEM, NVML_PSTATE_0) {
                Ok(read) => println!(
                    "GPU {index} ({name}): memory clock offset at state 0: {} to {} MHz, now {} \
                     MHz; set call exported: {exported}",
                    read.min_mhz, read.max_mhz, read.current_mhz
                ),
                Err(error) => println!(
                    "GPU {index} ({name}): the memory clock offset could not be read: {error}; set \
                     call exported: {exported}"
                ),
            }
        }
    }

    #[test]
    fn a_structure_that_is_not_the_one_asked_for_is_refused() {
        let bad = Err(NvmlError::MalformedData);
        let raw = laptop();
        let decode = |buf: &[u8]| decode_clock_offsets(buf, NVML_CLOCK_MEM, NVML_PSTATE_0);
        assert_eq!(decode(&raw[..23]), bad);
        assert_eq!(decode(&[raw.as_slice(), &[0]].concat()), bad);
        assert_eq!(decode_clock_offsets(&raw, 0, NVML_PSTATE_0), bad);
        assert_eq!(decode_clock_offsets(&raw, NVML_CLOCK_MEM, 8), bad);
        let mut other_version = raw;
        other_version[3] = 2;
        assert_eq!(decode(&other_version), bad);
        let mut upside_down = raw;
        upside_down[16..20].copy_from_slice(&7000_i32.to_le_bytes());
        assert_eq!(decode(&upside_down), bad);
    }
}

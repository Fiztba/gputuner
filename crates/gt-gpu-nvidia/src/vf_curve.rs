//! The voltage/frequency curve: its reading. The call that sets its offsets
//! is set apart with the crate's other NVAPI writes, in
//! [`crate::nvapi::vf_write`].
//!
//! Three get calls are involved: the table info (which slots exist), the
//! table status (domain, effective frequency and voltage per slot) and the
//! table control (frequency offset per slot). Nothing in this file writes
//! anything. All decoding is done by pure functions over byte slices.

use gt_core::decode::{read_i32_le, read_u32_le};
use gt_core::{offset_in_steps, vf_step_khz, VfCurve, VfPoint};

use crate::nvapi::{NvapiError, NvapiResult, PhysicalGpu};

const ID_GET_TABLE_INFO: u32 = 0x507B_4B59;
const ID_GET_TABLE_STATUS: u32 = 0x2153_7AD4;
const ID_GET_TABLE_CONTROL: u32 = 0x23F1_B133;

/// Size of the table info buffer, bytes.
pub const INFO_SIZE: usize = 0x182C;
/// Size of the table status buffer, bytes.
pub const STATUS_SIZE: usize = 0x1C28;
/// Size of the table control buffer, bytes.
pub const CONTROL_SIZE: usize = 0x2420;
/// Length of the slot validity mask, bytes.
pub const MASK_LEN: usize = 32;
/// Number of slots that are examined.
pub const SLOT_COUNT: u32 = 255;

const STRUCT_VERSION: u32 = 1;
const MASK_OFFSET: usize = 0x04;
const STATUS_SLOT_BASE: usize = 0x40;
const STATUS_SLOT_STRIDE: usize = 28;
/// Where the control table's slots start; the first word of a slot is its
/// domain.
pub(crate) const CONTROL_SLOT_BASE: usize = 0x44;
/// The size of a control table slot, bytes.
pub(crate) const CONTROL_SLOT_STRIDE: usize = 36;
const CONTROL_DELTA_IN_SLOT: usize = 0x14;
/// The domain of the graphics core's slots.
pub(crate) const DOMAIN_GRAPHICS_CORE: u32 = 0;

const MIN_VOLTAGE_UV: i32 = 300_000;
const MAX_VOLTAGE_UV: i32 = 1_350_000;
const MAX_FREQUENCY_KHZ: i32 = 6_000_000;
/// Lowest stock frequency a recovered point may have, kHz.
pub const MIN_STOCK_KHZ: i64 = 105_000;

/// Slot validity mask taken from the table info.
pub type SlotMask = [u8; MASK_LEN];

/// Version word for a buffer of `size` bytes: structure version in the high
/// half, size in the low half.
pub fn version_word(size: usize) -> u32 {
    (STRUCT_VERSION << 16) | (size as u32 & 0xFFFF)
}

/// Builds a zeroed request buffer with its version word, and the mask when
/// one is given.
pub fn prepare_buffer(size: usize, mask: Option<&SlotMask>) -> Vec<u8> {
    let mut buf = vec![0u8; size];
    buf[..4].copy_from_slice(&version_word(size).to_le_bytes());
    if let Some(mask) = mask {
        buf[MASK_OFFSET..MASK_OFFSET + MASK_LEN].copy_from_slice(mask);
    }
    buf
}

/// Checks a returned buffer's length and version word.
pub(crate) fn check_buffer(buf: &[u8], size: usize) -> NvapiResult<()> {
    if buf.len() != size || read_u32_le(buf, 0) != Some(version_word(size)) {
        return Err(NvapiError::MalformedData);
    }
    Ok(())
}

/// Extracts the slot validity mask from a table info buffer.
pub fn decode_mask(info: &[u8]) -> NvapiResult<SlotMask> {
    check_buffer(info, INFO_SIZE)?;
    let bytes = info.get(MASK_OFFSET..MASK_OFFSET + MASK_LEN).ok_or(NvapiError::MalformedData)?;
    let mut mask = [0u8; MASK_LEN];
    mask.copy_from_slice(bytes);
    Ok(mask)
}

/// Whether slot `index` is marked valid in the mask.
pub fn slot_present(mask: &SlotMask, index: u32) -> bool {
    mask.get((index >> 3) as usize).is_some_and(|b| b & (1 << (index & 7)) != 0)
}

/// Offset of the frequency offset of slot `index` in the control buffer.
///
/// Slot 0 has no offset field: it is the fixed anchor of the curve.
pub fn control_delta_offset(index: u32) -> Option<usize> {
    (index >= 1 && index < SLOT_COUNT)
        .then(|| CONTROL_SLOT_BASE + index as usize * CONTROL_SLOT_STRIDE + CONTROL_DELTA_IN_SLOT)
}

/// Decodes the graphics-core curve from the three returned buffers.
///
/// Only the leading run of graphics-core slots with plausible values and
/// strictly ascending voltage is kept: slots of other domains follow the
/// core slots and start again at a lower voltage. A point's own frequency
/// (`stock_frequency_khz`) is the reported frequency less the offset
/// brought down to the curve's step ([`gt_core::vf_step_khz`], the steps
/// the reported frequencies come in; toward minus infinity), floored at
/// [`MIN_STOCK_KHZ`]: the second live write (2026-12-10) showed +10 MHz on a
/// step of 15 MHz leaving every reported frequency as it was, so the
/// frequency follows only the part of an offset on the steps. For an offset
/// below zero off the steps the direction is not established on hardware
/// (this app writes none; another program may leave one): it is taken
/// toward minus infinity, -10 MHz as -15 MHz. With every offset on the step
/// this is the reported frequency less the offset.
pub fn decode_curve(mask: &SlotMask, status: &[u8], control: &[u8]) -> NvapiResult<VfCurve> {
    check_buffer(status, STATUS_SIZE)?;
    check_buffer(control, CONTROL_SIZE)?;
    let bad = NvapiError::MalformedData;
    let mut points: Vec<VfPoint> = Vec::new();
    let mut last_voltage_uv = i32::MIN;
    for index in (0..SLOT_COUNT).filter(|&i| slot_present(mask, i)) {
        let slot = STATUS_SLOT_BASE + index as usize * STATUS_SLOT_STRIDE;
        let domain = read_u32_le(status, slot + 4).ok_or(bad.clone())?;
        let effective_khz = read_i32_le(status, slot + 8).ok_or(bad.clone())?;
        let voltage_uv = read_i32_le(status, slot + 12).ok_or(bad.clone())?;
        let plausible = domain == DOMAIN_GRAPHICS_CORE
            && (MIN_VOLTAGE_UV..=MAX_VOLTAGE_UV).contains(&voltage_uv)
            && effective_khz > 0
            && effective_khz <= MAX_FREQUENCY_KHZ;
        if !plausible {
            if points.is_empty() {
                continue;
            }
            break;
        }
        if !points.is_empty() && voltage_uv <= last_voltage_uv {
            break;
        }
        let delta_khz = match control_delta_offset(index) {
            Some(offset) => Some(read_i32_le(control, offset).ok_or(bad.clone())?),
            None => None,
        };
        points.push(VfPoint {
            index,
            voltage_uv: u32::try_from(voltage_uv).ok(),
            stock_frequency_khz: None,
            effective_frequency_khz: u32::try_from(effective_khz).ok(),
            delta_khz,
            editable: index >= 1,
        });
        last_voltage_uv = voltage_uv;
    }
    // The own frequency, from the step the reported frequencies show.
    let step = vf_step_khz(&points);
    for point in &mut points {
        let reported = point.effective_frequency_khz.map(i64::from);
        let followed = offset_in_steps(i64::from(point.delta_khz.unwrap_or(0)), step);
        let own = reported.map(|khz| (khz - followed).clamp(MIN_STOCK_KHZ, i64::from(u32::MAX)));
        point.stock_frequency_khz = own.and_then(|khz| u32::try_from(khz).ok());
    }
    Ok(VfCurve::new(points))
}

/// What the three get calls returned: the mask of the info table, and the
/// status and control buffers as the driver filled them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfTables {
    /// The slot validity mask from the table info.
    pub mask: SlotMask,
    /// The table status buffer.
    pub status: Vec<u8>,
    /// The table control buffer: what the set call takes back.
    pub control: Vec<u8>,
}

impl VfTables {
    /// The graphics-core curve these tables hold ([`decode_curve`]).
    pub fn curve(&self) -> NvapiResult<VfCurve> {
        decode_curve(&self.mask, &self.status, &self.control)
    }
}

impl PhysicalGpu<'_> {
    /// Reads the three tables with their get calls. Get calls only. A
    /// driver without these functions gives
    /// [`NvapiError::FunctionUnavailable`].
    pub fn vf_tables(&self) -> NvapiResult<VfTables> {
        let mut info = prepare_buffer(INFO_SIZE, None);
        self.get_into(ID_GET_TABLE_INFO, "GetClockBoostTableInfo", &mut info)?;
        let mask = decode_mask(&info)?;
        let mut status = prepare_buffer(STATUS_SIZE, Some(&mask));
        self.get_into(ID_GET_TABLE_STATUS, "GetClockBoostTableStatus", &mut status)?;
        let mut control = prepare_buffer(CONTROL_SIZE, Some(&mask));
        self.get_into(ID_GET_TABLE_CONTROL, "GetClockBoostTableControl", &mut control)?;
        Ok(VfTables { mask, status, control })
    }

    /// Reads the graphics-core voltage/frequency curve.
    ///
    /// Uses get calls only. A driver without these functions gives
    /// [`NvapiError::FunctionUnavailable`]; a curve with no usable slot is
    /// returned empty.
    pub fn vf_curve(&self) -> NvapiResult<VfCurve> {
        self.vf_tables()?.curve()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn put(buf: &mut [u8], offset: usize, value: i32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Builds mask, status and control buffers from
    /// `(index, domain, effective kHz, voltage uV, delta kHz)` rows. The
    /// first word of each row's control slot is its domain, as the driver
    /// fills it.
    pub(crate) fn build(rows: &[(u32, i32, i32, i32, i32)]) -> (SlotMask, Vec<u8>, Vec<u8>) {
        let mut mask = [0u8; MASK_LEN];
        for r in rows {
            mask[(r.0 >> 3) as usize] |= 1 << (r.0 & 7);
        }
        let mut status = prepare_buffer(STATUS_SIZE, Some(&mask));
        let mut control = prepare_buffer(CONTROL_SIZE, Some(&mask));
        for &(i, domain, eff, volt, delta) in rows {
            let slot = STATUS_SLOT_BASE + i as usize * STATUS_SLOT_STRIDE;
            put(&mut status, slot + 4, domain);
            put(&mut status, slot + 8, eff);
            put(&mut status, slot + 12, volt);
            put(&mut control, CONTROL_SLOT_BASE + i as usize * CONTROL_SLOT_STRIDE, domain);
            if let Some(offset) = control_delta_offset(i) {
                put(&mut control, offset, delta);
            }
        }
        (mask, status, control)
    }

    #[test]
    fn geometry() {
        assert_eq!(version_word(INFO_SIZE), 0x0001_182C);
        assert_eq!(version_word(STATUS_SIZE), 0x0001_1C28);
        assert_eq!(version_word(CONTROL_SIZE), 0x0001_2420);
        assert_eq!(control_delta_offset(0), None);
        assert_eq!(control_delta_offset(1), Some(0x64 + 0x18));
        assert_eq!(control_delta_offset(5), Some(0x64 + 4 * 36 + 0x18));
        assert_eq!(control_delta_offset(255), None);
        assert!(control_delta_offset(254).unwrap() + 4 <= CONTROL_SIZE);
        assert!(STATUS_SLOT_BASE + 254 * STATUS_SLOT_STRIDE + 16 <= STATUS_SIZE);
    }

    #[test]
    fn mask_decoding() {
        let mut info = prepare_buffer(INFO_SIZE, None);
        info[4] = 0b0000_0101;
        info[4 + 31] = 0x40;
        let mask = decode_mask(&info).unwrap();
        assert!(slot_present(&mask, 0) && slot_present(&mask, 2) && slot_present(&mask, 254));
        assert!(!slot_present(&mask, 1) && !slot_present(&mask, 255) && !slot_present(&mask, 900));
        assert_eq!(decode_mask(&info[..100]), Err(NvapiError::MalformedData));
        info[0] ^= 1;
        assert_eq!(decode_mask(&info), Err(NvapiError::MalformedData));
    }

    #[test]
    fn core_points_with_stock_recovery() {
        let (mask, status, control) = build(&[
            (0, 0, 225_000, 650_000, 999_999),
            (1, 0, 900_000, 700_000, 0),
            (2, 0, 1_650_000, 800_000, 150_000),
            (3, 0, 1_900_000, 900_000, -100_000),
        ]);
        let curve = decode_curve(&mask, &status, &control).unwrap();
        assert_eq!(curve.len(), 4);
        assert_eq!(curve.editable_count(), 3);
        let p0 = curve.point(0).unwrap();
        assert_eq!((p0.delta_khz, p0.editable, p0.stock_frequency_khz), (None, false, Some(225_000)));
        let p2 = curve.point(2).unwrap();
        assert_eq!(p2.voltage_uv, Some(800_000));
        assert_eq!(p2.effective_frequency_khz, Some(1_650_000));
        assert_eq!(p2.delta_khz, Some(150_000));
        assert_eq!(p2.stock_frequency_khz, Some(1_500_000));
        assert_eq!(p2.derived_delta_khz(), Some(150_000));
        assert_eq!(curve.point(3).unwrap().stock_frequency_khz, Some(2_000_000));
    }

    /// Twenty points of the core on a step of 15 MHz: the own frequency of
    /// point `i` is 210 MHz plus `i` steps, the reported frequency that plus
    /// what the driver makes of the offset `delta(i)`, which is `follows`.
    fn on_steps(delta: impl Fn(u32) -> i32, follows: impl Fn(i32) -> i32) -> (SlotMask, Vec<u8>, Vec<u8>) {
        let rows: Vec<(u32, i32, i32, i32, i32)> = (0..20)
            .map(|i| {
                let own = 210_000 + 15_000 * i as i32;
                let delta = if i == 0 { 0 } else { delta(i) };
                (i, 0, own + follows(delta), 650_000 + 10_000 * i as i32, delta)
            })
            .collect();
        build(&rows)
    }

    #[test]
    fn an_offset_off_the_step_takes_nothing_from_the_own_frequency_it_does_not_move() {
        // The laptop's case: +10 MHz at every point, every reported
        // frequency as with 0. The own frequencies are the reported ones.
        let (mask, status, control) = on_steps(|_| 10_000, |_| 0);
        let curve = decode_curve(&mask, &status, &control).unwrap();
        assert_eq!(gt_core::vf_step_khz(&curve.points), 15_000);
        for point in &curve.points {
            assert_eq!(point.stock_frequency_khz, point.effective_frequency_khz, "{point:?}");
            assert_eq!(point.stock_frequency_khz, Some(210_000 + 15_000 * point.index));
        }
        assert_eq!(curve.point(5).unwrap().delta_khz, Some(10_000), "the offset as the driver keeps it");
    }

    #[test]
    fn an_offset_on_the_step_is_taken_away_whole() {
        let (mask, status, control) = on_steps(|_| 45_000, |delta| delta);
        let curve = decode_curve(&mask, &status, &control).unwrap();
        for point in &curve.points {
            assert_eq!(point.stock_frequency_khz, Some(210_000 + 15_000 * point.index), "{point:?}");
        }
        assert_eq!(curve.point(3).unwrap().effective_frequency_khz, Some(210_000 + 45_000 + 45_000));
    }

    #[test]
    fn a_mixed_curve_takes_away_each_offset_brought_down_to_the_step() {
        // On the step, off it above zero, off it below zero, and 0. Below
        // zero off the step is taken toward minus infinity: not established
        // on hardware.
        let delta = |i: u32| match i % 4 {
            0 => 30_000,
            1 => 25_000,
            2 => -10_000,
            _ => 0,
        };
        let follows = |delta: i32| delta.div_euclid(15_000) * 15_000;
        let (mask, status, control) = on_steps(delta, follows);
        let curve = decode_curve(&mask, &status, &control).unwrap();
        for point in &curve.points {
            assert_eq!(point.stock_frequency_khz, Some(210_000 + 15_000 * point.index), "{point:?}");
        }
        let five = curve.point(5).unwrap();
        assert_eq!((five.delta_khz, five.effective_frequency_khz), (Some(25_000), Some(300_000)));
        let six = curve.point(6).unwrap();
        assert_eq!((six.delta_khz, six.effective_frequency_khz), (Some(-10_000), Some(285_000)));
    }

    #[test]
    fn stock_is_floored() {
        let (mask, status, control) = build(&[(1, 0, 300_000, 700_000, 250_000)]);
        let curve = decode_curve(&mask, &status, &control).unwrap();
        assert_eq!(curve.point(1).unwrap().stock_frequency_khz, Some(105_000));
    }

    #[test]
    fn leading_junk_is_skipped_and_trailing_domains_end_the_curve() {
        let (mask, status, control) = build(&[
            (0, 1, 500_000, 700_000, 0),      // other domain before the curve
            (1, 0, 500_000, 100_000, 0),      // voltage too low
            (2, 0, 0, 700_000, 0),            // no frequency
            (4, 0, 800_000, 700_000, 0),
            (5, 0, 900_000, 750_000, 0),
            (6, 1, 950_000, 800_000, 0),      // other domain: stop
            (7, 0, 990_000, 850_000, 0),      // never reached
        ]);
        let curve = decode_curve(&mask, &status, &control).unwrap();
        let idx: Vec<u32> = curve.points.iter().map(|p| p.index).collect();
        assert_eq!(idx, vec![4, 5]);
    }

    #[test]
    fn non_ascending_voltage_and_out_of_range_frequency_end_the_curve() {
        let (mask, status, control) = build(&[
            (1, 0, 800_000, 700_000, 0),
            (2, 0, 900_000, 750_000, 0),
            (3, 0, 950_000, 750_000, 0), // equal voltage: stop
            (4, 0, 990_000, 900_000, 0),
        ]);
        assert_eq!(decode_curve(&mask, &status, &control).unwrap().len(), 2);
        let (mask, status, control) = build(&[
            (1, 0, 800_000, 700_000, 0),
            (2, 0, 10_501_000, 885_000, 0), // memory-like frequency: stop
            (3, 0, 900_000, 900_000, 0),
        ]);
        assert_eq!(decode_curve(&mask, &status, &control).unwrap().len(), 1);
    }

    #[test]
    fn unmasked_slots_are_ignored_and_empty_is_ok() {
        let (_, status, control) = build(&[(1, 0, 800_000, 700_000, 0)]);
        let empty = [0u8; MASK_LEN];
        assert!(decode_curve(&empty, &status, &control).unwrap().is_empty());
    }

    #[test]
    fn wrong_buffers_are_malformed() {
        let (mask, status, control) = build(&[(1, 0, 800_000, 700_000, 0)]);
        let bad = Err(NvapiError::MalformedData);
        assert_eq!(decode_curve(&mask, &status[..STATUS_SIZE - 1], &control), bad);
        assert_eq!(decode_curve(&mask, &status, &control[..64]), bad);
        assert_eq!(decode_curve(&mask, &control, &status), bad);
        let mut wrong = status.clone();
        wrong[2] = 2;
        assert_eq!(decode_curve(&mask, &wrong, &control), bad);
    }

    /// For the lead to run by hand on a machine with an NVIDIA GPU:
    /// `cargo test -p gt-gpu-nvidia this_machines_curve -- --ignored --nocapture`.
    /// It opens the real library and, for each GPU, reads the three tables
    /// with their get calls and prints the decoded curve. With
    /// `GPUTUNER_VF_DUMP` set to a folder that exists, the three buffers are
    /// also written there as they came, for a look at the fields this crate
    /// does not decode yet. Get calls only: nothing is set.
    #[test]
    #[ignore = "reads the real NVIDIA library; run by hand"]
    fn this_machines_curve_is_read_and_printed() {
        let api = match crate::nvapi::Nvapi::load() {
            Ok(api) => api,
            Err(error) => {
                println!("NVAPI did not load: {error}");
                return;
            }
        };
        let gpus = match api.physical_gpus() {
            Ok(gpus) => gpus,
            Err(error) => {
                println!("the GPUs could not be listed: {error}");
                return;
            }
        };
        let dump = std::env::var_os("GPUTUNER_VF_DUMP").map(std::path::PathBuf::from);
        for (n, gpu) in gpus.iter().enumerate() {
            let name = gpu.full_name().unwrap_or_else(|error| format!("(name not read: {error})"));
            println!("GPU {n} ({name})");
            let mut info = prepare_buffer(INFO_SIZE, None);
            if let Err(error) = gpu.get_into(ID_GET_TABLE_INFO, "GetClockBoostTableInfo", &mut info) {
                println!("  table info: {error}");
                continue;
            }
            let Ok(mask) = decode_mask(&info) else {
                println!("  table info: malformed");
                continue;
            };
            let mut status = prepare_buffer(STATUS_SIZE, Some(&mask));
            let status_read = gpu.get_into(ID_GET_TABLE_STATUS, "GetClockBoostTableStatus", &mut status);
            let mut control = prepare_buffer(CONTROL_SIZE, Some(&mask));
            let control_read = gpu.get_into(ID_GET_TABLE_CONTROL, "GetClockBoostTableControl", &mut control);
            println!("  status: {status_read:?}; control: {control_read:?}");
            if let Some(folder) = &dump {
                for (file, bytes) in [("info", &info), ("status", &status), ("control", &control)] {
                    let path = folder.join(format!("gpu{n}-{file}.bin"));
                    println!("  {}: {:?}", path.display(), std::fs::write(&path, bytes));
                }
            }
            match decode_curve(&mask, &status, &control) {
                Ok(curve) => {
                    println!("  {} points, {} that can be changed", curve.len(), curve.editable_count());
                    for point in &curve.points {
                        println!(
                            "  point {:3}: {:?} uV, now {:?} kHz, offset {:?} kHz",
                            point.index, point.voltage_uv, point.effective_frequency_khz, point.delta_khz
                        );
                    }
                }
                Err(error) => println!("  the curve could not be decoded: {error}"),
            }
        }
    }
}

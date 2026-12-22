//! The V/F curve as a control (`vf_curve`): its reading and its write,
//! through the three get calls of the V/F table, its set call
//! ([`crate::nvapi::vf_write`]) and NVML's documented get call of the
//! graphics clock offset, and no others.
//!
//! - *The reading.* The curve itself is read by `read_curve`, as before.
//!   The control's reading takes its range from NVML's graphics clock offset
//!   at performance state 0 (the table reports none): minimum and maximum
//!   the library's range in kHz (times 1000), as the library reports it,
//!   default 0 (the curve the GPU came with). The engine brings that range
//!   inward to the curve's step for what an apply may ask; the reading keeps
//!   the library's own, which is what a write is checked against here. The
//!   curve holds no single present value: `current` carries
//!   the library's present graphics clock offset in kHz, which the engine
//!   shows beside the curve and never as the control's value. It is
//!   writable where the set
//!   call's id resolves. Where the table's get calls are missing, or give no
//!   point that can be changed, there is no reading and the reason is said
//!   under the control's wire name as an answer ([`GpuError::NotSupported`]),
//!   so that the control is `unavailable`. Where the range cannot be read,
//!   the reading has no minimum and no maximum and the reason is said under
//!   the control's name: the engine shows it `read_only`, since this app
//!   does not write a clock without a range.
//! - *The write* ([`write_vf_curve`]) takes offsets only: a shape is made
//!   into offsets by the engine ([`offsets_to_write`]). It checks the points
//!   against the curve read now and every offset against the library's
//!   range read now, and judges no step (a put-back restores what was read,
//!   off the steps or not), reads the
//!   control table again immediately before the set call, changes the offset
//!   fields of the points named and nothing else, and hands that buffer
//!   back. After the set call the table is read once more: a slot that was
//!   not named and whose offset changed makes the write fail, so that the
//!   engine puts the curve back. Nothing else is read back here: the engine's
//!   apply reads every point's offset.
//! - *The memory clock offset takes the curve's offsets away.* NVML's set
//!   call for it leaves every point at 0 (seen on the development laptop on
//!   2026-12-22), so that write goes through [`keeping_the_curve`], which
//!   puts back what the curve held.
//!
//! The table calls go through [`TableCalls`], which the NVAPI GPU
//! implements and the tests fake: no test calls the real set function.

use std::time::Duration;

use gt_core::backend::{ItemError, Partial};
use gt_core::control::{ControlId, ControlReading};
use gt_core::curve::VfCurve;
use gt_core::error::GpuError;
use gt_core::vf::{changeable, offset_text, VfOffsets, VfSetting};

use super::controls::write_error;
use crate::nvapi::{NvapiError, NvapiResult, PhysicalGpu};
use crate::nvml::clock_offsets::{ClockOffsets, NVML_CLOCK_GRAPHICS, NVML_PSTATE_0};
use crate::nvml::{Device, NvmlError};
use crate::nvapi::vf_write::control_to_send;
use crate::vf_curve::{control_delta_offset, slot_present, VfTables, SLOT_COUNT};

/// Why there is no V/F curve where the driver does not offer the table's
/// get calls.
pub(super) const NO_TABLE_CALLS: &str =
    "this graphics driver does not offer the calls that read the V/F curve";
/// Why there is no V/F curve where the table holds no point that can be
/// changed.
pub(super) const NO_POINTS: &str =
    "the graphics driver reports no point of the V/F curve that can be changed";
/// Why the V/F curve is not written where the driver does not offer the
/// set call.
pub(super) const NO_SET_CALL: &str =
    "this graphics driver does not offer the call that sets the V/F curve";

/// kHz in a MHz: the library reports the graphics clock offset in MHz, and
/// the curve's offsets are kept in kHz. A unit, not the curve's step.
const KHZ_PER_MHZ: i64 = 1_000;

/// The offsets a write of `setting` sends: its points. A shape is made
/// into points by the engine at the apply, from the curve it reads then, so
/// a shape that reaches the backend unmade is refused and nothing is
/// written. Pure.
pub(super) fn offsets_to_write(setting: &VfSetting) -> Result<VfOffsets, GpuError> {
    setting.offsets().ok_or_else(|| {
        refused(format!(
            "{} is written as the offset of every point; a shape is made into offsets before it \
             is written, so nothing was written",
            ControlId::VfCurve.label()
        ))
    })
}

/// The three get calls of the V/F table and its set call. The NVAPI GPU
/// implements them; tests fake them.
pub(super) trait TableCalls {
    /// The three get calls.
    fn read_tables(&self) -> NvapiResult<VfTables>;
    /// Whether the driver offers the set call. Looks it up; calls nothing.
    fn can_set_table(&self) -> bool;
    /// The set call, with a buffer built from the control buffer read just
    /// before. **Writes to the driver** in the NVAPI GPU's implementation.
    fn set_table(&self, send: &mut [u8]) -> NvapiResult<()>;
}

impl TableCalls for PhysicalGpu<'_> {
    fn read_tables(&self) -> NvapiResult<VfTables> {
        self.vf_tables()
    }

    fn can_set_table(&self) -> bool {
        self.can_set_vf_table()
    }

    /// **Writes to the driver**: the V/F curve's offsets.
    fn set_table(&self, send: &mut [u8]) -> NvapiResult<()> {
        self.set_vf_table(send)
    }
}

/// What a failed read of the curve is reported as: missing get calls as
/// [`GpuError::NotSupported`] in a sentence, everything else as for any
/// other NVAPI call. Pure.
pub(super) fn curve_error(error: NvapiError) -> GpuError {
    match error {
        NvapiError::FunctionUnavailable(_) | NvapiError::NotSupported => {
            GpuError::not_supported(NO_TABLE_CALLS)
        }
        other => GpuError::from(other),
    }
}

/// What a failed read of the graphics clock offset's range is reported as.
/// Pure.
pub(super) fn range_error(error: NvmlError) -> GpuError {
    let why = match error {
        NvmlError::FunctionUnavailable(_) => {
            "this graphics driver does not offer the call that reads the graphics clock offset"
                .to_owned()
        }
        NvmlError::NotSupported => {
            "the graphics driver reports that this GPU has no graphics clock offset".to_owned()
        }
        other => format!("the graphics clock offset could not be read ({})", GpuError::from(other)),
    };
    GpuError::other(format!(
        "{why}, so the V/F curve has no range, and this app does not write a clock without a range"
    ))
}

/// NVML's graphics clock offset at performance state 0: its range bounds
/// the curve's offsets, and its present offset is shown beside them. A get
/// call.
pub(super) fn graphics_offsets(dev: &Device<'_>) -> Result<ClockOffsets, GpuError> {
    dev.clock_offsets(NVML_CLOCK_GRAPHICS, NVML_PSTATE_0).map_err(range_error)
}

/// The reading of the V/F curve from what the table read came to (`curve`),
/// what the range read came to (`range`) and whether the set call resolves.
/// Pure.
pub(super) fn vf_reading(
    curve: Result<VfCurve, GpuError>,
    range: Result<ClockOffsets, GpuError>,
    can_set: bool,
) -> Partial<Vec<ControlReading>> {
    let id = ControlId::VfCurve;
    let failed = |error: GpuError| Partial::with_errors(Vec::new(), vec![ItemError::new(id.as_str(), error)]);
    let curve = match curve {
        Ok(curve) => curve,
        Err(error) => return failed(error),
    };
    if curve.editable_count() == 0 {
        return failed(GpuError::not_supported(NO_POINTS));
    }
    let khz = |mhz: i32| i64::from(mhz) * KHZ_PER_MHZ;
    let (min, max, library, errors) = match range {
        Ok(range) => (
            Some(khz(range.min_mhz)),
            Some(khz(range.max_mhz)),
            Some(khz(range.current_mhz)),
            Vec::new(),
        ),
        Err(error) => (None, None, None, vec![ItemError::new(id.as_str(), error)]),
    };
    // The curve holds no single value: `current` carries the graphics clock
    // offset the library reports, which clients are shown beside the curve.
    let reading = ControlReading { id, min, default: Some(0), max, current: library, writable: can_set };
    Partial::with_errors(vec![reading], errors)
}

/// The V/F curve as a backend reads it: the tables through `calls`, the
/// range through `range`. Get calls only, and a look at whether the set
/// call resolves.
pub(super) fn read_vf_control(
    calls: &impl TableCalls,
    range: Result<ClockOffsets, GpuError>,
) -> Partial<Vec<ControlReading>> {
    let curve = calls.read_tables().and_then(|tables| tables.curve()).map_err(curve_error);
    vf_reading(curve, range, calls.can_set_table())
}

/// Why a write is refused, as [`GpuError::InvalidArgument`].
fn refused(what: String) -> GpuError {
    GpuError::InvalidArgument { what }
}

/// Checks `offsets` against `curve`, the curve read now, and `range`, the
/// graphics clock offset's range read now: the points are exactly its
/// changeable points, once each and in order, and every offset lies within
/// the range as the library reports it (not brought inward to the curve's
/// step). Nothing here judges the step: that is the apply's rule for what
/// it asks, and a put-back restores what was read, even an offset another
/// program left off the steps, or one between the range brought inward and
/// the library's own. Pure.
fn check_offsets(offsets: &VfOffsets, curve: &VfCurve, range: &ClockOffsets) -> Result<(), GpuError> {
    let label = ControlId::VfCurve.label();
    let points: Vec<u32> = changeable(curve).map(|point| point.index).collect();
    let named: Vec<u32> = offsets.points().iter().map(|point| point.index).collect();
    if points.is_empty() {
        return Err(GpuError::not_supported(NO_POINTS));
    }
    if named != points {
        return Err(refused(format!(
            "the points named for {label} are not the {} points of the curve that can be changed \
             now, so nothing was written",
            points.len()
        )));
    }
    let (min, max) = (i64::from(range.min_mhz) * KHZ_PER_MHZ, i64::from(range.max_mhz) * KHZ_PER_MHZ);
    for point in offsets.points() {
        let offset = i64::from(point.offset_khz);
        if offset < min || offset > max {
            return Err(refused(format!(
                "the offset of point {} of {label}, {}, is outside the {} to {} the graphics driver \
                 reports now, so nothing was written",
                point.index,
                offset_text(offset),
                offset_text(min),
                offset_text(max)
            )));
        }
    }
    Ok(())
}

/// Checks a write of `offsets` against what the driver offers now: the set
/// call resolves, the range was read (`range`), and the points and offsets
/// fit the curve and the range read now ([`check_offsets`]). The tables
/// read for the check are dropped: the write reads again right before its
/// set call. Nothing is set.
pub(super) fn plan_vf_write(
    calls: &impl TableCalls,
    offsets: &VfOffsets,
    range: &Result<ClockOffsets, GpuError>,
) -> Result<(), GpuError> {
    if !calls.can_set_table() {
        return Err(GpuError::not_supported(NO_SET_CALL));
    }
    let range = range.as_ref().map_err(Clone::clone)?;
    let curve = calls.read_tables().and_then(|tables| tables.curve()).map_err(curve_error)?;
    check_offsets(offsets, &curve, range)
}

/// The offset field of every present slot that has one, as read in
/// `tables`.
fn offset_fields(tables: &VfTables) -> Vec<(u32, Option<i32>)> {
    (1..SLOT_COUNT)
        .filter(|&index| slot_present(&tables.mask, index))
        .map(|index| {
            let at = control_delta_offset(index);
            let read = at.and_then(|at| tables.control.get(at..at + 4));
            (index, read.map(|bytes| i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])))
        })
        .collect()
}

/// The first slot that `offsets` do not name and whose offset reads
/// otherwise in `after` than in `before`: its index and both offsets.
/// Pure.
fn stray_change(
    offsets: &VfOffsets,
    before: &VfTables,
    after: &VfTables,
) -> Option<(u32, Option<i32>, Option<i32>)> {
    let named = |index: u32| offsets.points().iter().any(|point| point.index == index);
    let then = offset_fields(before);
    let now = offset_fields(after);
    then.into_iter().filter(|(index, _)| !named(*index)).find_map(|(index, was)| {
        let is = now.iter().find(|(other, _)| *other == index).and_then(|(_, is)| *is);
        (is != was).then_some((index, was, is))
    })
}

/// Writes `offsets` to the V/F curve through `calls`. **Writes to the
/// driver** with the NVAPI GPU. Reads the tables immediately before,
/// checks the points and offsets against that read and `range`
/// ([`check_offsets`]), and hands the control buffer just read back to the
/// set call with only the offsets of the points named changed
/// ([`control_to_send`]). Reads the tables once more after: a slot not
/// named whose offset changed fails the write, with a sentence that names
/// it. Nothing else is read back: that is the engine's.
pub(super) fn write_vf_curve(
    calls: &impl TableCalls,
    offsets: &VfOffsets,
    range: &Result<ClockOffsets, GpuError>,
) -> Result<(), GpuError> {
    if !calls.can_set_table() {
        return Err(GpuError::not_supported(NO_SET_CALL));
    }
    let range = range.as_ref().map_err(Clone::clone)?;
    let label = ControlId::VfCurve.label();
    let tables = calls.read_tables().map_err(curve_error)?;
    let curve = tables.curve().map_err(curve_error)?;
    check_offsets(offsets, &curve, range)?;
    let pairs: Vec<(u32, i32)> =
        offsets.points().iter().map(|point| (point.index, point.offset_khz)).collect();
    let mut send = control_to_send(&tables.control, &tables.mask, &pairs)
        .map_err(|error| write_error(ControlId::VfCurve, error))?;
    calls.set_table(&mut send).map_err(|error| write_error(ControlId::VfCurve, error))?;
    // A table that cannot be read now is the engine's read-back's to find.
    let Ok(after) = calls.read_tables() else { return Ok(()) };
    if let Some((index, was, is)) = stray_change(offsets, &tables, &after) {
        let shown = |offset: Option<i32>| {
            offset.map_or_else(|| "nothing".to_owned(), |offset| offset_text(i64::from(offset)))
        };
        return Err(GpuError::other(format!(
            "after {label} was set, slot {index} of the driver's V/F table, which was not asked to \
             change, reads {} where it read {}",
            shown(is),
            shown(was)
        )));
    }
    Ok(())
}

/// How long the driver is given to take the curve's offsets away after the
/// memory clock offset was set. When it does was not seen closer than
/// within a second.
const TAKEN_WAIT: Duration = Duration::from_millis(1_000);
/// How often the curve is looked at in that time.
const TAKEN_POLL: Duration = Duration::from_millis(20);

/// The offsets the curve holds now, when they can be read. Get calls only.
fn held_now(calls: &impl TableCalls) -> Option<VfOffsets> {
    let curve = calls.read_tables().and_then(|tables| tables.curve()).ok()?;
    VfOffsets::in_force(&curve)
}

/// Makes `write`, which sets the memory clock offset, and leaves the V/F
/// curve as it was. **Writes to the driver** twice where the curve holds an
/// offset: the driver takes every offset of the curve away with that write,
/// and they are written again ([`write_vf_curve`], within the range `range`
/// answers) as soon as they are gone, or not at all when they are still
/// there after [`TAKEN_WAIT`]. A curve that holds none, or cannot be read,
/// is left alone and costs no wait. `pause` is passed in so that this is
/// tested without waiting.
pub(super) fn keeping_the_curve(
    calls: Option<&impl TableCalls>,
    range: impl Fn() -> Result<ClockOffsets, GpuError>,
    mut pause: impl FnMut(Duration),
    write: impl FnOnce() -> Result<(), GpuError>,
) -> Result<(), GpuError> {
    let held = calls.and_then(|calls| Some((calls, held_now(calls)?)));
    write()?;
    let Some((calls, held)) = held.filter(|(_, held)| !held.is_own()) else { return Ok(()) };
    let mut waited = Duration::ZERO;
    while held_now(calls).is_none_or(|now| now == held) {
        if waited >= TAKEN_WAIT {
            return Ok(());
        }
        pause(TAKEN_POLL);
        waited += TAKEN_POLL;
    }
    write_vf_curve(calls, &held, &range()).map_err(|error| {
        GpuError::other(format!(
            "with {} the driver took the offsets of {} away, and they could not be written again: \
             {error}",
            ControlId::MemClockOffset.label(),
            ControlId::VfCurve.label()
        ))
    })
}

#[cfg(test)]
#[path = "vf_tests.rs"]
mod tests;

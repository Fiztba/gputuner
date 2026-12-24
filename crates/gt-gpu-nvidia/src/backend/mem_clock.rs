//! The memory clock offset: its reading and its write, through the two NVML
//! calls the reference documents for it and no others. The memory clock at
//! performance state 0 is the one read and set.
//!
//! - *The scale.* The library counts the offset in the memory's transfer rate,
//!   which is twice its clock. Everything outside this file counts it in the
//!   clock the driver reports, as other tuning programs do: one MHz of the
//!   library's is [`KHZ_PER_LIBRARY_MHZ`] here.
//! - *The read* is the get call ([`crate::nvml::clock_offsets`]). The
//!   control's minimum and maximum are the library's range in kHz of the
//!   clock, its default is 0 (the factory value), its present value is the
//!   present offset in the same, and it is writable where the library exports
//!   the set call. Where the library does not export the get call, answers "not
//!   supported", or does not accept this app's version of the call, there is
//!   no reading, and the reason is said under the control's wire name as an
//!   answer ([`GpuError::NotSupported`]), so that the control is
//!   `unavailable` with it. A range whose two ends are equal is the engine's
//!   to show as `read_only`.
//! - *The write* ([`write_mem_clock_offset`]) reads with the get call,
//!   checks the value against the range just read, and sets it with the set
//!   call ([`crate::nvml::write`]), handing back the structure exactly as the
//!   get call filled it with only the present offset changed. Nothing is read
//!   back here: the engine's apply does that, as for every other control.
//!
//! Both go through [`OffsetCalls`], which the NVML device implements and the
//! tests fake: no test calls the real set function.

use gt_core::backend::{ItemError, Partial};
use gt_core::control::{ControlId, ControlReading};
use gt_core::error::GpuError;

use crate::nvml::clock_offsets::{ClockOffsets, NVML_CLOCK_MEM, NVML_PSTATE_0};
use crate::nvml::{Device, NvmlError, NvmlResult};

/// What one MHz of the library's offset is of the memory's clock, in kHz: the
/// library counts transfers, two in a clock.
const KHZ_PER_LIBRARY_MHZ: i32 = 500;

/// Why there is no memory clock offset where the library does not export
/// the get call.
pub(super) const NO_GET_CALL: &str =
    "this graphics driver does not offer the call that reads the memory clock offset";
/// Why there is no memory clock offset where the library answers "not
/// supported".
pub(super) const NOT_SUPPORTED: &str =
    "the graphics driver reports that this GPU does not support a memory clock offset";
/// Why there is no memory clock offset where the library does not accept
/// this app's version of the get call.
pub(super) const GET_VERSION_REFUSED: &str =
    "the graphics driver does not accept this app's version of the call that reads the memory \
     clock offset";
/// Why the memory clock offset is not written where the library does not
/// export the set call.
pub(super) const NO_SET_CALL: &str =
    "this graphics driver does not offer the call that sets the memory clock offset";
/// What a set call refused with code 25 is reported as.
pub(super) const SET_VERSION_REFUSED: &str =
    "the graphics driver does not accept this app's version of the call that sets the memory \
     clock offset";

/// The two calls of the memory clock offset, for the memory clock at
/// performance state 0. The NVML device implements them; tests fake them.
pub(super) trait OffsetCalls {
    /// The get call: the range and the present offset.
    fn read_offsets(&self) -> NvmlResult<ClockOffsets>;
    /// Whether the library exports the set call. Looks it up; calls nothing.
    fn can_set_offsets(&self) -> bool;
    /// The set call, with what the get call answered just before.
    /// **Writes to the driver** in the NVML device's implementation.
    fn set_offset(&self, read: &ClockOffsets, offset_mhz: i32) -> NvmlResult<()>;
}

impl OffsetCalls for Device<'_> {
    fn read_offsets(&self) -> NvmlResult<ClockOffsets> {
        self.clock_offsets(NVML_CLOCK_MEM, NVML_PSTATE_0)
    }

    fn can_set_offsets(&self) -> bool {
        self.can_set_clock_offsets()
    }

    /// **Writes to the driver**: the memory clock offset.
    fn set_offset(&self, read: &ClockOffsets, offset_mhz: i32) -> NvmlResult<()> {
        self.set_clock_offsets(read, offset_mhz)
    }
}

/// What a failed get call is reported as: the answers that will be the same
/// every time as [`GpuError::NotSupported`] in a sentence, everything else
/// as for any other NVML call. Pure.
pub(super) fn read_error(error: NvmlError) -> GpuError {
    match error {
        NvmlError::FunctionUnavailable(_) => GpuError::not_supported(NO_GET_CALL),
        NvmlError::NotSupported => GpuError::not_supported(NOT_SUPPORTED),
        NvmlError::VersionNotAccepted => GpuError::not_supported(GET_VERSION_REFUSED),
        other => GpuError::from(other),
    }
}

/// What a failed set call is reported as. Pure.
pub(super) fn set_error(error: NvmlError) -> GpuError {
    let label = ControlId::MemClockOffset.label();
    match error {
        NvmlError::NoPermission => GpuError::AccessDenied {
            what: format!(
                "the graphics driver answered \"no permission\" to setting {label}, as it does to \
                 a process without administrator rights"
            ),
        },
        NvmlError::FunctionUnavailable(_) => GpuError::not_supported(NO_SET_CALL),
        NvmlError::NotSupported => GpuError::not_supported(format!(
            "the graphics driver answered that setting {label} is not supported on this GPU"
        )),
        NvmlError::VersionNotAccepted => GpuError::not_supported(SET_VERSION_REFUSED),
        NvmlError::InvalidArgument => GpuError::InvalidArgument {
            what: format!("the graphics driver refused the value given for {label}"),
        },
        other => GpuError::from(other),
    }
}

/// The reading of the memory clock offset from what the get call came to
/// (`read`, already reported by [`read_error`] when it failed) and whether
/// the set call is exported. A failed read gives no reading and its error
/// under the control's wire name. Pure.
pub(super) fn mem_clock_reading(
    read: Result<ClockOffsets, GpuError>,
    can_set: bool,
) -> Partial<Vec<ControlReading>> {
    let id = ControlId::MemClockOffset;
    match read {
        Ok(offsets) => {
            Partial::complete(vec![ControlReading {
                id,
                min: Some(clock_khz(offsets.min_mhz)),
                default: Some(0),
                max: Some(clock_khz(offsets.max_mhz)),
                current: Some(clock_khz(offsets.current_mhz)),
                writable: can_set,
            }])
        }
        Err(error) => Partial::with_errors(Vec::new(), vec![ItemError::new(id.as_str(), error)]),
    }
}

/// The memory clock offset as a backend reads it, through `calls`. Get
/// calls only, and a look at whether the set call is exported.
pub(super) fn read_mem_clock(calls: &impl OffsetCalls) -> Partial<Vec<ControlReading>> {
    mem_clock_reading(calls.read_offsets().map_err(read_error), calls.can_set_offsets())
}

/// The library's offset `mhz` in kHz of the memory's clock. Pure.
fn clock_khz(mhz: i32) -> i64 {
    i64::from(mhz) * i64::from(KHZ_PER_LIBRARY_MHZ)
}

/// `value_khz` of the memory's clock in the library's whole MHz, or the
/// refusal of a value that is none. An odd one is half a MHz of the clock: no
/// request asks for it, but one that was there before is put back. Pure.
fn library_mhz(value_khz: i32) -> Result<i32, GpuError> {
    if value_khz % KHZ_PER_LIBRARY_MHZ != 0 {
        let shown = ControlId::MemClockOffset.unit().format(i64::from(value_khz));
        return Err(GpuError::InvalidArgument {
            what: format!(
                "{shown} is not a whole number of half MHz, and the memory clock offset is set \
                 in those"
            ),
        });
    }
    Ok(value_khz / KHZ_PER_LIBRARY_MHZ)
}

/// Checks a write of `value_khz` against what the library offers now, with
/// the get call: the set call is exported, the value is one the library
/// takes, and it lies within the range just read. Returns the library's MHz and the
/// structure that was read. Nothing is set.
pub(super) fn plan_mem_clock_write(
    calls: &impl OffsetCalls,
    value_khz: i32,
) -> Result<(i32, ClockOffsets), GpuError> {
    let offset_mhz = library_mhz(value_khz)?;
    if !calls.can_set_offsets() {
        return Err(GpuError::not_supported(NO_SET_CALL));
    }
    let read = calls.read_offsets().map_err(read_error)?;
    if offset_mhz < read.min_mhz || offset_mhz > read.max_mhz {
        let show = |mhz: i32| ControlId::MemClockOffset.unit().format(clock_khz(mhz));
        return Err(GpuError::InvalidArgument {
            what: format!(
                "{} is outside the {} to {} the graphics driver reports for the memory clock \
                 offset now, so it was not written",
                show(offset_mhz),
                show(read.min_mhz),
                show(read.max_mhz)
            ),
        });
    }
    Ok((offset_mhz, read))
}

/// Writes the memory clock offset `value_khz` through `calls`. **Writes to
/// the driver** with the NVML device. Reads with the get call immediately
/// before, checks the value against that range ([`plan_mem_clock_write`]),
/// and hands the structure just read back to the set call with only the
/// present offset changed. Nothing is read back: that is the engine's.
pub(super) fn write_mem_clock_offset(
    calls: &impl OffsetCalls,
    value_khz: i32,
) -> Result<(), GpuError> {
    let (offset_mhz, read) = plan_mem_clock_write(calls, value_khz)?;
    calls.set_offset(&read, offset_mhz).map_err(set_error)
}

#[cfg(test)]
#[path = "mem_clock_tests.rs"]
mod tests;

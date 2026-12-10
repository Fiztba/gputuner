//! The NVAPI call that sets the offsets of the V/F curve.
//!
//! **This file writes to the driver.** It holds one of the four NVAPI
//! function ids of this crate that change driver state: the call that hands
//! the V/F table's control buffer back to the driver, which commits the
//! offset of every point of the curve. The other three set the GPU
//! temperature limit (see [`crate::nvapi::tuning`]), a power policy's limit
//! (see [`crate::nvapi::power::write`]) and the platform power controller's
//! packet (see [`crate::nvapi::platform`]); the crate's NVML writes, the
//! memory clock offset and the fans, are in [`crate::nvml::write`]. The set
//! call takes the buffer of the table control get call (see
//! [`crate::vf_curve`]): the same length and the same version word.
//!
//! What the set call does with the fields of that buffer other than the
//! offsets is not known. So the write is a read-modify-write (hard rule 4
//! of `docs/ARCHITECTURE.md`): the control table is read with its get call
//! immediately before, the offset fields of the graphics core's points
//! named are changed and nothing else, and that same buffer goes back.
//! Every other byte goes back exactly as it was read; a slot of another
//! domain is never changed, and a buffer that would change one is never
//! sent (see [`control_to_send`]).
//!
//! Nothing here judges whether an offset is allowed. The backend's V/F
//! write checks the points against the curve read now and every offset
//! against the range the vendor library reports now, and the engine's apply
//! validates first, writes its journal, and reads the curve back
//! afterwards. [`PhysicalGpu::set_vf_table`] is called by the backend's V/F
//! write, for `write_controls` and so for the engine's apply, and by
//! nothing else: it cannot be reached from outside this crate, and no test
//! or example calls it.

use std::ffi::c_void;

use gt_core::decode::read_u32_le;

use super::{map_status, NvapiError, NvapiResult, PhysicalGpu, RawGpu};
use crate::vf_curve::{
    check_buffer, control_delta_offset, slot_present, SlotMask, CONTROL_SIZE, CONTROL_SLOT_BASE,
    CONTROL_SLOT_STRIDE, DOMAIN_GRAPHICS_CORE,
};

/// The function id that writes: the only one in this file, and one of the
/// four NVAPI ones in this crate.
const ID_SET_TABLE_CONTROL: u32 = 0x0733_E009;
/// The name used for it in errors.
const SET_TABLE_CONTROL_NAME: &str = "SetClockBoostTableControl";

/// Why a V/F table buffer is not sent. Nothing is sent then. The texts are
/// plain sentences for whoever asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VfTableRefusal {
    /// The point has no offset field: the fixed first point, or an index
    /// past the table.
    #[error("point {0} of the V/F curve has no offset that can be set")]
    NoOffset(u32),
    /// The slot is not marked present in the table.
    #[error("point {0} of the V/F curve is not in the driver's table")]
    NotPresent(u32),
    /// The slot belongs to another part of the GPU than the graphics core.
    #[error(
        "slot {index} of the driver's V/F table belongs to another part of the GPU (domain \
         {domain}), and is never changed"
    )]
    OtherDomain {
        /// The slot.
        index: u32,
        /// The domain its control slot names.
        domain: u32,
    },
    /// The same point is named twice.
    #[error("point {0} of the V/F curve is named twice")]
    Twice(u32),
}

/// Builds the buffer to send to the set call from the control buffer the
/// get call returned just before. Pure.
///
/// `mask` is the slot mask of the info table read with it, and `offsets`
/// the points to set, each with its offset in kHz. Only the four bytes of
/// each named point's offset differ from `read`; offsets that are already
/// there give the buffer back unchanged.
///
/// It refuses, and nothing may then be sent: a buffer of another length or
/// version word than the control buffer this build knows
/// ([`NvapiError::MalformedData`]); a point without an offset field (the
/// first, or past the table); a point the mask does not mark present; a
/// point whose control slot names a domain other than the graphics core's;
/// a point named twice.
pub fn control_to_send(read: &[u8], mask: &SlotMask, offsets: &[(u32, i32)]) -> NvapiResult<Vec<u8>> {
    check_buffer(read, CONTROL_SIZE)?;
    let mut fields = Vec::with_capacity(offsets.len());
    for (n, &(index, offset_khz)) in offsets.iter().enumerate() {
        if offsets[..n].iter().any(|&(earlier, _)| earlier == index) {
            return Err(VfTableRefusal::Twice(index).into());
        }
        let at = control_delta_offset(index).ok_or(VfTableRefusal::NoOffset(index))?;
        if !slot_present(mask, index) {
            return Err(VfTableRefusal::NotPresent(index).into());
        }
        let slot = CONTROL_SLOT_BASE + index as usize * CONTROL_SLOT_STRIDE;
        let domain = read_u32_le(read, slot).ok_or(NvapiError::MalformedData)?;
        if domain != DOMAIN_GRAPHICS_CORE {
            return Err(VfTableRefusal::OtherDomain { index, domain }.into());
        }
        fields.push((at, offset_khz));
    }
    let mut send = read.to_vec();
    for (at, offset_khz) in fields {
        let field = send.get_mut(at..at + 4).ok_or(NvapiError::MalformedData)?;
        field.copy_from_slice(&offset_khz.to_le_bytes());
    }
    Ok(send)
}

type FnGpuBuf = unsafe extern "C" fn(RawGpu, *mut u8) -> i32;

impl PhysicalGpu<'_> {
    /// Whether this driver offers the call that sets the V/F table. Only
    /// looks the function up; nothing is called or changed.
    pub fn can_set_vf_table(&self) -> bool {
        self.api.resolve(ID_SET_TABLE_CONTROL, SET_TABLE_CONTROL_NAME).is_ok()
    }

    /// Hands `send` to the set call of the V/F table. **Writes to the
    /// driver.**
    ///
    /// `send` must be what [`control_to_send`] built from the control
    /// buffer read immediately before; a buffer of another length or version
    /// word is refused before anything is called. No point and no offset is
    /// judged here, and the curve is not read back: both are the caller's
    /// job.
    ///
    /// Only the backend's V/F write calls this, for `write_controls` and so
    /// for the engine's apply. It is visible inside this crate alone, so no
    /// example and no other crate can call it; and no test does.
    pub(crate) fn set_vf_table(&self, send: &mut [u8]) -> NvapiResult<()> {
        check_buffer(send, CONTROL_SIZE)?;
        let p = self.api.resolve(ID_SET_TABLE_CONTROL, SET_TABLE_CONTROL_NAME)?;
        // SAFETY: non-null; the id maps to `int (hGpu, pBuffer)`, the shape
        // of the get call for this buffer.
        let f: FnGpuBuf = unsafe { std::mem::transmute::<*mut c_void, FnGpuBuf>(p) };
        // SAFETY: the handle came from enumeration on this library. `send`
        // is a live, writable buffer of `CONTROL_SIZE` bytes, the size
        // encoded in the version word at its offset 0 (`check_buffer`
        // checked both), so the driver reads and writes inside it.
        map_status(unsafe { f(self.raw, send.as_mut_ptr()) })
    }
}

#[cfg(test)]
#[path = "vf_curve_write_tests.rs"]
pub(crate) mod tests;

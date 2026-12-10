//! The NVAPI call that sets a power policy's limit.
//!
//! This file holds one of the four NVAPI function ids of this crate that
//! change driver state: the call that sets power policy limits. The other
//! three set the GPU temperature limit (see [`crate::nvapi::tuning`]), the
//! offsets of the V/F curve (see [`crate::nvapi::vf_write`]) and the
//! platform power controller's packet (see [`crate::nvapi::platform`]); the
//! crate's NVML writes, the memory clock offset and the fans, are in
//! [`crate::nvml::write`]. It takes the
//! buffer of the policy limits get call (see [`crate::nvapi::power`]): the
//! same length and the same version word.
//!
//! The write is a read-modify-write of one policy (hard rule 4 of
//! `docs/ARCHITECTURE.md`, and "Policy writes" under "Controls"): the limits
//! buffer is read with only that policy's mask bit set immediately before,
//! the policy type in its record must be the one policy info reported, the
//! four bytes of its limit are replaced, and that same buffer goes back with
//! the same single bit. Every other byte goes back exactly as it was read,
//! so fields this app does not know keep whatever the driver put in them. A
//! buffer that names more than one policy is never sent, and neither is a
//! limit of 0 or of [`NO_LIMIT`] (see [`policy_limits_to_send`]).
//!
//! Seen on the development laptop (RTX 4090 Laptop GPU, driver 621.14) on
//! 2026-11-18, from an elevated process: status 0 in about 5 ms for a limit
//! within the policy's range, read back exactly; -1 for a limit of
//! [`NO_LIMIT`]; and -137 ("invalid user privilege") from a process that is
//! not elevated, which comes back as [`NvapiError::NoPermission`].
//!
//! Nothing here judges whether a value is allowed beyond those refusals. The
//! backend's `write_controls` checks the value against the minimum and
//! maximum the policy reports at that moment, and the engine's apply
//! validates first, writes its journal, and reads the limit back afterwards.
//! [`PhysicalGpu::set_power_policy_limit`] is called by the backend's
//! `write_controls`, for the engine's apply, and by nothing else: it cannot
//! be reached from outside this crate, and no test or example calls it.

use std::ffi::c_void;

use gt_core::decode::read_u32_le;

use super::{
    PolicyMask, LIMITS_MASK_OFFSET, LIMITS_RECORDS_OFFSET, LIMITS_RECORD_STRIDE, LIMITS_TYPE,
    LIMITS_VALUE, NO_LIMIT, POLICY_LIMITS_LEN, POLICY_LIMITS_VERSION, POLICY_PLACES,
};
use crate::nvapi::{map_status, NvapiError, NvapiResult, PhysicalGpu, RawGpu};

/// The function id that writes: the only one in this file, and one of the
/// four NVAPI ones in this crate.
const ID_SET_POLICY_LIMITS: u32 = 0xAFFC_2279;
/// The name used for it in errors.
const SET_POLICY_LIMITS_NAME: &str = "power policy limits set";

/// Why a policy limit is not sent. Nothing is sent then. The texts are plain
/// sentences for whoever asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PolicyLimitRefusal {
    /// The new limit is zero.
    #[error("a power policy limit of 0 is never set")]
    Zero,
    /// The new limit is the value that means "no limit of its own", which
    /// the driver does not take back.
    #[error(
        "a power policy cannot be set back to \"no limit of its own\"; the driver does not take \
         that value"
    )]
    NoLimit,
    /// The index is not a place in the driver's policy table.
    #[error("{0} is not a place in the driver's power policy table")]
    NoSuchPlace(u32),
    /// The buffer that was read does not name exactly the one policy.
    #[error("the power policy limits read for policy {0} did not name that policy alone")]
    NotOnePolicy(u32),
    /// The record of the policy is of another type than policy info gave.
    #[error(
        "the limit record of policy {index} is of type {found:#04x}, and policy info reported \
         type {expected:#04x}"
    )]
    OtherType {
        /// The policy's place in the table.
        index: u32,
        /// The type policy info reported.
        expected: u32,
        /// The type the limits buffer holds.
        found: u32,
    },
}

/// What is wrong with a limit and an index by themselves, whatever the
/// buffer holds. Pure.
fn refusal(index: u32, limit: u32) -> Option<PolicyLimitRefusal> {
    match limit {
        0 => Some(PolicyLimitRefusal::Zero),
        NO_LIMIT => Some(PolicyLimitRefusal::NoLimit),
        _ if index >= POLICY_PLACES => Some(PolicyLimitRefusal::NoSuchPlace(index)),
        _ => None,
    }
}

/// Builds the buffer to send to the set call from the limits buffer the get
/// call returned for one policy. Pure.
///
/// `index` is the policy's place in the table, `policy_type` the type policy
/// info reported for it, and `limit` the new limit, raw, in the policy's own
/// unit. Only the four bytes of that policy's limit differ from `read`; a
/// limit that is already there gives the buffer back unchanged.
///
/// It refuses, and nothing may then be sent:
///
/// - a limit of 0 or of [`NO_LIMIT`], and an index of 255 or above, before
///   the buffer is looked at;
/// - a buffer of another length or version word than the limits buffer
///   this build knows ([`NvapiError::MalformedData`]);
/// - a buffer whose mask is not exactly this one policy's bit;
/// - a record whose policy type is not `policy_type`.
pub fn policy_limits_to_send(
    read: &[u8],
    index: u32,
    policy_type: u32,
    limit: u32,
) -> NvapiResult<Vec<u8>> {
    if let Some(refusal) = refusal(index, limit) {
        return Err(refusal.into());
    }
    if read.len() != POLICY_LIMITS_LEN || read_u32_le(read, 0) != Some(POLICY_LIMITS_VERSION) {
        return Err(NvapiError::MalformedData);
    }
    // Compared word by word as read, so that a bit for index 255 counts too.
    let only = PolicyMask::naming([index]).words();
    for (n, word) in only.iter().enumerate() {
        let read_word = read_u32_le(read, LIMITS_MASK_OFFSET + n * 4);
        if read_word.ok_or(NvapiError::MalformedData)? != *word {
            return Err(PolicyLimitRefusal::NotOnePolicy(index).into());
        }
    }
    let record = LIMITS_RECORDS_OFFSET + index as usize * LIMITS_RECORD_STRIDE;
    let found = read_u32_le(read, record + LIMITS_TYPE).ok_or(NvapiError::MalformedData)?;
    if found != policy_type {
        let refusal = PolicyLimitRefusal::OtherType { index, expected: policy_type, found };
        return Err(refusal.into());
    }
    let mut send = read.to_vec();
    let at = record + LIMITS_VALUE;
    let field = send.get_mut(at..at + 4).ok_or(NvapiError::MalformedData)?;
    field.copy_from_slice(&limit.to_le_bytes());
    Ok(send)
}

type FnGpuBuf = unsafe extern "C" fn(RawGpu, *mut u8) -> i32;

impl PhysicalGpu<'_> {
    /// Whether this driver offers the call that sets a power policy's
    /// limit. Only looks the function up; nothing is called or changed.
    pub fn can_set_power_policy_limit(&self) -> bool {
        self.api.resolve(ID_SET_POLICY_LIMITS, SET_POLICY_LIMITS_NAME).is_ok()
    }

    /// Sets the limit of the policy at `index` to `limit`, raw, in the
    /// policy's own unit. **Writes to the driver.**
    ///
    /// `policy_type` is the type policy info reported for that policy. A
    /// limit of 0 or of [`NO_LIMIT`], and an index that is no place in the
    /// table, are refused before anything is called. The limits buffer is
    /// then read with the get call for that one policy, only its limit is
    /// replaced ([`policy_limits_to_send`]), and that buffer is sent to the
    /// set call. No range is checked here, and the limit is not read back:
    /// both are the caller's job. To a process that is not elevated the
    /// driver answers status -137, which comes back as
    /// [`NvapiError::NoPermission`].
    ///
    /// Only the backend's `write_controls` calls this, for the engine's
    /// apply. It is visible inside this crate alone, so no example and no
    /// other crate can call it; and no test does.
    pub(crate) fn set_power_policy_limit(
        &self,
        index: u32,
        policy_type: u32,
        limit: u32,
    ) -> NvapiResult<()> {
        if let Some(refusal) = refusal(index, limit) {
            return Err(refusal.into());
        }
        let p = self.api.resolve(ID_SET_POLICY_LIMITS, SET_POLICY_LIMITS_NAME)?;
        // Read immediately before the write, for this one policy, so that
        // whatever the driver holds in the fields this app does not own is
        // what goes back.
        let read = self.power_policy_limits_buffer(&PolicyMask::naming([index]))?;
        let mut send = policy_limits_to_send(&read, index, policy_type, limit)?;
        // SAFETY: non-null; the id maps to `int (hGpu, pBuffer)` in the
        // verified table, the signature of the get call for this buffer.
        let f: FnGpuBuf = unsafe { std::mem::transmute::<*mut c_void, FnGpuBuf>(p) };
        // SAFETY: the handle came from enumeration on this library. `send`
        // is a live, writable heap buffer of `POLICY_LIMITS_LEN` bytes, the
        // size encoded in the version word at its offset 0
        // (`policy_limits_to_send` checked both), so the driver reads and
        // writes inside it. It names exactly one policy.
        map_status(unsafe { f(self.raw, send.as_mut_ptr()) })
    }
}

#[cfg(test)]
#[path = "nvapi_power_write_tests.rs"]
mod tests;

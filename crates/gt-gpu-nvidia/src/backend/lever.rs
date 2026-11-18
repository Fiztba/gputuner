//! The power limit's one lever (rule 5 of `docs/ARCHITECTURE.md`): what the
//! `power_limit` control reads, whether it can be written, and what a write
//! of it would send. Everything here is pure; it works on what the reads of
//! the power side returned.
//!
//! The lever is chosen as "Controls" in the contract says. Where NVML
//! reports a power management limit, NVML is the lever, and that lever is
//! not built: the control is read and never written. Otherwise it is the
//! `total_board_power` policy's own limit, when that policy is in
//! milliwatts, is no placeholder, reports a minimum and a maximum, and the
//! driver offers the call that sets a policy's limit. The platform
//! controller is never the lever of this control: its GPU target is not
//! written by this app.

use gt_core::backend::Partial;
use gt_core::control::ControlUnit;
use gt_core::error::GpuError;
use gt_core::power_policy::{PowerPolicyEntry, PowerPolicyRole, PowerPolicyUnit};

use super::policies::{policy_item, MONITOR_INFO_ITEM, POLICY_INFO_ITEM, POLICY_LIMITS_ITEM};
use super::power::{is_not_supported, PowerInputs};

/// Milliwatts as text for a message: `175.0 W`.
fn watts(milliwatts: u32) -> String {
    ControlUnit::Milliwatts.format(i64::from(milliwatts))
}

/// Why the power limit is not written where NVML is the lever.
pub(super) const NVML_LEVER: &str = "NVML reports a power management limit for this GPU, and \
     setting the power limit through NVML is not built yet";
/// Why the power limit is not written where the driver reports no policy
/// for the total power of the board.
pub(super) const NO_BOARD_POLICY: &str =
    "the graphics driver reports no power policy for the total power of the board";
/// Why the power limit is not written where the driver lacks the set call.
pub(super) const NO_POLICY_SET_CALL: &str =
    "this graphics driver does not offer the call that sets a power policy's limit";
/// Why the power limit is not written through a policy that is no real
/// power limit.
pub(super) const NOT_A_POWER_LIMIT: &str = "the graphics driver's power policy for the total \
     power of the board is not a power limit in milliwatts with a minimum and a maximum";

/// Why the power limit is not written through a policy that holds no limit
/// of its own on a machine without a platform controller's GPU target.
pub(super) const NO_LIMIT_UNTESTED: &str = "this GPU's power policy holds no limit of its own, \
     and setting one has only been tested on a machine with a platform power controller";

/// The `total_board_power` policy as the power limit's lever: where it is
/// in the table, its type, and the range it reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BoardLever {
    /// The policy's place in the driver's table.
    pub index: u32,
    /// The policy type policy info reported.
    pub policy_type: u32,
    /// The lowest limit it takes, in milliwatts.
    pub min_mw: u32,
    /// The highest limit it takes, in milliwatts.
    pub max_mw: u32,
}

impl BoardLever {
    /// The policy as a lever, when it can be one: it holds the role
    /// `total_board_power`, is in milliwatts, is no placeholder, and reports
    /// a minimum and a maximum. Whether the driver offers the set call is
    /// asked elsewhere.
    pub fn of(policy: &PowerPolicyEntry) -> Option<Self> {
        let power = policy.role == PowerPolicyRole::TotalBoardPower
            && policy.unit == PowerPolicyUnit::Milliwatt
            && !policy.placeholder;
        let (Some(min_mw), Some(max_mw)) = (policy.min_raw, policy.max_raw) else {
            return None;
        };
        let (index, policy_type) = (policy.index, policy.policy_type);
        power.then_some(Self { index, policy_type, min_mw, max_mw })
    }
}

/// The policy that holds the role `total_board_power`, if one does.
pub(super) fn board_policy(policies: &[PowerPolicyEntry]) -> Option<&PowerPolicyEntry> {
    policies.iter().find(|policy| policy.role == PowerPolicyRole::TotalBoardPower)
}

/// Why the limit of the policy at `index` could not be read, when it could
/// not: the limits read failed, or its record was refused. `None` when it
/// was read, whether or not the policy holds a limit of its own. A policy
/// with a role has a channel the driver describes, so an error under its
/// own name is about its limit.
fn limit_unread(policies: &Partial<Vec<PowerPolicyEntry>>, index: u32) -> Option<GpuError> {
    let failed = policies.error_for(POLICY_LIMITS_ITEM);
    failed.or_else(|| policies.error_for(&policy_item(index))).cloned()
}

/// Whether NVML stands in the way of the policy lever: `Some` with what to
/// report when it is the lever (it reports a management limit), or when its
/// read failed for another reason than "not supported", so that whether it
/// is the lever is not known. `None` when NVML simply has no management
/// limit.
fn nvml_in_the_way(management: &Result<u32, GpuError>) -> Option<GpuError> {
    match management {
        Ok(_) => Some(GpuError::not_supported(NVML_LEVER)),
        Err(error) if !is_not_supported(error) => Some(error.clone()),
        Err(_) => None,
    }
}

/// What the `power_limit` control reads now, and whether it can be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PowerLimitState {
    /// The value it reads, in milliwatts.
    pub current_mw: Option<u32>,
    /// Whether it can be written.
    pub writable: bool,
    /// What kept the value from being read, when the lever's own value is
    /// not known; it is said under the control's name.
    pub unread: Option<GpuError>,
}

/// What the `power_limit` control reads and whether it can be written,
/// from what every source of the power side answered. `offers_policy_set`
/// says whether the driver offers the call that sets a policy's limit.
/// Pure. In this order:
///
/// - NVML reports a power management limit: NVML is the lever, which is not
///   built. The control reads that limit and is not writable. A management
///   read that failed for another reason than "not supported" leaves the
///   lever unknown: the control then reads the limit in force and is not
///   writable either (fail closed).
/// - Otherwise the `total_board_power` policy, where it is a lever
///   ([`BoardLever::of`]) and the driver offers the set call:
///   - it holds a limit of its own: the control reads it and is writable;
///   - it holds none, and the platform controller's packet gives a GPU
///     target: the control reads the policy's maximum (no limit of its own
///     is no limit below the ceiling, and a put-back writes the maximum,
///     since the driver does not take "none" back) and is writable;
///   - it holds none and there is no such target: the control reads the
///     limit in force and is not writable (that arrangement has not been
///     tested);
///   - its limit could not be read: no value at all and not writable.
///     Nothing stands in for the lever's own value.
/// - Otherwise there is no lever: the control reads the limit in force and
///   is not writable, so that it still shows a value.
pub(super) fn power_limit_state(inputs: &PowerInputs, offers_policy_set: bool) -> PowerLimitState {
    let in_force = inputs.candidates().in_force().map(|(limit_mw, _)| limit_mw);
    let read_only = |current_mw| PowerLimitState { current_mw, writable: false, unread: None };
    match &inputs.management {
        Ok(management_mw) => return read_only(Some(*management_mw)),
        Err(error) if !is_not_supported(error) => return read_only(in_force),
        Err(_) => {}
    }
    let board = board_policy(&inputs.policies.value);
    let Some((policy, lever)) = board.and_then(|p| Some((p, BoardLever::of(p)?))) else {
        return read_only(in_force);
    };
    if !offers_policy_set {
        return read_only(in_force);
    }
    let writable = |current_mw| PowerLimitState { current_mw, writable: true, unread: None };
    if let Some(own_mw) = policy.current_raw {
        return writable(Some(own_mw));
    }
    if let Some(unread) = limit_unread(&inputs.policies, policy.index) {
        return PowerLimitState { current_mw: None, writable: false, unread: Some(unread) };
    }
    let target = inputs.platform.as_ref().ok().and_then(|packet| packet.target_mw);
    match target {
        Some(_) => writable(Some(lever.max_mw)),
        None => read_only(in_force),
    }
}

/// One write of the power limit through the `total_board_power` policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PolicyWrite {
    /// The policy's place in the driver's table.
    pub index: u32,
    /// The policy type policy info reported.
    pub policy_type: u32,
    /// The new limit, in milliwatts.
    pub limit_mw: u32,
}

/// Plans a write of the power limit `limit_mw` from the policies read at
/// that moment, NVML's management limit, whether the driver offers the set
/// call, and the platform controller's GPU target (`None` when there is no
/// controller, or its packet gives none). Pure.
///
/// The lever is there exactly when [`power_limit_state`] says the control
/// is writable. Without it the write is refused with
/// [`GpuError::NotSupported`] and a sentence that says why: NVML is the
/// lever, there is no `total_board_power` policy, the driver does not offer
/// the call, that policy is no power limit in milliwatts with a range, or
/// it holds no limit of its own on a machine without a controller's target
/// (an arrangement that has not been tested). A read that failed is passed
/// on as it is: the management limit (other than "not supported"), the
/// policy table where it kept the policy from being found, or the policy's
/// own limit. A value outside the minimum and maximum the policy reports
/// now is [`GpuError::InvalidArgument`].
pub(super) fn plan_policy_write(
    limit_mw: u32,
    management: &Result<u32, GpuError>,
    policies: &Partial<Vec<PowerPolicyEntry>>,
    offers_policy_set: bool,
    target_mw: Option<u32>,
) -> Result<PolicyWrite, GpuError> {
    if let Some(refusal) = nvml_in_the_way(management) {
        return Err(refusal);
    }
    let Some(policy) = board_policy(&policies.value) else {
        let failed = policies.error_for(POLICY_INFO_ITEM);
        let failed = failed.or_else(|| policies.error_for(MONITOR_INFO_ITEM));
        return Err(failed.cloned().unwrap_or_else(|| GpuError::not_supported(NO_BOARD_POLICY)));
    };
    if !offers_policy_set {
        return Err(GpuError::not_supported(NO_POLICY_SET_CALL));
    }
    let lever = BoardLever::of(policy).ok_or_else(|| GpuError::not_supported(NOT_A_POWER_LIMIT))?;
    if policy.current_raw.is_none() {
        // No value was read for the lever: either its read failed, or the
        // policy holds no limit of its own. The second is a lever only
        // beside a platform controller's target.
        if let Some(unread) = limit_unread(policies, policy.index) {
            return Err(unread);
        }
        if target_mw.is_none() {
            return Err(GpuError::not_supported(NO_LIMIT_UNTESTED));
        }
    }
    if limit_mw < lever.min_mw || limit_mw > lever.max_mw {
        let what = format!(
            "a power limit of {} is outside the range of {} to {} that the graphics driver \
             reports now",
            watts(limit_mw),
            watts(lever.min_mw),
            watts(lever.max_mw)
        );
        return Err(GpuError::InvalidArgument { what });
    }
    Ok(PolicyWrite { index: lever.index, policy_type: lever.policy_type, limit_mw })
}

#[cfg(test)]
mod tests;

//! The controls that are written through a power policy's own limit, each
//! through its one lever (rule 5 of `docs/ARCHITECTURE.md`): what such a
//! control reads, whether it can be written, and what a write of it would
//! send. Everything here is pure; it works on what the reads of the power
//! side returned.
//!
//! *A policy as a lever* is one rule, described once by role and unit
//! ([`PolicyControl`]): the policy with the control's role, when it is in
//! the control's unit, is no placeholder, reports a minimum and a maximum,
//! holds a limit of its own that was read, and the driver offers the call
//! that sets a policy's limit ([`policy_lever`]). The power limit and the
//! three current limits all go by it.
//!
//! The power limit has rules of its own on top, as "Controls" in the
//! contract says. Where NVML reports a power management limit, NVML is the
//! lever, and that lever is not built: the control is read and never
//! written. A `total_board_power` policy that holds no limit of its own is
//! still its lever beside a platform controller's GPU target. The platform
//! controller is never the lever of this control: its GPU target is written
//! only when the engine asks for it on its own, through
//! `write_platform_target` (see `super::target`), for a power limit above
//! the factory maximum, its put-back and the hold. NVML and the platform
//! controller play no part in the current limits.

use gt_core::backend::Partial;
use gt_core::control::ControlId;
use gt_core::error::GpuError;
use gt_core::power_policy::{PowerPolicyEntry, PowerPolicyRole, PowerPolicyUnit};

use super::policies::{policy_item, MONITOR_INFO_ITEM, POLICY_INFO_ITEM, POLICY_LIMITS_ITEM};
use super::power::{is_not_supported, PowerInputs};

/// Why the power limit is not written where NVML is the lever.
pub(super) const NVML_LEVER: &str = "NVML reports a power management limit for this GPU, and \
     setting the power limit through NVML is not built yet";
/// Why the power limit is not written where the driver reports no policy
/// for the total power of the board.
pub(super) const NO_BOARD_POLICY: &str =
    "the graphics driver reports no power policy for the total power of the board";
/// Why a control is not written through a policy where the driver lacks the
/// set call.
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

/// A control that is written through the own limit of the power policy with
/// one role, in one unit, and the sentences that say why it cannot be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PolicyControl {
    /// The control.
    pub id: ControlId,
    /// The role of its policy.
    pub role: PowerPolicyRole,
    /// The unit its policy has to be in.
    pub unit: PowerPolicyUnit,
    /// Why there is no lever when no policy holds the role.
    pub no_policy: &'static str,
    /// Why there is no lever when the policy with the role is not a limit
    /// in that unit with a minimum and a maximum.
    pub not_a_limit: &'static str,
    /// Why there is no lever when the policy holds no limit of its own.
    pub no_own_limit: &'static str,
}

/// The power limit, through the `total_board_power` policy.
pub(super) const POWER_LIMIT: PolicyControl = PolicyControl {
    id: ControlId::PowerLimit,
    role: PowerPolicyRole::TotalBoardPower,
    unit: PowerPolicyUnit::Milliwatt,
    no_policy: NO_BOARD_POLICY,
    not_a_limit: NOT_A_POWER_LIMIT,
    no_own_limit: NO_LIMIT_UNTESTED,
};

/// The three current limits, each through its own policy, in the order
/// they are written in.
pub(super) const CURRENT_LIMITS: [PolicyControl; 3] = [
    PolicyControl {
        id: ControlId::CoreRailCurrentLimit,
        role: PowerPolicyRole::CoreRail,
        unit: PowerPolicyUnit::Milliampere,
        no_policy: "the graphics driver reports no limit for the current of the GPU core rail",
        not_a_limit: "the graphics driver's power policy for the current of the GPU core rail \
             is not a current limit in milliamperes with a minimum and a maximum",
        no_own_limit: "the graphics driver holds no limit of its own for the current of the \
             GPU core rail, and setting one where there is none has not been tested",
    },
    PolicyControl {
        id: ControlId::InputCurrentLimit,
        role: PowerPolicyRole::BoardInputCurrent,
        unit: PowerPolicyUnit::Milliampere,
        no_policy: "the graphics driver reports no limit for the current drawn at the board input",
        not_a_limit: "the graphics driver's power policy for the current drawn at the board \
             input is not a current limit in milliamperes with a minimum and a maximum",
        no_own_limit: "the graphics driver holds no limit of its own for the current drawn at \
             the board input, and setting one where there is none has not been tested",
    },
    PolicyControl {
        id: ControlId::MemoryRailCurrentLimit,
        role: PowerPolicyRole::MemoryRail,
        unit: PowerPolicyUnit::Milliampere,
        no_policy: "the graphics driver reports no limit for the current of the video memory rail",
        not_a_limit: "the graphics driver's power policy for the current of the video memory \
             rail is not a current limit in milliamperes with a minimum and a maximum",
        no_own_limit: "the graphics driver holds no limit of its own for the current of the \
             video memory rail, and setting one where there is none has not been tested",
    },
];

impl PolicyControl {
    /// The policy that holds this control's role, if one does.
    pub fn policy<'a>(&self, policies: &'a [PowerPolicyEntry]) -> Option<&'a PowerPolicyEntry> {
        policies.iter().find(|policy| policy.role == self.role)
    }

    /// The policy as this control's lever, as far as the policy alone can
    /// say: it holds the role, is in the unit, is no placeholder, and
    /// reports a minimum and a maximum. Whether it holds a limit of its own
    /// and whether the driver offers the set call is asked by
    /// [`policy_lever`].
    pub fn lever(&self, policy: &PowerPolicyEntry) -> Option<PolicyLever> {
        let fits = policy.role == self.role && policy.unit == self.unit && !policy.placeholder;
        let (Some(min), Some(max)) = (policy.min_raw, policy.max_raw) else {
            return None;
        };
        let (index, policy_type) = (policy.index, policy.policy_type);
        fits.then_some(PolicyLever { index, policy_type, min, max })
    }

    /// Plans a write of `limit` through `lever`: refused with
    /// [`GpuError::InvalidArgument`] when it lies outside the minimum and
    /// maximum the policy reports now.
    fn write(&self, lever: PolicyLever, limit: u32) -> Result<PolicyWrite, GpuError> {
        if limit < lever.min || limit > lever.max {
            let unit = self.id.unit();
            let label = self.id.label();
            let name = label.strip_prefix("the ").unwrap_or(label);
            let article = if name.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            let what = format!(
                "{article} {name} of {} is outside the range of {} to {} that the graphics \
                 driver reports now",
                unit.format(i64::from(limit)),
                unit.format(i64::from(lever.min)),
                unit.format(i64::from(lever.max))
            );
            return Err(GpuError::InvalidArgument { what });
        }
        let PolicyLever { index, policy_type, .. } = lever;
        Ok(PolicyWrite { control: self.id, index, policy_type, limit })
    }
}

/// A power policy as the lever of a control: where it is in the table, its
/// type, and the range it reports, raw, in the policy's unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PolicyLever {
    /// The policy's place in the driver's table.
    pub index: u32,
    /// The policy type policy info reported.
    pub policy_type: u32,
    /// The lowest limit it takes.
    pub min: u32,
    /// The highest limit it takes.
    pub max: u32,
}

/// The policy that holds the role `total_board_power`, if one does.
pub(super) fn board_policy(policies: &[PowerPolicyEntry]) -> Option<&PowerPolicyEntry> {
    POWER_LIMIT.policy(policies)
}

/// The failed read of the policy table that kept every role from being
/// given, if one did: policy info, or monitor info.
pub(super) fn table_failure(policies: &Partial<Vec<PowerPolicyEntry>>) -> Option<GpuError> {
    let failed = policies.error_for(POLICY_INFO_ITEM);
    failed.or_else(|| policies.error_for(MONITOR_INFO_ITEM)).cloned()
}

/// Why the limit of the policy at `index` could not be read, when it could
/// not: the limits read failed, or its record was refused. `None` when it
/// was read, whether or not the policy holds a limit of its own. A policy
/// with a role has a channel the driver describes, so an error under its
/// own name is about its limit.
pub(super) fn limit_unread(
    policies: &Partial<Vec<PowerPolicyEntry>>,
    index: u32,
) -> Option<GpuError> {
    let failed = policies.error_for(POLICY_LIMITS_ITEM);
    failed.or_else(|| policies.error_for(&policy_item(index))).cloned()
}

/// The lever of `control` in the policies read at that moment, or why
/// there is none. Pure. The one rule of a policy as a lever, for a reading
/// and for a write alike, refused in this order:
///
/// - no policy holds the role: the failed read of the table that kept it
///   from being found, or else [`GpuError::NotSupported`] with the
///   control's `no_policy` sentence;
/// - the driver does not offer the set call;
/// - the policy is not a limit in the control's unit with a minimum and a
///   maximum ([`PolicyControl::lever`]);
/// - its own limit could not be read: that read's error;
/// - it holds no limit of its own, unless `none_of_its_own_will_do` (the
///   power limit beside a platform controller's GPU target).
pub(super) fn policy_lever(
    control: &PolicyControl,
    policies: &Partial<Vec<PowerPolicyEntry>>,
    offers_set: bool,
    none_of_its_own_will_do: bool,
) -> Result<PolicyLever, GpuError> {
    let Some(policy) = control.policy(&policies.value) else {
        let reason = || GpuError::not_supported(control.no_policy);
        return Err(table_failure(policies).unwrap_or_else(reason));
    };
    if !offers_set {
        return Err(GpuError::not_supported(NO_POLICY_SET_CALL));
    }
    let not_a_limit = || GpuError::not_supported(control.not_a_limit);
    let lever = control.lever(policy).ok_or_else(not_a_limit)?;
    if policy.current_raw.is_none() {
        // No value was read for the lever: either its read failed, or the
        // policy holds no limit of its own.
        if let Some(unread) = limit_unread(policies, policy.index) {
            return Err(unread);
        }
        if !none_of_its_own_will_do {
            return Err(GpuError::not_supported(control.no_own_limit));
        }
    }
    Ok(lever)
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
///   ([`PolicyControl::lever`]) and the driver offers the set call:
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
    let Some((policy, lever)) = board.and_then(|p| Some((p, POWER_LIMIT.lever(p)?))) else {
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
        Some(_) => writable(Some(lever.max)),
        None => read_only(in_force),
    }
}

/// One write of a control through its policy's own limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PolicyWrite {
    /// The control it is a write of.
    pub control: ControlId,
    /// The policy's place in the driver's table.
    pub index: u32,
    /// The policy type policy info reported.
    pub policy_type: u32,
    /// The new limit, raw, in the policy's unit.
    pub limit: u32,
}

/// Plans a write of the power limit `limit_mw` from the policies read at
/// that moment, NVML's management limit, whether the driver offers the set
/// call, and the platform controller's GPU target (`None` when there is no
/// controller, or its packet gives none). Pure.
///
/// The lever is there exactly when [`power_limit_state`] says the control
/// is writable. Without it the write is refused with
/// [`GpuError::NotSupported`] and a sentence that says why: NVML is the
/// lever, then the reasons of [`policy_lever`] (no `total_board_power`
/// policy, the driver does not offer the call, that policy is no power
/// limit in milliwatts with a range, or it holds no limit of its own on a
/// machine without a controller's target, an arrangement that has not been
/// tested). A read that failed is passed on as it is: the management limit
/// (other than "not supported"), the policy table where it kept the policy
/// from being found, or the policy's own limit. A value outside the minimum
/// and maximum the policy reports now is [`GpuError::InvalidArgument`].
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
    let beside_target = target_mw.is_some();
    let lever = policy_lever(&POWER_LIMIT, policies, offers_policy_set, beside_target)?;
    POWER_LIMIT.write(lever, limit_mw)
}

/// Plans a write of the current limit `limit_ma` of `control` (one of
/// [`CURRENT_LIMITS`]) from the policies read at that moment and whether
/// the driver offers the set call. Pure.
///
/// It is planned exactly when the control's reading says it is writable:
/// the lever is [`policy_lever`]'s, and a policy without a limit of its own
/// is never one. A value outside the minimum and maximum the policy reports
/// now is [`GpuError::InvalidArgument`].
pub(super) fn plan_current_write(
    control: &PolicyControl,
    limit_ma: u32,
    policies: &Partial<Vec<PowerPolicyEntry>>,
    offers_policy_set: bool,
) -> Result<PolicyWrite, GpuError> {
    let lever = policy_lever(control, policies, offers_policy_set, false)?;
    control.write(lever, limit_ma)
}

#[cfg(test)]
mod tests;

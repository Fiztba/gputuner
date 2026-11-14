//! The driver's power policies as this app reports them: one entry for each
//! policy, with what its channel measures, its limit in force, its role, and
//! whether it is a placeholder.
//!
//! Everything here is pure. It works on what the three policy reads of
//! [`crate::nvapi::power`] returned; the rules are those of
//! `docs/ARCHITECTURE.md`, "Power policies". Nothing here reads or writes.

use gt_core::backend::{ItemError, Partial};
use gt_core::error::GpuError;
use gt_core::power_policy::{PowerPolicyEntry, PowerPolicyRole, PowerPolicyUnit};

use crate::nvapi::power::{MonitorInfo, PolicyInfo, PolicyLimits, PolicyRecord, POLICY_PLACES};

/// Item name of a policy info read that failed.
pub const POLICY_INFO_ITEM: &str = "policy_info";
/// Item name of a monitor info read that failed.
pub const MONITOR_INFO_ITEM: &str = "monitor_info";
/// Item name of a policy limits read that failed.
pub const POLICY_LIMITS_ITEM: &str = "policy_limits";

/// Item name of what is wrong with the policy at `index`: `policy_<index>`.
pub fn policy_item(index: u32) -> String {
    format!("policy_{index}")
}

/// A policy whose default equals its maximum at this value or above is a
/// placeholder: it means "no limit".
const PLACEHOLDER_FLOOR: u32 = 2_000_000;

// What a policy's channel has to measure for the policy to fit a role, as
// the kind and id monitor info gives for the channel.
/// Kind of the channel that measures the total power of the board.
const BOARD_POWER_KIND: u32 = 1;
/// Id of that channel among the channels of its kind.
const BOARD_POWER_ID: u32 = 0xF5;
/// Kind of a channel that measures the board's input, whatever its id.
const BOARD_INPUT_KIND: u32 = 8;
/// Kind of a channel that measures a supply rail.
const RAIL_KIND: u32 = 6;
/// Id of the GPU core rail among the rail channels.
const CORE_RAIL_ID: u32 = 0x01;
/// Id of the video memory rail among the rail channels.
const MEMORY_RAIL_ID: u32 = 0x10;

/// The roles a policy can be given, in the order they are looked for.
const ROLES: [PowerPolicyRole; 4] = [
    PowerPolicyRole::TotalBoardPower,
    PowerPolicyRole::BoardInputCurrent,
    PowerPolicyRole::CoreRail,
    PowerPolicyRole::MemoryRail,
];

/// True when the entry's default equals its maximum at 2 000 000 or more.
fn is_placeholder(entry: &PowerPolicyEntry) -> bool {
    match (entry.default_raw, entry.max_raw) {
        (Some(default), Some(max)) => default == max && max >= PLACEHOLDER_FLOOR,
        _ => false,
    }
}

/// The role the entry is a candidate for, from its unit and from the kind
/// and id of its channel. A placeholder is a candidate for nothing, and so
/// is a policy whose channel the driver does not describe.
fn candidate_for(entry: &PowerPolicyEntry) -> Option<PowerPolicyRole> {
    use PowerPolicyUnit::{Milliampere, Milliwatt};
    if entry.placeholder {
        return None;
    }
    let kind = entry.monitor_kind?;
    match (entry.unit, kind, entry.monitor_id) {
        (Milliwatt, BOARD_POWER_KIND, Some(BOARD_POWER_ID)) => Some(PowerPolicyRole::TotalBoardPower),
        (Milliampere, BOARD_INPUT_KIND, _) => Some(PowerPolicyRole::BoardInputCurrent),
        (Milliampere, RAIL_KIND, Some(CORE_RAIL_ID)) => Some(PowerPolicyRole::CoreRail),
        (Milliampere, RAIL_KIND, Some(MEMORY_RAIL_ID)) => Some(PowerPolicyRole::MemoryRail),
        _ => None,
    }
}

/// Marks the placeholders and gives the roles. Pure, and the one place
/// where both are decided.
///
/// - A placeholder is a policy whose default equals its maximum at
///   2 000 000 or more. It never gets a role.
/// - A policy is a candidate for a role by its unit and by what its channel
///   measures: milliwatts on the board power channel for
///   `total_board_power`; milliamperes on a board input channel for
///   `board_input_current`; milliamperes on the core rail for `core_rail`
///   and on the memory rail for `memory_rail`.
/// - A role is given only when exactly one policy is a candidate for it.
///   With two or more, none of them gets it. Every other policy is
///   [`PowerPolicyRole::Other`], and is never a control.
pub fn assign_roles(entries: &mut [PowerPolicyEntry]) {
    for entry in entries.iter_mut() {
        entry.placeholder = is_placeholder(entry);
        entry.role = PowerPolicyRole::Other;
    }
    for role in ROLES {
        let mut candidates = entries.iter_mut().filter(|entry| candidate_for(entry) == Some(role));
        if let (Some(only), None) = (candidates.next(), candidates.next()) {
            only.role = role;
        }
    }
}

/// What the entry of `record` says about its channel: the channel number
/// when it is not negative, and the kind and id of that channel when the
/// driver describes it.
fn channel_of(record: &PolicyRecord, monitor: &MonitorInfo) -> (Option<u32>, Option<(u32, u32)>) {
    let number = u32::try_from(record.channel).ok();
    let described = number.and_then(|number| monitor.channel(number));
    // The codes are kept bit for bit: the wire type is unsigned, and a code
    // the driver gave is shown as it is, never dropped.
    (number, described.map(|channel| (channel.kind.cast_unsigned(), channel.id.cast_unsigned())))
}

/// The limit in force of `record` from the limits buffer, or why that
/// buffer's record cannot be believed. `Ok(None)` is a policy for which the
/// driver holds no limit of its own.
fn limit_of(record: &PolicyRecord, limits: &PolicyLimits) -> Result<Option<u32>, String> {
    let Some(read) = limits.limit_of(record.index) else {
        return Err("the driver returned no limit for this policy".into());
    };
    if read.policy_type != record.policy_type {
        return Err(format!(
            "the limit that was read belongs to a policy of type {:#04x}, and this policy is of \
             type {:#04x}, so it is not used",
            read.policy_type, record.policy_type
        ));
    }
    Ok(read.limit)
}

/// Builds the policy entries from what the three reads returned, with
/// roles and placeholders decided by [`assign_roles`]. Pure.
///
/// `limits` is `None` when there was no policy to ask a limit for. A read
/// that failed is reported once, under its own name, and leaves what it
/// would have given empty in every entry. What is wrong with one policy is
/// reported under `policy_<index>`:
///
/// - its channel is negative, or not among the channels the driver
///   describes: the entry has no kind and no id, and gets no role;
/// - the limits buffer has no record for it, or one of another policy
///   type: the entry has no limit in force;
/// - the driver's mask named index 255, which is never a policy: it has no
///   entry at all.
pub fn policy_entries(
    info: &PolicyInfo,
    monitor: Result<MonitorInfo, GpuError>,
    limits: Option<Result<PolicyLimits, GpuError>>,
) -> Partial<Vec<PowerPolicyEntry>> {
    let mut errors = Vec::new();
    let mut read = |item: &str, error: GpuError| errors.push(ItemError::new(item, error));
    let monitor = monitor.map_err(|error| read(MONITOR_INFO_ITEM, error)).ok();
    let limits = limits.and_then(|limits| limits.map_err(|e| read(POLICY_LIMITS_ITEM, e)).ok());

    let mut entries = Vec::with_capacity(info.policies.len());
    for record in &info.policies {
        let mut wrong = |text: String| {
            errors.push(ItemError::new(policy_item(record.index), GpuError::other(text)));
        };
        let (channel, measured) = match &monitor {
            Some(monitor) => {
                let (channel, measured) = channel_of(record, monitor);
                if measured.is_none() {
                    let number = record.channel;
                    wrong(format!("channel {number} is not among the channels the driver describes"));
                }
                (channel, measured)
            }
            None => (u32::try_from(record.channel).ok(), None),
        };
        let current_raw = match limits.as_ref().map(|limits| limit_of(record, limits)) {
            Some(Ok(limit)) => limit,
            Some(Err(text)) => {
                wrong(text);
                None
            }
            None => None,
        };
        entries.push(PowerPolicyEntry {
            index: record.index,
            policy_type: record.policy_type,
            unit: record.unit(),
            min_raw: Some(record.min),
            default_raw: Some(record.default),
            max_raw: Some(record.max),
            current_raw,
            channel,
            monitor_kind: measured.map(|(kind, _)| kind),
            monitor_id: measured.map(|(_, id)| id),
            role: PowerPolicyRole::Other,
            placeholder: false,
        });
    }
    if info.last_place_named {
        let text = "the driver's mask names index 255, which is never a policy; it was ignored";
        errors.push(ItemError::new(policy_item(POLICY_PLACES), GpuError::other(text)));
    }
    assign_roles(&mut entries);
    Partial::with_errors(entries, errors)
}

#[cfg(test)]
mod tests;

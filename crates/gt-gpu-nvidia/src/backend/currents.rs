//! The three current limits: the core rail, the board input and the video
//! memory rail, each written through its own power policy
//! (`docs/ARCHITECTURE.md`, "Controls", "The current limits"). Their lever
//! is the one rule of [`super::lever`]; NVML and the platform controller
//! play no part in them.
//!
//! Everything here is pure. It works on the policies one read of the table
//! returned, the same read for all three controls.

use gt_core::backend::{ItemError, Partial};
use gt_core::control::{ControlReading, TuningValues};
use gt_core::error::GpuError;
use gt_core::power_policy::PowerPolicyEntry;

use super::lever::{
    limit_unread, plan_current_write, policy_lever, table_failure, PolicyControl, PolicyWrite,
    CURRENT_LIMITS,
};
use super::power::NO_POWER_POLICIES;

/// The reading of one current limit, or why it has none. The error that
/// comes with a reading is why its own limit could not be read.
fn current_reading(
    control: &PolicyControl,
    policies: &Partial<Vec<PowerPolicyEntry>>,
    offers_policy_set: bool,
) -> (Option<ControlReading>, Option<GpuError>) {
    let Some(policy) = control.policy(&policies.value) else {
        let why = match table_failure(policies) {
            Some(failed) => failed,
            None if policies.value.is_empty() => GpuError::not_supported(NO_POWER_POLICIES),
            None => GpuError::not_supported(control.no_policy),
        };
        return (None, Some(why));
    };
    let unread = limit_unread(policies, policy.index);
    if policy.current_raw.is_none() && unread.is_none() {
        // The policy holds no limit of its own. There is then no value to
        // show and no lever: the control is not there, and this is why.
        return (None, Some(GpuError::not_supported(control.no_own_limit)));
    }
    let writable = policy_lever(control, policies, offers_policy_set, false).is_ok();
    let reading = ControlReading {
        id: control.id,
        min: policy.min_raw.map(i64::from),
        default: policy.default_raw.map(i64::from),
        max: policy.max_raw.map(i64::from),
        current: policy.current_raw.map(i64::from),
        writable,
    };
    (Some(reading), unread.filter(|_| policy.current_raw.is_none()))
}

/// Builds the readings of the three current limits from the policies read
/// for all of them at once, and from whether the driver offers the call
/// that sets a policy's limit. Pure. In the order they are written in.
///
/// - *A policy holds the control's role:* a reading with the minimum,
///   default and maximum the policy reports, and its own limit as the value
///   now. It is writable exactly when [`policy_lever`] finds the lever. A
///   limit that could not be read reads `None`, is not writable, and the
///   read's error is said under the control's wire name. A policy that
///   holds no limit of its own gives no reading: nothing stands in for the
///   lever's value, and [`GpuError::NotSupported`] says so under the
///   control's wire name.
/// - *No policy holds it:* no reading, and an error under the control's
///   wire name: the failed read of the table that kept the roles from being
///   given; or, for a table that holds no policy at all,
///   [`GpuError::NotSupported`] with the sentence the `power_policies`
///   capability gives; or else [`GpuError::NotSupported`] with a sentence
///   that names what the driver does not report.
pub(super) fn current_limit_readings(
    policies: &Partial<Vec<PowerPolicyEntry>>,
    offers_policy_set: bool,
) -> Partial<Vec<ControlReading>> {
    let mut readings = Vec::new();
    let mut errors = Vec::new();
    for control in &CURRENT_LIMITS {
        let (reading, error) = current_reading(control, policies, offers_policy_set);
        readings.extend(reading);
        errors.extend(error.map(|error| ItemError::new(control.id.as_str(), error)));
    }
    Partial::with_errors(readings, errors)
}

/// The current limits `values` names, each with its control, in the order
/// they are written in.
fn named_currents(values: &TuningValues) -> [(&'static PolicyControl, Option<u32>); 3] {
    let TuningValues {
        core_rail_current_limit_ma,
        input_current_limit_ma,
        memory_rail_current_limit_ma,
        ..
    } = *values;
    let [core, input, memory] = &CURRENT_LIMITS;
    [
        (core, core_rail_current_limit_ma),
        (input, input_current_limit_ma),
        (memory, memory_rail_current_limit_ma),
    ]
}

/// True when `values` names at least one current limit.
pub(super) fn names_a_current(values: &TuningValues) -> bool {
    named_currents(values).iter().any(|(_, value)| value.is_some())
}

/// Plans every current limit `values` names, from the policies read once
/// for all of them and whether the driver offers the set call. Pure.
///
/// Each is planned by [`plan_current_write`], in the order they are
/// written in. The first refusal is the answer, and then nothing at all is
/// planned: a caller that writes only after this has answered makes every
/// refusal before its first write. Empty when no current limit is named.
pub(super) fn plan_current_writes(
    values: &TuningValues,
    policies: &Partial<Vec<PowerPolicyEntry>>,
    offers_policy_set: bool,
) -> Result<Vec<PolicyWrite>, GpuError> {
    let named = named_currents(values).into_iter();
    let named = named.filter_map(|(control, value)| Some((control, value?)));
    let offered = offers_policy_set;
    let plan = |(control, limit_ma)| plan_current_write(control, limit_ma, policies, offered);
    named.map(plan).collect()
}

#[cfg(test)]
mod tests;

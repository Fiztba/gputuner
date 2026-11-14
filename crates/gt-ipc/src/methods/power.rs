//! The power methods (milestones 4 and 6).
//!
//! `get_power_policies` only reads and needs
//! [`Access::Read`](super::Access::Read): the driver's power policies with
//! their roles, the platform controller's values, the power limit in force
//! with its source, and the limit the driver reports as enforced.

use gt_core::{GpuId, ItemError, PowerReading};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

method_spec!(
    /** `get_power_policies`. */
    GetPowerPolicies,
    "get_power_policies",
    GetPowerPoliciesParams,
    GetPowerPoliciesResult
);

/// Parameters of `get_power_policies`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetPowerPoliciesParams {
    /// The GPU whose power policies are wanted.
    pub gpu: GpuId,
}

/// Result of `get_power_policies`: a fresh read, made for this request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetPowerPoliciesResult {
    /// The GPU the reading belongs to.
    pub gpu: GpuId,
    /// What decides its power limit, as far as it could be read.
    pub power: PowerReading,
    /// One entry per piece that could not be read. Something a machine does
    /// not have (a platform controller on a desktop, for example) is not an
    /// error: the capability list says so with its reason.
    pub errors: Vec<ItemError>,
}

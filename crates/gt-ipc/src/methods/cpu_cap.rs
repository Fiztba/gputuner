//! The methods and the event of the cap on the processor's frequency.

use gt_core::cpu_cap::CpuCapState;
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients at every change of the cap.
pub const CPU_CAP_EVENT: &str = "cpu_cap";

method_spec!(/** `get_cpu_cap`. */ GetCpuCap, "get_cpu_cap", GetCpuCapParams, GetCpuCapResult);
method_spec!(/** `set_cpu_cap`. */ SetCpuCap, "set_cpu_cap", SetCpuCapParams, SetCpuCapResult);
method_spec!(
    /** `clear_cpu_cap`. */
    ClearCpuCap,
    "clear_cpu_cap",
    ClearCpuCapParams,
    ClearCpuCapResult
);

/// Parameters of `get_cpu_cap` (none). Open to every client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetCpuCapParams {}

/// Result of `get_cpu_cap`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetCpuCapResult {
    /// The cap as the service sees it now.
    pub state: CpuCapState,
}

/// Parameters of `set_cpu_cap`. Needs the `tune` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetCpuCapParams {
    /// The cap on mains, in megahertz, for every efficiency class.
    pub mhz: u32,
}

/// Result of `set_cpu_cap`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetCpuCapResult {
    /// The state, as `get_cpu_cap` gives it.
    pub state: CpuCapState,
}

/// Parameters of `clear_cpu_cap` (none). Needs the `tune` level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearCpuCapParams {}

/// Result of `clear_cpu_cap`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearCpuCapResult {
    /// The state, as `get_cpu_cap` gives it.
    pub state: CpuCapState,
}

/// `data` of the [`CPU_CAP_EVENT`] event: the cap's new state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCapEvent {
    /// The state, as `get_cpu_cap` gives it.
    pub state: CpuCapState,
}

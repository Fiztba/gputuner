//! The tuning methods and the `tuning` event (milestone 2).
//!
//! `get_controls` and `get_tuning_state` only read and need
//! [`Access::Read`](super::Access::Read). `apply` and `revert` change
//! hardware within the machine's own limits and need
//! [`Access::Tune`](super::Access::Tune). The service validates every value
//! against ranges read at that moment, writes its journal first and reads
//! the hardware back; a refusal carries one of the error codes
//! `out_of_range`, `not_available`, `readback_mismatch` or `gpu_mismatch`.

use gt_core::{Applied, ControlInfo, GpuId, Reverted, TuningState, TuningValues};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients on every change of a GPU's
/// tuning state.
pub const TUNING_EVENT: &str = "tuning";

method_spec!(/** `get_controls`. */ GetControls, "get_controls", GetControlsParams, GetControlsResult);
method_spec!(/** `apply`. */ Apply, "apply", ApplyParams, ApplyResult);
method_spec!(/** `revert`. */ Revert, "revert", RevertParams, RevertResult);
method_spec!(
    /** `get_tuning_state`. */
    GetTuningState,
    "get_tuning_state",
    GetTuningStateParams,
    GetTuningStateResult
);

/// Parameters of `get_controls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetControlsParams {
    /// The GPU whose controls are wanted.
    pub gpu: GpuId,
}

/// Result of `get_controls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetControlsResult {
    /// The GPU the controls belong to.
    pub gpu: GpuId,
    /// Its controls as they are now: state, range, current and applied value.
    pub controls: Vec<ControlInfo>,
}

/// What an `apply` applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyWhat {
    /// Values given in the request (`values`). A control that is left out
    /// is not touched; a control this service does not know makes the
    /// request invalid.
    Values(TuningValues),
    /// A stored profile, named by its id (`profile`). It takes the place of
    /// whatever was applied: a control it does not name is put back.
    Profile(String),
}

/// Parameters of `apply`: the GPU, and either `values` or `profile`. On the
/// wire exactly one of the two is given; a request with both or neither
/// does not parse (`invalid_params`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawApplyParams", into = "RawApplyParams")]
pub struct ApplyParams {
    /// The GPU to apply to.
    pub gpu: GpuId,
    /// What to apply.
    pub what: ApplyWhat,
}

impl ApplyParams {
    /// A request to apply `values` to `gpu`.
    pub fn values(gpu: GpuId, values: TuningValues) -> Self {
        Self { gpu, what: ApplyWhat::Values(values) }
    }

    /// A request to apply the profile with the id `profile` to `gpu`.
    pub fn profile(gpu: GpuId, profile: impl Into<String>) -> Self {
        Self { gpu, what: ApplyWhat::Profile(profile.into()) }
    }
}

/// The wire shape of [`ApplyParams`]; checked when it is converted.
#[derive(Serialize, Deserialize)]
struct RawApplyParams {
    gpu: GpuId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    values: Option<TuningValues>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
}

impl From<ApplyParams> for RawApplyParams {
    fn from(params: ApplyParams) -> Self {
        let (values, profile) = match params.what {
            ApplyWhat::Values(values) => (Some(values), None),
            ApplyWhat::Profile(profile) => (None, Some(profile)),
        };
        Self { gpu: params.gpu, values, profile }
    }
}

impl TryFrom<RawApplyParams> for ApplyParams {
    type Error = &'static str;

    fn try_from(raw: RawApplyParams) -> Result<Self, Self::Error> {
        let what = match (raw.values, raw.profile) {
            (Some(values), None) => ApplyWhat::Values(values),
            (None, Some(profile)) => ApplyWhat::Profile(profile),
            (Some(_), Some(_)) => {
                return Err("apply takes either `values` or `profile`, not both")
            }
            (None, None) => return Err("apply needs either `values` or `profile`"),
        };
        Ok(Self { gpu: raw.gpu, what })
    }
}

/// Result of `apply`: the state after it, and the controls whose write was
/// confirmed for the first time on this GPU model and driver branch.
pub type ApplyResult = Applied;

/// Parameters of `revert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertParams {
    /// The GPU whose applied values are put back.
    pub gpu: GpuId,
}

/// Result of `revert`: the state after it, and the values that were put
/// back (none when nothing was applied).
pub type RevertResult = Reverted;

/// Parameters of `get_tuning_state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTuningStateParams {
    /// The GPU to look up.
    pub gpu: GpuId,
}

/// Result of `get_tuning_state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTuningStateResult {
    /// What is applied to the GPU, and its newest incident.
    pub state: TuningState,
}

/// `data` of the [`TUNING_EVENT`] event: the new tuning state of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuningEvent {
    /// The state after the change.
    pub state: TuningState,
}

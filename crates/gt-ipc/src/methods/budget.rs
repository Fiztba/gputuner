//! The methods and the event of the adapter power budget's numbers and their
//! calibration.

use gt_core::budget::{BudgetState, CalibrationStep};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients at every change of the
/// budget's numbers or of a calibration.
pub const BUDGET_EVENT: &str = "budget";

method_spec!(/** `get_budget`. */ GetBudget, "get_budget", GetBudgetParams, GetBudgetResult);
method_spec!(
    /** `start_calibration`. */
    StartCalibration,
    "start_calibration",
    StartCalibrationParams,
    StartCalibrationResult
);
method_spec!(
    /** `cancel_calibration`. */
    CancelCalibration,
    "cancel_calibration",
    CancelCalibrationParams,
    CancelCalibrationResult
);
method_spec!(
    /** `set_system_reserve`. */
    SetSystemReserve,
    "set_system_reserve",
    SetSystemReserveParams,
    SetSystemReserveResult
);

method_spec!(
    /** `set_budget_enabled`. */
    SetBudgetEnabled,
    "set_budget_enabled",
    SetBudgetEnabledParams,
    SetBudgetEnabledResult
);
method_spec!(
    /** `set_total_draw_limit`. */
    SetTotalDrawLimit,
    "set_total_draw_limit",
    SetTotalDrawLimitParams,
    SetTotalDrawLimitResult
);

method_spec!(
    /** `forget_learned_limit`. */
    ForgetLearnedLimit,
    "forget_learned_limit",
    ForgetLearnedLimitParams,
    ForgetLearnedLimitResult
);

/// Parameters of `forget_learned_limit` (none). Needs the `configure`
/// level. Forgets the limit the drain guard learned; with none learned it
/// changes nothing and answers with the state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgetLearnedLimitParams {}

/// Result of `forget_learned_limit`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgetLearnedLimitResult {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

/// Parameters of `set_budget_enabled`. Needs the `configure` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetBudgetEnabledParams {
    /// Whether the budget is to be on.
    pub enabled: bool,
}

/// Result of `set_budget_enabled`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetBudgetEnabledResult {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

/// Parameters of `set_total_draw_limit`. Needs the `configure` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetTotalDrawLimitParams {
    /// The limit in milliwatts, or `None` to go by the adapter's rating.
    pub mw: Option<u32>,
}

/// Result of `set_total_draw_limit`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetTotalDrawLimitResult {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

/// Parameters of `get_budget` (none). Open to every client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetBudgetParams {}

/// Result of `get_budget`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetBudgetResult {
    /// The budget's numbers and a calibration under way.
    pub state: BudgetState,
}

/// Parameters of `start_calibration`. Needs the `configure` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartCalibrationParams {
    /// What to measure.
    pub step: CalibrationStep,
}

/// Result of `start_calibration`: the state as the calibration began. What
/// comes of it is in the state afterwards and in the `budget` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartCalibrationResult {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

/// Parameters of `cancel_calibration` (none). Needs the `configure` level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelCalibrationParams {}

/// Result of `cancel_calibration`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelCalibrationResult {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

/// Parameters of `set_system_reserve`. Needs the `configure` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSystemReserveParams {
    /// The reserve in milliwatts, or `None` to forget the stored one.
    pub mw: Option<u32>,
}

/// Result of `set_system_reserve`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSystemReserveResult {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

/// `data` of the [`BUDGET_EVENT`] event: the budget's new state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetEvent {
    /// The state, as `get_budget` gives it.
    pub state: BudgetState,
}

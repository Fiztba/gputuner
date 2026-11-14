//! The power method `get_power_policies` ("Milestones 4 and 6" in
//! `docs/ARCHITECTURE.md`). It only reads, and needs `read`.
//!
//! The answer is a fresh read of the hardware, made for this request on the
//! session's thread, like `get_controls`: the driver's power policies with
//! their roles, the platform controller's values, the power limit in force
//! with its source, and the limit the driver reports as enforced. Pieces
//! that could not be read are passed on in `errors`. Like every other read
//! it is answered while the service stops.

use gt_engine::{Engine, TuningError};
use gt_ipc::methods as m;
use serde_json::Value;

use super::dispatch::{parse, reply};
use super::session::Failure;
use super::tuning::failure_for;

/// Answers `get_power_policies` from `engine`. Changes nothing. A GPU the
/// engine does not know is a mistake in the request, answered the way
/// `get_controls` answers it.
pub(super) fn get_power_policies(engine: &Engine, params: Value) -> Result<Value, Failure> {
    let p = parse::<m::GetPowerPolicies>(params)?;
    let Some(reading) = engine.power(&p.gpu) else {
        return Err(failure_for(&TuningError::UnknownGpu(p.gpu), None));
    };
    reply::<m::GetPowerPolicies>(m::GetPowerPoliciesResult {
        gpu: p.gpu,
        power: reading.value,
        errors: reading.errors,
    })
}

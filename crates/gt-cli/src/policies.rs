//! `gputuner policies`: what decides each GPU's power limit. It only reads.
//!
//! For each GPU it asks `get_power_policies` (through the service, or the
//! in-process engine's `Engine::power`) and prints the power limit in force
//! with its source, the limit the driver enforces, the platform power
//! budget, the driver's power policies and what could not be read. Where a
//! piece is missing, the reason comes from the GPU's capability list
//! (`get_system`).
//!
//! `--json` prints `{"gpus": [ ... ]}`, one `get_power_policies` result per
//! GPU, as the wire carries it.

use gt_ipc::methods::GetPowerPoliciesResult;
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::{list, pretty};
use crate::source::{CliError, Source};
use crate::tune::{chosen, gpus_of};

pub(crate) mod text;

/// A `policies` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policies {
    /// The GPU named with `--gpu`. Without it, every GPU is shown.
    pub gpu: Option<String>,
}

/// Parses what follows `policies`. `gpu` is the value of `--gpu`, if it was
/// given.
pub fn parse(words: &[&str], gpu: Option<&str>) -> Result<Policies, CliError> {
    match words {
        [] => Ok(Policies { gpu: gpu.map(str::to_owned) }),
        _ => Err(crate::usage("too many arguments for 'policies'")),
    }
}

/// What the user is told when the service refuses `get_power_policies`. A
/// service that does not know the method is older than this command, which
/// is said, never covered by a silent fallback. Everything else stays what
/// it was.
pub(crate) fn explain(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::PoliciesServiceTooOld { method }
        }
        other => other,
    }
}

/// One GPU as `policies` shows it: the reading and the GPU's capabilities.
pub(crate) struct Shown {
    /// The GPU's id, with its name after it when there is one.
    pub label: String,
    /// The `get_power_policies` result, typed.
    pub result: GetPowerPoliciesResult,
    /// The GPU's capabilities as `get_system` lists them (`id`, `state`,
    /// `reason`).
    pub capabilities: Value,
}

/// The capabilities `get_system` lists for the GPU with this id; an empty
/// list when it lists none.
fn capabilities_of(system: &Value, id: &str) -> Value {
    let listed = list(&system["gpus"]).iter().find(|gpu| gpu["identity"]["id"] == id);
    listed.map_or_else(|| json!([]), |gpu| gpu["capabilities"].clone())
}

/// Runs a `policies` command against `source` and returns the text to
/// print. The GPUs are read first, so that a GPU id that is wrong is refused
/// before anything else is asked.
pub fn run(source: &mut dyn Source, policies: &Policies, json: bool) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let gpus = chosen(gpus_of(&system), policies.gpu.as_deref())?;
    let mut results = Vec::new();
    let mut shown = Vec::new();
    for gpu in &gpus {
        let reply = source
            .call(Method::GetPowerPolicies, json!({ "gpu": gpu.id }))
            .map_err(explain)?;
        let result: GetPowerPoliciesResult = serde_json::from_value(reply.clone())
            .map_err(|e| CliError::Data(format!("the power policies of {}: {e}", gpu.id)))?;
        results.push(reply);
        shown.push(Shown {
            label: gpu.label(),
            result,
            capabilities: capabilities_of(&system, &gpu.id),
        });
    }
    if json {
        return Ok(pretty(&json!({ "gpus": results })));
    }
    Ok(text::show(source.name(), &shown))
}

#[cfg(test)]
mod tests;

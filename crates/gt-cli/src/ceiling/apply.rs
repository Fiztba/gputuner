//! `gputuner override apply`: writes a power-ceiling override, through the
//! service, when `--yes` says so.
//!
//! - `override apply --proof [--yes]` and `override apply [--power <watts>]
//!   [--core-amps <amperes>] [--input-amps <amperes>] [--acknowledge
//!   <warning>]... [--yes]` take the request of `override plan`.
//! - Without `--yes` nothing is written: it asks `plan_override`, prints the
//!   plan, the steps for a machine that does not come back, and the command
//!   that writes it.
//! - With `--yes` it asks `apply_override` and prints what was written,
//!   that nothing changes for the GPU until Windows is restarted, and how to
//!   take it back.
//!
//! Both need the `override` level, an elevated administrator terminal,
//! which `main` checks before it connects to anything. There is no
//! `--direct` form: only the service writes. This program itself writes
//! nothing; the service does, when it is asked with `--yes`.

use gt_core::{OverridePlan, OverrideRequest};
use gt_ipc::Method;
use serde_json::json;

use super::plan::explain_plan;
use super::state_of;
use crate::commands::pretty;
use crate::source::CliError;
use crate::source::Source;
use crate::tune::Gpu;

pub(crate) mod text;

/// The command as the user types it, for messages.
pub const APPLY_COMMAND: &str = "override apply";

/// The codes with which the service refuses to write or remove an override
/// with a sentence that says it all. Nothing was written. `no_map`,
/// `foreign_values`, `proof_needed`, `restart_needed` and
/// `unacknowledged_warning` are the override's own; the others are the
/// refusals of every change.
pub(crate) const REFUSALS: [&str; 9] = [
    "no_map",
    "foreign_values",
    "proof_needed",
    "restart_needed",
    "unacknowledged_warning",
    "not_available",
    "invalid_params",
    "out_of_range",
    "not_found",
];

/// What the user is told when the service refuses `apply_override`,
/// `remove_override`, `remove_foreign_override` or `keep_override`
/// (`command` says which, as the user typed it).
///
/// - A refusal ([`REFUSALS`]): the service's sentence, as it is.
/// - `access_denied`: this account does not hold `override`; reported as a
///   terminal that is not elevated is (exit code 3).
/// - `unknown_method`: the installed service is older than this command.
/// - A connection lost before the answer: whether the change was made is
///   not known.
/// - Anything else: the service's sentence and code, with where to look.
pub(crate) fn explain_change(command: &'static str, error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::OverrideWriteServiceTooOld { method }
        }
        CliError::Service { code, message, .. } if code == "access_denied" => {
            CliError::OverrideNeedsElevation { command, said: Some(message) }
        }
        CliError::Service { code, message, .. } if REFUSALS.contains(&code.as_str()) => {
            CliError::Refused(message)
        }
        CliError::Service { code, message, .. } => {
            CliError::OverrideChangeFailed { command, code, message }
        }
        CliError::Pipe(reason) => {
            let what = if command == super::keep::KEEP_COMMAND {
                "kept the override"
            } else {
                "changed the GPU's driver key"
            };
            CliError::Pipe(format!(
                "{reason}. Whether 'gputuner {command}' {what} is not known: 'gputuner override' \
                 shows it"
            ))
        }
        other => other,
    }
}

/// `override apply` for `gpu`. With `write` (`--yes`) the service is asked
/// to write `request`; without it only its plan is asked for, and nothing is
/// written. `named` says that the command named the GPU with `--gpu`.
pub(crate) fn run(
    source: &mut dyn Source,
    gpu: &Gpu,
    named: bool,
    request: &OverrideRequest,
    write: bool,
    json: bool,
) -> Result<String, CliError> {
    if !write {
        return preview(source, gpu, named, request, json);
    }
    let params = json!({ "gpu": gpu.id, "request": request });
    let reply = source
        .call(Method::ApplyOverride, params)
        .map_err(|error| explain_change(APPLY_COMMAND, error))?;
    let state = state_of(&reply, &gpu.id)?;
    if json {
        return Ok(pretty(&reply));
    }
    Ok(text::written(source.name(), &gpu.label(), &state))
}

/// `override apply` without `--yes`: the plan, the steps for a machine that
/// does not come back, and the command that writes it. Only reads.
fn preview(
    source: &mut dyn Source,
    gpu: &Gpu,
    named: bool,
    request: &OverrideRequest,
    json: bool,
) -> Result<String, CliError> {
    let params = json!({ "gpu": gpu.id, "request": request });
    let reply = source.call(Method::PlanOverride, params).map_err(explain_plan)?;
    let plan: OverridePlan = serde_json::from_value(reply["plan"].clone()).map_err(|e| {
        CliError::Data(format!("the power-ceiling override plan for {}: {e}", gpu.id))
    })?;
    if json {
        return Ok(pretty(&reply["plan"]));
    }
    Ok(text::preview(source.name(), gpu, named, request, &plan))
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod text_tests;

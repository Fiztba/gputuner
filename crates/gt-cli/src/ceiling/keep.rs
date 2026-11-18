//! `gputuner override keep`: keeps the power-ceiling override that is on
//! trial on a GPU, through the service (`keep_override`).
//!
//! It needs the `override` level, an elevated administrator terminal, which
//! `main` checks before it connects to anything. There is no `--direct`
//! form: only the service keeps an override. It prints what the keep came
//! to and the state afterwards. A refusal (the proof cannot be kept, nothing
//! is on trial) is the service's sentence. This program itself changes
//! nothing, and keeping writes nothing to the GPU's driver key.

use std::fmt::Write as _;

use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::json;

use super::apply::explain_change;
use super::state_of;
use super::text::{state_lines, JSON_NOTE};
use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::Gpu;

/// The command as the user types it, for messages.
pub const KEEP_COMMAND: &str = "override keep";

/// `override keep` for `gpu`: asks the service to keep the override on
/// trial, and prints the state afterwards.
pub(crate) fn run(source: &mut dyn Source, gpu: &Gpu, json: bool) -> Result<String, CliError> {
    let reply = source
        .call(Method::KeepOverride, json!({ "gpu": gpu.id }))
        .map_err(|error| explain_change(KEEP_COMMAND, error))?;
    let state = state_of(&reply, &gpu.id)?;
    if json {
        return Ok(pretty(&reply));
    }
    Ok(kept(source.name(), &gpu.label(), &state))
}

/// The first line after the heading: what the keep came to.
fn outcome(status: OverrideStatus) -> &'static str {
    match status {
        OverrideStatus::Kept => {
            "Kept: GPUTuner's override stays in place, and it is no longer on trial."
        }
        OverrideStatus::OnTrial => {
            "The override is still on trial: the service did not keep it."
        }
        _ => "The override was not kept: what holds now is said below.",
    }
}

/// What `override keep` prints for the GPU `label`, read through `source`:
/// what it came to, then the state as `override` prints it.
pub fn kept(source: &str, label: &str, state: &OverrideState) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override keep (source: {source})");
    let _ = writeln!(out, "{}", outcome(state.status));
    state_lines(&mut out, label, state);
    let _ = writeln!(out, "\n{JSON_NOTE}");
    out
}

#[cfg(test)]
mod tests;

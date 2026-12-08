//! `gputuner override remove`: deletes this app's power-ceiling override
//! values from a GPU's driver key, through the service (`remove_override`).
//!
//! It needs the `override` level, an elevated administrator terminal, which
//! `main` checks before it connects to anything. There is no `--direct`
//! form: only the service deletes. It prints the state afterwards, each
//! value that was left alone because somebody else had changed it, and,
//! when the removal is pending, that the driver holds the old values until
//! it loads again, with the two ways to that (`gputuner override reload`,
//! or the next restart of Windows). This program itself deletes nothing.
//! With `--now` (see [`super::reload`]) the driver is reloaded at once.

use std::fmt::Write as _;

use gt_core::{KeyValue, OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::json;

use super::apply::explain_change;
use super::state_of;
use super::text::{key_value_words, state_lines, JSON_NOTE};
use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::Gpu;

/// The command as the user types it, for messages.
pub const REMOVE_COMMAND: &str = "override remove";

/// What a pending removal means, said when the state is `removal_pending`.
pub(crate) const PENDING: &str = "The removal is pending: the driver holds the values it loaded \
                                  until it loads again. To be back at the factory values: \
                                  gputuner override reload, which reloads the graphics driver now \
                                  (the screen may go black for a moment), or the next restart of \
                                  Windows.";

/// `override remove` for `gpu`: asks the service to delete this app's
/// values, and prints what became of them.
pub(crate) fn run(source: &mut dyn Source, gpu: &Gpu, json: bool) -> Result<String, CliError> {
    let (reply, state, left) = send(source, gpu)?;
    if json {
        return Ok(pretty(&reply));
    }
    Ok(removed(source.name(), &gpu.label(), &state, &left))
}

/// Asks the service to delete this app's values on `gpu`: the reply as it
/// came, the state in it and the values it left alone.
pub(crate) fn send(
    source: &mut dyn Source,
    gpu: &Gpu,
) -> Result<(serde_json::Value, OverrideState, Vec<KeyValue>), CliError> {
    let reply = source
        .call(Method::RemoveOverride, json!({ "gpu": gpu.id }))
        .map_err(|error| explain_change(REMOVE_COMMAND, error))?;
    let (state, left) = parse(&reply, gpu)?;
    Ok((reply, state, left))
}

/// The state in a `remove_override` reply for `gpu`, and the values it left
/// alone.
pub(crate) fn parse(
    reply: &serde_json::Value,
    gpu: &Gpu,
) -> Result<(OverrideState, Vec<KeyValue>), CliError> {
    let state = state_of(reply, &gpu.id)?;
    let left: Vec<KeyValue> = serde_json::from_value(reply["left"].clone()).map_err(|e| {
        CliError::Data(format!("the values the removal left alone on {}: {e}", gpu.id))
    })?;
    Ok((state, left))
}

/// The first line after the heading: what the removal came to.
pub(crate) fn outcome(status: OverrideStatus) -> &'static str {
    match status {
        OverrideStatus::None | OverrideStatus::RemovalPending | OverrideStatus::RemovedExternally => {
            "Done: every value that was still as GPUTuner wrote it was deleted from the GPU's \
             driver key."
        }
        OverrideStatus::Written => {
            "GPUTuner's override is still written: the service deleted none of its values."
        }
        OverrideStatus::OnTrial | OverrideStatus::Kept => {
            "GPUTuner's override is still in force: the service deleted none of its values."
        }
        OverrideStatus::Ineffective
        | OverrideStatus::Unexpected
        | OverrideStatus::RemovedAtStart
        | OverrideStatus::IdentityChanged
        | OverrideStatus::RemovedInSafeMode
        | OverrideStatus::ReloadFailed => {
            "Nothing was left to delete: the service had already deleted GPUTuner's values when it \
             closed the override, as said below."
        }
        OverrideStatus::Unknown => {
            "What the removal did is not known: the override journal cannot be read."
        }
    }
}

/// What `override remove` prints for the GPU `label`, read through
/// `source`: what it came to, each value left alone, the pending restart,
/// then the state as `override` prints it.
pub fn removed(source: &str, label: &str, state: &OverrideState, left: &[KeyValue]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override remove (source: {source})");
    let _ = writeln!(out, "{}", outcome(state.status));
    if !left.is_empty() {
        let _ = writeln!(
            out,
            "Left alone, because somebody else changed them after GPUTuner wrote them; they are \
             not GPUTuner's to delete:"
        );
        for value in left {
            let words = key_value_words(value, state.map.is_some());
            let _ = writeln!(out, "  {}: {words}", value.name);
            let _ = writeln!(out, "    bytes {}", value.data_hex);
        }
    }
    if state.status == OverrideStatus::RemovalPending {
        let _ = writeln!(out, "{PENDING}");
    }
    state_lines(&mut out, label, state);
    let _ = writeln!(out, "\n{JSON_NOTE}");
    out
}

#[cfg(test)]
mod tests;

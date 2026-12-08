//! `gputuner override remove-foreign`: the `romOverride` values in a GPU's
//! driver key that this app did not write, another tool's, which stand in
//! the way of every override ("Clean start" in the contract).
//!
//! - Without `--yes` nothing is written: it asks `get_override`, which
//!   anyone may read, and shows the values that are not GPUTuner's, what
//!   `--yes` would do with them, and the command that does it. With nothing
//!   foreign in the key it says so.
//! - With `--yes` it asks the service for `remove_foreign_override`, which
//!   saves them to a file in its data folder and deletes them only then, and
//!   prints what was removed, the file's name, and that Windows has to be
//!   restarted before GPUTuner writes an override.
//!
//! Both need the `override` level, an elevated administrator terminal,
//! which `main` checks before it connects to anything. There is no
//! `--direct` form: only the service deletes. This program itself deletes
//! nothing.

use std::fmt::Write as _;

use gt_core::{KeyValue, OverrideState};
use gt_ipc::methods::RemoveForeignOverrideResult;
use gt_ipc::Method;
use serde_json::json;

use super::apply::explain_change;
use super::text::{key_value_words, state_lines, JSON_NOTE};
use super::{explain_read, state_of};
use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::Gpu;

/// The command as the user types it, for messages.
pub const FOREIGN_COMMAND: &str = "override remove-foreign";

/// What is said when the key holds no value that GPUTuner did not write.
pub(crate) const NOTHING_FOREIGN: &str = "Nothing to remove: the GPU's driver key holds no \
                                          romOverride value that GPUTuner did not write. Nothing \
                                          was changed, and no restart is needed.";

/// What `--yes` does, said before anything is removed.
pub(crate) const WHAT_YES_DOES: &str = "With --yes the service first saves these values to a file \
                                        in its data folder, and deletes them only once that file \
                                        is written.";

/// Whose the values are, and which way back to factory is the better one.
pub(crate) const ANOTHER_TOOL: &str = "Another tool wrote them. Where that tool has its own way \
                                       of going back to the factory values, that way is the \
                                       better one.";

/// The restart that a removal needs, said before and after it.
pub(crate) const RESTART_AFTER: &str = "Afterwards the driver has to load again: it holds what it \
                                        loaded from them until it next loads, and GPUTuner writes \
                                        no override before that. Without an override of GPUTuner's \
                                        beside them, gputuner override reload does that at once \
                                        (the screen may go black for a moment); otherwise a restart \
                                        of Windows does.";

/// The restart, said after values were removed.
pub(crate) const RESTART_NOW: &str = "Restart Windows now: the driver holds the values it loaded \
                                      until it next loads, and GPUTuner writes no override before \
                                      Windows has been restarted.";

/// The load of the driver, said after values were removed while the
/// driver may hold them and the state offers the reload.
pub(crate) const LOAD_NOW: &str = "The driver holds what it loaded from them until it next loads, \
                                   and GPUTuner writes no override before that. Load it again \
                                   with gputuner override reload, which reloads the graphics \
                                   driver now (the screen may go black for a moment), or with the \
                                   next restart of Windows.";

/// Said after values were removed when the driver already reports the
/// factory values of the firmware image.
pub(crate) const NOTHING_HELD: &str = "The driver reports the factory values of the firmware \
                                       image, so it holds nothing of them: no reload and no \
                                       restart is needed.";

/// Said when GPUTuner's own values are in the key as well.
pub(crate) const OWN_STAY: &str = "GPUTuner's own values in the key are left alone; 'gputuner \
                                   override remove' removes those.";

/// `override remove-foreign` for `gpu`. With `delete` (`--yes`) the service
/// is asked to save and delete the values that are not GPUTuner's; without
/// it they are only shown, and nothing is sent that changes anything.
/// `named` says that the command named the GPU with `--gpu`.
pub(crate) fn run(
    source: &mut dyn Source,
    gpu: &Gpu,
    named: bool,
    delete: bool,
    json: bool,
) -> Result<String, CliError> {
    if !delete {
        return preview(source, gpu, named, json);
    }
    let reply = source
        .call(Method::RemoveForeignOverride, json!({ "gpu": gpu.id }))
        .map_err(|error| explain_change(FOREIGN_COMMAND, error))?;
    let result: RemoveForeignOverrideResult = serde_json::from_value(reply.clone()).map_err(|e| {
        CliError::Data(format!("the answer to the removal of foreign values on {}: {e}", gpu.id))
    })?;
    if json {
        return Ok(pretty(&reply));
    }
    let known = reply.get("load_needed").is_some();
    Ok(removed_with(source.name(), &gpu.label(), &result, known))
}

/// Without `--yes`: the values that are not GPUTuner's, from the state.
/// Only reads.
fn preview(
    source: &mut dyn Source,
    gpu: &Gpu,
    named: bool,
    json: bool,
) -> Result<String, CliError> {
    let reply = source.call(Method::GetOverride, json!({ "gpu": gpu.id })).map_err(explain_read)?;
    let state = state_of(&reply, &gpu.id)?;
    if let Some(why) = &state.key_error {
        return Err(CliError::Refused(format!(
            "the values in the GPU's driver key could not be read ({why}), so what 'gputuner \
             {FOREIGN_COMMAND}' would remove is not known. Nothing was changed"
        )));
    }
    let foreign: Vec<&KeyValue> = state.key_values.iter().filter(|value| !value.own).collect();
    if json {
        return Ok(pretty(&json!({ "gpu": gpu.id, "foreign": foreign })));
    }
    Ok(shown(source.name(), &gpu.label(), named.then_some(gpu.id.as_str()), &state))
}

/// The command line that removes them, with `--gpu` when the command named
/// one.
pub(crate) fn command_line(gpu: Option<&str>) -> String {
    match gpu {
        Some(gpu) => format!("gputuner {FOREIGN_COMMAND} --gpu {gpu} --yes"),
        None => format!("gputuner {FOREIGN_COMMAND} --yes"),
    }
}

/// Each value, with what it does and its bytes.
fn value_lines(out: &mut String, values: &[&KeyValue], has_map: bool, indent: &str) {
    for value in values {
        let words = key_value_words(value, has_map);
        let _ = writeln!(out, "{indent}{}: {words}", value.name);
        let _ = writeln!(out, "{indent}  bytes {}", value.data_hex);
    }
}

/// `override remove-foreign` without `--yes` on the GPU `label`, read
/// through `source`: the values that are not GPUTuner's, what `--yes` does,
/// and the command that does it; or that there is nothing to remove. `gpu`
/// is the GPU's id when the command named it.
pub fn shown(source: &str, label: &str, gpu: Option<&str>, state: &OverrideState) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override remove-foreign (source: {source})");
    let _ = writeln!(out, "\nGPU {label}");
    let foreign: Vec<&KeyValue> = state.key_values.iter().filter(|value| !value.own).collect();
    if foreign.is_empty() {
        let _ = writeln!(out, "  values in the GPU's driver key that GPUTuner did not write: none");
        let _ = writeln!(out, "\n{NOTHING_FOREIGN}");
        return out;
    }
    let _ = writeln!(
        out,
        "  values in the GPU's driver key that GPUTuner did not write ({}):",
        foreign.len()
    );
    value_lines(&mut out, &foreign, state.map.is_some(), "    ");
    let _ = writeln!(out, "\n{WHAT_YES_DOES}");
    let _ = writeln!(out, "{ANOTHER_TOOL}");
    let _ = writeln!(out, "{RESTART_AFTER}");
    if state.key_values.iter().any(|value| value.own) {
        let _ = writeln!(out, "{OWN_STAY}");
    }
    let _ = writeln!(out, "\nNothing was changed. To remove them, run from this terminal:");
    let _ = writeln!(out, "  {}", command_line(gpu));
    out
}

/// `override remove-foreign --yes` on the GPU `label`, read through
/// `source`: what was removed and the file it was saved to, the restart,
/// then the state as `override` prints it.
#[cfg(test)]
pub fn removed(source: &str, label: &str, result: &RemoveForeignOverrideResult) -> String {
    removed_with(source, label, result, true)
}

/// [`removed`], where `known` says whether the answer says if the driver
/// has to load again (`load_needed`); an older service's does not.
pub fn removed_with(
    source: &str,
    label: &str,
    result: &RemoveForeignOverrideResult,
    known: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override remove-foreign (source: {source})");
    if result.removed.is_empty() {
        let _ = writeln!(out, "{NOTHING_FOREIGN}");
    } else {
        let count = match result.removed.len() {
            1 => "1 value".to_owned(),
            many => format!("{many} values"),
        };
        let _ = writeln!(
            out,
            "Removed {count} that GPUTuner did not write from the GPU's driver key:"
        );
        let values: Vec<&KeyValue> = result.removed.iter().collect();
        value_lines(&mut out, &values, result.state.map.is_some(), "  ");
        match &result.saved_as {
            Some(file) => {
                let _ = writeln!(
                    out,
                    "They were saved first, to {file} in the service's data folder."
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "The service's answer names no file they were saved to."
                );
            }
        }
        let pending = result.state.status == gt_core::OverrideStatus::RemovalPending;
        match (result.load_needed, pending) {
            (true, true) => {
                let _ = writeln!(out, "{LOAD_NOW}");
            }
            // An older service, or an override of GPUTuner's beside them:
            // a restart of Windows, as before.
            (true, false) => {
                let _ = writeln!(out, "{RESTART_NOW}");
            }
            (false, _) if known => {
                let _ = writeln!(out, "{NOTHING_HELD}");
            }
            // An older service, which does not say: a restart, as before.
            (false, _) => {
                let _ = writeln!(out, "{RESTART_NOW}");
            }
        }
    }
    state_lines(&mut out, label, &result.state);
    let _ = writeln!(out, "\n{JSON_NOTE}");
    out
}

#[cfg(test)]
mod tests;

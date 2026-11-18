//! `gputuner override allow-unvalidated <on|off>`: the machine switch "allow
//! unvalidated overrides", through the service
//! (`set_allow_unvalidated_overrides`), and how `gputuner override` shows it.
//!
//! While the switch is on, a power ceiling may be raised on this machine
//! although no validation of it exists yet. It is a setting of the machine,
//! kept in the service's settings file, off by default; switching it needs
//! the `override` level, an elevated administrator terminal, which `main`
//! checks before it connects to anything. There is no `--direct` form and no
//! `--gpu`: only the service stores the settings, and they are the
//! machine's. Switching it off leaves an override already written alone. The
//! proof needs no switch: it raises nothing.
//!
//! This program itself changes nothing: it asks the service, and prints the
//! settings the service answers with.

use std::fmt::Write as _;

use gt_core::MachineSettings;
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::{pretty, rating_text};
use crate::source::{CliError, Source};

/// The command as the user types it, for messages.
pub const SWITCH_COMMAND: &str = "override allow-unvalidated";

/// What the switch means, said when it is switched on.
pub(crate) const ON_MEANS: &str = "\
While it is on, a power ceiling may be raised on this machine although no validation of it
exists yet. It is a setting of the machine, not of a GPU or of a user, and it stays on until
it is switched off: gputuner override allow-unvalidated off";

/// What switching it off does not do, said when it is switched off.
pub(crate) const OFF_LEAVES: &str = "\
No new power ceiling can be written on this machine while it is off. An override already
written is not touched by this: its values stay in the GPU's driver key until 'gputuner
override remove' deletes them.";

/// How the switch is shown by `gputuner override`, after its name.
pub(crate) fn state_words(switch: &Result<bool, String>) -> String {
    match switch {
        Ok(true) => "on: a power ceiling may be raised on this machine although no validation \
                     of it exists yet; to switch it off: gputuner override allow-unvalidated off"
            .to_owned(),
        Ok(false) => "off: no power ceiling can be written on this machine while it is off (the \
                      proof needs no switch); to switch it on: gputuner override \
                      allow-unvalidated on (from an elevated administrator terminal)"
            .to_owned(),
        Err(why) => format!("not known: the machine settings could not be read ({why})"),
    }
}

/// The line `gputuner override` prints about the switch.
pub(crate) fn state_line(out: &mut String, switch: &Result<bool, String>) {
    let _ = writeln!(out, "allow unvalidated overrides (this machine): {}", state_words(switch));
}

/// The settings in a reply that carries them under `settings`, typed.
fn settings_of(reply: &Value) -> Result<MachineSettings, CliError> {
    let settings = &reply["settings"];
    if !settings.is_object() {
        return Err(CliError::Data("the reply carries no settings".into()));
    }
    serde_json::from_value(settings.clone())
        .map_err(|e| CliError::Data(format!("the machine settings: {e}")))
}

/// Whether the switch is on in a `get_settings` reply, asked the way
/// `gputuner adapter` asks for the settings. Why it is not known, when the
/// reply carries no settings: the caller says so and goes on.
pub(crate) fn allowed_in(reply: &Value) -> Result<bool, String> {
    settings_of(reply).map(|s| s.allow_unvalidated_overrides).map_err(|e| e.to_string())
}

/// What the user is told when the service refuses
/// `set_allow_unvalidated_overrides`.
///
/// - `access_denied`: this account does not hold `override`; reported as a
///   terminal that is not elevated is (exit code 3).
/// - `service_not_elevated`: the service cannot store the settings.
/// - `invalid_params`, `not_available`: the service's sentence, as it is.
/// - `unknown_method`: the installed service is older than this command.
/// - A connection lost before the answer: whether the switch was changed
///   is not known.
/// - Anything else: the service's sentence and code, with where to look.
pub(crate) fn explain_switch(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::OverrideWriteServiceTooOld { method }
        }
        CliError::Service { code, message, .. } if code == "access_denied" => {
            CliError::OverrideNeedsElevation { command: SWITCH_COMMAND, said: Some(message) }
        }
        CliError::Service { code, .. } if code == "service_not_elevated" => {
            CliError::SwitchServiceNotElevated
        }
        CliError::Service { code, message, .. }
            if matches!(code.as_str(), "invalid_params" | "not_available") =>
        {
            CliError::Refused(message)
        }
        CliError::Service { code, message, .. } => {
            CliError::OverrideChangeFailed { command: SWITCH_COMMAND, code, message }
        }
        CliError::Pipe(reason) => CliError::Pipe(format!(
            "{reason}. Whether 'gputuner {SWITCH_COMMAND}' changed the setting is not known: \
             'gputuner override' shows it"
        )),
        other => other,
    }
}

/// `override allow-unvalidated on|off`: asks the service to switch it
/// (`allow` says which way), and prints what that means and the settings
/// afterwards.
pub(crate) fn run(source: &mut dyn Source, allow: bool, json: bool) -> Result<String, CliError> {
    let reply = source
        .call(Method::SetAllowUnvalidatedOverrides, json!({ "allow": allow }))
        .map_err(explain_switch)?;
    let settings = settings_of(&reply)?;
    if json {
        return Ok(pretty(&reply));
    }
    Ok(switched(source.name(), allow, &reply["settings"], &settings))
}

/// What `override allow-unvalidated` prints, read through `source`: what
/// was asked, what the switch now is and means, and the settings the
/// service answered with (`raw` as it came, `settings` typed). The reply is
/// the truth: when it does not show what was asked, that is said.
pub fn switched(source: &str, asked: bool, raw: &Value, settings: &MachineSettings) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner allow unvalidated overrides (source: {source})");
    let now = settings.allow_unvalidated_overrides;
    let word = |on: bool| if on { "on" } else { "off" };
    if now == asked {
        let _ = writeln!(out, "Switched {} for this machine.", word(now));
    } else {
        let _ = writeln!(
            out,
            "The service was asked to switch it {}, but its settings say it is {}.",
            word(asked),
            word(now)
        );
    }
    let _ = writeln!(out, "{}", if now { ON_MEANS } else { OFF_LEAVES });
    let _ = writeln!(out, "\nSettings of this machine now:");
    let _ = writeln!(out, "  allow unvalidated overrides: {}", word(now));
    let rating = rating_text(&raw["adapter_rating_mw"], &Value::Null);
    let _ = writeln!(out, "  adapter rating: {rating}");
    out
}

#[cfg(test)]
mod tests;

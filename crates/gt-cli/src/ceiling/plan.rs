//! `gputuner override plan`: what a power-ceiling override would write, and
//! what stands in the way. It only reads, needs no elevation and changes
//! nothing.
//!
//! - `override plan --proof` plans the proof.
//! - `override plan [--power <watts>] [--core-amps <amperes>]
//!   [--input-amps <amperes>] [--acknowledge <warning>]...` plans ceilings,
//!   with at least one of the three values.
//!
//! Through the service it asks `plan_override`; with `--direct` the
//! in-process engine makes the plan from what it can read, and stores
//! nothing. `--json` prints the plan as it came.

use gt_core::{OverridePlan, OverrideRequest, OverrideWarningId, PlanBlockerId};
use gt_ipc::Method;
use serde_json::json;

use super::state_of;
use crate::commands::pretty;
use crate::source::{CliError, Source, DIRECT};
use crate::tune::words::{parse_amperes, parse_watts};
use crate::tune::Gpu;
use crate::usage;

pub(crate) mod text;

/// The command as the user types it, for messages.
pub const PLAN_COMMAND: &str = "override plan";

/// The example the messages of `override plan` give.
const EXAMPLE: &str = "for example: gputuner override plan --power 200";

/// The options of `override plan` that take a value, with what each takes,
/// in the order the usage text lists them.
const VALUE_OPTIONS: [(&str, &str); 3] = [
    ("--power", "the power ceiling in watts"),
    ("--core-amps", "the core rail ceiling in amperes"),
    ("--input-amps", "the board input current ceiling in amperes"),
];

/// The option that names a warning to acknowledge.
const ACKNOWLEDGE: &str = "--acknowledge";

/// The option that asks for the proof.
const PROOF: &str = "--proof";

/// The option of `override apply` that writes what it plans.
const YES: &str = "--yes";

/// What is said when `--yes` was given to a command that does not take it.
pub(crate) const YES_ONLY: &str = "--yes applies only to 'override apply', 'override reload', \
                                   'override remove --now', 'override remove --offline' and \
                                   'override remove-foreign'";

/// The option of `override apply` and `override remove` that reloads the
/// graphics driver once the write or the removal has succeeded.
pub(crate) const NOW: &str = "--now";

/// What is said when `--now` was given to a command that does not take it.
pub(crate) const NOW_ONLY: &str = "--now applies only to 'override apply' and 'override remove'; \
                                   'override reload' reloads the graphics driver by itself";

/// The option of `override remove` that deletes without the service.
pub(crate) const OFFLINE: &str = "--offline";

/// The option of `override remove --offline` that deletes every
/// `romOverride` value of every NVIDIA adapter.
pub(crate) const ALL: &str = "--all";

/// The options of `override plan` and `override apply` as they were typed,
/// before they are read: the request, and `--yes`, which belongs to
/// `override apply`, `override remove --offline` and `override
/// remove-foreign` alone; also `--offline`
/// and `--all`, which belong to `override remove`. They are gathered
/// wherever they stand on the command line and read once the command is
/// known.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PlanOptions<'a> {
    /// `--offline` was given.
    offline: bool,
    /// `--all` was given.
    all: bool,
    /// `--proof` was given.
    proof: bool,
    /// The text given for each of [`VALUE_OPTIONS`], in its order.
    values: [Option<&'a str>; VALUE_OPTIONS.len()],
    /// The warnings named with `--acknowledge`, as typed, in order.
    acknowledged: Vec<&'a str>,
    /// The first of the request's options that was given, for the message
    /// that says they belong to `override plan` and `override apply`.
    first: Option<&'static str>,
    /// `--yes` was given.
    yes: bool,
    /// `--now` was given.
    now: bool,
}

impl<'a> PlanOptions<'a> {
    /// Takes `arg` when it is an option of `override plan` or `override
    /// apply`, with its value written after `=` or, when not, taken from
    /// `next`. Returns whether it was one. A value option needs a value,
    /// which is never another option, and may be given once;
    /// `--acknowledge` may be given several times; `--proof` and `--yes`
    /// take no value.
    pub fn take(
        &mut self,
        arg: &'a str,
        next: impl FnOnce() -> Option<&'a str>,
    ) -> Result<bool, CliError> {
        let (name, written) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg, None),
        };
        let flags = [
            (YES, &mut self.yes),
            (OFFLINE, &mut self.offline),
            (ALL, &mut self.all),
            (NOW, &mut self.now),
        ];
        for (flag, set) in flags {
            if name == flag {
                if written.is_some() {
                    return Err(usage(format!("{flag} takes no value")));
                }
                *set = true;
                return Ok(true);
            }
        }
        if name == PROOF {
            if written.is_some() {
                return Err(usage("--proof takes no value"));
            }
            self.proof = true;
            self.first.get_or_insert(PROOF);
            return Ok(true);
        }
        let is_plan_option = name == ACKNOWLEDGE
            || VALUE_OPTIONS.iter().any(|(option, _)| *option == name);
        if !is_plan_option {
            return Ok(false);
        }
        // The value written after `=`, or else the next argument; never
        // another option.
        let value = match written {
            Some(written) => Some(written),
            None => next(),
        }
        .filter(|value| !value.is_empty() && !value.starts_with('-'));
        if name == ACKNOWLEDGE {
            let Some(warning) = value else {
                return Err(usage(format!(
                    "--acknowledge needs the name of a warning (use: {})",
                    warning_names()
                )));
            };
            self.acknowledged.push(warning);
            self.first.get_or_insert(ACKNOWLEDGE);
            return Ok(true);
        }
        let Some(index) = VALUE_OPTIONS.iter().position(|(option, _)| *option == name) else {
            return Ok(false);
        };
        let (option, what) = VALUE_OPTIONS[index];
        let Some(text) = value else {
            return Err(usage(format!("{option} needs {what} ({EXAMPLE})")));
        };
        if self.values[index].replace(text).is_some() {
            return Err(usage(format!("{option} was given more than once")));
        }
        self.first.get_or_insert(option);
        Ok(true)
    }

    /// Whether `--yes` was given.
    pub fn yes(&self) -> bool {
        self.yes
    }

    /// Whether `--yes` was given, and takes it away from these options:
    /// for `budget`, which reads it itself.
    pub fn take_yes(&mut self) -> bool {
        std::mem::take(&mut self.yes)
    }

    /// Whether `--now` was given.
    pub fn now(&self) -> bool {
        self.now
    }

    /// Whether `--offline` was given.
    pub fn offline(&self) -> bool {
        self.offline
    }

    /// Whether `--all` was given.
    pub fn all(&self) -> bool {
        self.all
    }

    /// What is wrong when these options were given to a command they do not
    /// belong to: the request's options belong to `override plan` and
    /// `override apply`, `--yes` to `override apply`, `override reload`,
    /// `override remove-foreign` and `override remove` (which takes it only
    /// with `--now` or `--offline`, as [`super::parse`] says),
    /// `--offline` and `--all` to `override remove`, and `--now` to
    /// `override apply` and `override remove`. `action` is the
    /// word after `override`, and `None` for any other command or for
    /// `override` alone. `None` when nothing is out of place.
    pub fn misplaced(&self, action: Option<&str>) -> Option<String> {
        let takes_request = matches!(action, Some("plan" | "apply"));
        if let (Some(option), false) = (self.first, takes_request) {
            return Some(format!("{option} applies only to 'override plan' and 'override apply'"));
        }
        let remove = action == Some("remove");
        if self.offline && !remove {
            return Some(format!("{OFFLINE} applies only to 'override remove'"));
        }
        if self.all && !remove {
            return Some(format!("{ALL} applies only to 'override remove --offline'"));
        }
        if self.yes && !matches!(action, Some("apply" | "remove" | "remove-foreign" | "reload")) {
            return Some(YES_ONLY.to_owned());
        }
        if self.now && !matches!(action, Some("apply" | "remove")) {
            return Some(NOW_ONLY.to_owned());
        }
        None
    }

    /// The request these options make for `command` (`override plan` or
    /// `override apply`, for the messages). The proof, or at least one value;
    /// never both. Every value must be of its form and every warning one
    /// this build knows; anything else is a usage error. Whether a value
    /// is one the GPU takes is for the service to say.
    pub(crate) fn request(&self, command: &str) -> Result<OverrideRequest, CliError> {
        let given: Vec<&str> = VALUE_OPTIONS
            .iter()
            .zip(self.values)
            .filter_map(|((option, _), typed)| typed.map(|_| *option))
            .collect();
        if self.proof {
            if !given.is_empty() {
                return Err(usage(format!(
                    "--proof cannot be given together with {}: the proof raises nothing, so it \
                     names no ceiling",
                    given.join(" or ")
                )));
            }
            if !self.acknowledged.is_empty() {
                return Err(usage(
                    "--acknowledge goes with a ceiling: the proof raises nothing and passes no \
                     soft limit",
                ));
            }
            return Ok(OverrideRequest::proof());
        }
        if given.is_empty() {
            return Err(usage(format!(
                "{command} needs --proof, or at least one of --power <watts>, --core-amps \
                 <amperes> and --input-amps <amperes> (for example: gputuner {command} --power \
                 200)"
            )));
        }
        let [power, core, input] = self.values;
        let read = |index: usize, typed: Option<&str>, parse: fn(&str) -> Option<u32>| {
            let Some(text) = typed else { return Ok(None) };
            let (option, what) = VALUE_OPTIONS[index];
            parse(text).map(Some).ok_or_else(|| {
                let such = if index == 0 { "200 or 200.5" } else { "180 or 12.4" };
                usage(format!(
                    "'{text}' is not {what} for {option}: give a number above 0 with at most \
                     three decimals, such as {such} ({EXAMPLE})"
                ))
            })
        };
        Ok(OverrideRequest {
            proof: false,
            power_ceiling_mw: read(0, power, parse_watts)?,
            core_rail_ceiling_ma: read(1, core, parse_amperes)?,
            input_current_ceiling_ma: read(2, input, parse_amperes)?,
            acknowledged: self.warnings()?,
        })
    }

    /// The warnings named with `--acknowledge`, each once, in the order
    /// they were first named. A name this build does not know is a usage
    /// error that lists the names.
    fn warnings(&self) -> Result<Vec<OverrideWarningId>, CliError> {
        let mut known = Vec::new();
        for typed in &self.acknowledged {
            let found = OverrideWarningId::ALL.into_iter().find(|id| id.as_str() == *typed);
            let Some(id) = found else {
                return Err(usage(format!(
                    "'{typed}' is not a warning --acknowledge knows (use: {})",
                    warning_names()
                )));
            };
            if !known.contains(&id) {
                known.push(id);
            }
        }
        Ok(known)
    }
}

/// The wire names of the warnings, joined by commas.
fn warning_names() -> String {
    OverrideWarningId::ALL.map(OverrideWarningId::as_str).join(", ")
}

/// What the user is told when the service refuses `plan_override`.
///
/// - `unknown_method`: the installed service is older than this command.
/// - `invalid_params`, `out_of_range`, `not_found`: a request the service
///   refused (a ceiling not above the factory maximum or not in whole
///   watts, a GPU it does not know), with its sentence as it is.
/// - Anything else stays what it was.
pub(crate) fn explain_plan(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::PlanServiceTooOld { method }
        }
        CliError::Service { code, message, .. }
            if matches!(code.as_str(), "invalid_params" | "out_of_range" | "not_found") =>
        {
            CliError::Refused(message)
        }
        other => other,
    }
}

/// In direct mode, what the in-process engine is missing for a plan that
/// has no map: no firmware image at all, or one that gives no map. `None`
/// when the state says there is a map after all.
fn direct_missing(source: &mut dyn Source, gpu: &Gpu) -> Option<String> {
    let state = source
        .call(Method::GetOverride, json!({ "gpu": gpu.id }))
        .and_then(|reply| state_of(&reply, &gpu.id));
    match state {
        Ok(state) if state.map.is_some() => None,
        Ok(state) if state.image.is_none() => Some(text::DIRECT_NO_IMAGE.to_owned()),
        Ok(state) => Some(match state.no_map_reason {
            Some(why) => format!("{} ({why})", text::DIRECT_NO_MAP),
            None => text::DIRECT_NO_MAP.to_owned(),
        }),
        Err(error) => Some(format!("{} ({error})", text::DIRECT_UNKNOWN)),
    }
}

/// `override plan` for `gpu`: asks for the plan of `request` and prints it.
/// Only reads. The exit code is 0 whenever a plan was printed, whether or
/// not it could be applied.
pub(crate) fn run(
    source: &mut dyn Source,
    gpu: &Gpu,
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
    let no_map = plan.blockers.iter().any(|blocker| blocker.id == PlanBlockerId::NoMap);
    let missing = if source.name() == DIRECT && no_map {
        direct_missing(source, gpu)
    } else {
        None
    };
    Ok(text::plan(source.name(), &gpu.label(), request, &plan, missing.as_deref()))
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
pub(crate) mod text_tests;

//! `gputuner override`: the power-ceiling override's state, and handing a
//! firmware image over.
//!
//! - `override [--gpu <id>]` prints, for each GPU, the override's state
//!   (`get_override`, or the in-process engine's `Engine::override_state`):
//!   what this app has done, the firmware image, the factory values of the
//!   map, and the values in the GPU's driver key. It only reads.
//! - `override image <file> [--gpu <id>]` reads one file the user names and
//!   hands it to the service (`put_firmware_image`, in pieces), which needs
//!   the `override` level: an elevated administrator. With `--direct` the
//!   in-process engine builds the map from it and nothing is stored.
//! - `override plan ... [--gpu <id>]` asks what a request would write and
//!   what stands in the way (`plan_override`; see [`plan`]). It only reads.
//! - `override apply ... [--yes] [--gpu <id>]` takes the same request.
//!   Without `--yes` it only plans, and says what to do if the machine
//!   does not come back; with `--yes` it asks the service to write it
//!   (`apply_override`; see [`apply`]). Needs the `override` level.
//! - `override remove [--gpu <id>]` asks the service to delete this app's
//!   values (`remove_override`; see [`remove`]). Needs the `override` level.
//!
//! `--json` prints `{"gpus": [ ... ]}`, one `get_override` state per GPU,
//! for `override` and `override image`; for `override plan`, and for
//! `override apply` without `--yes`, the plan; for `override apply --yes`
//! and `override remove`, the service's result as it came.
//!
//! This program writes nothing to hardware, the driver or the registry
//! itself: only the service writes, when `override apply --yes` or
//! `override remove` asks it to. Nothing here knows a firmware format: what
//! an image gives is the backend's answer, printed as it came.

use std::path::PathBuf;

use gt_core::{OverrideRequest, OverrideState};
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::{chosen, gpus_of, the_one, Gpu};
use crate::usage;

pub(crate) mod apply;
pub(crate) mod check;
pub(crate) mod image;
pub(crate) mod plan;
pub(crate) mod remove;
pub(crate) mod text;

pub use plan::PlanOptions;

/// The command as the user types it, for messages.
pub const IMAGE_COMMAND: &str = "override image";

/// What `override` should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Print the override's state.
    Show,
    /// Hand the firmware image in this file over.
    Image(PathBuf),
    /// Print what this request would write, and what stands in the way.
    Plan(OverrideRequest),
    /// Write this request, when `write` (`--yes`) says so; otherwise only
    /// print its plan and what to do if the machine does not come back.
    Apply {
        /// What to write.
        request: OverrideRequest,
        /// `--yes` was given: the service is asked to write it.
        write: bool,
    },
    /// Delete this app's override values.
    Remove,
}

/// An `override` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Override {
    /// What to do.
    pub action: Action,
    /// The GPU named with `--gpu`. Without it, showing covers every GPU, and
    /// every other action goes to the machine's only GPU.
    pub gpu: Option<String>,
}

impl Override {
    /// The command as the user types it, when it needs the `override` level
    /// of the service (an elevated administrator): `override image`,
    /// `override apply` (also without `--yes`: it is the same command, run
    /// from the terminal that would write it) and `override remove`. `None`
    /// for a command that only reads.
    pub fn override_command(&self) -> Option<&'static str> {
        match self.action {
            Action::Image(_) => Some(IMAGE_COMMAND),
            Action::Apply { .. } => Some(apply::APPLY_COMMAND),
            Action::Remove => Some(remove::REMOVE_COMMAND),
            Action::Show | Action::Plan(_) => None,
        }
    }

    /// Whether the command needs the `override` level: an elevated
    /// administrator, when it goes to the service.
    pub fn needs_override(&self) -> bool {
        self.override_command().is_some()
    }

    /// The command as the user types it, when it has no `--direct` form:
    /// `override apply` and `override remove`, which only the service
    /// carries out.
    pub fn service_only(&self) -> Option<&'static str> {
        match self.action {
            Action::Apply { .. } | Action::Remove => self.override_command(),
            _ => None,
        }
    }
}

/// Parses what follows `override`. `gpu` is the value of `--gpu`, if it was
/// given, and `options` are the options of `override plan` and `override
/// apply`, which belong to them alone (`--yes` to `override apply` alone).
pub fn parse(
    words: &[&str],
    gpu: Option<&str>,
    options: &PlanOptions<'_>,
) -> Result<Override, CliError> {
    if let Some(misplaced) = options.misplaced(words.first().copied()) {
        return Err(usage(misplaced));
    }
    let action = match words {
        [] => Action::Show,
        ["plan"] => Action::Plan(options.request(plan::PLAN_COMMAND)?),
        ["plan", ..] => return Err(usage("too many arguments for 'override plan'")),
        ["apply"] => Action::Apply {
            request: options.request(apply::APPLY_COMMAND)?,
            write: options.yes(),
        },
        ["apply", ..] => return Err(usage("too many arguments for 'override apply'")),
        ["remove"] => Action::Remove,
        ["remove", ..] => return Err(usage("too many arguments for 'override remove'")),
        ["image"] => {
            return Err(usage(
                "override image needs the firmware image file (for example: gputuner override \
                 image C:\\firmware.rom)",
            ))
        }
        ["image", file] => Action::Image(PathBuf::from(file)),
        ["image", ..] => return Err(usage("too many arguments for 'override image'")),
        [other, ..] => {
            return Err(usage(format!(
                "unknown override action '{other}' (use: image <file>, plan, apply, remove)"
            )))
        }
    };
    Ok(Override { action, gpu: gpu.map(str::to_owned) })
}

/// What the user is told when the service refuses `get_override`. A service
/// that does not know the method is older than this command, which is said,
/// never covered by a silent fallback. Everything else stays what it was.
pub(crate) fn explain_read(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::OverrideServiceTooOld { method }
        }
        other => other,
    }
}

/// One GPU as `override` shows it.
pub(crate) struct Shown {
    /// The GPU's id, with its name after it when there is one.
    pub label: String,
    /// The override's state, typed.
    pub state: OverrideState,
}

/// The state in a reply that carries one under `state`, typed. `gpu` names
/// the GPU in the message when it does not.
pub(crate) fn state_of(reply: &Value, gpu: &str) -> Result<OverrideState, CliError> {
    serde_json::from_value(reply["state"].clone())
        .map_err(|e| CliError::Data(format!("the power-ceiling override state of {gpu}: {e}")))
}

/// Runs an `override` command against `source` and returns the text to
/// print. The GPUs are read first, so that a GPU id that is wrong or
/// missing is refused before anything else is asked or sent.
pub fn run(source: &mut dyn Source, command: &Override, json: bool) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let gpus = gpus_of(&system);
    let wanted = command.gpu.as_deref();
    match &command.action {
        Action::Show => show(source, &chosen(gpus, wanted)?, json),
        Action::Image(path) => {
            let gpu = the_one(gpus, wanted, IMAGE_COMMAND)?;
            image::run(source, &gpu, path, json)
        }
        Action::Plan(request) => {
            let gpu = the_one(gpus, wanted, plan::PLAN_COMMAND)?;
            plan::run(source, &gpu, request, json)
        }
        Action::Apply { request, write } => {
            let gpu = the_one(gpus, wanted, apply::APPLY_COMMAND)?;
            apply::run(source, &gpu, wanted.is_some(), request, *write, json)
        }
        Action::Remove => {
            let gpu = the_one(gpus, wanted, remove::REMOVE_COMMAND)?;
            remove::run(source, &gpu, json)
        }
    }
}

/// `override`: the state of each of `gpus`. Only reads.
fn show(source: &mut dyn Source, gpus: &[Gpu], json: bool) -> Result<String, CliError> {
    let mut states = Vec::new();
    let mut shown = Vec::new();
    for gpu in gpus {
        let reply =
            source.call(Method::GetOverride, json!({ "gpu": gpu.id })).map_err(explain_read)?;
        let state = state_of(&reply, &gpu.id)?;
        states.push(reply["state"].clone());
        shown.push(Shown { label: gpu.label(), state });
    }
    if json {
        return Ok(pretty(&json!({ "gpus": states })));
    }
    Ok(text::show(source.name(), &shown))
}

#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod text_tests;

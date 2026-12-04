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
//! - `override image [--gpu <id>]`, with no file, asks the service to read
//!   the firmware image from the driver itself and keep it
//!   (`read_firmware_image`; see [`image::read`]). Needs the `override`
//!   level, like the file; it has no `--direct` form: only the service reads
//!   the image, and the file stays the other way in.
//! - `override plan ... [--gpu <id>]` asks what a request would write and
//!   what stands in the way (`plan_override`; see [`plan`]). It only reads.
//! - `override apply ... [--yes] [--gpu <id>]` takes the same request.
//!   Without `--yes` it only plans, and says what to do if the machine
//!   does not come back; with `--yes` it asks the service to write it
//!   (`apply_override`; see [`apply`]). Needs the `override` level.
//! - `override remove [--gpu <id>]` asks the service to delete this app's
//!   values (`remove_override`; see [`remove`]). Needs the `override` level.
//! - `override reload [--yes] [--gpu <id>]` asks the service to reload the
//!   graphics driver (`reload_driver`) and waits for what came of it; without
//!   `--yes` it only shows the state and what a reload does. `--now` on
//!   `override apply` and `override remove` does the same after the write or
//!   the removal (see [`reload`]). Needs the `override` level.
//! - `override remove --offline [--all] [--yes]` deletes them without the
//!   service, from an elevated administrator terminal (see [`offline`]). It
//!   never goes through a [`Source`]: `main` sends it to [`offline::run`]
//!   before any is opened. Without `--yes` it only reads.
//! - `override remove-foreign [--yes] [--gpu <id>]` deals with the values in
//!   the key that this app did not write, another tool's. Without `--yes` it
//!   only reads and shows them; with `--yes` it asks the service to save them
//!   to a file in its data folder and delete them (`remove_foreign_override`;
//!   see [`foreign`]). Needs the `override` level.
//! - `override keep [--gpu <id>]` asks the service to keep the override
//!   that is on trial (`keep_override`; see [`keep`]). Needs the `override`
//!   level.
//! - `override allow-unvalidated <on|off>` asks the service to switch "allow
//!   unvalidated overrides" for the machine (`set_allow_unvalidated_overrides`;
//!   see [`switch`]). Needs the `override` level; takes no `--gpu`.
//!
//! `override` also shows whether "allow unvalidated overrides" is on, asked
//! with `get_settings`; settings that cannot be read are said to be so, and
//! the rest is shown all the same.
//!
//! `--json` prints `{"gpus": [ ... ], "settings": ..., "settings_error": ...}`
//! for `override` (one `get_override` state per GPU, and the machine settings
//! or why they could not be read) and `{"gpus": [ ... ]}` for `override
//! image <file>`; `{"gpus": [ ... ], "read": ...}` for `override image`
//! without a file, the state and whether this request read the image; for
//! `override plan`, and for `override apply` without `--yes`,
//! the plan; for `override remove-foreign` without `--yes`, `{"gpu": ...,
//! "foreign": [ ... ]}`, the values it would remove; for `override apply
//! --yes`, `override remove`, `override remove-foreign --yes`, `override
//! keep` and `override allow-unvalidated`, the service's result as it came;
//! for `override reload` and `override remove --now` without `--yes`,
//! `{"state": ..., "utilisation": ..., "utilisation_error": ...}`; for
//! `override reload --yes` and `--now --yes`, `{"steps": [ ... ],
//! "outcome": ..., "state": ...}`: each step's result as it came, how the
//! last one ended by name, and the state it ended at.
//!
//! This program writes nothing to hardware, the driver, the registry or the
//! settings itself, but for `override remove --offline --yes`: otherwise
//! only the service writes, when `override apply --yes`, `override remove`,
//! `override remove-foreign --yes`, `override keep` or `override
//! allow-unvalidated` asks it to, and only the service restarts the display
//! adapter, when `override reload --yes` or `--now --yes` asks it to.
//! Nothing here
//! knows a firmware format: what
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
pub(crate) mod foreign;
pub(crate) mod image;
pub(crate) mod keep;
pub(crate) mod offline;
pub(crate) mod plan;
pub(crate) mod reload;
pub(crate) mod remove;
pub(crate) mod switch;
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
    /// Ask the service to read the firmware image from the driver itself.
    ReadImage,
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
    /// `override apply --now`: write this request and then reload the
    /// graphics driver at once and wait for what came of it, when `write`
    /// (`--yes`) says so; otherwise only print its plan and what the reload
    /// does. For the proof, the whole proof: write, reload, check, remove,
    /// reload, check.
    ApplyNow {
        /// What to write.
        request: OverrideRequest,
        /// `--yes` was given.
        write: bool,
    },
    /// Delete this app's override values.
    Remove,
    /// `override remove --now`: delete this app's values and then reload
    /// the graphics driver at once and wait for what came of it, when `yes`
    /// (`--yes`) says so; otherwise only show the state and what that does.
    RemoveNow {
        /// `--yes` was given.
        yes: bool,
    },
    /// `override reload`: reload the graphics driver and wait for what came
    /// of it, when `yes` (`--yes`) says so; otherwise only show the state and
    /// what a reload does.
    Reload {
        /// `--yes` was given.
        yes: bool,
    },
    /// Delete override values without the service (`--offline`): this
    /// app's, or with `all` (`--all`) every one of every NVIDIA adapter;
    /// only with `delete` (`--yes`), and otherwise only look.
    RemoveOffline {
        /// `--all` was given.
        all: bool,
        /// `--yes` was given.
        delete: bool,
    },
    /// Delete the values in the key that this app did not write, after the
    /// service has saved them, when `delete` (`--yes`) says so; otherwise
    /// only show them.
    RemoveForeign {
        /// `--yes` was given: the service is asked to save and delete them.
        delete: bool,
    },
    /// Keep the override that is on trial.
    Keep,
    /// Switch "allow unvalidated overrides" for this machine on (`true`) or
    /// off.
    AllowUnvalidated(bool),
}

/// An `override` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Override {
    /// What to do.
    pub action: Action,
    /// The GPU named with `--gpu`. Without it, showing covers every GPU, and
    /// every other action goes to the machine's only GPU. Always `None` for
    /// the machine switch, which is about no GPU.
    pub gpu: Option<String>,
}

impl Override {
    /// The command as the user types it, when it needs the `override` level
    /// of the service (an elevated administrator): `override image`,
    /// `override apply` (also without `--yes`: it is the same command, run
    /// from the terminal that would write it), `override remove`, `override
    /// remove-foreign` (also without `--yes`, for the same reason), `override
    /// keep` and `override allow-unvalidated`. `None` for a command that
    /// only reads, and for `override remove --offline`, which goes to no
    /// service and checks the terminal's rights itself.
    pub fn override_command(&self) -> Option<&'static str> {
        match self.action {
            Action::Image(_) | Action::ReadImage => Some(IMAGE_COMMAND),
            Action::Apply { .. } | Action::ApplyNow { .. } => Some(apply::APPLY_COMMAND),
            Action::Remove | Action::RemoveNow { .. } => Some(remove::REMOVE_COMMAND),
            Action::Reload { .. } => Some(reload::RELOAD_COMMAND),
            Action::RemoveForeign { .. } => Some(foreign::FOREIGN_COMMAND),
            Action::Keep => Some(keep::KEEP_COMMAND),
            Action::AllowUnvalidated(_) => Some(switch::SWITCH_COMMAND),
            Action::Show | Action::Plan(_) | Action::RemoveOffline { .. } => None,
        }
    }

    /// `(all, delete)` for `override remove --offline`, which `main` runs
    /// without any source; `None` for every other command.
    pub fn offline(&self) -> Option<(bool, bool)> {
        match self.action {
            Action::RemoveOffline { all, delete } => Some((all, delete)),
            _ => None,
        }
    }

    /// Whether the command needs the `override` level: an elevated
    /// administrator, when it goes to the service.
    pub fn needs_override(&self) -> bool {
        self.override_command().is_some()
    }

    /// The command as the user types it, when it has no `--direct` form:
    /// `override image` without a file (only the service reads the image
    /// from the driver), `override apply`, `override remove`, `override
    /// remove-foreign`, `override keep` and `override allow-unvalidated`,
    /// which only the service carries out.
    pub fn service_only(&self) -> Option<&'static str> {
        match self.action {
            Action::ReadImage
            | Action::Apply { .. }
            | Action::ApplyNow { .. }
            | Action::Remove
            | Action::RemoveNow { .. }
            | Action::Reload { .. }
            | Action::RemoveForeign { .. }
            | Action::Keep
            | Action::AllowUnvalidated(_) => self.override_command(),
            _ => None,
        }
    }

    /// Whether the command reloads the graphics driver, or would with
    /// `--yes`: `override reload`, and `--now` on `override apply` and
    /// `override remove`. `gputuner --direct` has no service and reloads
    /// nothing.
    pub fn reloads(&self) -> bool {
        matches!(
            self.action,
            Action::ApplyNow { .. } | Action::RemoveNow { .. } | Action::Reload { .. }
        )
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
        ["apply"] => {
            let (request, write) = (options.request(apply::APPLY_COMMAND)?, options.yes());
            if options.now() {
                Action::ApplyNow { request, write }
            } else {
                Action::Apply { request, write }
            }
        }
        ["apply", ..] => return Err(usage("too many arguments for 'override apply'")),
        ["remove"] => remove_action(gpu, options)?,
        ["remove", ..] => return Err(usage("too many arguments for 'override remove'")),
        ["reload"] => Action::Reload { yes: options.yes() },
        ["reload", ..] => return Err(usage("too many arguments for 'override reload'")),
        ["remove-foreign"] => Action::RemoveForeign { delete: options.yes() },
        ["remove-foreign", ..] => {
            return Err(usage("too many arguments for 'override remove-foreign'"))
        }
        ["keep"] => Action::Keep,
        ["keep", ..] => return Err(usage("too many arguments for 'override keep'")),
        ["allow-unvalidated"] => {
            return Err(usage(
                "override allow-unvalidated needs on or off (for example: gputuner override \
                 allow-unvalidated on)",
            ))
        }
        ["allow-unvalidated", word] => Action::AllowUnvalidated(match *word {
            "on" => true,
            "off" => false,
            other => {
                return Err(usage(format!(
                    "'{other}' is not on or off (for example: gputuner override allow-unvalidated \
                     on)"
                )))
            }
        }),
        ["allow-unvalidated", ..] => {
            return Err(usage("too many arguments for 'override allow-unvalidated'"))
        }
        ["image"] => Action::ReadImage,
        ["image", file] => Action::Image(PathBuf::from(file)),
        ["image", ..] => return Err(usage("too many arguments for 'override image'")),
        [other, ..] => {
            return Err(usage(format!(
                "unknown override action '{other}' (use: image [<file>], plan, apply, remove, \
                 remove-foreign, keep, reload, allow-unvalidated <on|off>)"
            )))
        }
    };
    if let (Action::AllowUnvalidated(_), Some(_)) = (&action, gpu) {
        return Err(usage(format!(
            "--gpu does not apply to '{}': it is a setting of the whole machine",
            switch::SWITCH_COMMAND
        )));
    }
    Ok(Override { action, gpu: gpu.map(str::to_owned) })
}

/// `override remove`, with `--offline`, `--all` and `--yes` as given:
/// `--all` and `--yes` go only with `--offline`, and `--offline` takes no
/// `--gpu`, because it looks at every NVIDIA adapter in the registry.
fn remove_action(gpu: Option<&str>, options: &PlanOptions<'_>) -> Result<Action, CliError> {
    if !options.offline() {
        if options.all() {
            return Err(usage(
                "--all goes only with --offline: gputuner override remove --offline --all",
            ));
        }
        if options.now() {
            return Ok(Action::RemoveNow { yes: options.yes() });
        }
        if options.yes() {
            return Err(usage(
                "--yes goes with 'override remove' only together with --now or --offline; the \
                 service's removal alone asks for no --yes",
            ));
        }
        return Ok(Action::Remove);
    }
    if options.now() {
        return Err(usage(format!(
            "--now does not go with --offline: '{}' works on the registry without the service, \
             and only the service reloads the graphics driver. Restart Windows afterwards",
            offline::OFFLINE_COMMAND
        )));
    }
    if gpu.is_some() {
        return Err(usage(format!(
            "--gpu does not apply to '{}': it looks at every NVIDIA adapter in the registry",
            offline::OFFLINE_COMMAND
        )));
    }
    Ok(Action::RemoveOffline { all: options.all(), delete: options.yes() })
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
/// missing is refused before anything else is asked or sent; the machine
/// switch is about no GPU and asks nothing first.
pub fn run(source: &mut dyn Source, command: &Override, json: bool) -> Result<String, CliError> {
    run_in(source, command, json, &mut reload::wait::Service::new())
}

/// [`run`], with `world` for what a reload of the graphics driver waits
/// on: connecting to the service again, and the clock.
pub(crate) fn run_in(
    source: &mut dyn Source,
    command: &Override,
    json: bool,
    world: &mut dyn reload::wait::World,
) -> Result<String, CliError> {
    if let Action::AllowUnvalidated(allow) = command.action {
        return switch::run(source, allow, json);
    }
    let system = source.call(Method::GetSystem, json!({}))?;
    let gpus = gpus_of(&system);
    let wanted = command.gpu.as_deref();
    match &command.action {
        Action::Show => show(source, &chosen(gpus, wanted)?, json),
        Action::Image(path) => {
            let gpu = the_one(gpus, wanted, IMAGE_COMMAND)?;
            image::run(source, &gpu, path, json)
        }
        Action::ReadImage => {
            let gpu = the_one(gpus, wanted, IMAGE_COMMAND)?;
            image::read(source, &gpu, json)
        }
        Action::Plan(request) => {
            let gpu = the_one(gpus, wanted, plan::PLAN_COMMAND)?;
            plan::run(source, &gpu, request, json)
        }
        Action::Apply { request, write } => {
            let gpu = the_one(gpus, wanted, apply::APPLY_COMMAND)?;
            apply::run(source, &gpu, wanted.is_some(), request, *write, json)
        }
        Action::ApplyNow { request, write } => {
            let gpu = the_one(gpus, wanted, apply::APPLY_COMMAND)?;
            let asked = reload::Asked { gpu: &gpu, named: wanted.is_some(), json };
            reload::now::apply(source, world, &asked, request, *write)
        }
        Action::Remove => {
            let gpu = the_one(gpus, wanted, remove::REMOVE_COMMAND)?;
            remove::run(source, &gpu, json)
        }
        Action::RemoveNow { yes } => {
            let gpu = the_one(gpus, wanted, remove::REMOVE_COMMAND)?;
            let asked = reload::Asked { gpu: &gpu, named: wanted.is_some(), json };
            reload::now::remove(source, world, &asked, *yes)
        }
        Action::Reload { yes } => {
            let gpu = the_one(gpus, wanted, reload::RELOAD_COMMAND)?;
            let asked = reload::Asked { gpu: &gpu, named: wanted.is_some(), json };
            reload::run(source, world, &asked, *yes)
        }
        Action::RemoveForeign { delete } => {
            let gpu = the_one(gpus, wanted, foreign::FOREIGN_COMMAND)?;
            foreign::run(source, &gpu, wanted.is_some(), *delete, json)
        }
        Action::Keep => {
            let gpu = the_one(gpus, wanted, keep::KEEP_COMMAND)?;
            keep::run(source, &gpu, json)
        }
        Action::AllowUnvalidated(allow) => switch::run(source, *allow, json),
        // `main` runs it before any source is opened; it never gets here.
        Action::RemoveOffline { .. } => Err(CliError::Data(format!(
            "'{}' does not go through the service or the in-process engine",
            offline::OFFLINE_COMMAND
        ))),
    }
}

/// `override`: the state of each of `gpus`, then whether "allow
/// unvalidated overrides" is on for the machine. Only reads. Settings that
/// cannot be read cost nothing else; with no GPU they are not asked for.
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
    let settings = if gpus.is_empty() {
        None
    } else {
        Some(source.call(Method::GetSettings, json!({})).map_err(|e| e.to_string()))
    };
    if json {
        let (settings, error) = match settings {
            None => (Value::Null, Value::Null),
            Some(Ok(reply)) => (reply["settings"].clone(), Value::Null),
            Some(Err(why)) => (Value::Null, Value::String(why)),
        };
        let out = json!({ "gpus": states, "settings": settings, "settings_error": error });
        return Ok(pretty(&out));
    }
    let allowed = settings.map(|read| read.and_then(|reply| switch::allowed_in(&reply)));
    Ok(text::show(source.name(), allowed.as_ref(), &shown))
}

#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod read_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod text_tests;

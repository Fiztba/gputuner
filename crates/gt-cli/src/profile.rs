//! `gputuner profile`: the stored profiles, and the commands that change
//! them or apply one, which go to the service only.
//!
//! - `profile [--gpu <id>]` lists the profiles (`list_profiles`), grouped by
//!   GPU model where there are several, with the one applied to each GPU
//!   now (`get_tuning_state`). It only reads, so the in-process engine can
//!   answer it as far as it can read the profiles file.
//! - `profile save <name>` with one or more of `--temp-limit <degrees C>`,
//!   `--power-limit <watts>`, `--core-current <amperes>`, `--input-current
//!   <amperes>`, `--memory-current <amperes>`, `--platform-budget <watts>`,
//!   `--mem-clock-offset <MHz>`, `--vf-curve <form>` and `--fans <setting>`
//!   creates a profile for a GPU's model, or changes those values of the one
//!   with that name (`put_profile`). A form of the V/F curve is stored as
//!   the offset of every point, worked out against the GPU's curve as it is
//!   read at that moment.
//! - `profile apply <name>` applies one (`apply` with its id), `profile keep`
//!   marks the one applied to a GPU as kept (`keep`), `profile delete
//!   <name>` deletes one (`delete_profile`), and `profile automatic <name>
//!   plugged-in|battery|both|off` marks when it is applied by itself
//!   (`put_profile`); `profile at-start <name> on|off` is the same as `both`
//!   and `off`.
//!
//! A name is matched without regard to case among the profiles of the GPU's
//! model ([`pick`]). Nothing here knows a hardware value or a rule of the
//! service's: whether a value, a name or a mark is allowed is the service's
//! decision, and its sentence is printed when it refuses. The reply is the
//! truth: what is printed after a change is what the service answered.

use gt_core::{Automatic, validate_profile_name, TuningValues};

pub use options::ValueOptions;
use options::EXAMPLE;
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::{self, chosen, explain_read, gpus_of, the_one, Gpu};
use crate::usage;

mod options;
mod pick;
mod raised;
mod text;

/// What `profile` should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// List the stored profiles.
    List,
    /// Create the profile `name` for the GPU's model with `values`, or
    /// change the values of the one with that name. `vf_curve` is a form of
    /// the V/F curve as the shape it names, which the profile holds as it
    /// is; the service judges it against the GPU's curve when it is stored
    /// and makes it into offsets at each apply.
    Save { name: String, values: TuningValues, vf_curve: Option<gt_core::VfShapeSetting> },
    /// Apply the profile with this name.
    Apply(String),
    /// Mark the profile applied to the GPU as kept.
    Keep,
    /// Delete the profile with this name.
    Delete(String),
    /// Mark when the profile `name` is applied by itself.
    Automatic { name: String, marks: Automatic },
}

impl Action {
    /// The command as the user types it, for messages.
    pub fn command(&self) -> &'static str {
        match self {
            Self::List => "profile",
            Self::Save { .. } => "profile save",
            Self::Apply(_) => "profile apply",
            Self::Keep => "profile keep",
            Self::Delete(_) => "profile delete",
            Self::Automatic { .. } => "profile automatic",
        }
    }

    /// Whether the action changes something, which only the service does.
    pub fn changes_something(&self) -> bool {
        !matches!(self, Self::List)
    }
}

/// A `profile` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileCommand {
    /// What to do.
    pub action: Action,
    /// The GPU named with `--gpu`. Needed only where a name alone does not
    /// say which GPU, or which GPU model, is meant.
    pub gpu: Option<String>,
}

/// The name typed for a profile, checked by the rule the service applies
/// too, so that a name it would refuse is refused before anything is asked.
fn name_of(typed: &str) -> Result<String, CliError> {
    match validate_profile_name(typed) {
        Ok(name) => Ok(name.to_owned()),
        Err(why) => Err(usage(format!("'{typed}' cannot be a profile's name: {why}"))),
    }
}

/// The value options of `profile save`, with what each takes, for messages.
const VALUE_OPTIONS: &str = "--temp-limit <degrees C>, --power-limit <watts>, --core-current \
                             <amperes>, --input-current <amperes>, --memory-current <amperes>, \
                             --platform-budget <watts>, --mem-clock-offset <MHz>, --vf-curve \
                             <MHz> or --fans <setting>";

/// Parses what follows `profile`. `gpu` is the value of `--gpu` and
/// `options` the value options, as they were given.
pub fn parse(
    words: &[&str],
    gpu: Option<&str>,
    options: &ValueOptions<'_>,
) -> Result<ProfileCommand, CliError> {
    const ACTIONS: &str = "save, apply, keep, delete, automatic, at-start";
    let action = match words {
        [] => Action::List,
        ["save"] => {
            return Err(usage(format!(
                "profile save needs a name and one or more of {VALUE_OPTIONS} ({EXAMPLE})"
            )))
        }
        ["save", name] => {
            let name = name_of(name)?;
            let values = options.values()?;
            let vf_curve = options.vf_form()?;
            if values.is_empty() && vf_curve.is_none() {
                return Err(usage(format!(
                    "profile save needs the values to store: one or more of {VALUE_OPTIONS} \
                     ({EXAMPLE})"
                )));
            }
            Action::Save { name, values, vf_curve }
        }
        ["apply" | "delete" | "automatic" | "at-start"] => {
            return Err(usage(format!("profile {} needs a profile's name", words[0])))
        }
        ["apply", name] => Action::Apply(name_of(name)?),
        ["delete", name] => Action::Delete(name_of(name)?),
        ["keep"] => Action::Keep,
        ["at-start", name] => {
            return Err(usage(format!(
                "profile at-start needs on or off after the name (for example: gputuner \
                 profile at-start {name} on)"
            )))
        }
        ["at-start", name, switch] => {
            let on = match *switch {
                "on" => true,
                "off" => false,
                other => return Err(usage(format!("'{other}' is not on or off"))),
            };
            Action::Automatic { name: name_of(name)?, marks: on.into() }
        }
        ["automatic", name] => {
            return Err(usage(format!(
                "profile automatic needs plugged-in, battery, both or off after the name (for \
                 example: gputuner profile automatic {name} plugged-in)"
            )))
        }
        ["automatic", name, when] => {
            let marks = match *when {
                "plugged-in" => Automatic { mains: true, battery: false },
                "battery" => Automatic { mains: false, battery: true },
                "both" => Automatic::BOTH,
                "off" => Automatic::NONE,
                other => {
                    return Err(usage(format!("'{other}' is not plugged-in, battery, both or off")))
                }
            };
            Action::Automatic { name: name_of(name)?, marks }
        }
        [action, ..]
            if ["save", "apply", "keep", "delete", "automatic", "at-start"].contains(action) =>
        {
            return Err(usage(format!(
                "too many arguments for 'profile {action}' (a name with spaces goes in quotes)"
            )))
        }
        [other, ..] => {
            return Err(usage(format!("unknown profile action '{other}' (use: {ACTIONS})")))
        }
    };
    let saving = matches!(action, Action::Save { .. });
    if let Some(option) = options.first_given().filter(|_| !saving) {
        return Err(usage(format!("{option} applies only to 'profile save'")));
    }
    Ok(ProfileCommand { action, gpu: gpu.map(str::to_owned) })
}

/// What a refused method is about, for [`explain`].
#[derive(Clone, Copy)]
enum Kind {
    /// `list_profiles`: only reads.
    Read,
    /// `put_profile` or `delete_profile`: changes the stored profiles.
    Store,
    /// `apply` or `keep`: changes what is applied to a GPU.
    Tune,
}

/// What the user is told when the service refuses a profile method, or the
/// connection is lost before its answer.
///
/// - `unknown_method`: the service is older than profiles.
/// - `not_found`, `invalid_params`, `out_of_range`, `not_available`,
///   `gpu_mismatch` (and `readback_mismatch` for an apply) come with a
///   sentence that says it all, and it is passed on as it is.
/// - The rest is said as the tuning commands say it, for an apply or a
///   keep, and as a change to the stored profiles otherwise.
fn explain(error: CliError, kind: Kind) -> CliError {
    let code = match &error {
        CliError::Service { code, .. } => code.as_str(),
        CliError::Pipe(reason) if matches!(kind, Kind::Store) => {
            return CliError::Pipe(format!(
                "{reason}. Whether the change was made is not known: 'gputuner profile' shows \
                 the stored profiles"
            ))
        }
        _ if matches!(kind, Kind::Tune) => return tune::explain_change(error),
        _ => return error,
    };
    if code == "unknown_method" {
        let CliError::Service { method, .. } = error else { return error };
        return CliError::ProfilesServiceTooOld { method };
    }
    let says_it_all =
        ["not_found", "invalid_params", "out_of_range", "not_available", "gpu_mismatch"];
    let CliError::Service { code, message, .. } = error else { return error };
    match kind {
        Kind::Read => CliError::Service { method: "list_profiles".into(), code, message },
        _ if says_it_all.contains(&code.as_str()) => CliError::Refused(message),
        Kind::Tune => tune::explain_change(CliError::Service {
            method: "apply".into(),
            code,
            message,
        }),
        Kind::Store => match code.as_str() {
            "access_denied" => CliError::ProfilesNotPermitted(message),
            "service_not_elevated" => CliError::ProfilesServiceNotElevated,
            _ => CliError::ProfileChangeFailed { code, message },
        },
    }
}

/// Every stored profile, as the source lists them.
fn stored(source: &mut dyn Source) -> Result<Vec<Value>, CliError> {
    let reply =
        source.call(Method::ListProfiles, json!({})).map_err(|e| explain(e, Kind::Read))?;
    match reply["profiles"].as_array() {
        Some(profiles) => Ok(profiles.clone()),
        None => Err(CliError::Data("the reply carries no profiles".into())),
    }
}

/// Runs a `profile` command against `source` and returns the text to print.
/// The GPUs are read first, so that a GPU id that is wrong or missing is
/// refused before anything is asked to change.
pub fn run(
    source: &mut dyn Source,
    command: &ProfileCommand,
    json: bool,
) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let gpus = gpus_of(&system);
    let wanted = command.gpu.as_deref();
    // `--gpu` goes into the hints for the next step wherever one is needed.
    let several = gpus.len() > 1;
    let which = |gpu: &Gpu| (wanted.is_some() || several).then(|| gpu.id.clone());
    let name = source.name();
    match &command.action {
        Action::List => show(source, chosen(gpus, wanted)?, wanted.is_some(), json),
        Action::Keep => {
            let gpu = the_one(gpus, wanted, command.action.command())?;
            let reply = source
                .call(Method::Keep, json!({ "gpu": gpu.id }))
                .map_err(|e| explain(e, Kind::Tune))?;
            if !reply["profile"].is_object() {
                return Err(CliError::Data(
                    "the service's reply does not name the profile kept".into(),
                ));
            }
            if json {
                return Ok(pretty(&json!({
                    "source": name, "action": "keep", "gpu": gpu.id,
                    "profile": reply["profile"], "state": reply["state"],
                })));
            }
            Ok(text::kept(name, &gpu.label(), &reply["profile"], which(&gpu).as_deref()))
        }
        Action::Save { name: typed, values, vf_curve } => {
            let profiles = stored(source)?;
            let (gpu, existing) = pick::for_save(gpus, wanted, &profiles, typed)?;
            let mut values = *values;
            if let Some(shape) = vf_curve {
                values.vf_curve = Some((*shape).into());
            }
            let mut values_sent = existing.map_or_else(|| json!({}), |p| p["values"].clone());
            let Some(object) = values_sent.as_object_mut() else {
                return Err(CliError::Data("a stored profile carries no values".into()));
            };
            if let Value::Object(new) = json!(values) {
                object.extend(new.into_iter().filter(|(_, value)| !value.is_null()));
            }
            let draft = json!({
                "id": existing.map(|p| p["id"].clone()),
                "name": existing.map_or_else(|| json!(typed), |p| p["name"].clone()),
                "gpu": gpu.id,
                "values": values_sent,
                "automatic": existing.map_or(json!(Automatic::NONE), |p| p["automatic"].clone()),
            });
            let reply = source
                .call(Method::PutProfile, json!({ "profile": draft }))
                .map_err(|e| explain(e, Kind::Store))?;
            let profile = saved(&reply)?;
            if json {
                return Ok(pretty(&json!({
                    "source": name, "action": "save", "gpu": gpu.id,
                    "created": existing.is_none(), "profile": profile,
                })));
            }
            Ok(text::saved(name, &gpu.label(), profile, existing.is_none(), which(&gpu).as_deref()))
        }
        Action::Apply(typed) => {
            let profiles = stored(source)?;
            let (gpu, profile) = pick::for_gpu(gpus, wanted, &profiles, typed, "profile apply")?;
            let params = json!({ "gpu": gpu.id, "profile": profile["id"] });
            let reply = match source.call(Method::Apply, params) {
                Ok(reply) => reply,
                Err(e @ CliError::Service { .. }) if e.is_access_denied() => {
                    // Values this build cannot read leave the refusal as it is.
                    let values: Option<TuningValues> =
                        serde_json::from_value(profile["values"].clone()).ok();
                    let command = "profile apply";
                    return Err(tune::explain_apply(source, &gpu.id, values.as_ref(), command, e));
                }
                Err(e) => return Err(explain(e, Kind::Tune)),
            };
            if !reply["state"]["applied"].is_object() {
                return Err(CliError::Data(
                    "the service accepted the profile, but its reply does not say what is \
                     applied; 'gputuner tune' shows it"
                        .into(),
                ));
            }
            // The profile's state after the apply, as the service now lists
            // it. Not known when the list cannot be had; it is not guessed.
            let after = stored(source)
                .ok()
                .and_then(|list| list.into_iter().find(|p| p["id"] == profile["id"]))
                .unwrap_or(Value::Null);
            if json {
                return Ok(pretty(&json!({
                    "source": name, "action": "apply", "gpu": gpu.id, "profile": after,
                    "state": reply["state"], "first_confirmed": reply["first_confirmed"],
                })));
            }
            let shown = if after.is_null() { profile } else { &after };
            let state = after["state"].as_str();
            Ok(text::applied(name, &gpu.label(), shown, state, &reply, which(&gpu).as_deref()))
        }
        Action::Delete(typed) => {
            let profiles = stored(source)?;
            let profile = pick::by_name(gpus, wanted, &profiles, typed, "profile delete")?;
            let reply = source
                .call(Method::DeleteProfile, json!({ "id": profile["id"] }))
                .map_err(|e| explain(e, Kind::Store))?;
            if reply["deleted"] != true {
                return Err(CliError::Data(
                    "the service answered, but its reply does not say that the profile was \
                     deleted; 'gputuner profile' shows the stored profiles"
                        .into(),
                ));
            }
            if json {
                return Ok(pretty(&json!({
                    "source": name, "action": "delete", "profile": profile, "deleted": true,
                })));
            }
            Ok(text::deleted(name, profile))
        }
        Action::Automatic { name: typed, marks } => {
            let profiles = stored(source)?;
            // The GPUs by id and model, for reading a control's factory
            // maximum should the mark be refused.
            let models: Vec<(String, Option<Value>)> =
                gpus.iter().map(|gpu| (gpu.id.clone(), gpu.model.clone())).collect();
            let profile = pick::by_name(gpus, wanted, &profiles, typed, "profile automatic")?;
            let draft = json!({
                "id": profile["id"],
                "name": profile["name"],
                "gpu": null,
                "values": profile["values"],
                "automatic": marks,
            });
            let reply = match source.call(Method::PutProfile, json!({ "profile": draft })) {
                Ok(reply) => reply,
                Err(e) if marks.any() && e.is_access_denied() => {
                    return Err(raised::mark_denied(source, &models, wanted, profile, e))
                }
                Err(e) => return Err(explain(e, Kind::Store)),
            };
            let profile = saved(&reply)?;
            if json {
                return Ok(pretty(&json!({
                    "source": name, "action": "automatic", "profile": profile,
                })));
            }
            Ok(text::automatic(name, profile))
        }
    }
}

/// The profile a `put_profile` reply carries.
fn saved(reply: &Value) -> Result<&Value, CliError> {
    let profile = &reply["profile"];
    if profile.is_object() {
        Ok(profile)
    } else {
        Err(CliError::Data(
            "the service answered, but its reply does not carry the profile as it is stored now; \
             'gputuner profile' shows the stored profiles"
                .into(),
        ))
    }
}

/// `profile`: the stored profiles of `gpus`' models (of every model when
/// no GPU was named), and which one is applied to each GPU now.
fn show(
    source: &mut dyn Source,
    gpus: Vec<Gpu>,
    named: bool,
    json: bool,
) -> Result<String, CliError> {
    let mut profiles = stored(source)?;
    if named {
        profiles.retain(|profile| gpus.iter().any(|gpu| pick::same_model(gpu, profile)));
    }
    let mut shown = Vec::new();
    for gpu in &gpus {
        // What is applied now. A state that cannot be read costs this
        // column only, with the reason, and is never taken for "none".
        let (applied, error) = match source.call(Method::GetTuningState, json!({ "gpu": gpu.id })) {
            Ok(reply) if reply["state"]["status"] == "unknown" => {
                let why = reply["state"]["last_incident"]["detail"].as_str();
                (Value::Null, json!(why.unwrap_or("the service does not know what is applied")))
            }
            Ok(reply) if reply["state"].is_object() => {
                (reply["state"]["profile"].clone(), Value::Null)
            }
            Ok(_) => (Value::Null, json!("the reply carries no tuning state")),
            Err(CliError::StateUnknown(reason)) => (Value::Null, json!(reason)),
            Err(other) => (Value::Null, json!(explain_read(other).to_string())),
        };
        shown.push(json!({
            "gpu": gpu.id,
            "name": gpu.name,
            "model": gpu.model,
            "applied_profile": applied,
            "state_error": error,
        }));
    }
    let combined = json!({ "source": source.name(), "profiles": profiles, "gpus": shown });
    if json {
        return Ok(pretty(&combined));
    }
    let raised = raised::suspects(source, &gpus, &profiles);
    Ok(text::list(&combined, &raised))
}

#[cfg(test)]
mod current_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod raised_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod values_tests;

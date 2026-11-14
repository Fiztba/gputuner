//! `gputuner tune`: the controls of a GPU and what is applied to it, and the
//! two commands that change hardware, which they do through the service only.
//!
//! - `tune [--gpu <id>]` prints, for each GPU, its controls (`get_controls`)
//!   and its tuning state (`get_tuning_state`). It only reads, so the
//!   in-process engine can answer it too.
//! - `tune set temp-limit <degrees C> [--gpu <id>]` asks the service to
//!   `apply` a GPU temperature limit.
//! - `tune revert [--gpu <id>]` asks the service to put back what was there
//!   before this app's first change (`revert`).
//!
//! Nothing here knows a hardware value. Whether a value is allowed is the
//! service's decision, from the range the GPU reports at that moment; this
//! module only checks that what was typed is a whole number of degrees.
//!
//! The reply is the truth: what is printed after a change is what the
//! service answered, never what was asked for.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::TuningValues;
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::{list, pretty};
use crate::source::{CliError, Source};
use crate::usage;

pub(crate) mod text;
pub(crate) mod when;

/// What `tune` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Print the controls and what is applied.
    Show,
    /// Apply these values.
    Set(TuningValues),
    /// Put back what was there before this app's first change.
    Revert,
}

impl Action {
    /// Whether the action changes hardware, which only the service does.
    pub fn changes_hardware(self) -> bool {
        !matches!(self, Self::Show)
    }

    /// The command as the user types it, for messages.
    pub fn command(self) -> &'static str {
        match self {
            Self::Show => "tune",
            Self::Set(_) => "tune set",
            Self::Revert => "tune revert",
        }
    }
}

/// A `tune` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tune {
    /// What to do.
    pub action: Action,
    /// The GPU named with `--gpu`. Without it, showing covers every GPU and
    /// a change goes to the machine's only GPU.
    pub gpu: Option<String>,
}

/// Takes the value of `--gpu` into `gpu`. The option needs a value, which
/// is never another option, and may be given once.
pub fn gpu_option<'a>(value: Option<&'a str>, gpu: &mut Option<&'a str>) -> Result<(), CliError> {
    let id = value
        .filter(|id| !id.is_empty() && !id.starts_with('-'))
        .ok_or_else(|| usage("--gpu needs a GPU id ('gputuner tune' shows the ids)"))?;
    if gpu.replace(id).is_some() {
        return Err(usage("--gpu was given more than once"));
    }
    Ok(())
}

/// Reads a temperature typed in whole degrees C ("80") as milli-degrees.
/// Digits only: no sign, no decimal point and no unit, so the value is
/// exactly what was typed. `None` for anything else, and for a number too
/// large to be written in milli-degrees at all. No range is checked here:
/// the range comes from the GPU, and the service judges the value by it.
pub(crate) fn parse_degrees(text: &str) -> Option<i32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok()?.checked_mul(1000)
}

/// Parses what follows `tune`. `gpu` is the value of `--gpu`, if it was
/// given. Everything is refused here that can be without asking the service.
pub fn parse(words: &[&str], gpu: Option<&str>) -> Result<Tune, CliError> {
    const EXAMPLE: &str = "for example: gputuner tune set temp-limit 80";
    let action = match words {
        [] => Action::Show,
        ["revert"] => Action::Revert,
        ["revert", ..] => return Err(usage("too many arguments for 'tune revert'")),
        ["set"] => {
            return Err(usage(format!("tune set needs a control and its value ({EXAMPLE})")))
        }
        ["set", "temp-limit"] => {
            return Err(usage(format!(
                "tune set temp-limit needs the limit in whole degrees C ({EXAMPLE})"
            )))
        }
        ["set", "temp-limit", degrees] => match parse_degrees(degrees) {
            Some(mc) => Action::Set(TuningValues { gpu_temp_limit_mc: Some(mc) }),
            None => {
                return Err(usage(format!(
                    "'{degrees}' is not a temperature limit in whole degrees C ({EXAMPLE})"
                )))
            }
        },
        ["set", "temp-limit", ..] => {
            return Err(usage("too many arguments for 'tune set temp-limit'"))
        }
        ["set", other, ..] => {
            return Err(usage(format!(
                "unknown control '{other}' (use: tune set temp-limit <degrees C>)"
            )))
        }
        [other, ..] => {
            return Err(usage(format!(
                "unknown tune action '{other}' (use: set temp-limit <degrees C>, revert)"
            )))
        }
    };
    Ok(Tune { action, gpu: gpu.map(str::to_owned) })
}

/// A GPU as `get_system` lists it.
pub(crate) struct Gpu {
    /// Its id, as every other call names it.
    pub id: String,
    /// The name the driver reports, when it reports one.
    pub name: Option<String>,
    /// Its PCI ids as the wire carries them (`identity.pci`): the GPU model
    /// a profile is matched by. `None` when the GPU reports none.
    pub model: Option<Value>,
}

impl Gpu {
    /// The id, with the name after it when there is one:
    /// `pci-10de-2860-0100 (NVIDIA GeForce RTX 4070 Laptop GPU)`.
    pub(crate) fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{} ({name})", self.id),
            None => self.id.clone(),
        }
    }
}

/// The GPUs in a `get_system` result, in its order.
pub(crate) fn gpus_of(system: &Value) -> Vec<Gpu> {
    let gpu = |listed: &Value| {
        let identity = &listed["identity"];
        let name = identity["name"].as_str().filter(|name| !name.is_empty());
        let model = Some(identity["pci"].clone()).filter(Value::is_object);
        Some(Gpu {
            id: identity["id"].as_str()?.to_owned(),
            name: name.map(str::to_owned),
            model,
        })
    };
    list(&system["gpus"]).iter().filter_map(gpu).collect()
}

/// The labels of `gpus`, joined by commas.
pub(crate) fn labels(gpus: &[Gpu]) -> String {
    gpus.iter().map(Gpu::label).collect::<Vec<_>>().join(", ")
}

/// The GPUs a command is about: the one named with `--gpu`, or all of them.
/// An id that is not among them is refused with the ids that are.
pub(crate) fn chosen(mut gpus: Vec<Gpu>, wanted: Option<&str>) -> Result<Vec<Gpu>, CliError> {
    let Some(id) = wanted else { return Ok(gpus) };
    match gpus.iter().position(|gpu| gpu.id == id) {
        Some(index) => Ok(vec![gpus.swap_remove(index)]),
        None if gpus.is_empty() => Err(CliError::WhichGpu(format!(
            "there is no GPU with the id '{id}': no GPU was found on this machine"
        ))),
        None => Err(CliError::WhichGpu(format!(
            "there is no GPU with the id '{id}' on this machine. Its GPUs are: {}",
            labels(&gpus)
        ))),
    }
}

/// The one GPU a change goes to: the one named with `--gpu`, or the
/// machine's only GPU. With several GPUs and none named, the change is
/// refused with their ids; a GPU is never picked for the user.
pub(crate) fn the_one(
    gpus: Vec<Gpu>,
    wanted: Option<&str>,
    command: &str,
) -> Result<Gpu, CliError> {
    let mut chosen = chosen(gpus, wanted)?;
    match chosen.len() {
        0 => Err(CliError::NoGpu),
        1 => Ok(chosen.remove(0)),
        count => Err(CliError::WhichGpu(format!(
            "this machine has {count} GPUs, so '{command}' has to be told which one: add \
             --gpu <id> with one of {}",
            labels(&chosen)
        ))),
    }
}

/// What the user is told when the service refuses a tuning method that only
/// reads (`get_controls`, `get_tuning_state`). A service that does not know
/// the method is an older version than this program; everything else stays
/// what it was.
pub(crate) fn explain_read(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::ServiceTooOld { method }
        }
        other => other,
    }
}

/// What the user is told when `apply` or `revert` fails.
///
/// - `out_of_range`, `not_available`, `readback_mismatch` and
///   `gpu_mismatch` come with a sentence that says it all, and it is passed
///   on as it is.
/// - `access_denied` says who may tune. On the wire it means that the
///   caller lacks the level and nothing else: a driver that denied the
///   service access is sent as `internal`.
/// - `unknown_method` says that the service is an older version, and
///   `service_not_elevated` that it runs without administrator rights.
/// - Any other refusal (a write the driver did not accept, a service that
///   is stopping), and a connection lost before the answer came, do not
///   settle what the hardware holds now. Both point to `gputuner tune`,
///   which shows it.
pub(crate) fn explain_change(error: CliError) -> CliError {
    let (code, message) = match explain_read(error) {
        CliError::Service { code, message, .. } => (code, message),
        CliError::Pipe(reason) => {
            return CliError::Pipe(format!(
                "{reason}. Whether the change was made is not known: 'gputuner tune' shows \
                 what is applied"
            ))
        }
        other => return other,
    };
    match code.as_str() {
        "out_of_range" | "not_available" | "readback_mismatch" | "gpu_mismatch" => {
            CliError::Refused(message)
        }
        "access_denied" => CliError::TuneNotPermitted(message),
        "service_not_elevated" => CliError::TuningServiceNotElevated,
        _ => CliError::ChangeFailed { code, message },
    }
}

/// Runs a `tune` command against `source` and returns the text to print.
pub fn run(source: &mut dyn Source, tune: &Tune, json: bool) -> Result<String, CliError> {
    // A clock set before 1970 reads as 0, and ages are then left out.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    run_at(source, tune, json, now)
}

/// [`run`] at a moment of the caller's choice, in seconds since the Unix
/// epoch. The GPUs are read first, so that a GPU id that is wrong or missing
/// is refused before anything is asked to change.
fn run_at(
    source: &mut dyn Source,
    tune: &Tune,
    json: bool,
    now_unix_s: u64,
) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let gpus = gpus_of(&system);
    let wanted = tune.gpu.as_deref();
    match tune.action {
        Action::Show => show(source, &chosen(gpus, wanted)?, json, now_unix_s),
        Action::Set(values) => {
            let gpu = the_one(gpus, wanted, tune.action.command())?;
            set(source, &gpu, values, wanted.is_some(), json)
        }
        Action::Revert => {
            let gpu = the_one(gpus, wanted, tune.action.command())?;
            revert(source, &gpu, json)
        }
    }
}

/// `tune`: the controls and the tuning state of each of `gpus`. Only reads.
fn show(
    source: &mut dyn Source,
    gpus: &[Gpu],
    json: bool,
    now_unix_s: u64,
) -> Result<String, CliError> {
    let mut shown = Vec::new();
    for gpu in gpus {
        let params = json!({ "gpu": gpu.id });
        let controls = source.call(Method::GetControls, params.clone()).map_err(explain_read)?;
        if !controls["controls"].is_array() {
            return Err(CliError::Data("the reply carries no controls".into()));
        }
        // What is not known stays `null`, with the reason next to it.
        let (state, state_error) = match source.call(Method::GetTuningState, params) {
            Ok(reply) if reply["state"].is_object() => (reply["state"].clone(), Value::Null),
            Ok(_) => return Err(CliError::Data("the reply carries no tuning state".into())),
            Err(CliError::StateUnknown(reason)) => (Value::Null, Value::String(reason)),
            Err(other) => return Err(explain_read(other)),
        };
        shown.push(json!({
            "gpu": gpu.id,
            "name": gpu.name,
            "controls": controls["controls"],
            "state": state,
            "state_error": state_error,
        }));
    }
    let combined = json!({ "source": source.name(), "gpus": shown });
    if json {
        return Ok(pretty(&combined));
    }
    let names = profile_names(source, &combined);
    Ok(text::show(&combined, &names, now_unix_s))
}

/// The names of the profiles the tuning states in `combined` name, by id,
/// for the text of `tune`. Asked for only when a state names a profile.
/// A service or an engine that cannot list the profiles costs nothing but
/// the names: the ids are shown then.
fn profile_names(source: &mut dyn Source, combined: &Value) -> HashMap<String, String> {
    let named = list(&combined["gpus"]).iter().any(|gpu| gpu["state"]["profile"].is_string());
    if !named {
        return HashMap::new();
    }
    let Ok(reply) = source.call(Method::ListProfiles, json!({})) else {
        return HashMap::new();
    };
    let pair = |profile: &Value| {
        Some((profile["id"].as_str()?.to_owned(), profile["name"].as_str()?.to_owned()))
    };
    list(&reply["profiles"]).iter().filter_map(pair).collect()
}

/// `tune set`: asks the service to apply `values` to `gpu`, and prints what
/// it answered: what is applied now, what was there before, and the
/// controls this write confirmed for the first time. `named` says whether
/// the GPU was named with `--gpu`, so that the hint for putting it back
/// names it too.
fn set(
    source: &mut dyn Source,
    gpu: &Gpu,
    values: TuningValues,
    named: bool,
    json: bool,
) -> Result<String, CliError> {
    let params = json!({ "gpu": gpu.id, "values": values });
    let reply = source.call(Method::Apply, params).map_err(explain_change)?;
    let state = &reply["state"];
    if !state["applied"].is_object() {
        return Err(CliError::Data(
            "the service accepted the change, but its reply does not say what is applied; \
             'gputuner tune' shows it"
                .into(),
        ));
    }
    if json {
        return Ok(pretty(&json!({
            "source": source.name(),
            "action": "set",
            "gpu": gpu.id,
            "state": state,
            "first_confirmed": reply["first_confirmed"],
        })));
    }
    let which = if named { format!(" --gpu {}", gpu.id) } else { String::new() };
    let put_back = format!("gputuner tune revert{which}");
    Ok(text::set(source.name(), &gpu.label(), &reply, &put_back))
}

/// `tune revert`: asks the service to put back what was there before this
/// app's first change to `gpu`, and prints what it put back, or that nothing
/// was applied.
fn revert(source: &mut dyn Source, gpu: &Gpu, json: bool) -> Result<String, CliError> {
    let reply = source.call(Method::Revert, json!({ "gpu": gpu.id })).map_err(explain_change)?;
    if !reply["restored"].is_object() {
        return Err(CliError::Data(
            "the service answered, but its reply does not say what was put back; \
             'gputuner tune' shows what is applied"
                .into(),
        ));
    }
    if json {
        return Ok(pretty(&json!({
            "source": source.name(),
            "action": "revert",
            "gpu": gpu.id,
            "state": reply["state"],
            "restored": reply["restored"],
        })));
    }
    Ok(text::revert(source.name(), &gpu.label(), &reply))
}

#[cfg(test)]
mod direct_tests;
#[cfg(test)]
mod error_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
pub(crate) mod tests;

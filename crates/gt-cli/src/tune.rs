//! `gputuner tune`: the controls of a GPU and what is applied to it, and the
//! two commands that change hardware, which they do through the service only.
//!
//! - `tune [--gpu <id>]` prints, for each GPU, its controls (`get_controls`)
//!   and its tuning state (`get_tuning_state`). It only reads, so the
//!   in-process engine can answer it too.
//! - `tune set <control> <value> [<control> <value> ...] [--gpu <id>]` asks
//!   the service to `apply` one or more values together: `temp-limit
//!   <degrees C>`, `power-limit <watts>`, `core-current <amperes>`,
//!   `input-current <amperes>`, `memory-current <amperes>`,
//!   `platform-budget <watts>`, `mem-clock-offset <MHz>`, `vf-curve <form>`
//!   and `fans <setting>`. A form of the V/F curve (`+45`, `-30`, `0`,
//!   `+45,limit=900`) is sent as the shape it names, once the control
//!   `get_controls` shows says the curve can be set; the service makes it
//!   into the offset of every point against the curve it reads then.
//! - `tune revert [--gpu <id>]` asks the service to put back what was there
//!   before this app's first change (`revert`).
//! - `tune auto` is the auto-tuner's ([`crate::auto`]).
//!
//! Nothing here knows a hardware value. Whether a value is allowed is the
//! service's decision, from the range the GPU reports at that moment; this
//! module only checks the form of what was typed ([`words`]): whole degrees
//! C, or watts or amperes above 0 with at most three decimals.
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
pub(crate) mod words;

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
    /// For `tune set vf-curve`: the form of the V/F curve typed, as the
    /// shape it names, sent with the other values once the GPU's control
    /// was read.
    pub vf_curve: Option<gt_core::VfShapeSetting>,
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

/// Parses what follows `tune`. `gpu` is the value of `--gpu`, if it was
/// given. Everything is refused here that can be without asking the service.
pub fn parse(words: &[&str], gpu: Option<&str>) -> Result<Tune, CliError> {
    let mut vf_curve = None;
    let action = match words {
        [] => Action::Show,
        ["revert"] => Action::Revert,
        ["revert", ..] => return Err(usage("too many arguments for 'tune revert'")),
        ["set", controls @ ..] => {
            let (values, form) = words::parse_set(controls)?;
            vf_curve = form;
            Action::Set(values)
        }
        [other, ..] => {
            return Err(usage(format!(
                "unknown tune action '{other}' (use: set <control> <value>, revert, auto)"
            )))
        }
    };
    Ok(Tune { action, gpu: gpu.map(str::to_owned), vf_curve })
}

/// The V/F curve of `gpu` as `get_controls` shows it now, read before a
/// shape of it is sent, so that what was there before is said in its form.
/// Only reads; the points are never made here. Refused, with the reason,
/// where the GPU shows no curve, or one that cannot be read or is
/// read-only; the service makes the shape into offsets and judges them.
pub(crate) fn vf_settable(source: &mut dyn Source, gpu: &str) -> Result<gt_core::VfCurve, CliError> {
    let reply = source.call(Method::GetControls, json!({ "gpu": gpu })).map_err(explain_read)?;
    let controls = list(&reply["controls"]);
    let Some(control) = controls.iter().find(|control| control["id"] == "vf_curve") else {
        return Err(CliError::Refused(
            "the V/F curve cannot be set on this GPU: it has no such control".to_owned(),
        ));
    };
    let why = || control["reason"].as_str().or_else(|| control["note"].as_str());
    if control["vf_curve"].is_null() {
        let why = why().unwrap_or("its curve could not be read");
        return Err(CliError::Refused(format!("the V/F curve cannot be set on this GPU: {why}")));
    }
    if control["state"] == "read_only" {
        let why = why().unwrap_or("it is read-only");
        return Err(CliError::Refused(format!("the V/F curve cannot be set on this GPU: {why}")));
    }
    let info: gt_core::VfCurveInfo = serde_json::from_value(control["vf_curve"].clone())
        .map_err(|_| CliError::Data("the reply carries a V/F curve this build cannot read".into()))?;
    let step = control["step"].as_i64().filter(|step| *step > 0);
    Ok(info.curve(step.unwrap_or(gt_core::VF_STEP_FLOOR_KHZ)))
}

/// The backends that set nothing on any GPU.
const READ_ONLY_BACKENDS: [&str; 3] = ["generic", "intel", "amd"];

/// A GPU as `get_system` lists it.
pub(crate) struct Gpu {
    /// Its id, as every other call names it.
    pub id: String,
    /// The name the driver reports, when it reports one.
    pub name: Option<String>,
    /// Its PCI ids as the wire carries them (`identity.pci`): the GPU model
    /// a profile is matched by. `None` when the GPU reports none.
    pub model: Option<Value>,
    /// False for a GPU of which nothing can be set, because its backend only
    /// reads ([`READ_ONLY_BACKENDS`]).
    pub settable: bool,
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
            settable: !READ_ONLY_BACKENDS.iter().any(|name| listed["backend"] == *name),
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
/// machine's only GPU, or the only one of which anything can be set (a
/// laptop's processor graphics have nothing to set). With several and none
/// named, the change is refused with their ids; a GPU is never picked for
/// the user among those that could be meant.
pub(crate) fn the_one(
    gpus: Vec<Gpu>,
    wanted: Option<&str>,
    command: &str,
) -> Result<Gpu, CliError> {
    let mut chosen = chosen(gpus, wanted)?;
    if chosen.iter().filter(|gpu| gpu.settable).count() == 1 {
        chosen.retain(|gpu| gpu.settable);
    }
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

/// What the user is told when `apply` of `values` to `gpu` fails, from
/// `command` (`tune set`, `profile apply`).
///
/// `access_denied` comes for two reasons: the account lacks `tune`, or a
/// value is above its control's factory maximum and the client lacks the
/// `override` level, which only an elevated administrator holds. The second
/// is told apart by reading the controls again, which only reads: when a
/// value named is above its control's `max`, the refusal is
/// [`CliError::LimitNeedsElevation`], with the service's sentence (exit code
/// 3). Otherwise, and when the controls cannot be read, it is what
/// [`explain_change`] makes of it. `values` is `None` when what is applied is
/// not known to this program (a profile whose values it cannot read).
pub(crate) fn explain_apply(
    source: &mut dyn Source,
    gpu: &str,
    values: Option<&TuningValues>,
    command: &'static str,
    error: CliError,
) -> CliError {
    let said = match &error {
        CliError::Service { message, .. } if error.is_access_denied() => message.clone(),
        _ => return explain_change(error),
    };
    let Some(values) = values else { return explain_change(error) };
    let Ok(reply) = source.call(Method::GetControls, json!({ "gpu": gpu })) else {
        return explain_change(error);
    };
    if above_factory_maximum(&reply, values) {
        return CliError::LimitNeedsElevation { command, said };
    }
    explain_change(error)
}

/// Whether `values` name a value above the `max` of its control in a
/// `get_controls` reply: the factory maximum, which `tune` may reach and
/// only `override` may pass.
pub(crate) fn above_factory_maximum(controls: &Value, values: &TuningValues) -> bool {
    let above = |control: &Value| {
        let id = control["id"].as_str()?;
        let id = gt_core::ControlId::ALL.into_iter().find(|known| known.as_str() == id)?;
        Some(values.value(id)? > control["max"].as_i64()?)
    };
    list(&controls["controls"]).iter().any(|control| above(control) == Some(true))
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
        Action::Set(mut values) => {
            let gpu = the_one(gpus, wanted, tune.action.command())?;
            let mut curve = None;
            if let Some(shape) = tune.vf_curve {
                curve = Some(vf_settable(source, &gpu.id)?);
                values.vf_curve = Some(shape.into());
            }
            set(source, &gpu, values, curve.as_ref(), wanted.is_some(), json)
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
/// names it too. `curve` is the GPU's V/F curve as read before a shape of
/// it was sent, so that what was there before is printed in its form.
fn set(
    source: &mut dyn Source,
    gpu: &Gpu,
    values: TuningValues,
    curve: Option<&gt_core::VfCurve>,
    named: bool,
    json: bool,
) -> Result<String, CliError> {
    let params = json!({ "gpu": gpu.id, "values": values });
    let reply = match source.call(Method::Apply, params) {
        Ok(reply) => reply,
        Err(e) => return Err(explain_apply(source, &gpu.id, Some(&values), "tune set", e)),
    };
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
    Ok(text::set(source.name(), &gpu.label(), &reply, &put_back, curve))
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
mod ceiling_tests;
#[cfg(test)]
mod current_tests;
#[cfg(test)]
mod direct_tests;
#[cfg(test)]
mod error_tests;
#[cfg(test)]
mod fans_tests;
#[cfg(test)]
mod mem_clock_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod vf_curve_tests;
#[cfg(test)]
mod words_tests;

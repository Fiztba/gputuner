//! A profile that holds a value above its control's factory maximum, as far
//! as the controls a GPU of its model lists can tell: what marking one to be
//! applied at start says when the service denies it, and which `suspect`
//! profiles the listing tells how they come back. Only reads.

use gt_core::TuningValues;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::{explain, pick, Kind};
use crate::source::{CliError, Source};
use crate::tune::{self, Gpu};

/// Whether `profile` holds a value above its control's factory maximum, as
/// far as the controls of the GPU `gpu` tell: the `max` of each control
/// `get_controls` lists. `None` when it cannot be told: the controls could
/// not be read, or the profile's values are not ones this build reads.
fn holds_raised(source: &mut dyn Source, gpu: &str, profile: &Value) -> Option<bool> {
    let values: TuningValues = serde_json::from_value(profile["values"].clone()).ok()?;
    let controls = source.call(Method::GetControls, json!({ "gpu": gpu })).ok()?;
    Some(tune::above_factory_maximum(&controls, &values))
}

/// What the user is told when the service answers `access_denied` to
/// marking `profile` to be applied at start. A profile that holds a value
/// above its control's factory maximum may be marked only from an elevated
/// administrator terminal: the service's sentence is then printed as it is,
/// with exit code 3, as `tune set` does for such a value. Otherwise, and when
/// it cannot be told (no GPU of the profile's model is here, or its controls
/// cannot be read), the refusal is said as any change to the stored profiles.
/// `gpus` are the machine's GPUs by id and model; `wanted` the GPU named.
pub(super) fn mark_denied(
    source: &mut dyn Source,
    gpus: &[(String, Option<Value>)],
    wanted: Option<&str>,
    profile: &Value,
    error: CliError,
) -> CliError {
    let of_model = |(id, model): &&(String, Option<Value>)| {
        wanted.is_none_or(|wanted| wanted == id)
            && model.as_ref().is_some_and(|model| *model == profile["gpu_model"])
    };
    let Some((gpu, _)) = gpus.iter().find(of_model) else { return explain(error, Kind::Store) };
    if holds_raised(source, gpu, profile) != Some(true) {
        return explain(error, Kind::Store);
    }
    match error {
        CliError::Service { message, .. } => {
            CliError::LimitNeedsElevation { command: "profile automatic", said: message }
        }
        other => explain(other, Kind::Store),
    }
}

/// The ids of the `suspect` profiles that hold a value above a control's
/// factory maximum, as far as the controls of a GPU of their model on this
/// machine tell. A profile whose model is not here, whose values this build
/// does not read, or whose GPU's controls cannot be read is not among them:
/// nothing more is said of it. Each GPU's controls are read at most once,
/// and only when it has a `suspect` profile.
pub(super) fn suspects(source: &mut dyn Source, gpus: &[Gpu], profiles: &[Value]) -> Vec<String> {
    let mut controls: Vec<(String, Option<Value>)> = Vec::new();
    let mut raised = Vec::new();
    for profile in profiles.iter().filter(|profile| profile["state"] == "suspect") {
        let Some(gpu) = gpus.iter().find(|gpu| pick::same_model(gpu, profile)) else { continue };
        let Ok(values) = serde_json::from_value::<TuningValues>(profile["values"].clone()) else {
            continue;
        };
        let read = match controls.iter().find(|(id, _)| *id == gpu.id) {
            Some((_, read)) => read.clone(),
            None => {
                let read = source.call(Method::GetControls, json!({ "gpu": gpu.id })).ok();
                controls.push((gpu.id.clone(), read.clone()));
                read
            }
        };
        if read.is_some_and(|read| tune::above_factory_maximum(&read, &values)) {
            if let Some(id) = profile["id"].as_str() {
                raised.push(id.to_owned());
            }
        }
    }
    raised
}

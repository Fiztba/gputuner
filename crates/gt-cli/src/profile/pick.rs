//! Which profile, and which GPU, a name typed on the command line means.
//!
//! A profile belongs to one GPU model, matched by PCI ids. A name is matched
//! without regard to case among the profiles of the GPU's model, by the
//! same rule the service keeps names unique by; a profile's id is accepted
//! in place of its name, for a name that is not unique across models. With
//! one GPU `--gpu` is never needed. With several it is needed where a name
//! alone does not settle it, and the message then lists the ids.

use gt_core::{is_profile_id, same_profile_name};
use serde_json::Value;

use crate::source::CliError;
use crate::tune::{chosen, labels, the_one, Gpu};

/// Whether `profile` is for the model of `gpu`.
pub(crate) fn same_model(gpu: &Gpu, profile: &Value) -> bool {
    gpu.model.as_ref().is_some_and(|model| *model == profile["gpu_model"])
}

/// Whether `profile` is the one `typed` names: by its id, or by its name
/// without regard to case.
fn named(profile: &Value, typed: &str) -> bool {
    if is_profile_id(typed) {
        return profile["id"] == typed;
    }
    profile["name"].as_str().is_some_and(|name| same_profile_name(name, typed))
}

/// The names of `profiles`, quoted and joined by commas.
fn names<'a>(profiles: impl Iterator<Item = &'a Value>) -> String {
    let quoted: Vec<String> =
        profiles.map(|p| format!("'{}'", p["name"].as_str().unwrap_or("?"))).collect();
    quoted.join(", ")
}

/// No profile is called `typed` among those of `gpu`'s model.
fn none_for(gpu: &Gpu, profiles: &[Value], typed: &str) -> CliError {
    let of_model: Vec<&Value> = profiles.iter().filter(|p| same_model(gpu, p)).collect();
    let label = gpu.label();
    CliError::NoSuchProfile(if of_model.is_empty() {
        format!(
            "there is no profile called '{typed}' for GPU {label}: no profile is stored for its \
             model ('gputuner profile save <name> --temp-limit <degrees C>' makes one)"
        )
    } else {
        format!(
            "there is no profile called '{typed}' for GPU {label}. Its profiles are: {}",
            names(of_model.into_iter())
        )
    })
}

/// No profile at all is called `typed`.
fn none_at_all(profiles: &[Value], typed: &str) -> CliError {
    CliError::NoSuchProfile(if profiles.is_empty() {
        format!("there is no profile called '{typed}': no profile is stored")
    } else {
        let all = names(profiles.iter());
        format!("there is no profile called '{typed}'. The profiles are: {all}")
    })
}

/// The GPU and the profile for a command that goes to one GPU (`apply`).
/// Named GPU: the profile with that name among its model's. No GPU named:
/// the one pair of a GPU and a profile of its model with that name; with
/// none the profile is not there, and with several `--gpu` is needed.
pub(crate) fn for_gpu<'p>(
    gpus: Vec<Gpu>,
    wanted: Option<&str>,
    profiles: &'p [Value],
    typed: &str,
    command: &str,
) -> Result<(Gpu, &'p Value), CliError> {
    let gpus = chosen(gpus, wanted)?;
    if gpus.is_empty() {
        return Err(CliError::NoGpu);
    }
    let mut pairs: Vec<(usize, &Value)> = Vec::new();
    for (index, gpu) in gpus.iter().enumerate() {
        let found = profiles.iter().filter(|p| same_model(gpu, p) && named(p, typed));
        pairs.extend(found.map(|profile| (index, profile)));
    }
    match pairs.as_slice() {
        [(index, profile)] => {
            let (index, profile) = (*index, *profile);
            Ok((gpus.into_iter().nth(index).ok_or(CliError::NoGpu)?, profile))
        }
        [] if gpus.len() == 1 => Err(none_for(&gpus[0], profiles, typed)),
        [] => Err(none_at_all(profiles, typed)),
        _ => {
            let mut which: Vec<usize> = pairs.iter().map(|(index, _)| *index).collect();
            which.dedup();
            let listed: Vec<Gpu> = gpus
                .into_iter()
                .enumerate()
                .filter(|(index, _)| which.contains(index))
                .map(|(_, gpu)| gpu)
                .collect();
            Err(CliError::WhichGpu(format!(
                "the name '{typed}' alone does not say which GPU '{command}' is about: add --gpu \
                 <id> with one of {}",
                labels(&listed)
            )))
        }
    }
}

/// The GPU and the existing profile, if any, for `save`. A GPU named, or
/// the machine's only GPU: the profile with that name among its model's,
/// or none (a new one). Several GPUs and none named: the GPU of the one
/// existing profile with that name, when there is exactly one; otherwise
/// `--gpu` is needed, as a new profile has to be for some GPU's model.
pub(crate) fn for_save<'p>(
    gpus: Vec<Gpu>,
    wanted: Option<&str>,
    profiles: &'p [Value],
    typed: &str,
) -> Result<(Gpu, Option<&'p Value>), CliError> {
    if wanted.is_some() || gpus.len() <= 1 {
        let gpu = the_one(gpus, wanted, "profile save")?;
        let existing = profiles.iter().find(|p| same_model(&gpu, p) && named(p, typed));
        return Ok((gpu, existing));
    }
    match for_gpu(gpus, None, profiles, typed, "profile save") {
        Ok((gpu, profile)) => Ok((gpu, Some(profile))),
        Err(CliError::NoSuchProfile(_)) => Err(CliError::WhichGpu(
            "this machine has several GPUs, so a new profile has to be told whose model it is \
             for: add --gpu <id> ('gputuner tune' shows the ids)"
                .to_owned(),
        )),
        Err(other) => Err(other),
    }
}

/// The profile for a command that needs no GPU (`delete`, `automatic`): a
/// profile of a model that is not on this machine can be named too. A GPU
/// named: the profile with that name among its model's. None named: the
/// one profile with that name; with several, `--gpu` or the id is needed.
pub(crate) fn by_name<'p>(
    gpus: Vec<Gpu>,
    wanted: Option<&str>,
    profiles: &'p [Value],
    typed: &str,
    command: &str,
) -> Result<&'p Value, CliError> {
    if wanted.is_some() {
        let gpu = the_one(gpus, wanted, command)?;
        let found = profiles.iter().find(|p| same_model(&gpu, p) && named(p, typed));
        return found.ok_or_else(|| none_for(&gpu, profiles, typed));
    }
    let found: Vec<&Value> = profiles.iter().filter(|p| named(p, typed)).collect();
    match found.as_slice() {
        [profile] => Ok(profile),
        [] => Err(none_at_all(profiles, typed)),
        several => {
            let ids: Vec<&str> = several.iter().filter_map(|p| p["id"].as_str()).collect();
            let here: Vec<Gpu> = gpus
                .into_iter()
                .filter(|gpu| several.iter().any(|p| same_model(gpu, p)))
                .collect();
            let by_gpu = if here.is_empty() {
                String::new()
            } else {
                format!("add --gpu <id> with one of {}, or ", labels(&here))
            };
            Err(CliError::WhichGpu(format!(
                "{} profiles are called '{typed}', for different GPU models, so '{command}' has \
                 to be told which one: {by_gpu}name it by its id: {}",
                several.len(),
                ids.join(", ")
            )))
        }
    }
}

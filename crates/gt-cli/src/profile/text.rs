//! What the `profile` commands print for people. Values are shown in the
//! words of `tune` (temperatures in degrees C); the `--json` output keeps
//! the units of the wire. Everything is rendered from the JSON the service
//! or the engine answered.

use std::fmt::Write as _;

use serde_json::Value;

use crate::commands::list as items;
use crate::render::NA;
use crate::source::DIRECT;
use crate::tune::text::{first_confirmed_lines, values, BRING_BACK};

/// Said under the heading when the in-process engine answers.
const DIRECT_NOTE: &str = "The in-process engine only reads: saving, applying, keeping or \
                           deleting a profile needs the installed GPUTuner service (to install \
                           it: gputuner service install, from an administrator terminal).";

/// A profile's name as it is typed on a command line: in quotes when it
/// holds white space.
fn typed(name: &str) -> String {
    if name.chars().any(char::is_whitespace) {
        format!("\"{name}\"")
    } else {
        name.to_owned()
    }
}

/// A command for the next step: `gputuner profile keep --gpu <id>`.
fn hint(words: &str, which: Option<&str>) -> String {
    match which {
        Some(gpu) => format!("gputuner {words} --gpu {gpu}"),
        None => format!("gputuner {words}"),
    }
}

fn name_of(profile: &Value) -> &str {
    profile["name"].as_str().unwrap_or("unnamed")
}

/// A profile's state in plain words, with the service's sentence for
/// `failed` and `suspect`, and for `untested` when it has one (a start
/// mark that was not given). A state this build does not know keeps its wire
/// name, in words.
pub(super) fn state_words(profile: &Value) -> String {
    let detail = profile["state_detail"].as_str();
    match profile["state"].as_str() {
        Some("untested") => match detail {
            Some(why) => format!("untested ({why})"),
            // Its trial was put back, or its values were tested by hand.
            None if profile["tests"]["stability"]["outcome"] == "passed" => "not kept yet".to_owned(),
            None => "untested (never applied, or its values changed since)".to_owned(),
        },
        Some("on_trial") => "on trial (applied and not yet kept)".to_owned(),
        Some("kept") => "kept (confirmed after use)".to_owned(),
        Some("failed") => format!(
            "failed ({})",
            detail.unwrap_or("the machine or the driver went down while it was on trial")
        ),
        Some("suspect") => format!(
            "suspect ({}); apply it and keep it again by hand",
            detail.unwrap_or("it was left applied with nobody watching it")
        ),
        Some(other) => other.replace('_', " "),
        None => NA.to_owned(),
    }
}

/// When a profile is applied by itself, in words. The service applies only
/// one that is marked and kept.
fn automatic_words(profile: &Value) -> String {
    let marks = &profile["automatic"];
    let when = match (marks["mains"] == true, marks["battery"] == true) {
        (true, true) => "plugged in and on battery",
        (true, false) => "plugged in",
        (false, true) => "on battery",
        (false, false) if profile["can_apply_automatically"] == true => return "no".to_owned(),
        (false, false) => {
            return "no (it changes a clock or the V/F curve, so it has to pass the stability test \
                    first)"
                .to_owned()
        }
    };
    if profile["state"] == "kept" {
        when.to_owned()
    } else {
        format!("{when}, once it is kept")
    }
}

/// The model of a profile in words, for a model no GPU of this machine has:
/// `PCI 10de:2860, subsystem 1043:1bd3, revision a1`.
fn model_words(model: &Value) -> String {
    let hex = |key: &str, digits: usize| {
        model[key].as_u64().map(|n| format!("{n:0digits$x}"))
    };
    let mut words = match (hex("vendor_id", 4), hex("device_id", 4)) {
        (Some(vendor), Some(device)) => format!("PCI {vendor}:{device}"),
        _ => format!("PCI {NA}"),
    };
    let subsystem = (hex("subsystem_vendor_id", 4), hex("subsystem_device_id", 4));
    if let (Some(vendor), Some(device)) = subsystem {
        let _ = write!(words, ", subsystem {vendor}:{device}");
    }
    if let Some(revision) = hex("revision_id", 2) {
        let _ = write!(words, ", revision {revision}");
    }
    words
}

/// A GPU of the list as people read it: its id, and its name after it.
fn label(gpu: &Value) -> String {
    let id = gpu["gpu"].as_str().unwrap_or(NA);
    match gpu["name"].as_str() {
        Some(name) => format!("{id} ({name})"),
        None => id.to_owned(),
    }
}

/// Whether `profile` is applied now, in words, from the GPUs of its model.
fn applied_words(profile: &Value, of_model: &[&Value]) -> String {
    if of_model.is_empty() {
        return "no (no GPU of its model is on this machine)".to_owned();
    }
    let to: Vec<&&Value> =
        of_model.iter().filter(|gpu| gpu["applied_profile"] == profile["id"]).collect();
    if !to.is_empty() {
        if of_model.len() == 1 {
            return "yes".to_owned();
        }
        let gpus: Vec<String> = to.iter().map(|gpu| label(gpu)).collect();
        return format!("yes, to GPU {}", gpus.join(", "));
    }
    match of_model.iter().find_map(|gpu| gpu["state_error"].as_str()) {
        Some(reason) => format!("{NA} ({reason})"),
        None => "no".to_owned(),
    }
}

/// `profile`: the stored profiles, grouped by GPU model where there are
/// several or where the model is not on this machine. `combined` is what
/// `--json` prints. `raised` are the ids of the `suspect` profiles known to
/// hold a value above a control's factory maximum: each of them is told how
/// it comes back.
pub fn list(combined: &Value, raised: &[String]) -> String {
    let mut out = String::new();
    let source = combined["source"].as_str().unwrap_or(NA);
    let _ = writeln!(out, "GPUTuner profiles (source: {source})");
    if source == DIRECT {
        let _ = writeln!(out, "{DIRECT_NOTE}");
    }
    let profiles = items(&combined["profiles"]);
    if profiles.is_empty() {
        let _ = writeln!(
            out,
            "No profiles are stored. To make one: gputuner profile save <name> --temp-limit \
             <degrees C>"
        );
        return out;
    }
    // The models, in the order of the machine's GPUs, then any others in
    // the order of the list.
    let gpus = items(&combined["gpus"]);
    let mut models: Vec<&Value> = Vec::new();
    let known = gpus.iter().map(|gpu| &gpu["model"]).filter(|model| model.is_object());
    for model in known.chain(profiles.iter().map(|profile| &profile["gpu_model"])) {
        let has_profiles = profiles.iter().any(|profile| profile["gpu_model"] == *model);
        if has_profiles && !models.contains(&model) {
            models.push(model);
        }
    }
    for model in &models {
        let of_model: Vec<&Value> = gpus.iter().filter(|gpu| gpu["model"] == **model).collect();
        let headed = models.len() > 1 || of_model.is_empty();
        let indent = if headed { "  " } else { "" };
        if headed {
            if of_model.is_empty() {
                let _ = writeln!(
                    out,
                    "\nFor a GPU model that is not on this machine ({}):",
                    model_words(model)
                );
            } else {
                let labels: Vec<String> = of_model.iter().map(|gpu| label(gpu)).collect();
                let _ = writeln!(out, "\nFor GPU {}:", labels.join(", "));
            }
        }
        for profile in profiles.iter().filter(|profile| profile["gpu_model"] == **model) {
            let _ = writeln!(out, "\n{indent}{}", name_of(profile));
            let id = profile["id"].as_str().unwrap_or(NA);
            let _ = writeln!(out, "{indent}  id: {id}");
            let _ = writeln!(out, "{indent}  sets: {}", values(&profile["values"]));
            let _ = writeln!(out, "{indent}  state: {}", state_words(profile));
            if profile["id"].as_str().is_some_and(|id| raised.iter().any(|each| each == id)) {
                let _ = writeln!(
                    out,
                    "{indent}    It holds a limit above the factory maximum. {BRING_BACK}"
                );
            }
            if let Some(test) = crate::validate::text::of_profile(&profile["tests"]) {
                let _ = writeln!(out, "{indent}  stability test: {test}");
            }
            let _ = writeln!(out, "{indent}  applied automatically: {}", automatic_words(profile));
            let _ = writeln!(out, "{indent}  applied now: {}", applied_words(profile, &of_model));
        }
    }
    out
}

/// `profile save`: what is stored now, and how to try it.
pub fn saved(
    source: &str,
    gpu: &str,
    profile: &Value,
    created: bool,
    which: Option<&str>,
) -> String {
    let mut out = String::new();
    let name = name_of(profile);
    let done = if created { "saved new profile" } else { "changed the values of profile" };
    let _ = writeln!(out, "{done} '{name}' for GPU {gpu}, source: {source}");
    let _ = writeln!(out, "  sets: {}", values(&profile["values"]));
    let _ = writeln!(out, "  state: {}", state_words(profile));
    let _ = writeln!(out, "  applied automatically: {}", automatic_words(profile));
    let _ = writeln!(out, "To try it: {}", hint(&format!("profile apply {}", typed(name)), which));
    out
}

/// `profile apply`: what is applied now, what was there before, the
/// profile's state as the service lists it after the apply (`state`, when
/// it could be had), and how to keep it or put it back.
pub fn applied(
    source: &str,
    gpu: &str,
    profile: &Value,
    state: Option<&str>,
    reply: &Value,
    which: Option<&str>,
) -> String {
    let tuning = &reply["state"];
    let mut out = String::new();
    let _ = writeln!(out, "applied profile '{}' to GPU {gpu}, source: {source}", name_of(profile));
    let _ = writeln!(out, "  applied now: {}", values(&tuning["applied"]));
    let _ = writeln!(out, "  before GPUTuner's first change: {}", values(&tuning["before"]));
    match state {
        Some(_) => {
            let _ = writeln!(out, "  profile state: {}", state_words(profile));
        }
        None => {
            let _ = writeln!(out, "  profile state: {NA} ('gputuner profile' shows it)");
        }
    }
    first_confirmed_lines(&mut out, &reply["first_confirmed"]);
    if state != Some("kept") {
        let keep = hint("profile keep", which);
        let _ = writeln!(out, "Once it has proved itself in use, keep it: {keep}");
    }
    let _ = writeln!(out, "To put back what was there before: {}", hint("tune revert", which));
    out
}

/// `profile keep`: the profile that is kept now, and how to have it applied
/// at start when it is not.
pub fn kept(source: &str, gpu: &str, profile: &Value, which: Option<&str>) -> String {
    let mut out = String::new();
    let name = name_of(profile);
    let _ = writeln!(out, "kept profile '{name}' on GPU {gpu}, source: {source}");
    let _ = writeln!(out, "  state: {}", state_words(profile));
    let _ = writeln!(out, "  applied automatically: {}", automatic_words(profile));
    let marked = ["mains", "battery"].iter().any(|supply| profile["automatic"][supply] == true);
    if !marked && profile["can_apply_automatically"] == true {
        let command = format!("profile automatic {} both", typed(name));
        let _ = writeln!(out, "To have it applied by itself: {}", hint(&command, which));
    }
    out
}

/// `profile delete`: which profile was deleted.
pub fn deleted(source: &str, profile: &Value) -> String {
    let id = profile["id"].as_str().unwrap_or(NA);
    format!("deleted profile '{}' ({id}), source: {source}\n", name_of(profile))
}

/// `profile automatic`: when the profile is applied by itself now.
pub fn automatic(source: &str, profile: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "profile '{}', source: {source}", name_of(profile));
    let _ = writeln!(out, "  applied automatically: {}", automatic_words(profile));
    if ["mains", "battery"].iter().any(|supply| profile["automatic"][supply] == true) {
        let _ = writeln!(
            out,
            "It is applied when the service starts, once per start of Windows, and ten seconds after \
             the machine was plugged in or unplugged, while it is kept. No other profile for this \
             GPU model is applied then."
        );
    }
    out
}

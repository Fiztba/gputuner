//! What the `tune` commands print for people. Temperatures are shown in
//! degrees C; the `--json` output keeps the units of the wire.
//!
//! Everything is rendered from the JSON the service or the engine answered.
//! A control or a value this build does not know is still shown, by its wire
//! name, so that nothing a newer service says is dropped.

use std::fmt::Write as _;

use gt_core::{format_temp_mc, ControlId, ControlUnit};
use serde_json::{json, Value};

use super::when;
use crate::commands::list;
use crate::render::{scalar, without_unit, NA};
use crate::source::DIRECT;

/// Said under the heading when the in-process engine answers.
const DIRECT_NOTE: &str = "The in-process engine only reads: applying a value or putting one \
                           back needs the installed GPUTuner service (to install it: gputuner \
                           service install, from an administrator terminal).";

/// The control with this wire id, when this build knows it.
fn known(id: &str) -> Option<ControlId> {
    ControlId::ALL.into_iter().find(|control| control.as_str() == id)
}

/// What a control is called at the head of its lines: `GPU temperature
/// limit`. One this build does not know keeps its wire name, in words.
fn heading(id: &str) -> String {
    match known(id).map(ControlId::label) {
        Some(label) => label.strip_prefix("the ").unwrap_or(label).to_owned(),
        None => id.replace('_', " "),
    }
}

/// What a control is called inside a sentence: `the GPU temperature limit`.
fn in_sentence(id: &str) -> String {
    known(id).map_or_else(|| format!("the control '{id}'"), |control| control.label().to_owned())
}

/// A value of a control in the control's unit, as people read it: a
/// temperature in degrees C, anything else as its number with the unit's
/// wire name in words. `n/a` when there is no value.
fn in_unit(unit: &Value, value: &Value) -> String {
    let Some(number) = value.as_i64() else { return scalar("", value) };
    if *unit == json!(ControlUnit::MillidegreesC) {
        return format_temp_mc(number);
    }
    match unit.as_str() {
        Some(name) => format!("{number} {}", name.replace('_', " ")),
        None => number.to_string(),
    }
}

/// A set of values (`applied`, `before`, `restored`) in words:
/// `GPU temperature limit 80.0 C`, several joined by commas, and `nothing`
/// for an empty set or none at all.
fn values(set: &Value) -> String {
    let one = |(key, value): (&String, &Value)| {
        let shown = match value.as_i64() {
            Some(mc) if key.ends_with("_mc") => format_temp_mc(mc),
            _ => scalar(key, value),
        };
        format!("{} {shown}", heading(without_unit(key)))
    };
    let named: Vec<String> = set.as_object().into_iter().flatten().map(one).collect();
    if named.is_empty() {
        "nothing".to_owned()
    } else {
        named.join(", ")
    }
}

/// The lines of one control: its state with the reason or the note, the
/// value now, the value this app applied, the range and the step.
/// `applied_known` is false when what is applied could not be read: a
/// control that names no applied value is then not said to have none.
fn control_lines(out: &mut String, control: &Value, applied_known: bool) {
    let unit = &control["unit"];
    let value = |field: &str| in_unit(unit, &control[field]);
    let name = heading(control["id"].as_str().unwrap_or("unnamed control"));
    let _ = writeln!(out, "    {name}:");
    let state = scalar("state", &control["state"]);
    let why: Vec<&str> =
        ["reason", "note"].into_iter().filter_map(|key| control[key].as_str()).collect();
    if why.is_empty() {
        let _ = writeln!(out, "      state: {state}");
    } else {
        let _ = writeln!(out, "      state: {state} ({})", why.join("; "));
    }
    // A control that cannot be read has no values to show.
    if control["state"] == "unavailable" {
        return;
    }
    let _ = writeln!(out, "      now: {}", value("current"));
    let applied = match &control["applied"] {
        Value::Null if applied_known => "nothing".to_owned(),
        _ => value("applied"),
    };
    let _ = writeln!(out, "      applied by GPUTuner: {applied}");
    if control["min"].is_null() && control["max"].is_null() {
        let _ = writeln!(out, "      range: {NA}");
    } else {
        let _ = writeln!(out, "      range: {} to {}", value("min"), value("max"));
    }
    let _ = writeln!(out, "      step: {}", value("step"));
    if control["reduce_only"] == true {
        let _ = writeln!(
            out,
            "      reduce-only: it can be lowered from the machine's own value, never raised \
             above it"
        );
    }
}

/// Who asked for what is applied, in words.
fn requested(source: &Value) -> String {
    match source.as_str() {
        Some("manual") => "by hand (manual)".to_owned(),
        Some(other) => other.replace('_', " "),
        None => NA.to_owned(),
    }
}

/// The lines of a GPU's tuning state: what is applied, what was there
/// before, since when and who asked, then the newest incident. `unknown` is
/// why the state is not known, when it is not; it is then never shown as
/// "nothing".
fn state_lines(out: &mut String, state: &Value, unknown: &Value, now_unix_s: u64) {
    if let Some(reason) = unknown.as_str() {
        let _ = writeln!(out, "  applied: {NA} ({reason})");
        return;
    }
    let status = state["status"].as_str();
    if status == Some("none") {
        let _ = writeln!(out, "  applied: nothing");
    } else {
        let _ = writeln!(out, "  applied: {}", values(&state["applied"]));
        // A status a newer service knows and this build does not.
        if status != Some("applied") {
            let _ = writeln!(out, "    status: {}", scalar("status", &state["status"]));
        }
        let _ = writeln!(out, "    before GPUTuner's first change: {}", values(&state["before"]));
        let since = when::moment(&state["applied_at_unix_s"], now_unix_s);
        let _ = writeln!(out, "    since: {since}");
        let _ = writeln!(out, "    requested: {}", requested(&state["source"]));
    }
    let incident = &state["last_incident"];
    if incident.is_null() {
        let _ = writeln!(out, "  last incident: none");
        return;
    }
    let kind = incident["kind"].as_str().map_or_else(|| NA.to_owned(), |k| k.replace('_', " "));
    let at = when::moment(&incident["at_unix_s"], now_unix_s);
    let _ = writeln!(out, "  last incident: {kind}, {at}");
    let _ = writeln!(out, "    {}", scalar("detail", &incident["detail"]));
}

/// `tune`: every GPU with its controls and its tuning state. `combined` is
/// what `--json` prints; `now_unix_s` is the moment ages are counted from.
pub fn show(combined: &Value, now_unix_s: u64) -> String {
    let mut out = String::new();
    let source = scalar("source", &combined["source"]);
    let _ = writeln!(out, "GPUTuner tuning (source: {source})");
    if source == DIRECT {
        let _ = writeln!(out, "{DIRECT_NOTE}");
    }
    let gpus = list(&combined["gpus"]);
    if gpus.is_empty() {
        let _ = writeln!(out, "No GPUs found.");
    }
    for gpu in gpus {
        let id = scalar("gpu", &gpu["gpu"]);
        match gpu["name"].as_str() {
            Some(name) => {
                let _ = writeln!(out, "\nGPU {id} ({name})");
            }
            None => {
                let _ = writeln!(out, "\nGPU {id}");
            }
        }
        let controls = list(&gpu["controls"]);
        if controls.is_empty() {
            let _ = writeln!(out, "  controls: none");
        } else {
            let _ = writeln!(out, "  controls:");
        }
        let unknown = &gpu["state_error"];
        for control in controls {
            control_lines(&mut out, control, unknown.is_null());
        }
        state_lines(&mut out, &gpu["state"], unknown, now_unix_s);
    }
    out
}

/// `tune set`: what is applied now, what was there before this app's first
/// change, each control this write confirmed for the first time, and
/// `put_back`, the command that undoes it. `reply` is the `apply` result.
pub fn set(source: &str, gpu: &str, reply: &Value, put_back: &str) -> String {
    let state = &reply["state"];
    let mut out = String::new();
    let _ = writeln!(out, "applied to GPU {gpu}, source: {source}");
    let _ = writeln!(out, "  applied now: {}", values(&state["applied"]));
    let _ = writeln!(out, "  before GPUTuner's first change: {}", values(&state["before"]));
    for control in list(&reply["first_confirmed"]) {
        let name = control.as_str().map_or_else(|| control.to_string(), in_sentence);
        let _ = writeln!(
            out,
            "This was the first confirmed write of {name} on this GPU model and driver: it \
             read back as written, and the control is no longer unverified."
        );
    }
    let _ = writeln!(out, "To put back what was there before: {put_back}");
    out
}

/// `tune revert`: what was put back, or that nothing was applied, and what
/// is applied now. `reply` is the `revert` result.
pub fn revert(source: &str, gpu: &str, reply: &Value) -> String {
    let restored = &reply["restored"];
    let mut out = String::new();
    if restored.as_object().is_some_and(serde_json::Map::is_empty) {
        let _ = writeln!(out, "nothing was applied to GPU {gpu}, source: {source}");
        let _ = writeln!(out, "  nothing was changed");
        return out;
    }
    let _ = writeln!(out, "put back on GPU {gpu}, source: {source}");
    let _ = writeln!(out, "  put back: {}", values(restored));
    let _ = writeln!(out, "  applied now: {}", values(&reply["state"]["applied"]));
    out
}

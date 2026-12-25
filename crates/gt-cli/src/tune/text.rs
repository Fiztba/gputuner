//! What the `tune` commands print for people. Each value of a control this
//! build knows is shown in the control's unit as people read it
//! ([`ControlUnit::format`]: `87.0 C`, `150.0 W`, `12.434 A`); the `--json`
//! output keeps the units of the wire.
//!
//! Everything is rendered from the JSON the service or the engine answered.
//! A control or a value this build does not know is still shown, by its wire
//! name with its raw numbers, so that nothing a newer service says is
//! dropped.

use std::collections::HashMap;
use std::fmt::Write as _;

use gt_core::{
    shape_of, ControlId, ControlUnit, VfCurve, VfCurveInfo, VfOffsets, VfSetting, VfShape,
    VF_STEP_FLOOR_KHZ,
};
use serde_json::Value;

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

/// The control whose value a field of a set of values holds: its wire id, with
/// the unit behind it. The memory clock offset's field has a name of its own.
fn of_field(key: &str) -> Option<ControlId> {
    match key {
        "memory_clock_offset_khz" => Some(ControlId::MemClockOffset),
        _ => known(without_unit(key)),
    }
}

/// The suffix a field of a set of values carries for a unit: the
/// `_mw` of `power_limit_mw`.
const fn suffix(unit: ControlUnit) -> &'static str {
    match unit {
        ControlUnit::MillidegreesC => "_mc",
        ControlUnit::Milliwatts => "_mw",
        ControlUnit::Milliamperes => "_ma",
        ControlUnit::Kilohertz => "_khz",
        ControlUnit::Percent => "_percent",
    }
}

/// A value of the control `id` in the control's unit, as people read it:
/// `87.0 C`, `150.0 W`. A control this build does not know, or a unit it
/// does not know, keeps its raw number, with the unit's wire name in words.
/// `n/a` when there is no value.
fn in_unit(id: &str, unit: &Value, value: &Value) -> String {
    let Some(number) = value.as_i64() else { return scalar("", value) };
    let read: Option<ControlUnit> = serde_json::from_value(unit.clone()).ok();
    if let (Some(_), Some(unit)) = (known(id), read) {
        return unit.format(number);
    }
    match unit.as_str() {
        Some(name) => format!("{number} {}", name.replace('_', " ")),
        None => number.to_string(),
    }
}

/// A set of values (`applied`, `before`, `restored`) in words:
/// `GPU temperature limit 80.0 C, power limit 150.0 W`, every value named,
/// joined by commas, and `nothing` for an empty set or none at all. A value
/// of a control this build knows, in the field of that control's unit, is
/// shown in the unit as people read it; any other keeps the generic
/// rendering of its field.
pub(crate) fn values(set: &Value) -> String {
    values_with(set, None)
}

/// [`values`], with the V/F curve said by its shape where the set holds one,
/// and otherwise in the form its points have on `curve`, the GPU's curve,
/// when that is known: `offset +45 MHz, voltage limit 900 mV`. Without it,
/// points with a voltage limit are said as `changed at N points`.
pub(crate) fn values_with(set: &Value, curve: Option<&VfCurve>) -> String {
    let one = |(key, value): (&String, &Value)| {
        let control = of_field(key);
        let name = control.map_or(without_unit(key), |control| control.as_str());
        let unit = control.map(ControlId::unit).filter(|unit| key.ends_with(suffix(*unit)));
        let shown = match (unit, value.as_i64()) {
            (Some(unit), Some(number)) => unit.format(number),
            // The fans hold a setting in words: `fixed 60 %`.
            _ if key == ControlId::Fans.as_str() => fan_setting(value),
            // The V/F curve in its form: `offset +45 MHz`.
            _ if key == ControlId::VfCurve.as_str() => curve_form(value, curve),
            _ => scalar(key, value),
        };
        format!("{} {shown}", heading(name))
    };
    // The controls this build knows in the order they are written in, then
    // any other in the order of the reply.
    let order = |key: &String| {
        let id = of_field(key);
        id.and_then(|id| ControlId::ALL.iter().position(|each| *each == id))
            .unwrap_or(ControlId::ALL.len())
    };
    let mut entries: Vec<(&String, &Value)> = set.as_object().into_iter().flatten().collect();
    entries.sort_by_key(|(key, _)| order(key));
    let named: Vec<String> = entries.into_iter().map(one).collect();
    if named.is_empty() {
        "nothing".to_owned()
    } else {
        named.join(", ")
    }
}

/// A fan setting as the wire carries it, in words: `automatic`, `fixed 60
/// %`, `maximum`, `curve 40 C 30 %, 60 C 55 %, 80 C 100 %`, `target 70 C,
/// floor 30 %`. One this build cannot read keeps the generic rendering.
fn fan_setting(value: &Value) -> String {
    match serde_json::from_value::<gt_core::FanSetting>(value.clone()) {
        Ok(setting) => setting.text(),
        Err(_) => scalar("fans", value),
    }
}

/// A setting of the V/F curve as the wire carries it, in words. One that
/// holds a shape (what is applied from a shape, a profile that holds one)
/// is said as its shape: `offset +45 MHz, voltage limit 900 mV`. Points
/// alone are said in the form they have on `curve` ([`gt_core::shape_of`]):
/// `the GPU's own`, `offset +45 MHz`, `offset +45 MHz, voltage limit 900
/// mV`, `changed at 12 points`; without the curve, only the first two and
/// the last can be told apart. A setting this build cannot read keeps the
/// generic rendering.
fn curve_form(value: &Value, curve: Option<&VfCurve>) -> String {
    let Ok(setting) = serde_json::from_value::<VfSetting>(value.clone()) else {
        return scalar("vf_curve", value);
    };
    if let Some(shape) = setting.shape() {
        return shape.shape().text();
    }
    let Some(offsets) = setting.offsets() else { return scalar("vf_curve", value) };
    offsets_form(&offsets, curve).text()
}

/// The form of `offsets` on `curve`, or, without it, the form the offsets
/// alone tell.
fn offsets_form(offsets: &VfOffsets, curve: Option<&VfCurve>) -> VfShape {
    match curve {
        Some(curve) => shape_of(curve, offsets),
        None if offsets.is_own() => VfShape::Own,
        None => match offsets.points() {
            [first, rest @ ..] if rest.iter().all(|point| point.offset_khz == first.offset_khz) => {
                VfShape::Offset { offset_khz: first.offset_khz }
            }
            _ => VfShape::Other { changed: offsets.changed() },
        },
    }
}

/// What a control `vf_curve` of a `get_controls` reply shows of the curve,
/// with the curve's step, when it is there and this build can read it. A
/// reply without a step is read with the step of 1 MHz.
fn curve_info(control: &Value) -> Option<(VfCurveInfo, i64)> {
    let info: VfCurveInfo = serde_json::from_value(control["vf_curve"].clone()).ok()?;
    let step = control["step"].as_i64().filter(|step| *step > 0).unwrap_or(VF_STEP_FLOOR_KHZ);
    Some((info, step))
}

/// The GPU's V/F curve in a control `vf_curve` of a `get_controls` reply,
/// when it is there and this build can read it.
fn curve_of(control: &Value) -> Option<VfCurve> {
    curve_info(control).map(|(info, step)| info.curve(step))
}

/// The lines of the V/F curve beside its control: the form it is in now and
/// the one applied, and its points: how many, how many can be changed, and
/// the voltages they span. While the offsets in force are those GPUTuner
/// wrote from a shape, the curve is in that shape now
/// ([`VfCurveInfo::name`]), however the GPU's own curve has moved since.
fn curve_lines(out: &mut String, control: &Value, applied_known: bool) {
    let shown = &control["vf_curve"];
    let curve = curve_of(control);
    let named = curve_info(control).and_then(|(info, step)| info.name(step));
    let now = match (&shown["offsets"], named) {
        (Value::Null, _) => format!("{NA} (an offset could not be read)"),
        (_, Some(shape)) => shape.text(),
        (offsets, None) => curve_form(offsets, curve.as_ref()),
    };
    let _ = writeln!(out, "      now: {now}");
    let applied = match &shown["applied"] {
        Value::Null if applied_known => "nothing".to_owned(),
        Value::Null => NA.to_owned(),
        offsets => curve_form(offsets, curve.as_ref()),
    };
    let _ = writeln!(out, "      applied by GPUTuner: {applied}");
    if let Some(curve) = &curve {
        let changeable = curve.points.iter().filter(|point| point.editable).count();
        let volts: Vec<u32> = curve.points.iter().filter_map(|point| point.voltage_uv).collect();
        let span = match (volts.iter().min(), volts.iter().max()) {
            (Some(low), Some(high)) => format!(", {} mV to {} mV", low / 1000, high / 1000),
            _ => String::new(),
        };
        let _ = writeln!(out, "      points: {} ({changeable} can be changed){span}", curve.points.len());
    }
}

/// The lines of one control: its state with the reason or the note, the
/// value now, the value this app applied, the range, the ceiling when a
/// raised one is in force, and the step.
/// `applied_known` is false when what is applied could not be read: a
/// control that names no applied value is then not said to have none.
/// The fans have no one number: their setting now and the one applied come
/// from `fans`, followed by a line for each fan. Nor has the V/F curve: its
/// form now and the one applied come from `vf_curve` ([`curve_lines`]).
fn control_lines(out: &mut String, control: &Value, applied_known: bool) {
    let unit = &control["unit"];
    let id = control["id"].as_str().unwrap_or("unnamed control");
    let value = |field: &str| in_unit(id, unit, &control[field]);
    let name = heading(id);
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
    let fans = &control["fans"];
    if !control["vf_curve"].is_null() {
        curve_lines(out, control, applied_known);
    } else {
        let now = match &fans["setting"] {
            _ if fans.is_null() => value("current"),
            Value::Null => "not at one setting".to_owned(),
            setting => fan_setting(setting),
        };
        let _ = writeln!(out, "      now: {now}");
        let applied = match (&control["applied"], &fans["applied"]) {
            (_, setting) if !setting.is_null() => fan_setting(setting),
            (Value::Null, _) if applied_known => "nothing".to_owned(),
            _ => value("applied"),
        };
        let _ = writeln!(out, "      applied by GPUTuner: {applied}");
    }
    // A fan setting the service holds: the speed it commands now, and the
    // guard only while it holds.
    if let Some(percent) = fans["commanded_percent"].as_u64() {
        let _ = writeln!(out, "      speed now: {percent} %");
    }
    if fans["guard_holds"] == true {
        let _ = writeln!(
            out,
            "      guard: every fan is at maximum, because the GPU came within 5 C of its \
             temperature limit"
        );
    }
    if let Some(why) = fans["not_given_back"].as_str() {
        let _ = writeln!(
            out,
            "      the fans could not be given back to the driver's own control yet ({why}); the \
             service tries again every few seconds"
        );
    }
    if control["min"].is_null() && control["max"].is_null() {
        let _ = writeln!(out, "      range: {NA}");
    } else {
        let _ = writeln!(out, "      range: {} to {}", value("min"), value("max"));
    }
    if !control["ceiling"].is_null() {
        ceiling_line(out, control, &value("ceiling"), &value("max"));
    }
    // A step has no sign, also where the values do (`1 MHz`).
    let read: Option<ControlUnit> = serde_json::from_value(unit.clone()).ok();
    let step = match (known(id).and(read), control["step"].as_i64()) {
        (Some(unit), Some(step)) => unit.format_step(step),
        _ => value("step"),
    };
    let _ = writeln!(out, "      step: {step}");
    if control["reduce_only"] == true {
        let _ = writeln!(
            out,
            "      reduce-only: it can be lowered from the machine's own value, never raised \
             above it"
        );
    }
    for fan in list(&fans["fans"]) {
        fan_line(out, fan);
    }
}

/// The line of one fan beside the control `fans`: who controls it and the
/// speed it is driven to, `fan 0: manual, 60 %`; `n/a` for what could not
/// be read.
fn fan_line(out: &mut String, fan: &Value) {
    let index = scalar("index", &fan["index"]);
    let policy = match &fan["policy"] {
        Value::String(policy) if policy == "driver" => "the driver's control".to_owned(),
        Value::String(policy) => policy.replace('_', " "),
        Value::Object(other) => match other.get("unknown") {
            Some(raw) => format!("a policy this build does not know ({raw})"),
            None => scalar("policy", &fan["policy"]),
        },
        other => scalar("policy", other),
    };
    let speed = match fan["target_percent"].as_i64() {
        Some(percent) => format!("{percent} %"),
        None => NA.to_owned(),
    };
    let _ = writeln!(out, "      fan {index}: {policy}, {speed}");
}

/// The line of a control whose ceiling a raised override has put above its
/// factory maximum: the ceiling in the control's unit (`ceiling`), that it may
/// be set up to there from an elevated administrator terminal, and that up to
/// the range's top (`max`, `n/a` when not reported) an ordinary terminal is
/// enough. Which ceiling is raised is said by the control's unit.
fn ceiling_line(out: &mut String, control: &Value, ceiling: &str, max: &str) {
    let raised = match serde_json::from_value(control["unit"].clone()) {
        Ok(ControlUnit::Milliwatts) => "a raised power ceiling",
        Ok(ControlUnit::Milliamperes) => "a raised current ceiling",
        _ => "a raised ceiling",
    };
    let ordinary = if max == NA {
        "within the range an ordinary terminal is enough".to_owned()
    } else {
        format!("up to {max} an ordinary terminal is enough")
    };
    let _ = writeln!(
        out,
        "      ceiling: {ceiling} ({raised} is in force: it may be set up to {ceiling} from an \
         elevated administrator terminal; {ordinary})"
    );
}

/// Who asked for what is applied, in words.
fn requested(source: &Value) -> String {
    match source.as_str() {
        Some("manual") => "by hand (manual)".to_owned(),
        Some("profile") => "by applying a profile (profile)".to_owned(),
        Some("start_up") => {
            "by the service when it started, from the profile marked to apply at start \
             (start_up)"
                .to_owned()
        }
        Some("plugged_in") => {
            "by the service when the machine was plugged in, from the profile marked for that \
             (plugged_in)"
                .to_owned()
        }
        Some("on_battery") => {
            "by the service when the machine went on battery, from the profile marked for that \
             (on_battery)"
                .to_owned()
        }
        Some("after_update") => {
            "by the service after an update, from the profile that was applied before it \
             (after_update)"
                .to_owned()
        }
        Some(other) => other.replace('_', " "),
        None => NA.to_owned(),
    }
}

/// The profile a state names, in words: `'Quiet' (p-3f9a1c0e5b7d2a41)`, or
/// the id alone when its name is not known.
pub(crate) fn profile_named(id: &str, names: &HashMap<String, String>) -> String {
    match names.get(id) {
        Some(name) => format!("'{name}' ({id})"),
        None => id.to_owned(),
    }
}

/// The lines that say which controls a write confirmed for the first time.
pub(crate) fn first_confirmed_lines(out: &mut String, first_confirmed: &Value) {
    for control in list(first_confirmed) {
        let name = control.as_str().map_or_else(|| control.to_string(), in_sentence);
        let _ = writeln!(
            out,
            "This was the first confirmed write of {name} on this GPU model and driver: it \
             read back as written, and the control is no longer unverified."
        );
    }
}

/// The lines of a GPU's tuning state: what is applied, what was there
/// before, since when, who asked and from which profile, then the newest
/// incident. `unknown` is why the state could not be read, when it could
/// not; it is then never shown as "nothing". A state whose status is
/// `unknown` is shown as that, with the newest incident's detail as the
/// reason. `names` are the profiles' names by id. `curve` is the GPU's V/F
/// curve, when its control shows it.
fn state_lines(
    out: &mut String,
    state: &Value,
    unknown: &Value,
    names: &HashMap<String, String>,
    now_unix_s: u64,
    curve: Option<&VfCurve>,
) {
    let values = |set: &Value| values_with(set, curve);
    if let Some(reason) = unknown.as_str() {
        let _ = writeln!(out, "  applied: {NA} ({reason})");
        return;
    }
    let status = state["status"].as_str();
    let incident = &state["last_incident"];
    if status == Some("none") {
        let _ = writeln!(out, "  applied: nothing");
    } else if status == Some("unknown") {
        let _ = writeln!(out, "  applied: not known");
        match incident["detail"].as_str() {
            Some(reason) => {
                let _ = writeln!(out, "    status: unknown ({reason})");
            }
            None => {
                let _ = writeln!(out, "    status: unknown");
            }
        }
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
        if let Some(id) = state["profile"].as_str() {
            let _ = writeln!(out, "    profile: {}", profile_named(id, names));
        }
    }
    if incident.is_null() {
        let _ = writeln!(out, "  last incident: none");
        return;
    }
    let kind = incident["kind"].as_str().map_or_else(|| NA.to_owned(), |k| k.replace('_', " "));
    let at = when::moment(&incident["at_unix_s"], now_unix_s);
    let _ = writeln!(out, "  last incident: {kind}, {at}");
    if incident["kind"] == "set_aside" {
        // Said once: an unknown status already gave the detail as its reason.
        let detail = if status == Some("unknown") { &Value::Null } else { &incident["detail"] };
        set_aside_lines(out, detail);
        return;
    }
    // Said once: an unknown status already gave the detail as its reason.
    if status != Some("unknown") || incident["detail"].as_str().is_none() {
        let _ = writeln!(out, "    {}", scalar("detail", &incident["detail"]));
    }
}

/// How a limit above the factory maximum that the safeguard set aside comes
/// back, as a sentence. `tune` says it under the incident `set_aside`, and the
/// profile listing under a `suspect` profile that holds such a limit.
pub(crate) const BRING_BACK: &str = "To bring it back, apply it and keep it again from an \
                                     elevated administrator terminal.";

/// The lines under an incident `set_aside`: what the safeguard did, in
/// words, then the service's detail (when it sent one), then what brings the
/// limit back.
fn set_aside_lines(out: &mut String, detail: &Value) {
    let _ = writeln!(
        out,
        "    The safeguard set a limit above the factory maximum aside, because it may have been \
         causing trouble."
    );
    if let Some(detail) = detail.as_str().filter(|detail| !detail.is_empty()) {
        let _ = writeln!(out, "    {detail}");
    }
    let _ = writeln!(out, "    {BRING_BACK}");
}

/// `tune`: every GPU with its controls and its tuning state. `combined` is
/// what `--json` prints; `names` are the names of the profiles the states
/// name, by id; `now_unix_s` is the moment ages are counted from.
pub fn show(combined: &Value, names: &HashMap<String, String>, now_unix_s: u64) -> String {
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
        // What this app applied is known only from a state that was read
        // and says what is applied.
        let applied_known = unknown.is_null() && gpu["state"]["status"] != "unknown";
        for control in controls {
            control_lines(&mut out, control, applied_known);
        }
        let curve = controls.iter().find(|control| control["id"] == "vf_curve").and_then(curve_of);
        state_lines(&mut out, &gpu["state"], unknown, names, now_unix_s, curve.as_ref());
    }
    out
}

/// `tune set`: what is applied now, what was there before this app's first
/// change, each control this write confirmed for the first time, and
/// `put_back`, the command that undoes it. `reply` is the `apply` result;
/// `curve` the GPU's V/F curve, when it was read for a form of it.
pub fn set(source: &str, gpu: &str, reply: &Value, put_back: &str, curve: Option<&VfCurve>) -> String {
    let state = &reply["state"];
    let mut out = String::new();
    let _ = writeln!(out, "applied to GPU {gpu}, source: {source}");
    let _ = writeln!(out, "  applied now: {}", values_with(&state["applied"], curve));
    let _ = writeln!(out, "  before GPUTuner's first change: {}", values_with(&state["before"], curve));
    first_confirmed_lines(&mut out, &reply["first_confirmed"]);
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

//! The commands. Each returns the text to print on stdout.

use std::fmt::Write as _;
use std::time::Duration;

use gt_ipc::Method;
use serde_json::{json, Value};

use crate::monitor::{self, Monitor};
use crate::render::{fields, scalar, tree, NA};
use crate::source::{CliError, Sampled, Source};
use crate::{AdapterAction, Command};

/// How to store the adapter rating, shown wherever it is not set.
const SET_RATING_HINT: &str = "gputuner adapter set <watts>";

/// `value` as indented JSON with a line feed at its end: what `--json` prints.
pub fn pretty(value: &Value) -> String {
    // Serialising a `Value` cannot fail; the fallback keeps this panic-free.
    let mut text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    text.push('\n');
    text
}

/// The items of a JSON array; none for anything that is not an array.
pub fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn run(source: &mut dyn Source, command: &Command, json: bool) -> Result<String, CliError> {
    match command {
        Command::Status => status(source, json),
        Command::Monitor(seconds) => watch(source, *seconds, json),
        Command::Baseline => baseline(source, json),
        Command::Report => {
            let result = source.call(Method::GetReport, json!({}))?;
            Ok(pretty(&result["report"]))
        }
        Command::Adapter(action) => adapter(source, *action, json),
        Command::Tune(tune) => crate::tune::run(source, tune, json),
        Command::Profile(profile) => crate::profile::run(source, profile, json),
        Command::Policies(policies) => crate::policies::run(source, policies, json),
        Command::Override(command) => crate::ceiling::run(source, command, json),
        Command::CpuCap(action) => crate::cpu_cap::run(source, *action, json),
        Command::Budget(action) => crate::budget::run(source, *action, json),
    }
}

/// Joins system, report and telemetry into one object per GPU.
fn status(source: &mut dyn Source, json: bool) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let report = source.call(Method::GetReport, json!({}))?;
    let telemetry = source.call(Method::GetTelemetry, json!({}))?;
    // A service that cannot answer this yet must not cost the rest of status.
    let settings = source.call(Method::GetSettings, json!({})).map_err(|e| e.to_string());
    let power = power_json(&telemetry["system"], &system["system_capabilities"], settings);
    let by_id = |items: &Value, pointer: &str, id: &Value| -> Value {
        let found = list(items).iter().find(|item| item.pointer(pointer) == Some(id));
        found.cloned().unwrap_or(Value::Null)
    };
    let mut gpus = Vec::new();
    for gpu in list(&system["gpus"]) {
        let id = &gpu["identity"]["id"];
        let detail = by_id(&report["report"]["gpus"], "/identity/id", id);
        let sample = by_id(&telemetry["gpus"], "/gpu", id);
        let (notes, notes_error) = baseline_notes(source, id);
        gpus.push(json!({
            "identity": gpu["identity"],
            "backend": gpu["backend"],
            "capabilities": gpu["capabilities"],
            "limits": detail["limits"],
            "baseline_trusted": detail["baseline_trusted"],
            "modifications": detail.get("modifications").cloned().unwrap_or_else(|| json!([])),
            "notes": notes,
            "notes_error": notes_error,
            "errors": detail.get("errors").cloned().unwrap_or_else(|| json!([])),
            "latest_sample": sample["sample"],
            // Why the sample has no readings, or what keeps an unused GPU
            // awake; `null` for a GPU that is simply in use.
            "latest_sample_note": crate::monitor::state_note(&sample["sample"]),
        }));
    }
    let combined = json!({
        "source": source.name(),
        "machine": system["machine"],
        "cpu": system["cpu"],
        "power_source": system["power_source"],
        "power": power,
        "gpus": gpus,
    });
    if json {
        return Ok(pretty(&combined));
    }
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner status (source: {})", source.name());
    for key in ["machine", "cpu", "power_source"] {
        tree(&mut out, 0, key, &combined[key]);
    }
    power_text(&mut out, &combined["power"]);
    if gpus.is_empty() {
        let _ = writeln!(out, "No GPUs found.");
    }
    for (index, gpu) in gpus.iter().enumerate() {
        let _ = writeln!(out, "\nGPU {} ({})", index + 1, scalar("id", &gpu["identity"]["id"]));
        let trust = match gpu["baseline_trusted"].as_bool() {
            Some(true) => "trusted",
            Some(false) => "MODIFIED - defaults are not factory values",
            None => NA,
        };
        let _ = writeln!(out, "  baseline: {trust}");
        fields(&mut out, 1, gpu);
    }
    Ok(out)
}

/// The notes of the GPU `id`'s baseline, for `status`: findings that prove
/// nothing about the machine as it is now, and never make a baseline
/// untrusted. The compatibility report does not carry them, so the
/// baseline is asked. `null` with the reason when it cannot be, which
/// costs `status` nothing else; an empty list when there is no baseline or
/// it has no notes.
fn baseline_notes(source: &mut dyn Source, id: &Value) -> (Value, Value) {
    match source.call(Method::GetBaseline, json!({ "gpu": id })) {
        Ok(reply) => {
            let notes = &reply["baseline"]["notes"];
            (if notes.is_array() { notes.clone() } else { json!([]) }, Value::Null)
        }
        Err(error) => (Value::Null, Value::String(error.to_string())),
    }
}

fn watch(source: &mut dyn Source, seconds: u64, json: bool) -> Result<String, CliError> {
    if !json {
        eprintln!("gputuner: monitoring for {seconds} s (source: {})...", source.name());
    }
    let mut stats = Monitor::default();
    let interval =
        source.stream(Duration::from_secs(seconds), &mut |sampled| match sampled {
            Sampled::Gpu(gpu, sample) => stats.add(gpu, sample),
            Sampled::System(sample) => stats.add_system(sample),
        })?;
    if stats.is_empty() {
        return Err(CliError::Data(format!("no telemetry arrived in {seconds} s")));
    }
    let summary = stats.to_json(seconds, interval, source.name());
    Ok(if json { pretty(&summary) } else { monitor::text(&summary) })
}

fn baseline(source: &mut dyn Source, json: bool) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let mut results = Vec::new();
    for gpu in list(&system["gpus"]) {
        let id = &gpu["identity"]["id"];
        results.push(source.call(Method::GetBaseline, json!({ "gpu": id }))?);
    }
    if json {
        return Ok(pretty(&json!({ "source": source.name(), "baselines": results })));
    }
    let mut out = String::new();
    if results.is_empty() {
        let _ = writeln!(out, "No GPUs found.");
    }
    for result in &results {
        let _ = writeln!(out, "GPU {}", scalar("gpu", &result["gpu"]));
        let baseline = &result["baseline"];
        if baseline.is_null() {
            let _ = writeln!(out, "  no baseline recorded");
            continue;
        }
        if baseline["trusted"].as_bool() == Some(false) {
            // Who changed it is for the findings to say: one of them is this
            // app's own override in the driver's key, which until 2026-12-02
            // was headed "another tool changed this machine" like the rest.
            let _ = writeln!(
                out,
                "  MODIFIED: these are not factory values; \"modifications\" below says what was found."
            );
        }
        fields(&mut out, 1, baseline);
    }
    Ok(out)
}

/// The power section of `status`: the latest system sample, the system
/// capabilities and the stored adapter rating. Whatever is unknown stays
/// `null`; `settings` is the `get_settings` result or why there is none.
fn power_json(sample: &Value, capabilities: &Value, settings: Result<Value, String>) -> Value {
    let (rating, rating_error) = match settings {
        Ok(result) => (result["settings"]["adapter_rating_mw"].clone(), Value::Null),
        Err(reason) => (Value::Null, Value::String(reason)),
    };
    let capabilities = if capabilities.is_array() { capabilities.clone() } else { json!([]) };
    json!({
        "on_ac": sample["on_ac"],
        "battery_present": sample["battery_present"],
        "battery_percent": sample["battery_percent"],
        "charging": sample["charging"],
        "discharging": sample["discharging"],
        "battery_rate_mw": sample["battery_rate_mw"],
        "battery_assist": sample["battery_assist"],
        // `null` where the machine has no energy meter, the reading failed,
        // or an older service does not send it.
        "cpu_package_power_mw": sample["cpu_package_power_mw"],
        // `null` where there is no battery, the machine does not give it, the
        // reading failed, or an older service does not send it.
        "battery_voltage_mv": sample["battery_voltage_mv"],
        "system_capabilities": capabilities,
        "adapter_rating_mw": rating,
        "adapter_rating_error": rating_error,
    })
}

/// Millivolts as volts with three decimals ("16.255 V"); `None` for no
/// reading.
pub(crate) fn volts_text(mv: &Value) -> Option<String> {
    let mv = mv.as_f64().filter(|mv| mv.is_finite() && *mv >= 0.0)?;
    Some(format!("{:.3} V", mv / 1000.0))
}

/// "charging at 12.3 W", "discharging at 18.3 W" and so on. The rate is shown
/// without its sign because the word already says the direction.
fn battery_state(power: &Value) -> String {
    let rate = power["battery_rate_mw"]
        .as_f64()
        .map_or_else(|| format!("(rate {NA})"), |mw| format!("at {:.1} W", mw.abs() / 1000.0));
    match (power["charging"].as_bool(), power["discharging"].as_bool()) {
        (Some(true), _) => format!("charging {rate}"),
        (_, Some(true)) => format!("discharging {rate}"),
        (Some(false), Some(false)) => "not charging or discharging".to_owned(),
        _ => NA.to_owned(),
    }
}

/// The adapter rating as shown to people: the rating, "not set" with the
/// command that sets it, or "n/a" with the reason it could not be read.
pub(crate) fn rating_text(rating: &Value, error: &Value) -> String {
    match (rating.is_null(), error.as_str()) {
        (false, _) => scalar("adapter_rating_mw", rating),
        (true, Some(reason)) => format!("{NA} ({reason})"),
        (true, None) => format!("not set (set it with: {SET_RATING_HINT})"),
    }
}

/// Human-readable form of [`power_json`].
fn power_text(out: &mut String, power: &Value) {
    let battery = if power["battery_present"].as_bool() == Some(false) {
        "not fitted".to_owned()
    } else {
        scalar("battery_percent", &power["battery_percent"])
    };
    let running_on = match power["on_ac"].as_bool() {
        Some(true) => "AC",
        Some(false) => "battery",
        None => NA,
    };
    let _ = writeln!(out, "power:");
    let _ = writeln!(out, "  battery: {battery}");
    let _ = writeln!(out, "  running on: {running_on}");
    let _ = writeln!(out, "  battery state: {}", battery_state(power));
    // Said only where there is one: a desktop gets no line for it.
    if let Some(volts) = volts_text(&power["battery_voltage_mv"]) {
        let _ = writeln!(out, "  battery voltage: {volts}");
    }
    let assist = scalar("battery_assist", &power["battery_assist"]);
    let _ = writeln!(out, "  battery assist (on AC and discharging): {assist}");
    let cpu = scalar("cpu_package_power_mw", &power["cpu_package_power_mw"]);
    let _ = writeln!(out, "  CPU package: {cpu}");
    let capabilities = list(&power["system_capabilities"]);
    if capabilities.is_empty() {
        let _ = writeln!(out, "  system capabilities: {NA}");
    } else {
        let _ = writeln!(out, "  system capabilities:");
    }
    for capability in capabilities {
        let id = scalar("id", &capability["id"]);
        let state = scalar("state", &capability["state"]);
        match capability["reason"].as_str() {
            Some(reason) => {
                let _ = writeln!(out, "    {id}: {state} ({reason})");
            }
            None => {
                let _ = writeln!(out, "    {id}: {state}");
            }
        }
    }
    let rating = rating_text(&power["adapter_rating_mw"], &power["adapter_rating_error"]);
    let _ = writeln!(out, "  adapter rating: {rating}");
}

/// `adapter`, `adapter set <watts>` and `adapter clear`. Showing only reads.
/// Setting and clearing ask the service, which changes nothing but its own
/// settings file and decides by itself whether this caller may.
fn adapter(source: &mut dyn Source, action: AdapterAction, json: bool) -> Result<String, CliError> {
    // A new rating makes the service forget the limit its drain guard
    // learned (it was learned for the adapter before): what is learned
    // now is read first, so that the answer can say what went.
    let learned_before = match action {
        AdapterAction::Show => None,
        AdapterAction::Set(_) | AdapterAction::Clear => learned_limit_mw(source),
    };
    let (name, done, reply) = match action {
        AdapterAction::Show => ("show", "", source.call(Method::GetSettings, json!({}))),
        AdapterAction::Set(rating_mw) => (
            "set",
            "stored. ",
            source.call(Method::SetAdapterRating, json!({ "rating_mw": rating_mw })),
        ),
        AdapterAction::Clear => (
            "clear",
            "cleared. ",
            source.call(Method::SetAdapterRating, json!({ "rating_mw": null })),
        ),
    };
    let result = reply.map_err(|error| match error {
        CliError::Service { code, message, .. } if code == "access_denied" => {
            CliError::NotPermitted(message)
        }
        // The service's own technical detail is in its log, not shown here.
        CliError::Service { code, .. } if code == "service_not_elevated" => {
            CliError::ServiceNotElevated
        }
        other => other,
    })?;
    // The reply is the truth: print what the service now holds, not the request.
    let settings = &result["settings"];
    if !settings.is_object() {
        return Err(CliError::Data("the reply carries no settings".into()));
    }
    let forgotten = learned_before.filter(|_| learned_limit_mw(source).is_none());
    if json {
        let mut answer = json!({ "source": source.name(), "action": name, "settings": settings });
        if let Some(mw) = forgotten {
            answer["forgot_learned_limit_mw"] = json!(mw);
        }
        return Ok(pretty(&answer));
    }
    let rating = rating_text(&settings["adapter_rating_mw"], &Value::Null);
    let mut text = format!("{done}adapter rating (source: {}): {rating}\n", source.name());
    if let Some(mw) = forgotten {
        let watts = gt_core::budget::watts_text(i64::try_from(mw).unwrap_or(i64::MAX));
        let _ = writeln!(
            text,
            "The total draw limit of {watts} W that the drain guard had learned was forgotten with it: it \
             was learned for the adapter before. (gputuner budget shows the limit in use now.)"
        );
    }
    Ok(text)
}

/// The limit the drain guard has learned, in milliwatts, as `get_budget`
/// answers it now; `None` when nothing is learned, the budget cannot be
/// read, or the service is too old to know of it.
fn learned_limit_mw(source: &mut dyn Source) -> Option<u64> {
    let reply = source.call(Method::GetBudget, json!({})).ok()?;
    reply["state"]["guard"]["learned"]["mw"].as_u64()
}

#[cfg(test)]
mod tests;

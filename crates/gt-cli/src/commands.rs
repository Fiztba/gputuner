//! The four commands. Each returns the text to print on stdout.

use std::fmt::Write as _;
use std::time::Duration;

use gt_ipc::Method;
use serde_json::{json, Value};

use crate::monitor::{self, Monitor};
use crate::render::{fields, scalar, tree, NA};
use crate::source::{CliError, Source};
use crate::Command;

fn pretty(value: &Value) -> String {
    // Serialising a `Value` cannot fail; the fallback keeps this panic-free.
    let mut text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    text.push('\n');
    text
}

fn list(value: &Value) -> &[Value] {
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
    }
}

/// Joins system, report and telemetry into one object per GPU.
fn status(source: &mut dyn Source, json: bool) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let report = source.call(Method::GetReport, json!({}))?;
    let telemetry = source.call(Method::GetTelemetry, json!({}))?;
    let by_id = |items: &Value, pointer: &str, id: &Value| -> Value {
        let found = list(items).iter().find(|item| item.pointer(pointer) == Some(id));
        found.cloned().unwrap_or(Value::Null)
    };
    let mut gpus = Vec::new();
    for gpu in list(&system["gpus"]) {
        let id = &gpu["identity"]["id"];
        let detail = by_id(&report["report"]["gpus"], "/identity/id", id);
        let sample = by_id(&telemetry["gpus"], "/gpu", id);
        gpus.push(json!({
            "identity": gpu["identity"],
            "backend": gpu["backend"],
            "capabilities": gpu["capabilities"],
            "limits": detail["limits"],
            "baseline_trusted": detail["baseline_trusted"],
            "modifications": detail.get("modifications").cloned().unwrap_or_else(|| json!([])),
            "errors": detail.get("errors").cloned().unwrap_or_else(|| json!([])),
            "latest_sample": sample["sample"],
        }));
    }
    let combined = json!({
        "source": source.name(),
        "machine": system["machine"],
        "cpu": system["cpu"],
        "power_source": system["power_source"],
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

fn watch(source: &mut dyn Source, seconds: u64, json: bool) -> Result<String, CliError> {
    if !json {
        eprintln!("gputuner: monitoring for {seconds} s (source: {})...", source.name());
    }
    let mut stats = Monitor::default();
    let interval =
        source.stream(Duration::from_secs(seconds), &mut |gpu, sample| stats.add(gpu, sample))?;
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
            let _ = writeln!(out, "  MODIFIED: another tool changed this machine; these are not factory values.");
        }
        fields(&mut out, 1, baseline);
    }
    Ok(out)
}

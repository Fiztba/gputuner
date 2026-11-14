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
            let _ = writeln!(out, "  MODIFIED: another tool changed this machine; these are not factory values.");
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
        "system_capabilities": capabilities,
        "adapter_rating_mw": rating,
        "adapter_rating_error": rating_error,
    })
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
fn rating_text(rating: &Value, error: &Value) -> String {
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
    let assist = scalar("battery_assist", &power["battery_assist"]);
    let _ = writeln!(out, "  battery assist (on AC and discharging): {assist}");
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
    if json {
        return Ok(pretty(&json!({ "source": source.name(), "action": name, "settings": settings })));
    }
    let rating = rating_text(&settings["adapter_rating_mw"], &Value::Null);
    Ok(format!("{done}adapter rating (source: {}): {rating}\n", source.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers from a fixed table and remembers what it was asked.
    #[derive(Default)]
    struct Fake {
        settings: Option<Value>,
        refuse_with: Option<&'static str>,
        system: Value,
        calls: Vec<(Method, Value)>,
    }

    impl Source for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
            self.calls.push((method, params.clone()));
            let refused = |code: &str| CliError::Service {
                method: method.name().to_owned(),
                code: code.to_owned(),
                message: "said no".to_owned(),
            };
            match method {
                Method::GetSystem => Ok(json!({
                    "machine": {}, "cpu": {}, "power_source": { "kind": "ac" }, "gpus": [],
                    "system_capabilities": [
                        { "id": "battery_telemetry", "state": "read_only" },
                        { "id": "adapter_budget", "state": "unavailable", "reason": "why not" },
                    ],
                })),
                Method::GetReport => Ok(json!({ "report": { "gpus": [] } })),
                Method::GetTelemetry => Ok(json!({ "gpus": [], "system": self.system })),
                Method::GetSettings => self
                    .settings
                    .clone()
                    .map(|settings| json!({ "settings": settings }))
                    .ok_or_else(|| refused("unavailable")),
                Method::SetAdapterRating => match self.refuse_with {
                    Some(code) => Err(refused(code)),
                    None => Ok(json!({ "settings": { "adapter_rating_mw": params["rating_mw"] } })),
                },
                _ => Err(refused("unknown_method")),
            }
        }

        fn stream(&mut self, _: Duration, _: crate::source::OnSample<'_>) -> Result<u64, CliError> {
            Ok(0)
        }
    }

    fn assisting() -> Value {
        json!({
            "timestamp_ms": 1, "on_ac": true, "battery_present": true, "charging": false,
            "discharging": true, "battery_rate_mw": -18250, "battery_percent": 74,
            "battery_assist": true,
        })
    }

    #[test]
    fn status_shows_the_power_section() {
        let rated = json!({ "adapter_rating_mw": 330_000 });
        let mut fake = Fake { settings: Some(rated), system: assisting(), ..Fake::default() };
        let shown = run(&mut fake, &Command::Status, false).unwrap();
        let expected = "power:\n  battery: 74 %\n  running on: AC\n  \
            battery state: discharging at 18.2 W\n  \
            battery assist (on AC and discharging): yes\n  system capabilities:\n    \
            battery_telemetry: read_only\n    adapter_budget: unavailable (why not)\n  \
            adapter rating: 330.0 W\n";
        assert!(shown.contains(expected), "{shown}");
        let json: Value =
            serde_json::from_str(&run(&mut fake, &Command::Status, true).unwrap()).unwrap();
        assert_eq!(json["power"]["battery_rate_mw"], json!(-18250));
        assert_eq!(json["power"]["adapter_rating_mw"], json!(330_000));
        assert_eq!(json["power"]["adapter_rating_error"], Value::Null);
        assert_eq!(json["power"]["system_capabilities"][1]["id"], "adapter_budget");
    }

    #[test]
    fn status_shows_unknown_power_readings_as_na_and_an_unset_rating_with_its_command() {
        let unset = json!({ "adapter_rating_mw": null });
        let mut fake = Fake { settings: Some(unset), ..Fake::default() };
        let shown = run(&mut fake, &Command::Status, false).unwrap();
        for line in [
            "  battery: n/a\n",
            "  running on: n/a\n",
            "  battery state: n/a\n",
            "  battery assist (on AC and discharging): n/a\n",
            "  adapter rating: not set (set it with: gputuner adapter set <watts>)\n",
        ] {
            assert!(shown.contains(line), "{line:?} missing from:\n{shown}");
        }
        let json: Value =
            serde_json::from_str(&run(&mut fake, &Command::Status, true).unwrap()).unwrap();
        assert_eq!(json["power"]["battery_percent"], Value::Null);
        assert_eq!(json["power"]["on_ac"], Value::Null);
    }

    #[test]
    fn status_survives_a_service_that_cannot_answer_get_settings() {
        let mut fake = Fake::default();
        let shown = run(&mut fake, &Command::Status, false).unwrap();
        assert!(shown.contains("  adapter rating: n/a (the service refused 'get_settings'"), "{shown}");
        assert!(!shown.contains("not set"), "{shown}");
    }

    #[test]
    fn battery_state_wording() {
        let state = |charging: Value, discharging: Value, rate: Value| {
            battery_state(&json!({
                "charging": charging, "discharging": discharging, "battery_rate_mw": rate
            }))
        };
        assert_eq!(state(json!(true), json!(false), json!(45_000)), "charging at 45.0 W");
        assert_eq!(state(json!(false), json!(true), json!(-61_240)), "discharging at 61.2 W");
        assert_eq!(state(json!(true), json!(false), Value::Null), "charging (rate n/a)");
        assert_eq!(state(Value::Null, json!(true), Value::Null), "discharging (rate n/a)");
        assert_eq!(state(json!(false), json!(false), json!(0)), "not charging or discharging");
        assert_eq!(state(Value::Null, json!(false), json!(0)), NA);
        assert_eq!(state(Value::Null, Value::Null, Value::Null), NA);
        let mut out = String::new();
        power_text(&mut out, &json!({ "battery_present": false, "on_ac": true }));
        assert!(out.contains("  battery: not fitted\n  running on: AC\n"), "{out}");
        assert!(out.contains("  system capabilities: n/a\n"), "{out}");
    }

    #[test]
    fn adapter_show_set_and_clear() {
        let rated = json!({ "adapter_rating_mw": 280_000 });
        let mut fake = Fake { settings: Some(rated), ..Fake::default() };
        let show = Command::Adapter(AdapterAction::Show);
        assert_eq!(run(&mut fake, &show, false).unwrap(), "adapter rating (source: fake): 280.0 W\n");
        let set = Command::Adapter(AdapterAction::Set(330_000));
        assert_eq!(
            run(&mut fake, &set, false).unwrap(),
            "stored. adapter rating (source: fake): 330.0 W\n"
        );
        let clear = Command::Adapter(AdapterAction::Clear);
        assert_eq!(
            run(&mut fake, &clear, false).unwrap(),
            "cleared. adapter rating (source: fake): not set \
             (set it with: gputuner adapter set <watts>)\n"
        );
        // Clearing sends an explicit null; the service refuses a missing field.
        assert_eq!(
            fake.calls,
            [
                (Method::GetSettings, json!({})),
                (Method::SetAdapterRating, json!({ "rating_mw": 330_000 })),
                (Method::SetAdapterRating, json!({ "rating_mw": null })),
            ]
        );
        let json: Value = serde_json::from_str(&run(&mut fake, &set, true).unwrap()).unwrap();
        assert_eq!(
            json,
            json!({ "source": "fake", "action": "set", "settings": { "adapter_rating_mw": 330_000 } })
        );
        let json: Value = serde_json::from_str(&run(&mut fake, &clear, true).unwrap()).unwrap();
        assert_eq!(json["settings"]["adapter_rating_mw"], Value::Null);
        assert_eq!(json["action"], "clear");
    }

    #[test]
    fn a_not_permitted_reply_says_who_may_change_the_rating() {
        let mut fake = Fake { refuse_with: Some("access_denied"), ..Fake::default() };
        let error = run(&mut fake, &Command::Adapter(AdapterAction::Set(330_000)), false).unwrap_err();
        assert!(matches!(error, CliError::NotPermitted(_)), "{error:?}");
        let text = error.to_string();
        for part in ["was not permitted", "Administrators group", "SYSTEM", "the service runs as",
            "gputuner adapter", "said no"]
        {
            assert!(text.contains(part), "{part:?} missing from:\n{text}");
        }
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(!text.contains("  "), "{text}");
        let needs = CliError::NeedsService("adapter set".into()).to_string();
        assert!(needs.contains("written only by the service") && !needs.contains("  "), "{needs}");
        // A service without administrator rights: said in plain words, on one
        // line, without the service's technical message or the error code.
        fake.refuse_with = Some("service_not_elevated");
        let error = run(&mut fake, &Command::Adapter(AdapterAction::Set(330_000)), false).unwrap_err();
        assert!(matches!(error, CliError::ServiceNotElevated), "{error:?}");
        assert_eq!(
            error.to_string(),
            "The adapter rating is stored for the whole machine, and the GPUTuner service that \
             answered runs without administrator rights, so it cannot store it. Install the \
             service: run 'gputuner service install' from an administrator terminal. Reading \
             works without the service: gputuner --direct adapter"
        );
        assert_eq!(error.to_string().lines().count(), 1);
        assert!(
            CliError::ServiceNotRunning.to_string().contains(
                "run 'gputuner service install' from an administrator terminal (use --direct"
            ),
            "{}",
            CliError::ServiceNotRunning
        );
        let error = run(&mut fake, &Command::Adapter(AdapterAction::Clear), true).unwrap_err();
        assert!(matches!(error, CliError::ServiceNotElevated), "{error:?}");
        // Any other refusal is passed on as it is.
        fake.refuse_with = Some("invalid_params");
        let error = run(&mut fake, &Command::Adapter(AdapterAction::Clear), true).unwrap_err();
        assert!(matches!(error, CliError::Service { .. }), "{error:?}");
    }
}

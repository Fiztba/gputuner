//! Tests of `status`, `baseline` and `adapter` against a fake source.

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

/// A machine with one GPU whose baseline is `baseline` (the `get_baseline`
/// example's, changed by the test), as the service answers.
struct WithBaseline {
    baseline: Value,
    baseline_refused: bool,
}

impl WithBaseline {
    /// The example's baseline: one modification and one note.
    fn example() -> Self {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/get_baseline.response.json");
        let text = std::fs::read_to_string(path).unwrap();
        let reply: Value = serde_json::from_str(&text).unwrap();
        Self { baseline: reply["result"]["baseline"].clone(), baseline_refused: false }
    }

    /// The same baseline with its note and no modification: trusted.
    fn notes_only() -> Self {
        let mut with = Self::example();
        with.baseline["modifications"] = json!([]);
        with.baseline["trusted"] = json!(true);
        with
    }
}

const GPU_ID: &str = "pci-10de-2860-0100";

impl Source for WithBaseline {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, _: Value) -> Result<Value, CliError> {
        let gpu = json!({ "identity": { "id": GPU_ID }, "backend": "nvidia", "capabilities": [] });
        let detail = json!({
            "identity": { "id": GPU_ID },
            "baseline_trusted": self.baseline["trusted"],
            "modifications": self.baseline["modifications"],
            "errors": [],
        });
        Ok(match method {
            Method::GetSystem => json!({ "gpus": [gpu], "system_capabilities": [] }),
            Method::GetReport => json!({ "report": { "gpus": [detail] } }),
            Method::GetTelemetry => json!({ "gpus": [], "system": null }),
            Method::GetSettings => json!({ "settings": { "adapter_rating_mw": null } }),
            Method::GetBaseline if self.baseline_refused => {
                return Err(CliError::Service {
                    method: method.name().into(),
                    code: "internal".into(),
                    message: "it broke".into(),
                })
            }
            Method::GetBaseline => json!({ "gpu": GPU_ID, "baseline": self.baseline }),
            other => panic!("'{}' was not expected", other.name()),
        })
    }

    fn stream(&mut self, _: Duration, _: crate::source::OnSample<'_>) -> Result<u64, CliError> {
        Ok(0)
    }
}

/// The note of the `get_baseline` example, as it is shown.
const NOTE: &str = "    The previous app left an override journal on this machine, so it once \
                    changed power limits here. It proves nothing about the machine as it is \
                    now. (evidence: romoverride-journal.json (1923 bytes, JSON array with 7 \
                    entries))\n";

fn position(text: &str, part: &str) -> usize {
    text.find(part).unwrap_or_else(|| panic!("{part:?} missing from:\n{text}"))
}

#[test]
fn baseline_shows_the_notes_under_the_modifications() {
    let text = run(&mut WithBaseline::example(), &Command::Baseline, false).unwrap();
    assert!(text.contains("  MODIFIED: another tool changed this machine"), "{text}");
    let modifications = position(&text, "\n  modifications:\n");
    let notes = position(&text, "\n  notes:\n");
    assert!(modifications < notes, "{text}");
    assert!(text.contains(&format!("\n  notes:\n{NOTE}")), "{text}");

    // Notes and no modification: trusted, and not called modified.
    let text = run(&mut WithBaseline::notes_only(), &Command::Baseline, false).unwrap();
    assert!(!text.contains("MODIFIED"), "{text}");
    assert!(text.contains("  modifications: none\n  notes:\n"), "{text}");
    assert!(text.contains(NOTE), "{text}");
    // A baseline without notes shows none of them.
    let mut plain = WithBaseline::notes_only();
    plain.baseline.as_object_mut().unwrap().remove("notes");
    let text = run(&mut plain, &Command::Baseline, false).unwrap();
    assert!(!text.contains("notes"), "{text}");
}

#[test]
fn status_shows_the_notes_under_the_modifications_and_trusts_a_baseline_with_notes_only() {
    let text = run(&mut WithBaseline::notes_only(), &Command::Status, false).unwrap();
    assert!(text.contains("  baseline: trusted\n"), "{text}");
    assert!(!text.contains("MODIFIED"), "{text}");
    assert!(text.contains("  modifications: none\n  notes:\n"), "{text}");
    assert!(text.contains(&NOTE[2..]), "{text}");
    let json: Value =
        serde_json::from_str(&run(&mut WithBaseline::notes_only(), &Command::Status, true).unwrap())
            .unwrap();
    assert_eq!(json["gpus"][0]["notes"][0]["kind"], "other_tool_state");
    assert_eq!(json["gpus"][0]["notes_error"], Value::Null);

    let text = run(&mut WithBaseline::example(), &Command::Status, false).unwrap();
    assert!(text.contains("  baseline: MODIFIED"), "{text}");
    assert!(position(&text, "\n  modifications:\n") < position(&text, "\n  notes:\n"), "{text}");

    // A baseline that cannot be asked costs status nothing but the notes.
    let mut refused = WithBaseline::notes_only();
    refused.baseline_refused = true;
    let text = run(&mut refused, &Command::Status, false).unwrap();
    let unknown = "  notes: n/a\n  notes error: the service refused 'get_baseline'";
    assert!(text.contains(unknown), "{text}");
    assert!(text.contains("  baseline: trusted\n"), "{text}");
}

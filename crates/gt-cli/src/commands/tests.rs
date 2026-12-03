//! Tests of `status`, `baseline` and `adapter` against a fake source.

use super::*;

/// Answers from a fixed table and remembers what it was asked.
#[derive(Default)]
struct Fake {
    settings: Option<Value>,
    refuse_with: Option<&'static str>,
    system: Value,
    /// What `get_budget` answers with as its learned limit, in milliwatts;
    /// a rating other than the one before forgets it, as the service does.
    learned_mw: Option<u64>,
    /// Whether `get_budget` is answered at all.
    budget_read: bool,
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
            Method::GetBudget if self.budget_read => Ok(json!({
                "state": { "guard": { "status": "off", "learned": self.learned_mw.map(|mw| json!({
                    "mw": mw, "at_unix_s": 1, "draw_mw": 262_000, "proof": "second_sag"
                })) } }
            })),
            Method::SetAdapterRating => match self.refuse_with {
                Some(code) => Err(refused(code)),
                None => {
                    let before = self.settings.as_ref().map(|settings| settings["adapter_rating_mw"].clone());
                    if before.as_ref() != Some(&params["rating_mw"]) {
                        self.learned_mw = None;
                    }
                    self.settings = Some(json!({ "adapter_rating_mw": params["rating_mw"] }));
                    Ok(json!({ "settings": { "adapter_rating_mw": params["rating_mw"] } }))
                }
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
        battery assist (on AC and discharging): yes\n  CPU package: n/a\n  \
        system capabilities:\n    \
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
            // What is learned is read before each change; with nothing
            // learned (here: a budget that cannot be read) not after it.
            (Method::GetBudget, json!({})),
            (Method::SetAdapterRating, json!({ "rating_mw": 330_000 })),
            (Method::GetBudget, json!({})),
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
fn a_new_rating_says_that_the_learned_limit_went_with_it_and_the_same_rating_does_not() {
    let rated = json!({ "adapter_rating_mw": 330_000 });
    let learned =
        || Fake { settings: Some(rated.clone()), learned_mw: Some(285_000), budget_read: true, ..Fake::default() };
    // Another rating: the service forgets, and the answer says so.
    let mut fake = learned();
    assert_eq!(
        run(&mut fake, &Command::Adapter(AdapterAction::Set(280_000)), false).unwrap(),
        "stored. adapter rating (source: fake): 280.0 W\n\
         The total draw limit of 285.0 W that the drain guard had learned was forgotten with it: it was \
         learned for the adapter before. (gputuner budget shows the limit in use now.)\n"
    );
    assert_eq!(
        fake.calls.iter().map(|(method, _)| *method).collect::<Vec<_>>(),
        [Method::GetBudget, Method::SetAdapterRating, Method::GetBudget]
    );
    // Clearing it forgets as well, and `--json` carries the figure.
    let mut fake = learned();
    let json: Value =
        serde_json::from_str(&run(&mut fake, &Command::Adapter(AdapterAction::Clear), true).unwrap()).unwrap();
    assert_eq!(json["forgot_learned_limit_mw"], 285_000);
    // The same rating again: nothing is forgotten and nothing is said of it.
    let mut fake = learned();
    assert_eq!(
        run(&mut fake, &Command::Adapter(AdapterAction::Set(330_000)), false).unwrap(),
        "stored. adapter rating (source: fake): 330.0 W\n"
    );
    let json: Value = serde_json::from_str(
        &run(&mut fake, &Command::Adapter(AdapterAction::Set(330_000)), true).unwrap(),
    )
    .unwrap();
    assert!(json.get("forgot_learned_limit_mw").is_none(), "{json}");
    // Showing the rating asks for nothing but the settings.
    let mut fake = learned();
    run(&mut fake, &Command::Adapter(AdapterAction::Show), false).unwrap();
    assert_eq!(fake.calls, [(Method::GetSettings, json!({}))]);
    // A refusal is the refusal, whatever was learned.
    let mut fake = Fake { refuse_with: Some("access_denied"), ..learned() };
    let error = run(&mut fake, &Command::Adapter(AdapterAction::Set(280_000)), false).unwrap_err();
    assert!(matches!(error, CliError::NotPermitted(_)), "{error:?}");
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
    // The heading does not say who changed it: a finding may be this app's own.
    assert!(text.contains("  MODIFIED: these are not factory values; \"modifications\" below says what was found."), "{text}");
    assert!(!text.contains("another tool changed this machine"), "{text}");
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

/// The `result` of the wire example `name` in `schemas/`.
fn example(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../schemas/{name}.json"));
    let reply: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    reply.get("result").cloned().unwrap_or(reply)
}

/// Answers from the wire examples; a test changes the system sample, the
/// system capabilities and the stream's samples.
struct Examples {
    system: Value,
    telemetry: Value,
    stream: Vec<Value>,
}

impl Examples {
    fn new() -> Self {
        let event = example("system_telemetry.event");
        Self {
            system: example("get_system.response"),
            telemetry: example("get_telemetry.response"),
            stream: vec![event["data"]["sample"].clone()],
        }
    }

    /// The `cpu_power` entry of the system capabilities.
    fn cpu_power(&mut self) -> &mut Value {
        let list = self.system["system_capabilities"].as_array_mut().unwrap();
        list.iter_mut().find(|c| c["id"] == "cpu_power").unwrap()
    }
}

impl Source for Examples {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, _: Value) -> Result<Value, CliError> {
        Ok(match method {
            Method::GetSystem => self.system.clone(),
            Method::GetReport => example("get_report.response"),
            Method::GetTelemetry => self.telemetry.clone(),
            Method::GetSettings => example("get_settings.response"),
            Method::GetBaseline => example("get_baseline.response"),
            other => panic!("'{}' was not expected", other.name()),
        })
    }

    fn stream(&mut self, _: Duration, on_sample: crate::source::OnSample<'_>) -> Result<u64, CliError> {
        for sample in &self.stream {
            on_sample(crate::source::Sampled::System(sample));
        }
        Ok(1000)
    }
}

fn status_json(source: &mut Examples) -> Value {
    serde_json::from_str(&run(source, &Command::Status, true).unwrap()).unwrap()
}

#[test]
fn status_shows_the_cpu_package_from_the_wire_examples() {
    let mut examples = Examples::new();
    let shown = run(&mut examples, &Command::Status, false).unwrap();
    let expected = "  battery assist (on AC and discharging): yes\n  CPU package: 43.1 W\n  \
                    system capabilities:\n";
    assert!(shown.contains(expected), "{shown}");
    assert!(shown.contains("    cpu_power: read_only\n"), "{shown}");
    let json = status_json(&mut examples);
    assert_eq!(json["power"]["cpu_package_power_mw"], json!(43_070));
    let ids: Vec<&Value> =
        list(&json["power"]["system_capabilities"]).iter().map(|c| &c["id"]).collect();
    assert_eq!(ids, [&json!("battery_telemetry"), &json!("adapter_budget"), &json!("cpu_power")]);
}

#[test]
fn status_shows_no_cpu_package_reading_as_na_with_null_and_from_an_older_service() {
    // A machine without an energy meter: `null`.
    let mut unmetered = Examples::new();
    unmetered.telemetry["system"]["cpu_package_power_mw"] = Value::Null;
    // An older service: no field at all.
    let mut older = Examples::new();
    older.telemetry["system"].as_object_mut().unwrap().remove("cpu_package_power_mw");
    // No system sample yet.
    let mut none = Examples::new();
    none.telemetry["system"] = Value::Null;
    for source in [&mut unmetered, &mut older, &mut none] {
        let shown = run(source, &Command::Status, false).unwrap();
        assert!(shown.contains("  CPU package: n/a\n"), "{shown}");
        let json = status_json(source);
        let power = json["power"].as_object().unwrap();
        assert_eq!(power.get("cpu_package_power_mw"), Some(&Value::Null), "{json}");
    }
}

#[test]
fn status_shows_an_unavailable_cpu_power_capability_with_its_reason() {
    let mut examples = Examples::new();
    *examples.cpu_power() = json!({
        "id": "cpu_power", "state": "unavailable", "reason": "no energy meter on this machine"
    });
    examples.telemetry["system"]["cpu_package_power_mw"] = Value::Null;
    let shown = run(&mut examples, &Command::Status, false).unwrap();
    assert!(
        shown.contains("    cpu_power: unavailable (no energy meter on this machine)\n"),
        "{shown}"
    );
    let json = status_json(&mut examples);
    assert_eq!(json["power"]["system_capabilities"][2]["state"], "unavailable");
    assert_eq!(json["power"]["system_capabilities"][2]["reason"], "no energy meter on this machine");
}

#[test]
fn monitor_summarises_the_cpu_package_in_text_and_json() {
    let mut examples = Examples::new();
    let first = examples.stream[0].clone();
    let mut lower = first.clone();
    lower["cpu_package_power_mw"] = json!(16_250);
    let mut unmetered = first.clone();
    unmetered["cpu_package_power_mw"] = Value::Null;
    let mut older = first.clone();
    older.as_object_mut().unwrap().remove("cpu_package_power_mw");
    examples.stream = vec![first, lower, unmetered, older];
    let json: Value =
        serde_json::from_str(&run(&mut examples, &Command::Monitor(4), true).unwrap()).unwrap();
    let system = &json["system"];
    assert_eq!(system["samples"].as_u64(), Some(4));
    assert_eq!(system["cpu_package_samples"].as_u64(), Some(2));
    assert_eq!(system["cpu_package_missing_samples"].as_u64(), Some(2));
    assert_eq!(system["min_cpu_package_power_mw"], json!(16_250.0));
    // (43070 + 16250) / 2 = 29660.
    assert_eq!(system["avg_cpu_package_power_mw"], json!(29_660.0));
    assert_eq!(system["max_cpu_package_power_mw"], json!(43_070.0));
    let shown = run(&mut examples, &Command::Monitor(4), false).unwrap();
    assert!(
        shown.contains(
            "  CPU package: min 16.2 W / avg 29.7 W / max 43.1 W (no reading in 2 of 4 samples)\n"
        ),
        "{shown}"
    );
}

#[test]
fn status_shows_the_battery_voltage_beside_the_battery_and_nothing_without_one() {
    let mut examples = Examples::new();
    let shown = run(&mut examples, &Command::Status, false).unwrap();
    assert!(shown.contains("  battery state: discharging at 18.2 W\n  battery voltage: 16.255 V\n"), "{shown}");
    assert_eq!(status_json(&mut examples)["power"]["battery_voltage_mv"], json!(16_255));
    // A desktop, a reading that failed, or an older service: no line at all.
    let mut none = Examples::new();
    none.telemetry["system"]["battery_voltage_mv"] = Value::Null;
    let mut older = Examples::new();
    older.telemetry["system"].as_object_mut().unwrap().remove("battery_voltage_mv");
    for source in [&mut none, &mut older] {
        let shown = run(source, &Command::Status, false).unwrap();
        assert!(!shown.contains("battery voltage"), "{shown}");
        assert_eq!(status_json(source)["power"]["battery_voltage_mv"], Value::Null);
    }
}

#[test]
fn monitor_gives_the_lowest_and_highest_battery_voltage_and_nothing_without_one() {
    let mut examples = Examples::new();
    let first = examples.stream[0].clone();
    let mut sagged = first.clone();
    sagged["battery_voltage_mv"] = json!(15_980);
    let mut unread = first.clone();
    unread["battery_voltage_mv"] = Value::Null;
    examples.stream = vec![first, sagged, unread];
    let json: Value =
        serde_json::from_str(&run(&mut examples, &Command::Monitor(3), true).unwrap()).unwrap();
    assert_eq!(json["system"]["min_battery_voltage_mv"], json!(15_980.0));
    assert_eq!(json["system"]["max_battery_voltage_mv"], json!(16_255.0));
    let shown = run(&mut examples, &Command::Monitor(3), false).unwrap();
    assert!(shown.contains("  battery voltage: lowest 15.980 V / highest 16.255 V\n"), "{shown}");
    // None read over the watch: no line.
    for sample in &mut examples.stream {
        sample["battery_voltage_mv"] = Value::Null;
    }
    let shown = run(&mut examples, &Command::Monitor(3), false).unwrap();
    assert!(!shown.contains("battery voltage"), "{shown}");
}

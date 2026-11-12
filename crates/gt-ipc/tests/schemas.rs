//! Every file in `schemas/` must parse into its Rust type and re-serialise to
//! the same JSON value, so the examples and the types cannot drift apart.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gt_core::{BatteryAssistStats, CapabilityId, CapabilityScope, CapabilityState};
use gt_ipc::methods::{
    GetBaseline, GetHistory, GetReport, GetSettings, GetSystem, GetSystemHistory, GetTelemetry,
    Hello, SetAdapterRating, SetAdapterRatingParams, Subscribe, Unsubscribe,
};
use gt_ipc::{
    Access, ErrorCode, Event, Method, MethodSpec, Request, Response, SystemTelemetryEvent, TelemetryEvent,
    SYSTEM_TELEMETRY_EVENT, TELEMETRY_EVENT,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

fn schemas_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("schemas")
}

fn load(name: &str) -> Value {
    let path = schemas_dir().join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Parses `value` as `T`, re-serialises it and checks nothing changed.
fn round_trip<T: Serialize + DeserializeOwned>(name: &str, value: &Value) -> T {
    let typed: T = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let again = serde_json::to_value(&typed).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(&again, value, "{name} changed when re-serialised");
    typed
}

fn check_method<M: MethodSpec>(seen: &mut BTreeSet<String>) -> M::Result {
    let name = format!("{}.request.json", M::NAME);
    let raw = load(&name);
    let request: Request = round_trip(&name, &raw);
    assert_eq!(request.method, M::NAME);
    assert_eq!(Method::from_name(&request.method), Some(M::METHOD));
    round_trip::<M::Params>(&name, &request.params);
    seen.insert(name);

    let name = format!("{}.response.json", M::NAME);
    let raw = load(&name);
    let response: Response = round_trip(&name, &raw);
    assert_eq!(response.id, request.id, "{name}: id must match the request");
    let result = response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message));
    let typed = round_trip::<M::Result>(&name, &result);
    seen.insert(name);
    typed
}

#[test]
fn every_schema_file_round_trips_through_its_type() {
    let mut seen = BTreeSet::new();
    check_method::<Hello>(&mut seen);
    let system = check_method::<GetSystem>(&mut seen);
    check_method::<GetBaseline>(&mut seen);
    let telemetry = check_method::<GetTelemetry>(&mut seen);
    check_method::<GetHistory>(&mut seen);
    check_method::<Subscribe>(&mut seen);
    check_method::<Unsubscribe>(&mut seen);
    let report = check_method::<GetReport>(&mut seen).report;
    let history = check_method::<GetSystemHistory>(&mut seen);
    let settings = check_method::<GetSettings>(&mut seen);
    let stored = check_method::<SetAdapterRating>(&mut seen);
    // One check per method, so a new method cannot go without examples.
    assert_eq!(seen.len(), Method::ALL.len() * 2);

    // The examples must obey the rules, not only parse.
    for set in [&system.system_capabilities, &report.system_capabilities] {
        assert!(set.is_scoped_to(CapabilityScope::System));
        let ids: Vec<CapabilityId> = set.iter().map(|c| c.id).collect();
        assert_eq!(ids, CapabilityId::system_scoped());
        // What the engine emits for a machine with a battery: read-only for
        // both, never `available` (nothing here can be changed yet).
        for capability in set.iter() {
            assert_eq!(capability.state, CapabilityState::ReadOnly, "{:?}", capability.id);
        }
    }
    assert!(system.gpus.iter().all(|g| g.capabilities.is_scoped_to(CapabilityScope::Gpu)));
    assert!(report.gpus.iter().all(|g| g.capabilities.is_scoped_to(CapabilityScope::Gpu)));
    let sample = telemetry.system.expect("the example carries a system sample");
    assert_eq!(sample.with_derived_battery_assist(), sample);
    for sample in &history.samples {
        assert_eq!(sample.with_derived_battery_assist(), *sample);
    }
    assert_eq!(history.battery_assist, BatteryAssistStats::from_samples(&history.samples));
    assert_eq!(settings.settings.adapter_rating_mw, None);
    assert!(settings.settings.validate().is_ok() && stored.settings.validate().is_ok());
    assert!(stored.settings.adapter_rating_mw.is_some());

    let name = "error.response.json";
    let response: Response = round_trip(name, &load(name));
    assert!(!response.is_ok());
    seen.insert(name.to_owned());

    // One example per error code that has a meaning of its own on the wire.
    for (name, code) in [
        ("error.service_not_elevated.response.json", ErrorCode::ServiceNotElevated),
        ("error.starting.response.json", ErrorCode::Starting),
        ("error.busy.response.json", ErrorCode::Busy),
    ] {
        let response: Response = round_trip(name, &load(name));
        let error = response.outcome.expect_err("the example is a refusal");
        assert_eq!(error.code, code, "{name}");
        assert!(!error.message.is_empty(), "{name}");
        seen.insert(name.to_owned());
    }

    let name = "telemetry.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, TELEMETRY_EVENT);
    round_trip::<TelemetryEvent>(name, &event.data);
    seen.insert(name.to_owned());

    let name = "system_telemetry.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, SYSTEM_TELEMETRY_EVENT);
    let data: SystemTelemetryEvent = round_trip(name, &event.data);
    assert_eq!(data.sample.with_derived_battery_assist(), data.sample);
    seen.insert(name.to_owned());

    // A file nobody checks would be an untested example.
    let on_disk: BTreeSet<String> = std::fs::read_dir(schemas_dir())
        .expect("schemas directory")
        .map(|entry| entry.expect("directory entry").file_name().to_string_lossy().into_owned())
        .filter(|file| file.ends_with(".json"))
        .collect();
    assert_eq!(on_disk, seen);
}

#[test]
fn method_names_are_unique_and_match_their_serde_form() {
    for method in Method::ALL {
        assert_eq!(Method::from_name(method.name()), Some(method));
        assert_eq!(serde_json::to_value(method).unwrap(), Value::from(method.name()));
        assert_eq!(method.is_mutating(), method.access() != Access::Read);
    }
    assert_eq!(Method::from_name("set_power_limit"), None);
}

#[test]
fn access_levels_follow_the_contract() {
    for method in Method::ALL {
        let expected =
            if method == Method::SetAdapterRating { Access::Configure } else { Access::Read };
        assert_eq!(method.access(), expected, "{}", method.name());
    }
    // Nothing in this build changes hardware.
    assert!(Method::ALL.iter().all(|m| m.access() < Access::Tune));
    assert_eq!(Access::ALL, [Access::Read, Access::Configure, Access::Tune]);
    for (held, required, allowed) in [
        (Access::Read, Access::Read, true),
        (Access::Read, Access::Configure, false),
        (Access::Read, Access::Tune, false),
        (Access::Configure, Access::Read, true),
        (Access::Configure, Access::Configure, true),
        (Access::Configure, Access::Tune, false),
        (Access::Tune, Access::Read, true),
        (Access::Tune, Access::Configure, true),
        (Access::Tune, Access::Tune, true),
    ] {
        assert_eq!(held.allows(required), allowed, "{held:?} for {required:?}");
    }
    assert_eq!(serde_json::to_value(Access::ALL).unwrap(), serde_json::json!(["read", "configure", "tune"]));
}

#[test]
fn set_adapter_rating_needs_the_field_but_accepts_null() {
    let parse = |text: &str| serde_json::from_str::<SetAdapterRatingParams>(text);
    assert_eq!(parse(r#"{"rating_mw":null}"#).unwrap().rating_mw, None);
    assert_eq!(parse(r#"{"rating_mw":330000}"#).unwrap().rating_mw, Some(330_000));
    // Leaving the field out must not read as "clear the rating".
    assert!(parse("{}").is_err());
    assert!(parse(r#"{"rating_mw":-1}"#).is_err());
    let cleared = SetAdapterRatingParams { rating_mw: None };
    assert_eq!(serde_json::to_string(&cleared).unwrap(), r#"{"rating_mw":null}"#);
}

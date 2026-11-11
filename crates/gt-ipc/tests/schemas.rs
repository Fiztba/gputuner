//! Every file in `schemas/` must parse into its Rust type and re-serialise to
//! the same JSON value, so the examples and the types cannot drift apart.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gt_ipc::methods::{
    GetBaseline, GetHistory, GetReport, GetSystem, GetTelemetry, Hello, Subscribe, Unsubscribe,
};
use gt_ipc::{Event, Method, MethodSpec, Request, Response, TelemetryEvent, TELEMETRY_EVENT};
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

fn check_method<M: MethodSpec>(seen: &mut BTreeSet<String>) {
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
    round_trip::<M::Result>(&name, &result);
    seen.insert(name);
}

#[test]
fn every_schema_file_round_trips_through_its_type() {
    let mut seen = BTreeSet::new();
    check_method::<Hello>(&mut seen);
    check_method::<GetSystem>(&mut seen);
    check_method::<GetBaseline>(&mut seen);
    check_method::<GetTelemetry>(&mut seen);
    check_method::<GetHistory>(&mut seen);
    check_method::<Subscribe>(&mut seen);
    check_method::<Unsubscribe>(&mut seen);
    check_method::<GetReport>(&mut seen);

    let name = "error.response.json";
    let response: Response = round_trip(name, &load(name));
    assert!(!response.is_ok());
    seen.insert(name.to_owned());

    let name = "telemetry.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, TELEMETRY_EVENT);
    round_trip::<TelemetryEvent>(name, &event.data);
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
        assert!(!method.is_mutating());
    }
    assert_eq!(Method::from_name("set_power_limit"), None);
}

//! Every file in `schemas/` must parse into its Rust type and re-serialise to
//! the same JSON value, so the examples and the types cannot drift apart.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gt_core::{
    BatteryAssistStats, CapabilityId, CapabilityScope, CapabilityState, ControlId, IncidentKind,
    TempLimitError, TuningSource, TuningStatus, TuningValues,
};
use gt_ipc::methods::{
    Apply, ApplyParams, GetBaseline, GetControls, GetHistory, GetReport, GetSettings, GetSystem,
    GetSystemHistory, GetTelemetry, GetTuningState, Hello, Revert, SetAdapterRating,
    SetAdapterRatingParams, Subscribe, Unsubscribe,
};
use gt_ipc::{
    Access, ErrorCode, Event, Method, MethodSpec, Request, Response, SystemTelemetryEvent,
    TelemetryEvent, TuningEvent, SYSTEM_TELEMETRY_EVENT, TELEMETRY_EVENT, TUNING_EVENT,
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
    let controls = check_method::<GetControls>(&mut seen);
    let applied = check_method::<Apply>(&mut seen);
    let reverted = check_method::<Revert>(&mut seen);
    let tuning = check_method::<GetTuningState>(&mut seen);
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

    // The tuning examples obey the control model.
    for control in &controls.controls {
        assert_eq!(control.unit, control.id.unit(), "{}", control.id);
        assert_eq!(control.reduce_only, control.id.reduce_only(), "{}", control.id);
        if control.state.is_readable() {
            assert!(control.min <= control.max && control.current.is_some(), "{}", control.id);
        } else {
            // What cannot be read has no numbers, only its reason.
            let numbers = [control.min, control.max, control.step, control.current, control.applied];
            assert!(numbers.iter().all(Option::is_none), "{}", control.id);
            assert!(control.state.reason().is_some_and(|reason| !reason.is_empty()));
        }
    }
    let limit = &controls.controls[0];
    assert_eq!((limit.id, &limit.state), (ControlId::GpuTempLimit, &CapabilityState::Unverified));
    assert!(limit.note.is_some(), "an unverified control says what its first change means");
    assert_eq!(applied.state.status, TuningStatus::Applied);
    assert_eq!(applied.state.source, Some(TuningSource::Manual));
    assert_eq!(applied.first_confirmed, [ControlId::GpuTempLimit]);
    let (now, before) = (applied.state.applied.unwrap(), applied.state.before.unwrap());
    assert!(now.gpu_temp_limit_mc < before.gpu_temp_limit_mc, "the limit only goes down");
    assert_eq!(reverted.state.status, TuningStatus::None);
    assert_eq!(reverted.restored, before, "a revert puts back what the apply recorded");
    assert!(reverted.state.applied.is_none() && reverted.state.before.is_none());
    // After a drop nothing is applied, and the incident says what was found.
    assert_eq!(tuning.state.status, TuningStatus::None);
    assert_eq!(tuning.state.last_incident.unwrap().kind, IncidentKind::Dropped);

    let name = "error.response.json";
    let response: Response = round_trip(name, &load(name));
    assert!(!response.is_ok());
    seen.insert(name.to_owned());

    // One example per error code that has a meaning of its own on the wire.
    for (name, code) in [
        ("error.service_not_elevated.response.json", ErrorCode::ServiceNotElevated),
        ("error.starting.response.json", ErrorCode::Starting),
        ("error.busy.response.json", ErrorCode::Busy),
        ("error.out_of_range.response.json", ErrorCode::OutOfRange),
        ("error.not_available.response.json", ErrorCode::NotAvailable),
        ("error.readback_mismatch.response.json", ErrorCode::ReadbackMismatch),
        ("error.gpu_mismatch.response.json", ErrorCode::GpuMismatch),
    ] {
        let response: Response = round_trip(name, &load(name));
        let error = response.outcome.expect_err("the example is a refusal");
        assert_eq!(error.code, code, "{name}");
        assert!(!error.message.is_empty(), "{name}");
        seen.insert(name.to_owned());
    }

    // The sentence of the range refusal is the one the control model writes.
    let refusal: Response = round_trip("out_of_range", &load("error.out_of_range.response.json"));
    let out = TempLimitError::OutOfRange { value_mc: 90_000, min_mc: 75_000, max_mc: 87_000 };
    assert_eq!(refusal.outcome.unwrap_err().message, out.to_string());

    let name = "tuning.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, TUNING_EVENT);
    let data: TuningEvent = round_trip(name, &event.data);
    assert_eq!(data.state, applied.state, "the event carries the state the apply returned");
    seen.insert(name.to_owned());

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
        let expected = match method {
            Method::SetAdapterRating => Access::Configure,
            // The two methods that change hardware, within its own limits.
            Method::Apply | Method::Revert => Access::Tune,
            _ => Access::Read,
        };
        assert_eq!(method.access(), expected, "{}", method.name());
    }
    // Reading the controls and the tuning state is open to every client.
    assert_eq!(Method::GetControls.access(), Access::Read);
    assert_eq!(Method::GetTuningState.access(), Access::Read);
    // Nothing in this build goes beyond factory limits.
    assert!(Method::ALL.iter().all(|m| m.access() < Access::Override));
    assert_eq!(Access::ALL, [Access::Read, Access::Configure, Access::Tune, Access::Override]);
    assert!(Access::ALL.windows(2).all(|pair| pair[0] < pair[1]));
    for level in Access::ALL {
        assert!(Access::Override.allows(level), "{level:?}");
        assert_eq!(level.allows(Access::Override), level == Access::Override, "{level:?}");
    }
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
    assert_eq!(
        serde_json::to_value(Access::ALL).unwrap(),
        serde_json::json!(["read", "configure", "tune", "override"])
    );
}

#[test]
fn apply_needs_its_values_and_refuses_a_control_it_does_not_know() {
    let parse = |text: &str| serde_json::from_str::<ApplyParams>(text);
    let limit = parse(r#"{"gpu":"g0","values":{"gpu_temp_limit_mc":80000}}"#).unwrap();
    assert_eq!(limit.values, TuningValues { gpu_temp_limit_mc: Some(80_000) });
    // Values that name nothing parse; the service has nothing to apply then.
    assert!(parse(r#"{"gpu":"g0","values":{}}"#).unwrap().values.is_empty());
    // Leaving the values out, or naming a control this build does not know,
    // is refused rather than read as "apply nothing" or applied in part.
    assert!(parse(r#"{"gpu":"g0"}"#).is_err());
    assert!(parse(r#"{"values":{"gpu_temp_limit_mc":80000}}"#).is_err());
    assert!(parse(r#"{"gpu":"g0","values":{"core_voltage_uv":900000}}"#).is_err());
    assert!(parse(r#"{"gpu":"g0","values":{"gpu_temp_limit_mc":"80"}}"#).is_err());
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

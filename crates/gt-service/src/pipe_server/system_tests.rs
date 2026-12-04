//! System samples (mains and battery, and the CPU package's draw) over the
//! pipe: the `system_telemetry` event, `get_telemetry`,
//! `get_system_history`, `get_system` and `get_report`, also against their
//! wire examples in `schemas/`.

use gt_core::{BatteryAssistStats, CapabilityId, CapabilityState, SystemSample};
use gt_ipc::methods as m;
use gt_ipc::{Response, ServerMessage};
use serde_json::{json, Value};

use super::dispatch::reply;
use super::history::{
    fit_history, history_cap, system_history_cap, Trim, MAX_HISTORY_SAMPLES, MAX_SYSTEM_HISTORY_SAMPLES,
};
use super::live_identify;
use super::wire_tests::{engine, Server};
use crate::testing::EXAMPLE_CPU_PACKAGE_MW;

#[test]
fn system_samples_are_streamed_and_served() {
    let server = Server::start("system", Some(engine(None)), live_identify());
    let mut client = server.connect();
    // A filter that matches no GPU does not hold the system samples back.
    let subscribed = client.ok::<m::Subscribe>(json!({ "gpus": [] }));
    assert_eq!(subscribed.interval_ms, 250);
    let mut streamed: Vec<SystemSample> = Vec::new();
    while streamed.len() < 2 {
        // The engine has no GPU, so every event is the pass's system sample.
        let event = client.event();
        assert_eq!(event.event, gt_ipc::SYSTEM_TELEMETRY_EVENT);
        let data: m::SystemTelemetryEvent = serde_json::from_value(event.data).unwrap();
        streamed.push(data.sample);
    }
    // One per sampling pass, each with the flag derived from its readings.
    assert!(streamed[1].timestamp_ms > streamed[0].timestamp_ms);
    for sample in &streamed {
        assert_eq!((sample.on_ac, sample.discharging), (Some(true), Some(true)));
        assert_eq!(sample.battery_assist, Some(true));
        assert_eq!(sample.battery_rate_mw, Some(-18_250));
        assert_eq!(sample.battery_percent, Some(74));
        assert_eq!(sample.cpu_package_power_mw, Some(EXAMPLE_CPU_PACKAGE_MW));
    }

    // Requests are answered while events keep flowing.
    let telemetry = client.ok::<m::GetTelemetry>(json!({}));
    assert!(telemetry.gpus.is_empty());
    let latest = telemetry.system.expect("the latest system sample");
    assert!(latest.timestamp_ms >= streamed[1].timestamp_ms);
    assert_eq!(latest.battery_assist, Some(true));

    let history = client.ok::<m::GetSystemHistory>(json!({}));
    assert_eq!(history.interval_ms, 250);
    assert!(!history.truncated);
    assert!(streamed.iter().all(|sample| history.samples.contains(sample)));
    assert!(history.samples.windows(2).all(|pair| pair[0].timestamp_ms < pair[1].timestamp_ms));
    let count = u32::try_from(history.samples.len()).unwrap();
    let all_assist = BatteryAssistStats { samples: count, assist_samples: count };
    assert_eq!(history.battery_assist, all_assist);

    let since = json!({ "since_ms": streamed[0].timestamp_ms });
    let later = client.ok::<m::GetSystemHistory>(since);
    assert_eq!(later.samples.first(), Some(&streamed[1]));
    assert!(!later.truncated);

    // The newest sample only; the assist count covers what is returned.
    let newest = client.ok::<m::GetSystemHistory>(json!({ "max_samples": 1 }));
    assert_eq!(newest.samples.len(), 1);
    assert!(newest.truncated);
    assert!(newest.samples[0].timestamp_ms >= latest.timestamp_ms);
    assert_eq!(newest.battery_assist, BatteryAssistStats { samples: 1, assist_samples: 1 });

    let system = client.ok::<m::GetSystem>(json!({}));
    assert!(system.gpus.is_empty());
    assert_eq!(system.system_capabilities.len(), 3);
    for id in [CapabilityId::BatteryTelemetry, CapabilityId::AdapterBudget, CapabilityId::CpuPower] {
        assert_eq!(system.system_capabilities.state(id), Some(&CapabilityState::ReadOnly));
    }
    let report = client.ok::<m::GetReport>(json!({})).report;
    assert_eq!(report.system_capabilities, system.system_capabilities);

    assert!(client.ok::<m::Unsubscribe>(json!({})).was_subscribed);
    drop(client);
    server.stop();
}

/// About the widest a system sample can be on the wire.
fn wide_sample(index: u64) -> SystemSample {
    SystemSample {
        timestamp_ms: 10_000_000_000_000_000_000 + index,
        on_ac: Some(true),
        battery_present: Some(false),
        charging: Some(false),
        discharging: Some(index % 3 == 0),
        battery_rate_mw: Some(i32::MIN),
        battery_percent: Some(u32::MAX),
        battery_assist: None,
        cpu_package_power_mw: Some(u32::MAX),
        battery_voltage_mv: Some(u32::MAX),
        // The reader takes no speed above the sanity bound.
        cpu_class_mhz: Some([Some(gt_core::cpu_cap::CPU_CAP_SANITY_MHZ); gt_core::cpu_cap::CPU_CAP_CLASSES]),
    }
    .with_derived_battery_assist()
}

fn system_history(count: u64) -> m::GetSystemHistoryResult {
    let samples: Vec<SystemSample> = (0..count).map(wide_sample).collect();
    m::GetSystemHistoryResult {
        interval_ms: 250,
        battery_assist: BatteryAssistStats::from_samples(&samples),
        samples,
        truncated: false,
    }
}

#[test]
fn an_oversized_system_history_keeps_the_newest_and_recounts_assist() {
    const COUNT: u64 = 20_000;
    let full = system_history(COUNT);
    let full_stats = full.battery_assist;
    assert!(full.encoded_len() > gt_ipc::MAX_FRAME_LEN);
    let fitted = fit_history(full);
    assert!(fitted.truncated);
    assert!(!fitted.samples.is_empty() && fitted.samples.len() < COUNT as usize);
    assert_eq!(fitted.samples.last(), Some(&wide_sample(COUNT - 1)));
    // The share is over the samples returned, not the ones that were dropped.
    assert_eq!(fitted.battery_assist, BatteryAssistStats::from_samples(&fitted.samples));
    assert_ne!(fitted.battery_assist, full_stats);
    assert_eq!(fitted.battery_assist.samples as usize, fitted.samples.len());
    let value = reply::<m::GetSystemHistory>(fitted).unwrap();
    let mut frame = Vec::new();
    gt_ipc::write_message(&mut frame, &ServerMessage::Response(Response::ok(7, value)))
        .expect("fits one frame");
}

#[test]
fn the_most_system_samples_one_call_returns_fit_one_frame_untrimmed() {
    let most = fit_history(system_history(MAX_SYSTEM_HISTORY_SAMPLES as u64));
    assert!(!most.truncated);
    assert_eq!(most.samples.len(), MAX_SYSTEM_HISTORY_SAMPLES);
    assert_eq!(system_history_cap(None), MAX_SYSTEM_HISTORY_SAMPLES);
    assert_eq!(system_history_cap(Some(0)), 1);
    assert_eq!(system_history_cap(Some(u32::MAX)), MAX_SYSTEM_HISTORY_SAMPLES);
    assert_eq!(history_cap(None), MAX_HISTORY_SAMPLES);
    assert_eq!(history_cap(Some(0)), 1);
    assert_eq!(history_cap(Some(7)), 7);
    assert_eq!(history_cap(Some(u32::MAX)), MAX_HISTORY_SAMPLES);
}

/// The example of a message in `schemas/`.
fn example(file: &str) -> Value {
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    serde_json::from_str(&std::fs::read_to_string(schemas.join(file)).unwrap()).unwrap()
}

/// The names of an object's fields, sorted.
fn fields(value: &Value) -> Vec<String> {
    let mut names: Vec<String> = value.as_object().expect("an object").keys().cloned().collect();
    names.sort();
    names
}

/// A system sample as the service sent it, against the example's: the same
/// fields, and the same readings where the test machine is the example's
/// (on mains, discharging, the CPU package at the example's draw).
fn assert_like_example(sent: &Value, example: &Value) {
    assert_eq!(fields(sent), fields(example), "{sent}");
    for field in [
        "on_ac",
        "battery_present",
        "charging",
        "discharging",
        "battery_rate_mw",
        "battery_percent",
        "battery_assist",
        "cpu_package_power_mw",
        "battery_voltage_mv",
    ] {
        assert_eq!(sent[field], example[field], "{field}");
    }
}

/// The result of a call that succeeded, as it came over the pipe.
fn result_of(response: Response) -> Value {
    response.outcome.unwrap_or_else(|error| panic!("the call failed: {error:?}"))
}

#[test]
fn every_system_answer_is_as_its_wire_example_has_it() {
    let server = Server::start("system-wire", Some(engine(None)), live_identify());
    let mut client = server.connect();
    client.ok::<m::Subscribe>(json!({ "gpus": [] }));

    let event = client.event();
    let wanted = example("system_telemetry.event.json");
    assert_eq!(event.event, wanted["event"]);
    assert_like_example(&event.data["sample"], &wanted["data"]["sample"]);

    let telemetry = result_of(client.call(m::GetTelemetry::NAME, json!({})));
    let wanted = example("get_telemetry.response.json");
    assert_eq!(fields(&telemetry), fields(&wanted["result"]));
    assert_like_example(&telemetry["system"], &wanted["result"]["system"]);

    let history = result_of(client.call(m::GetSystemHistory::NAME, json!({})));
    let wanted = example("get_system_history.response.json");
    assert_eq!(fields(&history), fields(&wanted["result"]));
    let samples = history["samples"].as_array().unwrap();
    assert!(!samples.is_empty());
    for sample in samples {
        assert_like_example(sample, &wanted["result"]["samples"][1]);
    }

    // The system capabilities, word for word: the test machine has a
    // battery and the meter of the CPU package's draw, like the example's.
    let system = result_of(client.call(m::GetSystem::NAME, json!({})));
    let wanted = example("get_system.response.json");
    assert_eq!(fields(&system), fields(&wanted["result"]));
    assert_eq!(system["system_capabilities"], wanted["result"]["system_capabilities"]);

    let report = result_of(client.call(m::GetReport::NAME, json!({})));
    let wanted = example("get_report.response.json");
    assert_eq!(
        report["report"]["system_capabilities"],
        wanted["result"]["report"]["system_capabilities"]
    );

    drop(client);
    server.stop();
}

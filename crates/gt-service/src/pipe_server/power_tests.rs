//! `get_power_policies` over a real pipe, on a private pipe name per test.
//!
//! The engines have GPUs on the engine crate's fake backend, whose power
//! reading is whatever the test gives it: nothing here touches hardware.

use gt_core::{GpuError, ItemError, Partial, PowerReading};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::tuning_tests::{schema, ADMIN_SID};
use super::wire_tests::Server;
use crate::testing::{administrator, engine_with_gpus, power_gpu, standard_user, unique_gpu};

const USER_SID: &str = "S-1-5-21-10-20-30-1001";

/// The reading and the errors of the schema example.
fn example_reading() -> Partial<PowerReading> {
    let result = schema("get_power_policies.response.json")["result"].clone();
    let value: PowerReading = serde_json::from_value(result["power"].clone()).unwrap();
    let errors: Vec<ItemError> = serde_json::from_value(result["errors"].clone()).unwrap();
    Partial::with_errors(value, errors)
}

#[test]
fn a_read_client_gets_the_reading_in_the_shape_of_the_schema_example() {
    let gpu = unique_gpu("power-read");
    let engine = engine_with_gpus(vec![power_gpu(&gpu, Some(example_reading()))]);
    // A standard user: read access and nothing more.
    let server = Server::start("power-read", Some(engine), standard_user(USER_SID));
    let mut client = server.connect();

    let raw = client.call(m::GetPowerPolicies::NAME, json!({ "gpu": gpu })).outcome.unwrap();
    // The schema example, field for field and in its nesting, apart from the
    // GPU's id. Its one error is passed on as it was read.
    let mut example = schema("get_power_policies.response.json")["result"].clone();
    example["gpu"] = json!(gpu);
    assert_eq!(raw, example);
    assert_eq!(raw["errors"].as_array().map(Vec::len), Some(1));

    let typed = client.ok::<m::GetPowerPolicies>(json!({ "gpu": gpu }));
    assert_eq!(typed.gpu.as_str(), gpu);
    assert_eq!(Partial::with_errors(typed.power, typed.errors), example_reading());
    drop(client);
    server.stop();
}

#[test]
fn every_error_of_the_reading_is_passed_on() {
    let gpu = unique_gpu("power-errors");
    let mut reading = Partial::failed(
        "power_policies",
        GpuError::not_supported("reading the power policies"),
    );
    reading.push_error("platform_power_budget", GpuError::other("not initialised"));
    let engine = engine_with_gpus(vec![power_gpu(&gpu, Some(reading.clone()))]);
    let server = Server::start("power-errors", Some(engine), standard_user(USER_SID));
    let mut client = server.connect();

    let result = client.ok::<m::GetPowerPolicies>(json!({ "gpu": gpu }));
    assert_eq!(result.power, PowerReading::default());
    assert_eq!(result.errors, reading.errors);
    let raw = client.call(m::GetPowerPolicies::NAME, json!({ "gpu": gpu })).outcome.unwrap();
    let items: Vec<&str> =
        raw["errors"].as_array().unwrap().iter().map(|e| e["item"].as_str().unwrap()).collect();
    assert_eq!(items, ["power_policies", "platform_power_budget"]);
    drop(client);
    server.stop();
}

#[test]
fn a_gpu_with_nothing_to_report_gives_an_empty_reading_and_no_error() {
    let gpu = unique_gpu("power-empty");
    let engine = engine_with_gpus(vec![power_gpu(&gpu, None)]);
    let server = Server::start("power-empty", Some(engine), standard_user(USER_SID));
    let mut client = server.connect();

    let raw = client.call(m::GetPowerPolicies::NAME, json!({ "gpu": gpu })).outcome.unwrap();
    // Every value that is missing is `null`, never zero.
    let empty = json!({
        "gpu": gpu,
        "power": {
            "policies": [],
            "platform": null,
            "limit_mw": null,
            "limit_source": null,
            "enforced_limit_mw": null
        },
        "errors": []
    });
    assert_eq!(raw, empty);
    drop(client);
    server.stop();
}

#[test]
fn an_unknown_gpu_is_refused_as_get_controls_refuses_one() {
    let gpu = unique_gpu("power-unknown");
    let engine = engine_with_gpus(vec![power_gpu(&gpu, Some(example_reading()))]);
    let server = Server::start("power-unknown", Some(engine), standard_user(USER_SID));
    let mut client = server.connect();

    for method in [m::GetPowerPolicies::NAME, m::GetControls::NAME] {
        let error = client.refused(method, json!({ "gpu": "nope" }));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{method}");
        assert_eq!(error.message, "there is no GPU with the id `nope`", "{method}");
    }
    // Params that do not name a GPU are a mistake in the request too.
    for bad in [json!({}), Value::Null, json!({ "gpu": 7 })] {
        let error = client.refused(m::GetPowerPolicies::NAME, bad.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    // And the connection goes on answering.
    assert_eq!(client.ok::<m::GetPowerPolicies>(json!({ "gpu": gpu })).errors.len(), 1);
    drop(client);
    server.stop();
}

#[test]
fn it_is_answered_while_a_stop_is_in_progress_like_every_other_read() {
    let gpu = unique_gpu("power-stopping");
    let engine = engine_with_gpus(vec![power_gpu(&gpu, Some(example_reading()))]);
    let server = Server::start("power-stopping", Some(engine), administrator(ADMIN_SID));
    let mut client = server.connect();
    let before = client.ok::<m::GetPowerPolicies>(json!({ "gpu": gpu }));
    // What the stop does before it puts anything back.
    server.ctx.slot.end_tuning();

    let during = client.ok::<m::GetPowerPolicies>(json!({ "gpu": gpu }));
    assert_eq!(during, before);
    // The other reads answer the same way.
    assert_eq!(client.ok::<m::GetControls>(json!({ "gpu": gpu })).gpu.as_str(), gpu);
    assert_eq!(client.ok::<m::GetSystem>(json!({})).gpus.len(), 1);
    drop(client);
    server.stop();
}

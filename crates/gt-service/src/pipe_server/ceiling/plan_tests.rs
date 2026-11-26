//! `plan_override` over a real pipe, on a private pipe name per test, plus
//! the pure mapping of its errors.
//!
//! The GPUs are on the engine crate's fake backend, whose driver key, maps
//! and encoding live in memory; every image is made up in the test's
//! memory. Nothing here touches hardware, the driver or the registry, and a
//! plan writes nothing at all.

use gt_core::{
    GpuError, GpuId, KeyEffect, MapField, MapPolicy, PowerMap, PowerPolicyRole, PowerPolicyUnit,
};
use gt_engine::testing::{fake_current_map, fake_key_value, FakeCeiling};
use gt_engine::PlanError;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::super::tuning_tests::{schema, ADMIN_SID};
use super::super::wire_tests::Server;
use super::plan_failure;
use super::tests::{image_of, Rig, USER_SID};
use crate::log;
use crate::testing::{ceiling_gpu, elevated_administrator, engine_with_gpus, standard_user};

/// The GPU of the wire example.
const EXAMPLE_GPU: &str = "pci-10de-2860-0100";

/// The map the wire example was made from: the board power, policy 2, with
/// a factory maximum of 140 W that the driver does not confirm now, and the
/// core rail, policy 13, with 150 A, on firmware version 95.06.25.00.4A.
fn example_map() -> PowerMap {
    let field = |offset, factory, confirmed| MapField { offset, factory, confirmed };
    PowerMap {
        firmware_version: "95.06.25.00.4A".into(),
        table_offset: 0x8_A350,
        entry_bytes: 91,
        entries: 20,
        field_position: 2,
        policies: vec![
            MapPolicy {
                index: 2,
                role: PowerPolicyRole::TotalBoardPower,
                unit: PowerPolicyUnit::Milliwatt,
                min: field(0x8_A3EC, 5_000, true),
                default: field(0x8_A3F0, 115_000, true),
                max: field(0x8_A3F4, 140_000, false),
            },
            MapPolicy {
                index: 13,
                role: PowerPolicyRole::CoreRail,
                unit: PowerPolicyUnit::Milliampere,
                min: field(0x8_A7D5, 1_000, true),
                default: field(0x8_A7D9, 150_000, true),
                max: field(0x8_A7DD, 150_000, true),
            },
        ],
        key_effect: KeyEffect::InEffect,
    }
}

#[test]
fn a_read_client_gets_the_wire_example_exactly() {
    let ceiling = FakeCeiling::new();
    let image = image_of(64);
    ceiling.set_map(&image, Ok(example_map()));
    // Somebody else's two values, one of them on the board power maximum.
    ceiling.set_key_values(vec![
        fake_key_value("romOverride00", 0x8_A3F4, 175_000),
        fake_key_value("romOverride01", 0x8_A3F0, 175_000),
    ]);
    let engine = engine_with_gpus(vec![ceiling_gpu(EXAMPLE_GPU, Some(ceiling.clone()))]);
    engine.put_firmware_image(&GpuId::new(EXAMPLE_GPU), &image).unwrap();
    let server = Server::start("plan-example", Some(engine), standard_user(USER_SID));
    let mut client = server.connect();

    let request = schema("plan_override.request.json");
    assert_eq!(request["method"], m::PlanOverride::NAME);
    let answer = client.call(m::PlanOverride::NAME, request["params"].clone()).outcome.unwrap();
    // The example carries the soft limit of a power ceiling that is not shown
    // to fit the power adapter: no adapter rating is stored here, and the
    // request does not acknowledge it.
    let example = schema("plan_override.response.json")["result"].clone();
    assert_eq!(answer, example, "the answer is the example");
    assert_eq!(ceiling.encoded(), [vec![(0x8_A3F4, 230_000), (0x8_A7DD, 250_000)]]);
    // A plan writes nothing, so nothing about it is logged.
    let lines = log::capture::containing(EXAMPLE_GPU);
    assert!(lines.iter().all(|line| !line.contains("plan_override")), "{lines:?}");
    drop(client);
    server.stop();
}

#[test]
fn every_failure_has_its_code() {
    let rig = Rig::start("plan-errors", standard_user(USER_SID));
    let image = image_of(32);
    rig.ceiling.set_map(&image, Ok(fake_current_map()));
    rig.engine().put_firmware_image(&GpuId::new(rig.gpu.as_str()), &image).unwrap();
    let mut client = rig.server.connect();
    let gpu = rig.gpu.as_str();
    let call = |client: &mut super::super::wire_tests::Client, params: Value| {
        client.refused(m::PlanOverride::NAME, params)
    };

    // A GPU the engine does not know, as `get_override` answers it.
    let error = call(&mut client, json!({ "gpu": "nope", "request": { "proof": true } }));
    let expected = (ErrorCode::InvalidParams, "there is no GPU with the id `nope`");
    assert_eq!((error.code, error.message.as_str()), expected);
    // A request of no meaning, and one that cannot be read.
    let error = call(&mut client, json!({ "gpu": gpu, "request": {} }));
    let text = "the request names neither the proof nor a ceiling";
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::InvalidParams, text));
    let bad = [
        json!({ "gpu": gpu, "request": { "memory_rail_ceiling_ma": 1 } }),
        json!({ "gpu": gpu }),
        Value::Null,
    ];
    for params in bad {
        assert_eq!(call(&mut client, params.clone()).code, ErrorCode::InvalidParams, "{params}");
    }
    // A role the map does not hold is the request's mistake on this GPU.
    let mut map = fake_current_map();
    map.policies.retain(|policy| policy.role != PowerPolicyRole::BoardInputCurrent);
    rig.ceiling.set_map(&image, Ok(map));
    let params = json!({ "gpu": gpu, "request": { "input_current_ceiling_ma": 13000 } });
    let error = call(&mut client, params);
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert!(error.message.contains("holds no board input current policy"), "{}", error.message);
    // A ceiling that is no raise.
    let error = call(&mut client, json!({ "gpu": gpu, "request": { "power_ceiling_mw": 170000 } }));
    let text = "for the power ceiling, a ceiling of 170.0 W is not above the factory maximum of \
                175.0 W; there is nothing to raise";
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::OutOfRange, text));
    // A backend that refuses to encode.
    rig.ceiling.refuse_encoding(Some(GpuError::other("the firmware version cannot be encoded")));
    let error = call(&mut client, json!({ "gpu": gpu, "request": { "proof": true } }));
    let expected = (ErrorCode::InvalidParams, "the firmware version cannot be encoded");
    assert_eq!((error.code, error.message.as_str()), expected);
    rig.ceiling.refuse_encoding(None);
    let plan = client.ok::<m::PlanOverride>(json!({ "gpu": gpu, "request": { "proof": true } })).plan;
    assert!(plan.proof && plan.can_apply(), "{plan:?}");
    drop(client);
    rig.finish();
}

#[test]
fn without_an_image_a_plan_says_why_and_while_starting_there_is_none() {
    let rig = Rig::start("plan-none", standard_user(USER_SID));
    let mut client = rig.server.connect();
    let params = json!({ "gpu": rig.gpu, "request": { "power_ceiling_mw": 200000 } });
    let plan = client.ok::<m::PlanOverride>(params).plan;
    assert!(plan.values.is_empty() && plan.warnings.is_empty());
    let ids: Vec<_> = plan.blockers.iter().map(|blocker| blocker.id).collect();
    use gt_core::PlanBlockerId::*;
    assert_eq!(ids, [NoMap, ProofNeeded, UnvalidatedNotAllowed]);
    assert!(rig.ceiling.key_reads() >= 1, "the key is read for the request");
    drop(client);
    rig.finish();

    let server = Server::start("plan-starting", None, elevated_administrator(ADMIN_SID));
    let mut client = server.connect();
    let params = json!({ "gpu": "g", "request": { "proof": true } });
    let error = client.refused(m::PlanOverride::NAME, params);
    assert_eq!(error.code, ErrorCode::Starting);
    drop(client);
    server.stop();
}

#[test]
fn the_plan_errors_of_the_engine_become_the_wires() {
    let unknown = PlanError::UnknownGpu(GpuId::new("nope"));
    let failure = (ErrorCode::InvalidParams, "there is no GPU with the id `nope`".to_owned());
    assert_eq!(plan_failure(&unknown), failure);
    let invalid = PlanError::Invalid("the request names neither the proof nor a ceiling".into());
    assert_eq!(plan_failure(&invalid), (ErrorCode::InvalidParams, invalid.to_string()));
    let out = PlanError::OutOfRange("for the power ceiling, a ceiling of 1.0 W is not above".into());
    assert_eq!(plan_failure(&out), (ErrorCode::OutOfRange, out.to_string()));
}

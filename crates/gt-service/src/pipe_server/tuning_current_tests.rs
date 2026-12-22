//! The current limits over a real pipe, on a private pipe name per test:
//! what `get_controls` lists, what an `apply` with a current limit answers
//! for a client that holds `tune`, what is refused and with which code, and
//! what the log says, every value in amperes.
//!
//! The engines have one GPU on the engine crate's fake controls, which live
//! in memory: nothing here touches hardware, and every journal goes to a
//! temporary folder.

use gt_core::{CapabilityState, ControlId, TuningState};
use gt_engine::testing::{FakeControls, NO_MEMORY_RAIL_POLICY};
use gt_engine::tuning::JOURNAL_FILE;
use gt_ipc::methods as m;
use gt_ipc::{Access, ErrorCode, Method};
use serde_json::{json, Value};

use super::tuning::refused_line;
use super::tuning_power_tests::Rig;
use super::tuning_tests::ADMIN_SID;
use crate::access::Refusal;
use crate::testing::{administrator, standard_user};

const USER_SID: &str = "S-1-5-21-10-20-30-1001";
const LIMIT: ControlId = ControlId::PowerLimit;
const CORE: ControlId = ControlId::CoreRailCurrentLimit;
const INPUT: ControlId = ControlId::InputCurrentLimit;

/// A server over what the development laptop reports, its current limits
/// among it: the core rail at 189 A, the input current at 12.434 A, and no
/// policy for the memory rail.
fn laptop(tag: &str, identify: std::sync::Arc<super::Identify>) -> Rig {
    Rig::over(tag, FakeControls::laptop_with_currents(), identify)
}

/// The params of an `apply` with a core rail and an input current limit.
fn rails(rig: &Rig, core_ma: u32, input_ma: u32) -> Value {
    rig.apply(json!({ "core_rail_current_limit_ma": core_ma, "input_current_limit_ma": input_ma }))
}

#[test]
fn a_tune_client_reads_the_current_limits_in_milliamperes() {
    let rig = laptop("current-read", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let ids: Vec<&str> = raw["controls"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "gpu_temp_limit",
            "power_limit",
            "core_rail_current_limit",
            "input_current_limit",
            "memory_rail_current_limit",
            "platform_envelope"
        ]
    );
    let unverified = "not yet confirmed on this GPU model and driver: the first change is a test \
                      that is read back and can be put back";
    assert_eq!(
        raw["controls"][2],
        json!({
            "id": "core_rail_current_limit", "state": "unverified", "unit": "milliamperes",
            "min": 1, "max": 189_000, "step": 100, "current": 189_000, "applied": null,
            "reduce_only": false, "note": unverified, "ceiling": null
        })
    );
    assert_eq!(
        raw["controls"][3],
        json!({
            "id": "input_current_limit", "state": "unverified", "unit": "milliamperes",
            "min": 1_000, "max": 12_434, "step": 100, "current": 12_434, "applied": null,
            "reduce_only": false, "note": unverified, "ceiling": null
        })
    );
    assert_eq!(
        raw["controls"][4],
        json!({
            "id": "memory_rail_current_limit", "state": "unavailable",
            "reason": NO_MEMORY_RAIL_POLICY, "unit": "milliamperes",
            "min": null, "max": null, "step": null, "current": null, "applied": null,
            "reduce_only": false, "note": null, "ceiling": null
        })
    );
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    drop(client);
    rig.finish();
}

#[test]
fn a_tune_client_applies_and_reverts_current_limits_and_the_log_says_amperes() {
    let rig = laptop("current-apply", administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let raw = client.call(m::Apply::NAME, rails(&rig, 188_000, 12_000)).outcome.unwrap();
    let applied = json!({ "core_rail_current_limit_ma": 188_000, "input_current_limit_ma": 12_000 });
    let before = json!({ "core_rail_current_limit_ma": 189_000, "input_current_limit_ma": 12_434 });
    assert_eq!(raw["state"]["status"], "applied");
    assert_eq!((&raw["state"]["applied"], &raw["state"]["before"]), (&applied, &before));
    assert_eq!(raw["first_confirmed"], json!(["core_rail_current_limit", "input_current_limit"]));
    assert_eq!(rig.controls.writes(), [(CORE, 188_000), (INPUT, 12_000)], "in the fixed order");

    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let core = listed.iter().find(|control| control.id == CORE).unwrap();
    assert_eq!((core.state.clone(), core.applied, core.current), (CapabilityState::Available, Some(188_000), Some(188_000)));

    rig.controls.forget_writes();
    let reverted = client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    assert_eq!(reverted["restored"], before);
    assert_eq!(rig.controls.writes(), [(CORE, 189_000), (INPUT, 12_434)]);
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(rig.id()));

    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (core_rail_current_limit 188.0 A, \
             input_current_limit 12.0 A): applied; before: core_rail_current_limit 189.0 A, \
             input_current_limit 12.434 A; first confirmed write of core_rail_current_limit, \
             input_current_limit on this GPU model and driver"
        )
    );
    assert_eq!(
        rig.line("put back"),
        format!(
            "tuning: revert by {ADMIN_SID} on GPU {gpu}: put back core_rail_current_limit 189.0 A, \
             input_current_limit 12.434 A"
        )
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_refused_current_value_reaches_the_wire_with_its_code_and_writes_nothing() {
    let rig = laptop("current-errors", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let refused = |client: &mut super::wire_tests::Client, params: Value, code: ErrorCode, text: &str| {
        let error = client.refused(m::Apply::NAME, params);
        assert_eq!((error.code, error.message.as_str()), (code, text));
    };
    refused(
        &mut client,
        rig.apply(json!({ "input_current_limit_ma": 12_500 })),
        ErrorCode::OutOfRange,
        "12.5 A is outside the 1.0 A to 12.434 A this GPU allows for the input current limit",
    );
    refused(
        &mut client,
        rig.apply(json!({ "core_rail_current_limit_ma": 187_223 })),
        ErrorCode::OutOfRange,
        "187.223 A is not a whole multiple of 0.1 A, the step of the core rail current limit",
    );
    refused(
        &mut client,
        rig.apply(json!({ "memory_rail_current_limit_ma": 20_000 })),
        ErrorCode::NotAvailable,
        &format!("the memory rail current limit cannot be changed here: {NO_MEMORY_RAIL_POLICY}"),
    );
    for bad in [json!({ "input_current_limit_ma": -1 }), json!({ "core_rail_current_limit_ma": "188000" })] {
        let error = client.refused(m::Apply::NAME, rig.apply(bad.clone()));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    // Each attempt left its line, with the value in amperes and the code.
    assert!(rig.line("(input_current_limit 12.5 A)").ends_with("(out_of_range)"));
    assert!(rig.line("(memory_rail_current_limit 20.0 A)").ends_with("(not_available)"));

    // The core rail lands somewhere else: put back, both numbers in amperes.
    rig.controls.current_limit(CORE).next_write_lands_on(187_900);
    let error = client.refused(m::Apply::NAME, rails(&rig, 188_000, 12_000));
    assert_eq!(error.code, ErrorCode::ReadbackMismatch);
    assert_eq!(
        error.message,
        "the core rail current limit was written as 188.0 A but reads back as 187.9 A; it was put \
         back and nothing stays applied"
    );
    assert_eq!(rig.controls.writes(), [(CORE, 188_000), (CORE, 189_000)], "the input was never written");
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let core = listed.iter().find(|control| control.id == CORE).unwrap();
    assert_eq!(core.state, CapabilityState::ReadOnly);
    assert!(rig.line("not applied: the core rail current limit was written as 188.0 A").ends_with("(readback_mismatch)"));
    drop(client);
    rig.finish();
}

#[test]
fn a_client_without_tune_cannot_apply_a_current_limit() {
    let rig = laptop("current-refused", standard_user(USER_SID));
    let mut client = rig.server.connect();
    for params in [rails(&rig, 188_000, 12_000), rig.apply(json!({ "input_current_limit_ma": 12_000 }))] {
        let error = client.refused(m::Apply::NAME, params);
        assert_eq!(error.code, ErrorCode::AccessDenied);
        assert!(error.message.contains("needs the `tune` access level"), "{}", error.message);
    }
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    // Reading goes on, and the line such a refusal leaves says amperes.
    assert_eq!(client.ok::<m::GetControls>(rig.params()).controls.len(), 6);
    let refusal = Refusal::NeedsLevel { required: Access::Tune, held: Access::Read };
    assert_eq!(
        refused_line(USER_SID, Method::Apply, &rails(&rig, 188_000, 12_000), &refusal),
        format!(
            "tuning: apply by {USER_SID} on GPU {} (core_rail_current_limit 188.0 A, \
             input_current_limit 12.0 A): refused: {refusal}",
            rig.gpu
        )
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_profile_with_a_current_limit_is_stored_and_applied_over_the_wire() {
    let rig = laptop("current-profile", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let values = json!({ "power_limit_mw": 150_000, "input_current_limit_ma": 12_000 });
    let draft = json!({ "profile": {
        "name": "Input", "gpu": rig.gpu, "values": values, "automatic": { "mains": false, "battery": false }
    } });
    let stored = client.ok::<m::PutProfile>(draft).profile;
    assert!(stored.can_apply_automatically);
    assert!(rig.controls.writes().is_empty());
    let applied = client.call(m::Apply::NAME, json!({ "gpu": rig.gpu, "profile": stored.id })).outcome.unwrap();
    assert_eq!(applied["state"]["applied"], values);
    assert_eq!(rig.controls.writes(), [(LIMIT, 150_000), (INPUT, 12_000)]);
    assert_eq!(
        super::tuning_power_tests::line_about(&stored.id, "stored as"),
        format!(
            "tuning: put_profile by {ADMIN_SID} of `Input`, a new profile: stored as the profile \
             `Input` ({}): power_limit 150.0 W, input_current_limit 12.0 A, untested",
            stored.id
        )
    );
    drop(client);
    rig.finish();
}

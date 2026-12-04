//! `apply_override` and `remove_override` over a real pipe, on a private
//! pipe name per test, plus the pure helpers of `write`.
//!
//! The GPUs are on the engine crate's fake backend: its driver key is a
//! list held in memory, which the fake's two writing calls change. No
//! registry value is created, changed or deleted anywhere, no hardware is
//! touched, and the data folder is a fresh folder under the system temp
//! directory.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::{
    GpuId, KeyEffect, MapField, MapFieldKind, MapPolicy, OverrideRequest,
    OverrideStatus, OverrideWarningId, PlanBlockerId, PlannedValue, PowerMap, PowerPolicyRole,
    PowerPolicyUnit, TouchedField,
};
use gt_engine::testing::{fake_key_value, fake_map, fake_policies, FakeCeiling, WriteFault};
use gt_engine::OverrideError;
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::{json, Value};

use super::super::super::tuning::{refused_line, STOPPING_MESSAGE};
use super::super::super::tuning_tests::{schema, ADMIN_SID};
use super::super::super::wire_tests::Server;
use super::super::super::Identify;
use super::super::tests::{image_of, USER_SID};
use super::{override_failure, request_text, status_name, written_text};
use crate::log;
use crate::testing::{
    administrator, ceiling_gpu, elevated_administrator, engine_in, standard_user, temp_dir,
    unique_gpu,
};

/// The GPU of the wire examples.
const EXAMPLE_GPU: &str = "pci-10de-2860-0100";
const MONDAY: u64 = 2_001;
const TUESDAY: u64 = 2_002;

/// The map the wire examples were made from: the board power (policy 2,
/// 35, 115 and 140 W), the board input current (policy 9, 9.8 A) and the
/// core rail (policy 13, 150 A), on firmware version 95.06.25.00.4A.
pub(super) fn example_map(key_effect: KeyEffect) -> PowerMap {
    let field = |offset, factory| MapField { offset, factory, confirmed: true };
    let policy = |index, role, unit, base: u32, (min, default, max)| MapPolicy {
        index,
        role,
        unit,
        min: field(base, min),
        default: field(base + 4, default),
        max: field(base + 8, max),
    };
    PowerMap {
        firmware_version: "95.06.25.00.4A".into(),
        table_offset: 566_016,
        entry_bytes: 91,
        entries: 20,
        field_position: 2,
        policies: vec![
            policy(2, PowerPolicyRole::TotalBoardPower, PowerPolicyUnit::Milliwatt, 566_252, (35_000, 115_000, 140_000)),
            policy(9, PowerPolicyRole::BoardInputCurrent, PowerPolicyUnit::Milliampere, 566_889, (1_000, 9_800, 9_800)),
            policy(13, PowerPolicyRole::CoreRail, PowerPolicyUnit::Milliampere, 567_253, (1, 150_000, 150_000)),
        ],
        key_effect,
    }
}

/// A server whose engine keeps its data in a fresh folder, over one GPU on
/// the fake backend, with a firmware image taken and the power policies
/// readable. The run of Windows is `session`.
struct WriteRig {
    gpu: String,
    ceiling: FakeCeiling,
    server: Server,
    dir: PathBuf,
    session: Arc<AtomicU64>,
    image: Vec<u8>,
}

impl WriteRig {
    fn start(tag: &str, gpu: String, map: PowerMap, identify: Arc<Identify>) -> Self {
        let (ceiling, dir) = (FakeCeiling::new(), temp_dir(tag));
        let image = image_of(96);
        ceiling.set_map(&image, Ok(map));
        ceiling.set_power(Some(fake_policies()));
        // The driver offers the firmware image read, as on the machine the
        // wire examples describe; nothing here asks for it.
        ceiling.set_driver_image(Some(Ok(Vec::new())));
        let mut engine = engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]);
        let session = Arc::new(AtomicU64::new(MONDAY));
        let marker = Arc::clone(&session);
        engine.set_boot_session_source(Arc::new(move || Some(marker.load(Ordering::SeqCst))));
        engine.put_firmware_image(&GpuId::new(gpu.as_str()), &image).unwrap();
        let server = Server::start(tag, Some(engine), identify);
        Self { gpu, ceiling, server, dir, session, image }
    }

    fn new(tag: &str, identify: Arc<Identify>) -> Self {
        Self::start(tag, unique_gpu(tag), fake_map(), identify)
    }

    fn params(&self, request: Value) -> Value {
        json!({ "gpu": self.gpu, "request": request })
    }

    fn lines(&self) -> Vec<String> {
        log::capture::containing(&self.gpu)
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Whether one of `lines` is `text`, after the time and the program's
/// name the log puts in front.
fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.ends_with(&format!("gputuner-service {text}")))
}

/// `answer` with what cannot be made to match the example taken from it:
/// the firmware image's hash, size and time (the fake's image is made up in
/// the test), and the time the values were written.
fn as_example(mut answer: Value, example: &Value) -> Value {
    answer["state"]["image"] = example["state"]["image"].clone();
    if answer["state"]["own"].is_object() {
        answer["state"]["own"]["written_at_unix_s"] = example["state"]["own"]["written_at_unix_s"].clone();
    }
    answer
}

#[test]
fn both_methods_give_the_wire_examples() {
    let rig = WriteRig::start(
        "ovr-write-example",
        EXAMPLE_GPU.to_owned(),
        example_map(KeyEffect::NotInEffect),
        elevated_administrator(ADMIN_SID),
    );
    let mut client = rig.server.connect();
    let request = schema("apply_override.request.json");
    assert_eq!(request["method"], m::ApplyOverride::NAME);
    let answer = client.call(m::ApplyOverride::NAME, request["params"].clone()).outcome.unwrap();
    let example = schema("apply_override.response.json")["result"].clone();
    assert_eq!(answer["state"]["image"]["stored"], true);
    assert_eq!(as_example(answer, &example), example, "the answer is the example");
    assert_eq!(rig.ceiling.key_now().len(), 1);
    assert_eq!(rig.ceiling.key_now()[0].data_hex, "950625004af4a3080004f81e0200");

    // The map built once the values are gone, as the example shows it.
    rig.ceiling.set_map(&rig.image, Ok(example_map(KeyEffect::NoValues)));
    let request = schema("remove_override.request.json");
    assert_eq!(request["method"], m::RemoveOverride::NAME);
    let answer = client.call(m::RemoveOverride::NAME, request["params"].clone()).outcome.unwrap();
    let example = schema("remove_override.response.json")["result"].clone();
    assert_eq!(as_example(answer, &example), example, "the answer is the example");
    assert!(rig.ceiling.key_now().is_empty());
    drop(client);
    rig.finish();
}

#[test]
fn every_value_written_or_deleted_is_logged_with_its_bytes_and_the_account() {
    let rig = WriteRig::new("ovr-write-log", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let state = client.ok::<m::ApplyOverride>(rig.params(json!({ "proof": true }))).state;
    assert_eq!(state.status, OverrideStatus::Written);
    let bytes = "01000000000a10000004b0a70200";
    let asked = format!("override: apply_override by {ADMIN_SID} on GPU {} (the proof)", rig.gpu);
    let wrote = format!("{asked}: wrote romOverride00 = {bytes} (the maximum of policy 0: 175.0 W in the firmware, 174.0 W written)");
    let done = format!("{asked}: done; the override is written; it takes effect when the driver loads again: a reload of the driver on request, or the next restart of Windows");
    let lines = rig.lines();
    assert!(has(&lines, &wrote), "{lines:?}");
    assert!(has(&lines, &done), "{lines:?}");

    let (state, left) = {
        let result = client.ok::<m::RemoveOverride>(json!({ "gpu": rig.gpu }));
        (result.state, result.left)
    };
    assert_eq!((state.status, left), (OverrideStatus::None, Vec::new()));
    let asked = format!("override: remove_override by {ADMIN_SID} on GPU {}", rig.gpu);
    let lines = rig.lines();
    assert!(has(&lines, &format!("{asked}: deleted romOverride00 = {bytes}")), "{lines:?}");
    assert!(has(&lines, &format!("{asked}: done; the override is none")), "{lines:?}");
    // Nothing left to remove: said, and nothing deleted.
    client.ok::<m::RemoveOverride>(json!({ "gpu": rig.gpu }));
    let lines = rig.lines();
    assert!(has(&lines, &format!("{asked}: nothing was deleted; the override is none")), "{lines:?}");
    assert_eq!(rig.ceiling.deletes().len(), 1);
    drop(client);
    rig.finish();
}

#[test]
fn a_value_somebody_else_changed_is_left_reported_and_logged() {
    let rig = WriteRig::new("ovr-write-left", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    client.ok::<m::ApplyOverride>(rig.params(json!({ "proof": true })));
    let theirs = fake_key_value("romOverride00", 0x100A, 250_000);
    rig.ceiling.set_key_values(vec![theirs.clone()]);
    let result = client.ok::<m::RemoveOverride>(json!({ "gpu": rig.gpu }));
    assert_eq!(result.state.status, OverrideStatus::None);
    assert_eq!(result.left.len(), 1);
    assert_eq!(result.left[0].data_hex, theirs.data_hex);
    assert_eq!(rig.ceiling.key_now(), [theirs.clone()]);
    let lines = rig.lines();
    let left = format!("left alone romOverride00 = {}, which somebody else changed", theirs.data_hex);
    assert!(lines.iter().any(|line| line.ends_with(&left)), "{lines:?}");
    let closed = "the values GPUTuner wrote were gone or changed, so the override journal was closed";
    assert!(lines.iter().any(|line| line.contains(closed)), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn every_error_has_its_code_and_every_refusal_is_logged() {
    let rig = WriteRig::new("ovr-write-errors", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let gpu = rig.gpu.clone();
    let mut refused = |method: &str, params: Value| client.refused(method, params);
    let apply = m::ApplyOverride::NAME;

    let error = refused(apply, json!({ "gpu": "nope", "request": { "proof": true } }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::InvalidParams, "there is no GPU with the id `nope`"));
    for bad in [json!({ "gpu": gpu, "request": {} }), json!({ "gpu": gpu }), Value::Null] {
        assert_eq!(refused(apply, bad.clone()).code, ErrorCode::InvalidParams, "{bad}");
    }
    let error = refused(apply, rig.params(json!({ "power_ceiling_mw": 170000 })));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    // A ceiling stays refused in this build: no proof has passed.
    let error = refused(apply, rig.params(json!({ "power_ceiling_mw": 200000 })));
    assert_eq!(error.code, ErrorCode::ProofNeeded, "{}", error.message);
    // Somebody else's value in the key.
    rig.ceiling.set_key_values(vec![fake_key_value("romOverride00", 0x7000, 1)]);
    let error = refused(apply, rig.params(json!({ "proof": true })));
    assert_eq!(error.code, ErrorCode::ForeignValues);
    rig.ceiling.set_key_values(Vec::new());
    // A write that does not read back.
    rig.ceiling.set_write_fault(Some(WriteFault::ReadsBackDifferently));
    let error = refused(apply, rig.params(json!({ "proof": true })));
    assert_eq!(error.code, ErrorCode::ReadbackMismatch);
    assert!(error.message.contains("01000000000a10000004b0a70201"), "{}", error.message);
    rig.ceiling.set_write_fault(None);
    // Written once; a second time is not available.
    let state = rig.ceiling.writes().len();
    assert_eq!(state, 1);
    drop(refused);
    client.ok::<m::ApplyOverride>(rig.params(json!({ "proof": true })));
    let error = client.refused(apply, rig.params(json!({ "proof": true })));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.ends_with("remove it first"), "{}", error.message);
    // Removed in a later run of Windows, in which the driver loaded the
    // values: a restart is needed first. (The driver's report, not the run
    // of Windows, says whether it holds them: brief P18-S.)
    rig.session.store(TUESDAY, Ordering::SeqCst);
    let mut loaded = fake_policies();
    loaded.policies[0].max_raw = Some(174_000);
    rig.ceiling.set_power(Some(loaded));
    let removed = client.ok::<m::RemoveOverride>(json!({ "gpu": gpu }));
    assert_eq!(removed.state.status, OverrideStatus::RemovalPending);
    let error = client.refused(apply, rig.params(json!({ "proof": true })));
    assert_eq!(error.code, ErrorCode::RestartNeeded);
    // Every refusal left a line with the account and the code.
    let lines = rig.lines();
    let refusals: Vec<&String> = lines.iter().filter(|line| line.contains(": not written: ")).collect();
    assert!(refusals.len() >= 7, "{lines:?}");
    assert!(refusals.iter().all(|line| line.contains(ADMIN_SID)), "{refusals:?}");
    assert!(lines.iter().any(|line| line.ends_with("(restart_needed)")), "{lines:?}");
    assert!(lines.iter().any(|line| line.ends_with("(readback_mismatch)")), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn an_engine_without_a_map_refuses_with_no_map() {
    let gpu = unique_gpu("ovr-write-nomap");
    let ceiling = FakeCeiling::new();
    ceiling.set_power(Some(fake_policies()));
    let dir = temp_dir("ovr-write-nomap");
    let engine = engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]);
    let server = Server::start("ovr-write-nomap", Some(engine), elevated_administrator(ADMIN_SID));
    let mut client = server.connect();
    let error = client.refused(m::ApplyOverride::NAME, json!({ "gpu": gpu, "request": { "proof": true } }));
    assert_eq!(error.code, ErrorCode::NoMap);
    assert!(ceiling.writes().is_empty());
    drop(client);
    server.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_client_below_override_is_refused_and_nothing_is_written() {
    for (tag, identify, held) in [
        ("ovr-write-user", standard_user(USER_SID), "read"),
        ("ovr-write-admin", administrator(ADMIN_SID), "tune"),
    ] {
        let rig = WriteRig::new(tag, identify);
        let mut client = rig.server.connect();
        for method in [Method::ApplyOverride, Method::RemoveOverride] {
            let params = rig.params(json!({ "proof": true }));
            let error = client.refused(method.name(), params.clone());
            assert_eq!(error.code, ErrorCode::AccessDenied, "{tag} {}", method.name());
            assert!(error.message.contains(&format!("holds `{held}`")), "{tag}: {}", error.message);
            // The trace such a refusal leaves (the throttle is shared by the
            // whole test process, so the line itself is checked).
            let refusal = crate::access::decide(None, method.access()).unwrap_err();
            let line = refused_line(ADMIN_SID, method, &params, &refusal);
            assert!(line.contains(&format!("{} by {ADMIN_SID} on GPU {}", method.name(), rig.gpu)), "{line}");
        }
        assert!(rig.ceiling.writes().is_empty() && rig.ceiling.deletes().is_empty(), "{tag}");
        assert_eq!(client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state.status, OverrideStatus::None);
        drop(client);
        rig.finish();
    }
}

#[test]
fn both_methods_are_refused_once_a_stop_has_begun() {
    let rig = WriteRig::new("ovr-write-stop", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    client.ok::<m::ApplyOverride>(rig.params(json!({ "proof": true })));
    rig.server.ctx.slot.end_tuning();
    for (method, params) in [
        (m::ApplyOverride::NAME, rig.params(json!({ "proof": true }))),
        (m::RemoveOverride::NAME, json!({ "gpu": rig.gpu })),
    ] {
        let error = client.refused(method, params);
        assert_eq!((error.code, error.message.as_str()), (ErrorCode::Unavailable, STOPPING_MESSAGE));
    }
    assert!(rig.ceiling.deletes().is_empty(), "nothing was removed");
    assert_eq!(rig.ceiling.writes().len(), 1);
    let lines = rig.lines();
    assert!(lines.iter().any(|line| line.contains("remove_override") && line.contains("not attempted: the service is stopping")), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn the_failures_of_the_engine_become_the_wires() {
    let blocked = |first| OverrideError::Blocked { first, text: "x".into() };
    let cases = [
        (OverrideError::UnknownGpu(GpuId::new("g")), ErrorCode::InvalidParams),
        (OverrideError::Invalid("x".into()), ErrorCode::InvalidParams),
        (OverrideError::OutOfRange("x".into()), ErrorCode::OutOfRange),
        (blocked(PlanBlockerId::NoMap), ErrorCode::NoMap),
        (blocked(PlanBlockerId::ForeignValues), ErrorCode::ForeignValues),
        (blocked(PlanBlockerId::ProofNeeded), ErrorCode::ProofNeeded),
        (blocked(PlanBlockerId::UnacknowledgedWarning), ErrorCode::UnacknowledgedWarning),
        (blocked(PlanBlockerId::UnconfirmedField), ErrorCode::NotAvailable),
        (blocked(PlanBlockerId::UnvalidatedNotAllowed), ErrorCode::NotAvailable),
        (OverrideError::AlreadyWritten, ErrorCode::NotAvailable),
        (OverrideError::RestartNeeded, ErrorCode::RestartNeeded),
        (OverrideError::StateUnknown("x".into()), ErrorCode::NotAvailable),
        (OverrideError::NoJournal("x".into()), ErrorCode::NotAvailable),
        (OverrideError::NotSaved("x".into()), ErrorCode::NotAvailable),
        (OverrideError::NoSnapshot("x".into()), ErrorCode::NotAvailable),
        (OverrideError::KeyUnreadable("x".into()), ErrorCode::NotAvailable),
        (OverrideError::ReadbackMismatch("x".into()), ErrorCode::ReadbackMismatch),
    ];
    for (error, code) in cases {
        let (found, text) = override_failure(&error);
        assert_eq!(found, code, "{error:?}");
        assert_eq!(text, error.to_string(), "the engine's sentence is the message");
    }
    let (_, text) = override_failure(&blocked(PlanBlockerId::NoMap));
    assert_eq!(text, "the override was not written: x");
    assert_eq!(status_name(OverrideStatus::RemovalPending), "removal_pending");
}

#[test]
fn a_request_and_a_value_are_named_plainly() {
    assert_eq!(request_text(&OverrideRequest::proof()), "the proof");
    let request = OverrideRequest {
        power_ceiling_mw: Some(230_000),
        core_rail_ceiling_ma: Some(250_000),
        acknowledged: vec![OverrideWarningId::FarAboveFactory],
        ..OverrideRequest::default()
    };
    assert_eq!(
        request_text(&request),
        "power ceiling 230.0 W, core rail ceiling 250.0 A, acknowledging far_above_factory"
    );
    let value = PlannedValue {
        name: "romOverride00".into(),
        data_hex: "ab".into(),
        touches: TouchedField {
            policy: 2,
            role: PowerPolicyRole::TotalBoardPower,
            unit: PowerPolicyUnit::Milliwatt,
            field: MapFieldKind::Maximum,
            factory: 140_000,
        },
        value: 139_000,
    };
    assert_eq!(
        written_text(&value),
        "romOverride00 = ab (the maximum of policy 2: 140.0 W in the firmware, 139.0 W written)"
    );
}

//! `keep_override` and `set_allow_unvalidated_overrides` over a real pipe,
//! on a private pipe name per test: the wire examples, the `override` level,
//! and the log lines.
//!
//! The GPU is on the engine crate's fake backend: its driver key is a list
//! held in memory. No registry value is created, changed or deleted
//! anywhere, no hardware is touched, and the data folder is a fresh folder
//! under the system temp directory.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::{
    GpuId, KeyEffect, MapField, MapFieldKind, MapPolicy, OverrideCheck, OverrideRecord,
    OverrideRequest, OverrideStatus, OverrideValue, PlannedValue, PowerMap, PowerPolicyRole,
    PowerPolicyUnit, ProofRecord, TouchedField,
};
use gt_engine::ceiling::journal::{self, FirstRun, JournalIdentity, JournalStatus, OverrideJournal};
use gt_engine::ceiling::proofs::{self, Proofs};
use gt_engine::ceiling::ProofKey;
use gt_engine::testing::{fake_policies, FakeCeiling};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::{json, Value};

use super::super::tuning_tests::schema;
use super::super::wire_tests::Server;
use super::super::Identify;
use super::switch::switched_text;
use super::tests::image_of;
use crate::log;
use crate::testing::{
    administrator, ceiling_gpu, elevated_administrator, engine_in, standard_user, temp_dir,
    test_trust, unique_gpu,
};

/// The GPU of the wire examples.
const EXAMPLE_GPU: &str = "pci-10de-2860-0100";
const MONDAY: u64 = 3_001;
const TUESDAY: u64 = 3_002;

/// The map of the example of `keep_override`: the board power (policy 2,
/// 35, 115 and 140 W, its maximum covered by the app's own value and so not
/// confirmed), the board input current (policy 9, 9.8 A) and the core rail
/// (policy 13, 150 A), on firmware version 95.06.25.00.4A, with the value
/// in the key in effect.
fn example_map() -> PowerMap {
    let field = |offset, factory| MapField { offset, factory, confirmed: true };
    let policy = |index, role, unit, base: u32, (min, default, max)| MapPolicy {
        index,
        role,
        unit,
        min: field(base, min),
        default: field(base + 4, default),
        max: field(base + 8, max),
    };
    let mut board = policy(2, PowerPolicyRole::TotalBoardPower, PowerPolicyUnit::Milliwatt, 566_252, (35_000, 115_000, 140_000));
    board.max.confirmed = false;
    PowerMap {
        firmware_version: "95.06.25.00.4A".into(),
        table_offset: 566_016,
        entry_bytes: 91,
        entries: 20,
        field_position: 2,
        policies: vec![
            board,
            policy(9, PowerPolicyRole::BoardInputCurrent, PowerPolicyUnit::Milliampere, 566_889, (1_000, 9_800, 9_800)),
            policy(13, PowerPolicyRole::CoreRail, PowerPolicyUnit::Milliampere, 567_253, (1, 150_000, 150_000)),
        ],
        key_effect: KeyEffect::InEffect,
    }
}

/// The value of the example: the board power maximum at 150 W.
fn example_value() -> PlannedValue {
    let touches = TouchedField {
        policy: 2,
        role: PowerPolicyRole::TotalBoardPower,
        unit: PowerPolicyUnit::Milliwatt,
        field: MapFieldKind::Maximum,
        factory: 140_000,
    };
    PlannedValue { name: "romOverride00".into(), data_hex: "950625004af4a3080004f0490200".into(), touches, value: 150_000 }
}

/// A server whose engine keeps its data in a fresh folder, over the GPU
/// `gpu` on the fake backend with the example's map, in the run of Windows
/// TUESDAY.
struct KeepRig {
    gpu: String,
    ceiling: FakeCeiling,
    server: Server,
    dir: PathBuf,
}

impl KeepRig {
    fn start(tag: &str, gpu: String, identify: Arc<Identify>) -> Self {
        let (ceiling, dir) = (FakeCeiling::new(), temp_dir(tag));
        let image = image_of(128);
        ceiling.set_map(&image, Ok(example_map()));
        ceiling.set_power(Some(fake_policies()));
        // The driver offers the firmware image read, as on the machine the
        // wire examples describe; nothing here asks for it.
        ceiling.set_driver_image(Some(Ok(Vec::new())));
        let mut engine = engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]);
        let session = Arc::new(AtomicU64::new(TUESDAY));
        engine.set_boot_session_source(Arc::new(move || Some(session.load(Ordering::SeqCst))));
        engine.put_firmware_image(&GpuId::new(gpu.as_str()), &image).unwrap();
        let server = Server::start(tag, Some(engine), identify);
        Self { gpu, ceiling, server, dir }
    }

    /// The example's ceiling, written in MONDAY and checked in TUESDAY, as
    /// its journal says, with its value in the key and the example's proof
    /// recorded for the GPU.
    fn on_trial(&self) {
        let example = schema("keep_override.response.json")["result"]["state"].clone();
        let check: OverrideCheck = serde_json::from_value(example["check"].clone()).unwrap();
        let proof: ProofRecord = serde_json::from_value(example["proof"].clone()).unwrap();
        let written = example_value();
        let record = OverrideRecord { version_hex: Some("950625004a".into()), offset: 566_260, value: 150_000 };
        let value = OverrideValue { name: written.name.clone(), data_hex: written.data_hex.clone(), record: Some(record) };
        self.ceiling.set_key_values(vec![value]);
        let engine = self.server.ctx.slot.get().unwrap();
        let gpu = &engine.system().gpus[0];
        let entry = OverrideJournal {
            gpu: GpuId::new(self.gpu.as_str()),
            identity: JournalIdentity {
                pci: gpu.pci,
                firmware_version: "95.06.25.00.4A".into(),
                vbios_version: gpu.vbios_version.clone(),
                driver_version: gpu.driver.version.clone(),
            },
            proof: false,
            request: OverrideRequest { power_ceiling_mw: Some(150_000), ..OverrideRequest::default() },
            factory: vec![written.touches],
            written: vec![written],
            key_before: Vec::new(),
            policies: fake_policies().policies,
            platform: None,
            boot_session: Some(MONDAY),
            written_at_unix_s: 1_763_553_600,
            who: r"MACHINE\owner".into(),
            status: JournalStatus::Written,
            first_run: Some(FirstRun { boot_session: TUESDAY, began_at_unix_s: 1_763_557_200 }),
            check: Some(check),
            owed: None,
            deleted_after_load: None,
            kept: None,
            reload: None,
            image_sha256: None,
        };
        journal::save(&self.dir, &test_trust(), &entry).unwrap();
        let key = ProofKey::of(gpu.pci.as_ref(), gpu.vbios_version.as_deref(), gpu.driver.branch.as_deref()).unwrap();
        // The proof is recorded for the image held, as a proof of this
        // build is.
        let image = engine.override_state(&GpuId::new(self.gpu.as_str())).unwrap().image;
        let mut all = Proofs::default();
        all.set(key, proof, image.map(|image| image.sha256));
        proofs::save(&self.dir, &test_trust(), &all).unwrap();
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// `answer` with what cannot be made to match the example taken from it:
/// the firmware image's hash, size and time (the fake's image is made up in
/// the test).
fn as_example(mut answer: Value, example: &Value) -> Value {
    answer["state"]["image"] = example["state"]["image"].clone();
    answer
}

/// Whether one of `lines` ends in `text`.
fn ends(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.ends_with(text))
}

#[test]
fn keep_override_gives_the_wire_example_and_is_logged() {
    let sid = unique_gpu("S-1-5-21-keep");
    let rig = KeepRig::start("ovr-keep-example", EXAMPLE_GPU.to_owned(), elevated_administrator(&sid));
    rig.on_trial();
    let mut client = rig.server.connect();
    assert_eq!(client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state.status, OverrideStatus::OnTrial);
    let request = schema("keep_override.request.json");
    assert_eq!(request["method"], m::KeepOverride::NAME);
    let answer = client.call(m::KeepOverride::NAME, request["params"].clone()).outcome.unwrap();
    let example = schema("keep_override.response.json")["result"].clone();
    assert_eq!(answer["state"]["image"]["stored"], true);
    assert_eq!(as_example(answer, &example), example, "the answer is the example");
    let kept = journal::load(&rig.dir, &test_trust(), &GpuId::new(EXAMPLE_GPU)).unwrap().unwrap().kept.unwrap();
    assert_eq!(kept.by, sid);
    let lines = log::capture::containing(&sid);
    let asked = format!("override: keep_override by {sid} on GPU {EXAMPLE_GPU}");
    assert!(ends(&lines, &format!("{asked}: kept; the override is kept")), "{lines:?}");
    // A second time: refused, with the sentence and the code, and logged.
    let error = client.refused(m::KeepOverride::NAME, request["params"].clone());
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotAvailable, "the override is kept already"));
    let lines = log::capture::containing(&sid);
    assert!(ends(&lines, &format!("{asked}: not kept: the override is kept already (not_available)")), "{lines:?}");
    assert!(rig.ceiling.writes().is_empty() && rig.ceiling.deletes().is_empty(), "the key is not touched");
    drop(client);
    rig.finish();
}

#[test]
fn keep_override_says_why_it_keeps_nothing() {
    let sid = unique_gpu("S-1-5-21-keep-none");
    let rig = KeepRig::start("ovr-keep-none", unique_gpu("ovr-keep-none"), elevated_administrator(&sid));
    let mut client = rig.server.connect();
    let error = client.refused(m::KeepOverride::NAME, json!({ "gpu": rig.gpu }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotAvailable, "there is no override of GPUTuner on this GPU to keep"));
    let error = client.refused(m::KeepOverride::NAME, json!({ "gpu": "nope" }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::InvalidParams, "there is no GPU with the id `nope`"));
    let error = client.refused(m::KeepOverride::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    let lines = log::capture::containing(&sid);
    assert!(lines.iter().filter(|line| line.contains("keep_override by")).count() >= 3, "every refusal is logged: {lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn the_switch_gives_the_wire_example_and_every_change_is_logged_with_the_account() {
    let sid = unique_gpu("S-1-5-21-switch");
    let rig = KeepRig::start("ovr-switch", unique_gpu("ovr-switch"), elevated_administrator(&sid));
    let mut client = rig.server.connect();
    client.ok::<m::SetAdapterRating>(json!({ "rating_mw": 330_000 }));
    let request = schema("set_allow_unvalidated_overrides.request.json");
    assert_eq!(request["method"], m::SetAllowUnvalidatedOverrides::NAME);
    let answer = client.call(m::SetAllowUnvalidatedOverrides::NAME, request["params"].clone()).outcome.unwrap();
    let example = schema("set_allow_unvalidated_overrides.response.json")["result"].clone();
    assert_eq!(answer, example, "the answer is the example");
    assert!(client.ok::<m::GetSettings>(json!({})).settings.allow_unvalidated_overrides);
    // Again, and off.
    client.ok::<m::SetAllowUnvalidatedOverrides>(json!({ "allow": true }));
    let off = client.ok::<m::SetAllowUnvalidatedOverrides>(json!({ "allow": false }));
    assert!(!off.settings.allow_unvalidated_overrides);
    assert_eq!(off.settings.adapter_rating_mw, Some(330_000), "the rating stays");
    let lines = log::capture::containing(&sid);
    let asked = format!("settings: set_allow_unvalidated_overrides by {sid}");
    assert!(ends(&lines, &format!("{asked}: \"allow unvalidated overrides\" is switched on (it was off)")), "{lines:?}");
    assert!(ends(&lines, &format!("{asked}: \"allow unvalidated overrides\" stays on")), "{lines:?}");
    assert!(ends(&lines, &format!("{asked}: \"allow unvalidated overrides\" is switched off (it was on)")), "{lines:?}");
    // A request that cannot be read changes nothing, and is logged.
    let error = client.refused(m::SetAllowUnvalidatedOverrides::NAME, json!({ "allow": "yes" }));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert!(lines.len() < log::capture::containing(&sid).len(), "the refusal is logged");
    assert!(!client.ok::<m::GetSettings>(json!({})).settings.allow_unvalidated_overrides);
    drop(client);
    rig.finish();
}

#[test]
fn both_methods_need_the_override_level_and_change_nothing_below_it() {
    for (tag, held, identify) in [
        ("ovr-keep-user", "read", standard_user as fn(&str) -> Arc<Identify>),
        ("ovr-keep-admin", "tune", administrator),
    ] {
        let sid = unique_gpu("S-1-5-21-below");
        let rig = KeepRig::start(tag, unique_gpu(tag), identify(&sid));
        rig.on_trial();
        let mut client = rig.server.connect();
        for (method, params) in [
            (Method::KeepOverride, json!({ "gpu": rig.gpu })),
            (Method::SetAllowUnvalidatedOverrides, json!({ "allow": true })),
        ] {
            let error = client.refused(method.name(), params);
            assert_eq!(error.code, ErrorCode::AccessDenied, "{tag} {}", method.name());
            assert!(error.message.contains(&format!("holds `{held}`")), "{tag}: {}", error.message);
        }
        assert_eq!(client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state.status, OverrideStatus::OnTrial);
        assert!(!client.ok::<m::GetSettings>(json!({})).settings.allow_unvalidated_overrides);
        drop(client);
        rig.finish();
    }
}

#[test]
fn keep_is_refused_once_a_stop_has_begun() {
    let rig = KeepRig::start("ovr-keep-stop", unique_gpu("ovr-keep-stop"), elevated_administrator(&unique_gpu("S-1-5-21-stop")));
    rig.on_trial();
    rig.server.ctx.slot.end_tuning();
    let mut client = rig.server.connect();
    let error = client.refused(m::KeepOverride::NAME, json!({ "gpu": rig.gpu }));
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state.status, OverrideStatus::OnTrial);
    drop(client);
    rig.finish();
}

#[test]
fn a_switch_is_named_plainly() {
    assert_eq!(switched_text(false, true), "\"allow unvalidated overrides\" is switched on (it was off)");
    assert_eq!(switched_text(true, false), "\"allow unvalidated overrides\" is switched off (it was on)");
    assert_eq!(switched_text(false, false), "\"allow unvalidated overrides\" stays off");
}

#[test]
fn keep_override_sends_the_override_event_of_the_wire_example() {
    let sid = unique_gpu("S-1-5-21-keep-event");
    let rig = KeepRig::start("ovr-keep-event", EXAMPLE_GPU.to_owned(), elevated_administrator(&sid));
    rig.on_trial();
    let mut watcher = rig.server.connect();
    watcher.ok::<m::Subscribe>(json!({}));
    let mut client = rig.server.connect();
    let kept = client.ok::<m::KeepOverride>(json!({ "gpu": rig.gpu })).state;
    let event = super::write::foreign_tests::next_override_event(&mut watcher);
    let mut sent = serde_json::to_value(&event).unwrap();
    let example = schema("override.event.json");
    // The fake image's hash, size and time cannot be made to match.
    assert_eq!(sent["data"]["state"]["image"]["stored"], true);
    sent["data"]["state"]["image"] = example["data"]["state"]["image"].clone();
    assert_eq!(sent, example, "the event is the example");
    let data: m::OverrideEvent = serde_json::from_value(event.data).unwrap();
    assert_eq!(data.state, kept);
    // A keep that is refused changes nothing, and sends nothing: the next
    // override event is the one of the removal after it.
    client.refused(m::KeepOverride::NAME, json!({ "gpu": rig.gpu }));
    let removed = client.ok::<m::RemoveOverride>(json!({ "gpu": rig.gpu })).state;
    let next = super::write::foreign_tests::next_override_event(&mut watcher);
    let data: m::OverrideEvent = serde_json::from_value(next.data).unwrap();
    assert_eq!(data.state, removed);
    assert_eq!(removed.status, OverrideStatus::RemovalPending);
    drop((watcher, client));
    rig.finish();
}

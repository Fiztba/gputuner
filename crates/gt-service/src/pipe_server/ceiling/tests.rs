//! `get_override` and `put_firmware_image` over a real pipe, on a private
//! pipe name per test, plus the pure helpers of `ceiling`.
//!
//! The GPUs are on the engine crate's fake backend, whose driver key and
//! maps live in memory; every image is built in the test's memory. Nothing
//! here touches hardware, the driver or the registry, and an image kept on
//! disk goes to a temporary folder.

use std::fs;
use std::path::PathBuf;

use gt_core::{GpuId, KeyEffect, OverrideState, OverrideStatus};
use gt_engine::testing::{fake_key_value, fake_map, FakeCeiling};
use gt_engine::{CeilingError, Engine, TuningStoreError};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use gt_platform::hash::sha256_hex;
use gt_platform::secure_dir::SecureDirError;
use serde_json::{json, Value};

use super::super::tuning::STOPPING_MESSAGE;
use super::super::tuning_tests::{schema, ADMIN_SID};
use super::super::wire_tests::{Client, Server};
use super::super::Identify;
use super::{ceiling_failure, key_effect_words};
use crate::log;
use crate::testing::{
    ceiling_gpu, elevated_administrator, engine_in, engine_with_gpus, standard_user, temp_dir,
    unique_gpu,
};

pub(super) const USER_SID: &str = "S-1-5-21-10-20-30-1001";

/// A firmware image of `len` bytes, made up in memory.
pub(super) fn image_of(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index * 7 % 251) as u8).collect()
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn sha(bytes: &[u8]) -> String {
    sha256_hex(bytes).unwrap()
}

/// The params of one piece of `image`: the bytes from `start` to `end`.
pub(super) fn piece(gpu: &str, image: &[u8], start: usize, end: usize) -> Value {
    json!({
        "gpu": gpu,
        "total_bytes": image.len(),
        "offset": start,
        "data_hex": hex(&image[start..end]),
        "sha256": sha(image),
    })
}

/// A server over one GPU with the fake power-ceiling side `ceiling`, its
/// engine holding images in memory.
pub(super) struct Rig {
    pub(super) gpu: String,
    pub(super) ceiling: FakeCeiling,
    pub(super) server: Server,
    pub(super) dir: Option<PathBuf>,
}

impl Rig {
    pub(super) fn start(tag: &str, identify: std::sync::Arc<Identify>) -> Self {
        let (gpu, ceiling) = (unique_gpu(tag), FakeCeiling::new());
        let engine = engine_with_gpus(vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]);
        Self { server: Server::start(tag, Some(engine), identify), gpu, ceiling, dir: None }
    }

    /// As [`Rig::start`], with an engine that keeps images in a temporary
    /// folder.
    pub(super) fn on_disk(tag: &str, identify: std::sync::Arc<Identify>) -> Self {
        let (gpu, ceiling, dir) = (unique_gpu(tag), FakeCeiling::new(), temp_dir(tag));
        let engine = engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]);
        let server = Server::start(tag, Some(engine), identify);
        Self { server, gpu, ceiling, dir: Some(dir) }
    }

    pub(super) fn engine(&self) -> std::sync::Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// The log lines about this rig's GPU.
    pub(super) fn lines(&self) -> Vec<String> {
        log::capture::containing(&self.gpu)
    }

    pub(super) fn finish(self) {
        self.server.stop();
        if let Some(dir) = self.dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// Sends `image` in pieces of `size` bytes and returns the last answer.
pub(super) fn send(
    client: &mut Client,
    gpu: &str,
    image: &[u8],
    size: usize,
) -> m::PutFirmwareImageResult {
    let mut start = 0;
    loop {
        let end = (start + size).min(image.len());
        let answer = client.ok::<m::PutFirmwareImage>(piece(gpu, image, start, end));
        if end == image.len() {
            return answer;
        }
        assert_eq!(answer.received_bytes as usize, end);
        assert_eq!(answer.state, None);
        start = end;
    }
}

/// Panics unless `a` has the shape of `b`: the same keys at every level of
/// nesting, and the same kind of value, where `null` stands for an optional
/// value and matches anything. Arrays are compared by their first items.
pub(super) fn assert_shape(a: &Value, b: &Value, at: &str) {
    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => {}
        (Value::Object(x), Value::Object(y)) => {
            let (mut kx, mut ky): (Vec<_>, Vec<_>) = (x.keys().collect(), y.keys().collect());
            kx.sort();
            ky.sort();
            assert_eq!(kx, ky, "keys at {at}");
            for key in x.keys() {
                assert_shape(&x[key], &y[key], &format!("{at}.{key}"));
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if let (Some(first), Some(other)) = (x.first(), y.first()) {
                assert_shape(first, other, &format!("{at}[0]"));
            }
        }
        (x, y) => assert_eq!(
            std::mem::discriminant(x),
            std::mem::discriminant(y),
            "kind of value at {at}: {x} and {y}"
        ),
    }
}

#[test]
fn the_known_digest_of_one_zero_byte() {
    // The hash the service compares with is Windows' own SHA-256.
    let zero = "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d";
    assert_eq!(sha(&[0]), zero);
}

#[test]
fn a_read_client_gets_the_state_in_the_shape_of_the_schema_example() {
    let rig = Rig::start("ovr-read", standard_user(USER_SID));
    let image = image_of(40);
    rig.ceiling.set_map(&image, Ok(fake_map()));
    // One value that touches the map's board power maximum, one that does not.
    rig.ceiling.set_key_values(vec![
        fake_key_value("romOverride00", 0x100A, 200_000),
        fake_key_value("romOverride01", 0x7000, 1),
    ]);
    let id = GpuId::new(rig.gpu.as_str());
    rig.engine().put_firmware_image(&id, &image).unwrap();
    let mut client = rig.server.connect();

    let raw = client.call(m::GetOverride::NAME, json!({ "gpu": rig.gpu })).outcome.unwrap();
    let example = schema("get_override.response.json")["result"].clone();
    assert_shape(&raw, &example, "result");
    assert!(raw["state"]["key_values"][0]["touches"].is_object(), "{raw}");
    assert!(raw["state"]["key_values"][1]["touches"].is_null(), "{raw}");
    // Exactly what the engine says, from a fresh read.
    let typed = client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu }));
    assert_eq!(typed.state, rig.engine().override_state(&id).unwrap());
    assert_eq!(typed.state.status, OverrideStatus::None);
    assert_eq!(typed.state.image.as_ref().map(|i| i.bytes), Some(40));
    assert_eq!(typed.state.map.as_ref().map(|map| map.policies.len()), Some(2));
    // It is logged nowhere.
    assert!(rig.lines().iter().all(|line| !line.contains("get_override")));
    drop(client);
    rig.finish();
}

#[test]
fn without_an_image_the_state_says_why_there_is_no_map() {
    let rig = Rig::start("ovr-none", standard_user(USER_SID));
    let mut client = rig.server.connect();
    let state = client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state;
    assert_eq!(state.image, None);
    assert_eq!(state.map, None);
    assert!(state.no_map_reason.is_some_and(|why| !why.is_empty()));
    assert!(rig.ceiling.key_reads() >= 1, "the key is read for the request");
    drop(client);
    rig.finish();
}

#[test]
fn an_unknown_gpu_is_refused_as_get_power_policies_refuses_one() {
    let rig = Rig::start("ovr-unknown", standard_user(USER_SID));
    let mut client = rig.server.connect();
    for method in [m::GetOverride::NAME, m::GetPowerPolicies::NAME] {
        let error = client.refused(method, json!({ "gpu": "nope" }));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{method}");
        assert_eq!(error.message, "there is no GPU with the id `nope`", "{method}");
    }
    for bad in [json!({}), Value::Null, json!({ "gpu": 7 })] {
        let error = client.refused(m::GetOverride::NAME, bad.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu }));
    drop(client);
    rig.finish();
}

#[test]
fn both_methods_answer_starting_while_there_is_no_engine() {
    let server = Server::start("ovr-starting", None, elevated_administrator(ADMIN_SID));
    let mut client = server.connect();
    let gpu = "g-starting";
    let image = image_of(4);
    let calls = [
        (m::GetOverride::NAME, json!({ "gpu": gpu })),
        (m::PutFirmwareImage::NAME, piece(gpu, &image, 0, 4)),
    ];
    for (method, params) in calls {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::Starting, "{method}");
    }
    drop(client);
    server.stop();
}

#[test]
fn get_override_is_answered_during_a_stop_and_put_firmware_image_is_refused() {
    let rig = Rig::start("ovr-stopping", elevated_administrator(ADMIN_SID));
    let image = image_of(10);
    rig.ceiling.set_map(&image, Ok(fake_map()));
    let mut client = rig.server.connect();
    // A first piece before the stop, the rest after it.
    client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 0, 4));
    let before = client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu }));
    rig.server.ctx.slot.end_tuning();

    assert_eq!(client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })), before);
    for (start, end) in [(4, 10), (0, 10)] {
        let error = client.refused(m::PutFirmwareImage::NAME, piece(&rig.gpu, &image, start, end));
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(error.message, STOPPING_MESSAGE);
    }
    assert!(rig.ceiling.handed().is_empty(), "nothing reached the backend");
    assert_eq!(rig.engine().override_state(&GpuId::new(rig.gpu.as_str())).unwrap().image, None);
    let lines = rig.lines();
    let stopping = "refused: the service is stopping";
    assert!(lines.iter().any(|line| line.contains(stopping)), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn the_failures_of_the_engine_become_the_wires() {
    let request = [
        CeilingError::UnknownGpu(GpuId::new("nope")),
        CeilingError::Empty,
        CeilingError::TooLarge { bytes: 3, max: 2 },
        CeilingError::NotSupported("only for NVIDIA GPUs".into()),
        CeilingError::ImageRefused("the image is for another device".into()),
    ];
    for error in &request {
        assert_eq!(ceiling_failure(error), (ErrorCode::InvalidParams, error.to_string()));
    }
    let path = PathBuf::from(r"C:\nowhere\GPUTuner2");
    let rights = SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_051b };
    let not_created = TuningStoreError::NotCreated { path: path.clone(), source: rights };
    let no_rights = CeilingError::NotKept(not_created);
    let (code, message) = ceiling_failure(&no_rights);
    assert_eq!(code, ErrorCode::NotAvailable);
    assert!(message.starts_with("the firmware image was not kept: "), "{message}");
    assert!(message.contains("installed service"), "{message}");
    let owner = SecureDirError::Owner { sid: "S-1-5-21-1".into() };
    let untrusted = CeilingError::NotKept(TuningStoreError::Untrusted { path, source: owner });
    let (code, message) = ceiling_failure(&untrusted);
    assert_eq!((code, message.contains("installed service")), (ErrorCode::NotAvailable, false));
    let unhashed = CeilingError::NotHashed(gt_platform::hash::HashError::Api {
        call: "BCryptHashData",
        status: 1,
    });
    assert_eq!(ceiling_failure(&unhashed).0, ErrorCode::Internal);
}

#[test]
fn every_key_effect_has_its_words() {
    for effect in [
        KeyEffect::NoValues,
        KeyEffect::InEffect,
        KeyEffect::NotInEffect,
        KeyEffect::UnversionedOnly,
        KeyEffect::Undecided,
    ] {
        assert!(!key_effect_words(effect).is_empty());
    }
    let mut map = fake_map();
    map.key_effect = KeyEffect::InEffect;
    let state = OverrideState {
        gpu: GpuId::new("g"),
        status: OverrideStatus::None,
        image: None,
        map: Some(map),
        no_map_reason: None,
        key_values: Vec::new(),
        key_error: None,
        own: None,
        check: None,
        proof: None,
        reload_begun_at_unix_s: None,
        keep_possible_in_s: None,
        foreign_removed: None,
        image_read: gt_core::ImageRead::default(),
    };
    let text = super::taken_text(&state);
    assert!(text.ends_with("a map with 2 policies; the values in the key are in effect"), "{text}");
}

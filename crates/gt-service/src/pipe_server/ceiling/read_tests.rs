//! `read_firmware_image` over a real pipe, on a private pipe name per test:
//! who may ask for the read, the gate of a stop, what the engine's answer
//! becomes on the wire, and the log lines. The GPUs are on the engine
//! crate's fake backend, whose "driver" hands over an image made up in
//! memory; nothing here calls a vendor library.

use gt_core::error::GpuError;
use gt_core::{GpuId, ImageSource};
use gt_engine::testing::{fake_key_value, fake_map};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::{json, Value};

use super::super::super::tuning::{refused_line, STOPPING_MESSAGE};
use super::super::super::tuning_tests::{schema, ADMIN_SID};
use super::super::super::wire_tests::Server;
use super::super::tests::{assert_shape, image_of, sha, Rig, USER_SID};
use super::read_text;
use crate::testing::{
    administrator, elevated_administrator, standard_user, system_client,
};

/// A rig whose fake driver hands over `image`, which maps.
fn readable(tag: &str, identify: std::sync::Arc<super::super::super::Identify>) -> (Rig, Vec<u8>) {
    let rig = Rig::start(tag, identify);
    let image = image_of(64);
    rig.ceiling.set_driver_image(Some(Ok(image.clone())));
    rig.ceiling.set_map(&image, Ok(fake_map()));
    (rig, image)
}

fn ask(gpu: &str) -> Value {
    json!({ "gpu": gpu })
}

#[test]
fn an_elevated_administrator_and_system_ask_for_the_read_others_are_refused() {
    for (tag, identify) in [
        ("rd-elevated", elevated_administrator(ADMIN_SID)),
        ("rd-system", system_client()),
    ] {
        let (rig, _) = readable(tag, identify);
        let mut client = rig.server.connect();
        let answer = client.ok::<m::ReadFirmwareImage>(ask(&rig.gpu));
        assert!(answer.read, "{tag}");
        assert_eq!(rig.ceiling.image_reads(), 1, "{tag}");
        drop(client);
        rig.finish();
    }
    for (tag, identify, held) in [
        ("rd-admin", administrator(ADMIN_SID), "tune"),
        ("rd-user", standard_user(USER_SID), "read"),
    ] {
        let (rig, _) = readable(tag, identify);
        let mut client = rig.server.connect();
        let error = client.refused(m::ReadFirmwareImage::NAME, ask(&rig.gpu));
        assert_eq!(error.code, ErrorCode::AccessDenied, "{tag}");
        assert!(error.message.contains(&format!("holds `{held}`")), "{tag}: {}", error.message);
        assert!(error.message.contains("Run as administrator"), "{tag}: {}", error.message);
        // Reading the state is still open to it, and nothing was read.
        let state = client.ok::<m::GetOverride>(ask(&rig.gpu)).state;
        assert!(state.image_read.possible, "{tag}");
        assert_eq!(rig.ceiling.image_reads(), 0, "{tag}");
        // The refused attempt leaves a trace, sparingly (the throttle is
        // shared by the whole test process, so the line itself is checked).
        let method = Method::ReadFirmwareImage;
        let refusal = crate::access::decide(None, method.access()).unwrap_err();
        let line = refused_line(ADMIN_SID, method, &ask(&rig.gpu), &refusal);
        let names = format!("read_firmware_image by {ADMIN_SID} on GPU {}", rig.gpu);
        assert!(line.contains(&names), "{line}");
        drop(client);
        rig.finish();
    }
}

#[test]
fn the_read_is_kept_answered_in_the_schemas_shape_and_logged() {
    let (rig, image) = readable("rd-read", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let raw = client.call(m::ReadFirmwareImage::NAME, ask(&rig.gpu)).outcome.unwrap();
    // The JSON of the answer, for whoever reads the test's output.
    println!("{}", serde_json::to_string_pretty(&raw).unwrap());
    let example = schema("read_firmware_image.response.json")["result"].clone();
    assert_shape(&raw, &example, "result");
    let answer: m::ReadFirmwareImageResult = serde_json::from_value(raw).unwrap();
    assert!(answer.read);
    let held = answer.state.image.as_ref().expect("the image read is held");
    assert_eq!((held.bytes, held.source), (64, ImageSource::Driver));
    assert_eq!(held.sha256, sha(&image));
    assert!(answer.state.image_read.possible);
    // The state is what `get_override` says now.
    let now = client.ok::<m::GetOverride>(ask(&rig.gpu)).state;
    assert_eq!(now, answer.state);

    // Asked again: a usable image is held, so nothing is read.
    let again = client.ok::<m::ReadFirmwareImage>(ask(&rig.gpu));
    assert!(!again.read);
    assert_eq!(again.state, now);
    assert_eq!(rig.ceiling.image_reads(), 1);

    let lines = rig.lines();
    let read: Vec<&String> = lines.iter().filter(|line| line.contains("read_firmware_image")).collect();
    assert_eq!(read.len(), 2, "{lines:?}");
    let first = format!(
        "firmware image: read_firmware_image by {ADMIN_SID} for GPU {}: read from the driver, 64 \
         bytes, SHA-256 {}, kept in memory; a map with 2 policies; the key holds no values",
        rig.gpu,
        sha(&image)
    );
    assert!(read[0].ends_with(&first), "{}", read[0]);
    assert!(
        read[1].ends_with(
            ": nothing was read: a firmware image that is this GPU's is already held"
        ),
        "{}",
        read[1]
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_read_the_machine_stands_in_the_way_of_is_not_available_with_the_sentence() {
    let (rig, _) = readable("rd-values", elevated_administrator(ADMIN_SID));
    rig.ceiling.set_key_values(vec![fake_key_value("romOverride00", 0x100A, 200_000)]);
    let mut client = rig.server.connect();
    let error = client.refused(m::ReadFirmwareImage::NAME, ask(&rig.gpu));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    let why = "the GPU's driver key \
               holds override values (romOverride00), and the driver's copy of the image carries \
               what it loaded from them. Remove the values and restart Windows, then ask again; or \
               the image can be given as a file";
    assert_eq!(error.message, why);
    // The state said so before.
    let state = client.ok::<m::GetOverride>(ask(&rig.gpu)).state;
    assert_eq!(state.image_read.reason.as_deref(), Some(why));
    assert_eq!(rig.ceiling.image_reads(), 0);
    let lines = rig.lines();
    assert!(lines.iter().any(|line| line.ends_with("(not_available)")), "{lines:?}");
    drop(client);
    rig.finish();

    // A driver that fails the read: not available, nothing kept.
    let (rig, _) = readable("rd-failed", elevated_administrator(ADMIN_SID));
    rig.ceiling.set_driver_image(Some(Err(GpuError::vendor_call("NVAPI", -5))));
    let mut client = rig.server.connect();
    let error = client.refused(m::ReadFirmwareImage::NAME, ask(&rig.gpu));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(
        error.message,
        "the firmware image could not be read from the driver: NVAPI failed with vendor status \
         -5. Nothing was kept; the image can be given as a file"
    );
    assert_eq!(client.ok::<m::GetOverride>(ask(&rig.gpu)).state.image, None);
    drop(client);
    rig.finish();
}

#[test]
fn a_backend_without_the_read_and_an_unknown_gpu_are_invalid_params() {
    // The fake's driver hands nothing over unless told to.
    let rig = Rig::start("rd-none", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let error = client.refused(m::ReadFirmwareImage::NAME, ask(&rig.gpu));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert!(error.message.starts_with("the firmware image cannot be read from the driver for this GPU: "));
    assert!(error.message.ends_with("; the image can be given as a file"), "{}", error.message);
    let state = client.ok::<m::GetOverride>(ask(&rig.gpu)).state;
    assert_eq!(state.image_read.reason.as_deref(), Some(error.message.as_str()));
    for bad in [json!({ "gpu": "nope" }), json!({}), json!({ "gpu": 7 })] {
        let error = client.refused(m::ReadFirmwareImage::NAME, bad.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    let unknown = client.refused(m::ReadFirmwareImage::NAME, json!({ "gpu": "nope" }));
    assert_eq!(unknown.message, "there is no GPU with the id `nope`");
    drop(client);
    rig.finish();
}

#[test]
fn the_read_is_refused_once_a_stop_has_begun_and_starting_without_an_engine() {
    let (rig, _) = readable("rd-stopping", elevated_administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let before = client.ok::<m::GetOverride>(ask(&rig.gpu));
    rig.server.ctx.slot.end_tuning();
    let error = client.refused(m::ReadFirmwareImage::NAME, ask(&rig.gpu));
    assert_eq!(error.code, ErrorCode::Unavailable);
    assert_eq!(error.message, STOPPING_MESSAGE);
    assert_eq!(rig.ceiling.image_reads(), 0, "nothing reached the driver");
    assert_eq!(client.ok::<m::GetOverride>(ask(&rig.gpu)), before);
    let lines = rig.lines();
    let stopping = format!(
        "firmware image: read_firmware_image by {ADMIN_SID} for GPU {}: refused: the service is \
         stopping (unavailable)",
        rig.gpu
    );
    assert!(lines.iter().any(|line| line.ends_with(&stopping)), "{lines:?}");
    drop(client);
    rig.finish();

    let server = Server::start("rd-starting", None, elevated_administrator(ADMIN_SID));
    let mut client = server.connect();
    let error = client.refused(m::ReadFirmwareImage::NAME, ask("g-starting"));
    assert_eq!(error.code, ErrorCode::Starting);
    drop(client);
    server.stop();
}

#[test]
fn what_came_of_a_read_in_the_words_of_the_log() {
    let state = gt_core::OverrideState {
        gpu: GpuId::new("g0"),
        status: gt_core::OverrideStatus::None,
        image: None,
        map: None,
        no_map_reason: Some("no image".into()),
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
    assert_eq!(
        read_text(false, &state),
        "nothing was read: a firmware image that is this GPU's is already held"
    );
    assert_eq!(
        read_text(true, &state),
        "read from the driver, no image held afterwards, taken, but the engine holds no image \
         now; no map: no image"
    );
}

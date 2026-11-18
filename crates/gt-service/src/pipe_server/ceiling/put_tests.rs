//! `put_firmware_image` over a real pipe, on a private pipe name per test:
//! who may send an image, how its pieces are put together and checked, what
//! the engine's answer becomes, and the log lines. The GPUs are on the
//! engine crate's fake backend and every image is made up in memory.

use gt_core::{MapError, FIRMWARE_IMAGE_MAX_BYTES};
use gt_engine::testing::{fake_map, UNKNOWN_IMAGE};
use gt_ipc::methods::{self as m, FIRMWARE_PIECE_MAX_BYTES};
use gt_ipc::{ErrorCode, Method};
use serde_json::json;

use super::super::tuning::refused_line;
use super::super::tuning_tests::ADMIN_SID;
use super::super::wire_tests::Server;
use super::tests::{image_of, piece, send, sha, Rig, USER_SID};
use crate::testing::{
    administrator, ceiling_gpu, elevated_administrator, engine_with_gpus, standard_user,
    system_client, unique_gpu,
};

#[test]
fn an_elevated_administrator_and_system_send_an_image_others_are_refused() {
    let image = image_of(8);
    for (tag, identify) in [
        ("ovr-elevated", elevated_administrator(ADMIN_SID)),
        ("ovr-system", system_client()),
    ] {
        let rig = Rig::start(tag, identify);
        rig.ceiling.set_map(&image, Ok(fake_map()));
        let mut client = rig.server.connect();
        let answer = client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 0, 8));
        assert!(answer.state.is_some(), "{tag}");
        drop(client);
        rig.finish();
    }
    for (tag, identify, held) in [
        ("ovr-admin", administrator(ADMIN_SID), "tune"),
        ("ovr-user", standard_user(USER_SID), "read"),
    ] {
        let rig = Rig::start(tag, identify);
        let mut client = rig.server.connect();
        let error = client.refused(m::PutFirmwareImage::NAME, piece(&rig.gpu, &image, 0, 8));
        assert_eq!(error.code, ErrorCode::AccessDenied, "{tag}");
        assert!(error.message.contains(&format!("holds `{held}`")), "{tag}: {}", error.message);
        assert!(error.message.contains("Run as administrator"), "{tag}: {}", error.message);
        // Reading is still open to it, and nothing reached the backend.
        client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu }));
        assert!(rig.ceiling.handed().is_empty(), "{tag}");
        // The refused attempt leaves a trace, sparingly (the throttle is
        // shared by the whole test process, so the line itself is checked).
        let params = piece(&rig.gpu, &image, 0, 8);
        let method = Method::PutFirmwareImage;
        let refusal = crate::access::decide(None, method.access()).unwrap_err();
        let line = refused_line(ADMIN_SID, method, &params, &refusal);
        let names = format!("put_firmware_image by {ADMIN_SID} on GPU {}", rig.gpu);
        assert!(line.contains(&names), "{line}");
        drop(client);
        rig.finish();
    }
}

#[test]
fn one_piece_or_several_make_the_image_the_engine_takes() {
    let rig = Rig::start("ovr-pieces", elevated_administrator(ADMIN_SID));
    let small = image_of(5);
    let large = image_of(FIRMWARE_PIECE_MAX_BYTES * 2 + 17);
    rig.ceiling.set_map(&small, Ok(fake_map()));
    rig.ceiling.set_map(&large, Ok(fake_map()));
    let mut client = rig.server.connect();

    let one = send(&mut client, &rig.gpu, &small, 5);
    assert_eq!((one.received_bytes, one.total_bytes), (5, 5));
    let state = one.state.unwrap();
    assert_eq!(state.image.as_ref().map(|i| (i.bytes, i.stored)), Some((5, false)));
    assert_eq!(state.image.as_ref().unwrap().sha256, sha(&small));

    // The largest pieces allowed, and a short one at the end.
    let several = send(&mut client, &rig.gpu, &large, FIRMWARE_PIECE_MAX_BYTES);
    let total = u32::try_from(large.len()).unwrap();
    assert_eq!((several.received_bytes, several.total_bytes), (total, total));
    let now = client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state;
    assert_eq!(several.state.unwrap(), now);
    // The backend was handed each whole file once, byte for byte, and then
    // again for every state read since.
    let handed = rig.ceiling.handed();
    assert!(handed.contains(&small));
    assert!(handed.contains(&large));
    assert!(handed.iter().all(|h| *h == small || *h == large), "no partial image reached it");

    let lines = rig.lines();
    let taken: Vec<&String> = lines.iter().filter(|line| line.contains(": taken, ")).collect();
    assert_eq!(taken.len(), 2, "{lines:?}");
    assert!(taken[0].contains(&format!("{} bytes, SHA-256 {}", 5, sha(&small))), "{}", taken[0]);
    assert!(taken[0].contains(ADMIN_SID), "{}", taken[0]);
    assert!(
        taken[0].ends_with("kept in memory; a map with 2 policies; the key holds no values"),
        "{}",
        taken[0]
    );
    // Nothing for the pieces before the last.
    let logged = lines.iter().filter(|line| line.contains("firmware image:")).count();
    assert_eq!(logged, 2, "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn an_engine_with_a_data_folder_keeps_the_image_on_disk() {
    let rig = Rig::on_disk("ovr-disk", elevated_administrator(ADMIN_SID));
    let image = image_of(12);
    rig.ceiling.set_map(&image, Ok(fake_map()));
    let mut client = rig.server.connect();
    let state = send(&mut client, &rig.gpu, &image, 5).state.unwrap();
    assert_eq!(state.image.map(|i| i.stored), Some(true));
    let lines = rig.lines();
    assert!(lines.iter().any(|line| line.contains("taken, kept on disk; a map")), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn the_answer_before_the_last_piece_and_a_restart_at_zero() {
    let rig = Rig::start("ovr-restart", elevated_administrator(ADMIN_SID));
    let first = image_of(9);
    let second: Vec<u8> = image_of(6).into_iter().rev().collect();
    rig.ceiling.set_map(&second, Ok(fake_map()));
    let mut client = rig.server.connect();

    let call = client.call(m::PutFirmwareImage::NAME, piece(&rig.gpu, &first, 0, 4));
    let raw = call.outcome.unwrap();
    assert_eq!(raw, json!({ "received_bytes": 4, "total_bytes": 9, "state": null }));
    // A piece at 0 starts over, with another file.
    let answer = client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &second, 0, 3));
    assert_eq!((answer.received_bytes, answer.total_bytes, answer.state), (3, 6, None));
    let last = client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &second, 3, 6));
    assert_eq!(last.state.unwrap().image.map(|i| i.sha256), Some(sha(&second)));
    assert_eq!(rig.ceiling.handed().first(), Some(&second));
    drop(client);
    rig.finish();
}

#[test]
fn a_piece_that_does_not_follow_is_refused_and_the_image_is_dropped() {
    let rig = Rig::start("ovr-order", elevated_administrator(ADMIN_SID));
    let image = image_of(9);
    let other = rig.gpu.clone() + "-other";
    let mut changed_size = piece(&rig.gpu, &image, 3, 6);
    changed_size["total_bytes"] = json!(10);
    let mut changed_hash = piece(&rig.gpu, &image, 3, 6);
    changed_hash["sha256"] = json!(sha(b"another file"));
    let mut changed_gpu = piece(&rig.gpu, &image, 3, 6);
    changed_gpu["gpu"] = json!(other);
    let cases = [
        ("out of order", piece(&rig.gpu, &image, 4, 6), "must start at 3"),
        ("a changed size", changed_size, "size of 10 bytes"),
        ("a changed hash", changed_hash, "another SHA-256"),
        // The engine knows no such GPU, which is said first.
        ("a changed GPU", changed_gpu, "there is no GPU with the id"),
    ];
    let mut client = rig.server.connect();
    for (case, bad, says) in cases {
        client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 0, 3));
        let error = client.refused(m::PutFirmwareImage::NAME, bad);
        assert_eq!(error.code, ErrorCode::InvalidParams, "{case}");
        assert!(error.message.contains(says), "{case}: {}", error.message);
        // The piece that would have followed finds no image in the making.
        let next = client.refused(m::PutFirmwareImage::NAME, piece(&rig.gpu, &image, 3, 6));
        let gone = "no firmware image is being sent";
        assert!(next.message.contains(gone), "{case}: {}", next.message);
    }
    assert!(rig.ceiling.handed().is_empty());
    let lines = rig.lines();
    let refused = |line: &String| line.contains(": refused: ") && line.contains("(invalid_params)");
    assert!(lines.iter().any(refused), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn sizes_hexadecimal_and_hash_are_checked_before_anything_is_kept() {
    let rig = Rig::start("ovr-sizes", elevated_administrator(ADMIN_SID));
    let image = image_of(4);
    let large = image_of(FIRMWARE_PIECE_MAX_BYTES + 1);
    let mut too_large_total = piece(&rig.gpu, &image, 0, 4);
    too_large_total["total_bytes"] = json!(FIRMWARE_IMAGE_MAX_BYTES + 1);
    let mut bad_hex = piece(&rig.gpu, &image, 0, 4);
    bad_hex["data_hex"] = json!("0011zz33");
    let mut odd_hex = piece(&rig.gpu, &image, 0, 4);
    odd_hex["data_hex"] = json!("0011223");
    let mut short_hash = piece(&rig.gpu, &image, 0, 4);
    short_hash["sha256"] = json!("abcd");
    let mut zero_total = piece(&rig.gpu, &image, 0, 4);
    zero_total["total_bytes"] = json!(0);
    let mut empty = piece(&rig.gpu, &image, 0, 4);
    empty["data_hex"] = json!("");
    let cases = [
        ("a piece too large", piece(&rig.gpu, &large, 0, large.len()), "more than the 262144"),
        ("a total that is too large", too_large_total, "more than the 2097152"),
        ("a total of 0", zero_total, "0 bytes"),
        ("an empty piece", empty, "empty"),
        ("bad hexadecimal", bad_hex, "not hexadecimal"),
        ("an odd number of digits", odd_hex, "even number"),
        ("a hash that is not 64 digits", short_hash, "64 hexadecimal digits"),
    ];
    let mut client = rig.server.connect();
    for (case, bad, says) in cases {
        let error = client.refused(m::PutFirmwareImage::NAME, bad);
        assert_eq!(error.code, ErrorCode::InvalidParams, "{case}");
        assert!(error.message.contains(says), "{case}: {}", error.message);
    }
    assert!(rig.ceiling.handed().is_empty());
    drop(client);
    rig.finish();
}

#[test]
fn a_wrong_hash_hands_nothing_on_and_case_does_not_matter() {
    let rig = Rig::start("ovr-hash", elevated_administrator(ADMIN_SID));
    let image = image_of(6);
    rig.ceiling.set_map(&image, Ok(fake_map()));
    let mut client = rig.server.connect();
    let mut wrong = piece(&rig.gpu, &image, 0, 6);
    wrong["sha256"] = json!(sha(b"something else"));
    let error = client.refused(m::PutFirmwareImage::NAME, wrong);
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert!(error.message.contains("not the one the request named"), "{}", error.message);
    assert!(rig.ceiling.handed().is_empty());
    let lines = rig.lines();
    assert!(lines.iter().any(|line| line.contains("not the one the request named")), "{lines:?}");

    let mut upper = piece(&rig.gpu, &image, 0, 6);
    upper["sha256"] = json!(sha(&image).to_uppercase());
    assert!(client.ok::<m::PutFirmwareImage>(upper).state.is_some());
    drop(client);
    rig.finish();
}

#[test]
fn the_engines_refusal_is_passed_on_as_invalid_params() {
    let rig = Rig::start("ovr-refused", elevated_administrator(ADMIN_SID));
    // The fake answers every image it was not told about: not this GPU's.
    let image = image_of(7);
    let mut client = rig.server.connect();
    let error = client.refused(m::PutFirmwareImage::NAME, piece(&rig.gpu, &image, 0, 7));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert_eq!(error.message, UNKNOWN_IMAGE);
    assert_eq!(rig.ceiling.handed(), [image.clone()]);
    assert_eq!(client.ok::<m::GetOverride>(json!({ "gpu": rig.gpu })).state.image, None);
    let lines = rig.lines();
    let refused = format!("refused: {UNKNOWN_IMAGE} (invalid_params)");
    assert!(lines.iter().any(|line| line.ends_with(&refused)), "{lines:?}");
    drop(client);
    rig.finish();

    // A backend that builds no map at all refuses every image.
    let gpu = unique_gpu("ovr-unsupported");
    let engine = engine_with_gpus(vec![ceiling_gpu(&gpu, None)]);
    let server = Server::start("ovr-unsupported", Some(engine), elevated_administrator(ADMIN_SID));
    let mut client = server.connect();
    let error = client.refused(m::PutFirmwareImage::NAME, piece(&gpu, &image, 0, 7));
    assert_eq!(error.code, ErrorCode::InvalidParams, "{}", error.message);
    drop(client);
    server.stop();
}

#[test]
fn an_image_without_a_map_is_kept_and_the_answer_carries_the_reason() {
    let rig = Rig::start("ovr-nomap", elevated_administrator(ADMIN_SID));
    let image = image_of(11);
    let why = "the driver reports 150 W where the image holds 140 W";
    rig.ceiling.set_map(&image, Err(MapError::DoesNotReconcile(why.into())));
    let mut client = rig.server.connect();
    let state = client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 0, 11)).state.unwrap();
    assert_eq!(state.map, None);
    assert_eq!(state.no_map_reason.as_deref(), Some(why));
    assert_eq!(state.image.map(|i| i.bytes), Some(11));
    let lines = rig.lines();
    let kept = format!("kept in memory; no map: {why}");
    assert!(lines.iter().any(|line| line.ends_with(&kept)), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn the_image_in_the_making_is_gone_when_the_connection_ends() {
    let rig = Rig::start("ovr-gone", elevated_administrator(ADMIN_SID));
    let image = image_of(8);
    rig.ceiling.set_map(&image, Ok(fake_map()));
    let mut client = rig.server.connect();
    client.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 0, 4));
    drop(client);

    let mut again = rig.server.connect();
    let error = again.refused(m::PutFirmwareImage::NAME, piece(&rig.gpu, &image, 4, 8));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert!(error.message.contains("no firmware image is being sent"), "{}", error.message);
    assert!(rig.ceiling.handed().is_empty());
    // Pieces on one connection do not mix with another's either.
    let mut other = rig.server.connect();
    again.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 0, 4));
    let error = other.refused(m::PutFirmwareImage::NAME, piece(&rig.gpu, &image, 4, 8));
    assert!(error.message.contains("no firmware image is being sent"), "{}", error.message);
    let done = again.ok::<m::PutFirmwareImage>(piece(&rig.gpu, &image, 4, 8));
    assert!(done.state.is_some());
    drop((again, other));
    rig.finish();
}

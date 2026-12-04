//! `remove_foreign_override` over a real pipe, on a private pipe name per
//! test: the wire example, the `override` event it sends, the `override`
//! level, the refusals and the log lines.
//!
//! The GPU is on the engine crate's fake backend, whose driver key is a list
//! held in memory, and the display class key is the engine crate's fake over
//! that list ([`CeilingRegistry`]). No registry value is created, changed or
//! deleted anywhere, no hardware is touched, and the data folder is a fresh
//! folder under the system temp directory.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::{GpuId, KeyEffect, OverrideStatus};
use gt_engine::testing::{fake_key_value, fake_policies, CeilingRegistry, FakeCeiling};
use gt_engine::OverrideError;
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Event, Method};
use serde_json::{json, Value};

use super::super::super::tuning::STOPPING_MESSAGE;
use super::super::super::tuning_tests::schema;
use super::super::super::wire_tests::{Client, Server};
use super::super::super::Identify;
use super::super::tests::image_of;
use super::override_failure;
use super::tests::example_map;
use crate::log;
use crate::testing::{
    administrator, ceiling_gpu, elevated_administrator, engine_in, standard_user, temp_dir,
    unique_gpu,
};

/// The GPU of the wire example.
const EXAMPLE_GPU: &str = "pci-10de-2860-0100";
const MONDAY: u64 = 4_001;

/// The bytes of the example's two values, which another tool wrote: the
/// board power maximum at 175 W, and an offset the map does not explain.
const FIRST: &str = "0000000000f4a308000498ab0200";
const SECOND: &str = "000000000041a408000498ab0200";

/// A server whose engine keeps its data in a fresh folder, over the GPU
/// `gpu` on the fake backend with the example's map, the display class key
/// over the fake's driver key, and the example's two values of another
/// tool's in the key.
struct ForeignRig {
    gpu: String,
    ceiling: FakeCeiling,
    registry: Arc<CeilingRegistry>,
    server: Server,
    dir: PathBuf,
}

impl ForeignRig {
    fn start(tag: &str, gpu: String, identify: Arc<Identify>) -> Self {
        let (ceiling, dir) = (FakeCeiling::new(), temp_dir(tag));
        let image = image_of(80);
        ceiling.set_map(&image, Ok(example_map(KeyEffect::NoValues)));
        ceiling.set_power(Some(fake_policies()));
        // The driver offers the firmware image read, as on the machine the
        // wire examples describe; nothing here asks for it.
        ceiling.set_driver_image(Some(Ok(Vec::new())));
        let mut engine = engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]);
        engine.set_boot_session_source(Arc::new(|| Some(MONDAY)));
        // The fake GPU's PCI ids are 10de:1234.
        let registry = Arc::new(CeilingRegistry::new(ceiling.clone(), 0x10de, 0x1234, Some(MONDAY)));
        engine.use_class_key(registry.clone());
        engine.put_firmware_image(&GpuId::new(gpu.as_str()), &image).unwrap();
        ceiling.set_key_values(vec![
            fake_key_value("romOverride00", 566_260, 175_000),
            fake_key_value("romOverride01", 566_337, 175_000),
        ]);
        let server = Server::start(tag, Some(engine), identify);
        Self { gpu, ceiling, registry, server, dir }
    }

    fn params(&self) -> Value {
        json!({ "gpu": self.gpu })
    }

    fn saved_files(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else { return Vec::new() };
        let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
        names.filter(|name| name.starts_with("saved-overrides-")).collect()
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Whether one of `lines` ends in `text`.
fn ends(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.ends_with(text))
}

/// The next `override` event the client is sent, the samples on the way
/// skipped.
pub(crate) fn next_override_event(client: &mut Client) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = client.event();
        if event.event == m::OVERRIDE_EVENT {
            return event;
        }
        assert!(Instant::now() < deadline, "no override event arrived");
    }
}

#[test]
fn the_wire_example_is_reproduced_logged_and_sent_to_a_subscriber() {
    let sid = unique_gpu("S-1-5-21-foreign");
    let rig = ForeignRig::start("ovr-foreign-example", EXAMPLE_GPU.to_owned(), elevated_administrator(&sid));
    let mut watcher = rig.server.connect();
    watcher.ok::<m::Subscribe>(json!({}));
    let mut client = rig.server.connect();
    // The driver holds what it loaded from the values: once they are gone
    // from the key, the image no longer reconciles with what it reports.
    let (ceiling, image) = (rig.ceiling.clone(), image_of(80));
    let example = schema("remove_foreign_override.response.json")["result"].clone();
    let reason = example["state"]["no_map_reason"].as_str().unwrap().to_owned();
    rig.registry.check_before_delete(Arc::new(move || {
        ceiling.set_map(&image, Err(gt_core::MapError::DoesNotReconcile(reason.clone())));
        true
    }));

    let request = schema("remove_foreign_override.request.json");
    assert_eq!(request["method"], m::RemoveForeignOverride::NAME);
    let answer = client.call(m::RemoveForeignOverride::NAME, request["params"].clone()).outcome.unwrap();
    let example = schema("remove_foreign_override.response.json")["result"].clone();
    // The file's name carries the time it was written.
    let saved_as = answer["saved_as"].as_str().unwrap().to_owned();
    assert!(saved_as.starts_with("saved-overrides-") && saved_as.ends_with(".json"), "{saved_as}");
    assert_eq!(rig.saved_files(), [saved_as.clone()]);
    // What cannot be made to match: the fake image's hash, size and time,
    // and the time in the file's name.
    let mut shown = answer.clone();
    shown["state"]["image"] = example["state"]["image"].clone();
    shown["saved_as"] = example["saved_as"].clone();
    // And the time of the removal, which the clock gives.
    shown["state"]["foreign_removed"]["removed_at_unix_s"] = example["state"]["foreign_removed"]["removed_at_unix_s"].clone();
    assert_eq!(answer["state"]["image"]["stored"], true);
    assert_eq!(shown, example, "the answer is the example");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.registry.deleted(), ["romOverride00", "romOverride01"]);
    assert!(rig.ceiling.deletes().is_empty(), "the backend's own deletion is not used");

    // Every value deleted, with its bytes and the account.
    let lines = log::capture::containing(&sid);
    let asked = format!("override: remove_foreign_override by {sid} on GPU {EXAMPLE_GPU}");
    let expected = [
        format!("{asked}: saved the values GPUTuner did not write to {saved_as} in the data folder first"),
        format!("{asked}: deleted romOverride00 = {FIRST}, which GPUTuner did not write"),
        format!("{asked}: deleted romOverride01 = {SECOND}, which GPUTuner did not write"),
        format!(
            "{asked}: override on GPU {EXAMPLE_GPU}: the driver may still hold what it loaded from \
             the deleted values until it next loads (the driver does not report what the firmware \
             image holds ({})); the override journal records the removal, so the override is \
             removal pending and a reload of the graphics driver lets go of them",
            example["state"]["no_map_reason"].as_str().unwrap()
        ),
        format!(
            "{asked}: done; the override is removal_pending; the driver keeps what it loaded until \
             it loads again: a reload of the driver on request, or the next restart of Windows"
        ),
    ];
    for line in &expected {
        assert!(ends(&lines, line), "{line}\n{lines:?}");
    }

    // The subscriber is told, with the state of the answer.
    let event = next_override_event(&mut watcher);
    let data: m::OverrideEvent = serde_json::from_value(event.data).unwrap();
    assert_eq!(serde_json::to_value(&data.state).unwrap(), answer["state"]);
    assert_eq!(data.state.status, OverrideStatus::RemovalPending);
    drop((watcher, client));
    rig.finish();
}

#[test]
fn with_nothing_foreign_nothing_is_deleted_saved_or_sent() {
    let sid = unique_gpu("S-1-5-21-foreign-none");
    let rig = ForeignRig::start("ovr-foreign-none", unique_gpu("ovr-foreign-none"), elevated_administrator(&sid));
    rig.ceiling.set_key_values(Vec::new());
    let mut client = rig.server.connect();
    let result = client.ok::<m::RemoveForeignOverride>(rig.params());
    assert!(result.removed.is_empty() && result.saved_as.is_none());
    assert_eq!(result.state.status, OverrideStatus::None);
    assert!(rig.saved_files().is_empty() && rig.registry.deleted().is_empty());
    let lines = log::capture::containing(&sid);
    let line = format!(
        "override: remove_foreign_override by {sid} on GPU {}: nothing was deleted: the key holds \
         no value that GPUTuner did not write; the override is none",
        rig.gpu
    );
    assert!(ends(&lines, &line), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn a_client_below_override_is_refused_and_nothing_is_deleted() {
    for (tag, identify, held) in [
        ("ovr-foreign-user", standard_user as fn(&str) -> Arc<Identify>, "read"),
        ("ovr-foreign-admin", administrator, "tune"),
    ] {
        let rig = ForeignRig::start(tag, unique_gpu(tag), identify(&unique_gpu("S-1-5-21-below")));
        let mut client = rig.server.connect();
        let error = client.refused(Method::RemoveForeignOverride.name(), rig.params());
        assert_eq!(error.code, ErrorCode::AccessDenied, "{tag}");
        assert!(error.message.contains(&format!("holds `{held}`")), "{tag}: {}", error.message);
        assert!(rig.registry.deleted().is_empty() && rig.saved_files().is_empty(), "{tag}");
        assert_eq!(rig.ceiling.key_now().len(), 2, "{tag}");
        drop(client);
        rig.finish();
    }
    assert_eq!(Method::RemoveForeignOverride.access(), gt_ipc::Access::Override);
}

#[test]
fn it_is_refused_once_a_stop_has_begun() {
    let sid = unique_gpu("S-1-5-21-foreign-stop");
    let rig = ForeignRig::start("ovr-foreign-stop", unique_gpu("ovr-foreign-stop"), elevated_administrator(&sid));
    rig.server.ctx.slot.end_tuning();
    let mut client = rig.server.connect();
    let error = client.refused(m::RemoveForeignOverride::NAME, rig.params());
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::Unavailable, STOPPING_MESSAGE));
    assert!(rig.registry.deleted().is_empty() && rig.saved_files().is_empty());
    let lines = log::capture::containing(&sid);
    assert!(lines.iter().any(|line| line.contains("remove_foreign_override") && line.contains("not attempted: the service is stopping")), "{lines:?}");
    drop(client);
    rig.finish();
}

#[test]
fn every_failure_has_its_code_and_is_logged_with_what_was_deleted() {
    let sid = unique_gpu("S-1-5-21-foreign-fail");
    let rig = ForeignRig::start("ovr-foreign-fail", unique_gpu("ovr-foreign-fail"), elevated_administrator(&sid));
    let mut client = rig.server.connect();
    let error = client.refused(m::RemoveForeignOverride::NAME, json!({ "gpu": "nope" }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::InvalidParams, "there is no GPU with the id `nope`"));
    assert_eq!(client.refused(m::RemoveForeignOverride::NAME, json!({})).code, ErrorCode::InvalidParams);
    // A deletion that fails part way.
    rig.registry.fail_deleting("romOverride01");
    let error = client.refused(m::RemoveForeignOverride::NAME, rig.params());
    assert_eq!(error.code, ErrorCode::ReadbackMismatch);
    assert!(error.message.contains(&format!("Deleted: romOverride00 = {FIRST}.")), "{}", error.message);
    assert!(error.message.contains(&format!("Not deleted: romOverride01 = {SECOND}")), "{}", error.message);
    let lines = log::capture::containing(&sid);
    let refused: Vec<&String> = lines.iter().filter(|line| line.contains(": not removed: ")).collect();
    assert_eq!(refused.len(), 2, "{lines:?}");
    assert!(refused[1].contains(&format!("Deleted: romOverride00 = {FIRST}")), "{refused:?}");
    assert!(refused[1].ends_with("(readback_mismatch)"), "{refused:?}");
    assert_eq!(rig.ceiling.key_now().len(), 1);
    drop(client);
    rig.finish();

    // The engine's refusals that delete nothing are `not_available`.
    for error in [
        OverrideError::NotRemoved(gt_engine::NO_CLASS_KEY.into()),
        OverrideError::NoJournal("x".into()),
        OverrideError::KeyUnreadable("x".into()),
        OverrideError::StateUnknown("x".into()),
    ] {
        assert_eq!(override_failure(&error), (ErrorCode::NotAvailable, error.to_string()), "{error:?}");
    }
}

#[test]
fn the_override_event_is_an_event_of_its_gpu_and_the_filter_holds_it_back() {
    use crate::pipe_server::history::{message_for, override_event};
    let state = gt_core::OverrideState {
        gpu: GpuId::new("g1"),
        status: OverrideStatus::None,
        image: None,
        map: None,
        no_map_reason: Some("no firmware image has been given for this GPU yet".into()),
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
    let sent = override_event(state.clone(), None).expect("no filter");
    assert_eq!(sent.event, m::OVERRIDE_EVENT);
    let data: m::OverrideEvent = serde_json::from_value(sent.data).unwrap();
    assert_eq!(data.state, state);
    assert!(override_event(state.clone(), Some(&[GpuId::new("g1")])).is_some());
    assert!(override_event(state.clone(), Some(&[GpuId::new("g2")])).is_none());
    assert!(override_event(state.clone(), Some(&[])).is_none());
    let published = gt_engine::EngineEvent::Override { state };
    assert_eq!(message_for(published, None).map(|event| event.event), Some(m::OVERRIDE_EVENT.to_owned()));
}

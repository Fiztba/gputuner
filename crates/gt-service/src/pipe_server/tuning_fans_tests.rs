//! The fans over a real pipe, on a private pipe name per test: the schema
//! examples against what the service answers, an `apply` and a revert for
//! a client that holds `tune`, a curve stored in a profile and applied at
//! its first speed, and what the log says.
//!
//! The engines have one GPU on the engine crate's fake controls and fake
//! fans, which live in memory: nothing here touches hardware, and every
//! journal goes to a temporary folder.

use std::fs;
use std::path::PathBuf;

use gt_core::{ControlId, TuningState};
use gt_engine::testing::{FakeControls, FakeFans, FanDriver};
use gt_ipc::methods as m;
use serde_json::{json, Value};

use super::tuning_power_tests::line_about;
use super::tuning_tests::{schema, ADMIN_SID};
use super::wire_tests::Server;
use crate::testing::{administrator, fans_engine, temp_dir, unique_gpu};

/// A server over the development laptop's controls and `fans`.
struct FanRig {
    dir: PathBuf,
    gpu: String,
    fans: FakeFans,
    server: Server,
}

impl FanRig {
    fn start(tag: &str, fans: FakeFans) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        let engine = fans_engine(&dir, &gpu, &FakeControls::laptop(), &fans);
        let server = Server::start(tag, Some(engine), administrator(ADMIN_SID));
        Self { dir, gpu, fans, server }
    }

    fn params(&self) -> Value {
        json!({ "gpu": self.gpu })
    }

    /// The params of an example request, on this rig's GPU.
    fn example_params(&self, file: &str) -> Value {
        let mut params = schema(file)["params"].clone();
        if params.get("gpu").is_some() {
            params["gpu"] = json!(self.gpu);
        }
        params
    }

    fn line(&self, part: &str) -> String {
        line_about(&self.gpu, part)
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_fan_examples_are_what_the_service_answers() {
    let rig = FanRig::start("fans-wire", FakeFans::new(2));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();

    let raw = client.call(m::Apply::NAME, rig.example_params("apply_fans.request.json")).outcome.unwrap();
    let mut example = schema("apply_fans.response.json")["result"].clone();
    example["state"]["gpu"] = json!(gpu);
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    assert_eq!(raw, example);
    assert_eq!(rig.fans.calls(), [(0, Some(60)), (1, Some(60))]);

    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let shown = raw["controls"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(shown, schema("get_controls_fans.response.json")["result"]["controls"][0]);

    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (fans fixed 60 %): applied; before: fans \
             automatic; first confirmed write of fans on this GPU model and driver"
        )
    );
    let reverted = client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    assert_eq!(reverted["restored"], json!({ "fans": { "mode": "automatic" } }));
    assert_eq!(rig.fans.now(), [(0, 60), (0, 60)], "given back to the driver");
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(gt_core::GpuId::new(gpu.as_str())));
    assert_eq!(
        rig.line("put back"),
        format!("tuning: revert by {ADMIN_SID} on GPU {gpu}: put back fans automatic")
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_curve_is_stored_in_a_profile_and_applied_at_its_first_speed() {
    let rig = FanRig::start("fans-profile", FakeFans::new(2));
    let mut client = rig.server.connect();
    let stored = client.ok::<m::PutProfile>(rig.example_params_profile()).profile;
    assert!(stored.can_apply_automatically, "the guard watches every speed this app holds");
    assert_eq!(stored.values.fans.map(|fans| fans.text()), Some("curve 40 C 30 %, 60 C 55 %, 80 C 100 %".to_owned()));
    let applied = client.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": stored.id }));
    assert_eq!(applied.state.applied.and_then(|values| values.fans), stored.values.fans);
    // At the fake's 55 C the curve reads 49 %.
    assert_eq!(rig.fans.calls(), [(0, Some(49)), (1, Some(49))]);
    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let shown = raw["controls"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(shown["fans"]["commanded_percent"], json!(49));
    assert_eq!(shown["fans"]["guard_holds"], json!(false));
    drop(client);
    rig.finish();
}

#[test]
fn a_speed_one_percent_off_is_in_place_and_the_apply_line_says_so() {
    let rig = FanRig::start("fans-rounds", FakeFans::new(1).with_driver(FanDriver::RoundsByOne));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let applied = client.ok::<m::Apply>(json!({ "gpu": gpu, "values": { "fans": { "mode": "fixed", "percent": 60 } } }));
    assert_eq!(applied.first_confirmed, [ControlId::Fans]);
    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (fans fixed 60 %): applied; before: fans \
             automatic; first confirmed write of fans on this GPU model and driver; the fans were \
             set to 60 % and fan 0 reads 59 %: taken as in place, since a driver may round a \
             speed by one percent"
        )
    );
    drop(client);
    rig.finish();
}

impl FanRig {
    /// The params of the example profile with a fan curve, on this rig's GPU.
    fn example_params_profile(&self) -> Value {
        let mut params = schema("put_profile_fans.request.json")["params"].clone();
        params["profile"]["gpu"] = json!(self.gpu);
        params
    }
}

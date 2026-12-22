//! The V/F curve over a real pipe, on a private pipe name per test: the
//! schema examples against what the service answers, as points and as a
//! shape, an `apply` and a revert for a client that holds `tune`, a curve
//! stored in a profile that may not be applied at start, the refusals of
//! the wire, and what the log says.
//!
//! The engines have one GPU on the engine crate's fake controls and fake
//! curve (the first five points of the development laptop's, whose step is
//! therefore 1 MHz), which live in memory: nothing here touches hardware,
//! and every journal goes to a temporary folder.

use std::fs;
use std::path::PathBuf;

use gt_core::{ControlId, TuningState, VfShapeSetting};
use gt_engine::testing::{CurveDriver, FakeControls, FakeCurve};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::tuning_power_tests::line_about;
use super::tuning_tests::{schema, ADMIN_SID};
use super::wire_tests::Server;
use crate::testing::{administrator, curve_engine, temp_dir, unique_gpu};

/// A server over the development laptop's controls and `curve`.
struct CurveRig {
    dir: PathBuf,
    gpu: String,
    curve: FakeCurve,
    server: Server,
}

impl CurveRig {
    fn start(tag: &str, curve: FakeCurve) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        let engine = curve_engine(&dir, &gpu, &FakeControls::laptop(), &curve);
        let server = Server::start(tag, Some(engine), administrator(ADMIN_SID));
        Self { dir, gpu, curve, server }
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
        if params.get("profile").is_some() {
            params["profile"]["gpu"] = json!(self.gpu);
        }
        params
    }

    /// An `apply` of `vf_curve` as the wire carries it.
    fn apply_params(&self, vf_curve: Value) -> Value {
        json!({ "gpu": self.gpu, "values": { "vf_curve": vf_curve } })
    }

    fn line(&self, part: &str) -> String {
        line_about(&self.gpu, part)
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Every point of the short curve at `khz`, as the wire carries them.
fn points_at(khz: i32) -> Value {
    json!((1..=4).map(|index| json!({ "index": index, "offset_khz": khz })).collect::<Vec<_>>())
}

#[test]
fn the_vf_curve_examples_are_what_the_service_answers() {
    let rig = CurveRig::start("vf-wire", FakeCurve::laptop_first(5));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();

    let raw = client.call(m::Apply::NAME, rig.example_params("apply_vf_curve.request.json")).outcome.unwrap();
    let mut example = schema("apply_vf_curve.response.json")["result"].clone();
    example["state"]["gpu"] = json!(gpu);
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    assert_eq!(raw, example);
    assert_eq!(rig.curve.writes().len(), 1);

    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let controls = raw["controls"].as_array().unwrap();
    let shown = controls.iter().find(|control| control["id"] == "vf_curve").unwrap().clone();
    assert_eq!(shown, schema("get_controls_vf_curve.response.json")["result"]["controls"][0]);

    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (vf_curve offset +45 MHz): applied; before: \
             vf_curve the GPU's own curve; first confirmed write of vf_curve on this GPU model and \
             driver"
        )
    );
    let reverted = client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    assert_eq!(reverted["restored"], schema("apply_vf_curve.response.json")["result"]["state"]["before"]);
    assert!(rig.curve.offsets().is_own(), "the GPU's own curve again");
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(gt_core::GpuId::new(gpu.as_str())));
    assert_eq!(
        rig.line("put back"),
        format!("tuning: revert by {ADMIN_SID} on GPU {gpu}: put back vf_curve the GPU's own curve")
    );
    drop(client);
    rig.finish();
}

#[test]
fn the_shape_examples_are_what_the_service_answers_and_the_log_names_the_shape() {
    let rig = CurveRig::start("vf-wire-shape", FakeCurve::laptop_first(5));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();

    let raw =
        client.call(m::Apply::NAME, rig.example_params("apply_vf_curve_shape.request.json")).outcome.unwrap();
    let mut example = schema("apply_vf_curve_shape.response.json")["result"].clone();
    example["state"]["gpu"] = json!(gpu);
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    assert_eq!(raw, example);
    // What was written is the points made, never the shape.
    let points = json!({ "points": example["state"]["applied"]["vf_curve"]["points"] });
    let made: gt_core::VfOffsets = serde_json::from_value(points).unwrap();
    assert_eq!(rig.curve.writes(), [made]);

    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let controls = raw["controls"].as_array().unwrap();
    let shown = controls.iter().find(|control| control["id"] == "vf_curve").unwrap().clone();
    assert_eq!(shown, schema("get_controls_vf_curve_shape.response.json")["result"]["controls"][0]);
    // The offsets in force stay points only.
    assert!(shown["vf_curve"]["offsets"].get("shape").is_none());

    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (vf_curve offset +45 MHz, voltage limit 470 \
             mV): applied; before: vf_curve the GPU's own curve; first confirmed write of vf_curve \
             on this GPU model and driver"
        )
    );
    client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    assert!(rig.curve.offsets().is_own());
    drop(client);
    rig.finish();
}

#[test]
fn a_shape_without_a_limit_reads_with_the_limit_null_or_left_out() {
    let rig = CurveRig::start("vf-wire-no-limit", FakeCurve::laptop_first(5));
    let mut client = rig.server.connect();
    for shape in [json!({ "offset_khz": 30000 }), json!({ "offset_khz": 30000, "limit_uv": null })] {
        let applied = client.ok::<m::Apply>(rig.apply_params(json!({ "shape": shape })));
        let setting = applied.state.applied.and_then(|values| values.vf_curve).unwrap();
        assert_eq!(setting.shape(), Some(VfShapeSetting { offset_khz: 30_000, limit_uv: None }));
        assert!(rig.curve.offsets().points().iter().all(|point| point.offset_khz == 30_000));
        client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    }
    drop(client);
    rig.finish();
}

#[test]
fn the_wire_refuses_both_neither_and_unknown_fields_and_writes_nothing() {
    let rig = CurveRig::start("vf-wire-refused", FakeCurve::laptop_first(5));
    let mut client = rig.server.connect();
    let shape = json!({ "offset_khz": 45000, "limit_uv": 470000 });
    let refused = |client: &mut super::wire_tests::Client, vf_curve: Value| {
        client.call(m::Apply::NAME, rig.apply_params(vf_curve)).outcome.unwrap_err()
    };
    let both = refused(&mut client, json!({ "points": points_at(45_000), "shape": shape }));
    assert_eq!(both.code, ErrorCode::OutOfRange, "{}", both.message);
    assert_eq!(
        both.message,
        "a V/F curve is asked for either as points or as a shape, and this one names both; send one \
         of them"
    );
    let neither = refused(&mut client, json!({}));
    assert_eq!(neither.code, ErrorCode::InvalidParams, "{}", neither.message);
    assert!(
        neither.message.contains(r#"a V/F curve setting names its points ("points") or a shape ("shape")"#),
        "{}",
        neither.message
    );
    let unknown = refused(&mut client, json!({ "shape": shape, "offset_khz": 45000 }));
    assert_eq!(unknown.code, ErrorCode::InvalidParams, "{}", unknown.message);
    let unknown = refused(&mut client, json!({ "shape": { "offset_khz": 45000, "limit_mv": 900 } }));
    assert_eq!(unknown.code, ErrorCode::InvalidParams, "{}", unknown.message);
    let under = refused(&mut client, json!({ "shape": { "offset_khz": 45000, "limit_uv": 400000 } }));
    assert_eq!(under.code, ErrorCode::OutOfRange, "{}", under.message);
    assert!(under.message.starts_with("the V/F curve cannot be set to offset +45 MHz, voltage limit 400 mV: "));
    assert!(rig.curve.writes().is_empty());
    drop(client);
    rig.finish();
}

#[test]
fn a_curve_is_stored_in_a_profile_and_never_marked_for_start() {
    let rig = CurveRig::start("vf-profile", FakeCurve::laptop_first(5));
    let mut client = rig.server.connect();
    let stored = client.ok::<m::PutProfile>(rig.example_params("put_profile_vf_curve.request.json")).profile;
    assert!(!stored.can_apply_automatically, "a clock can make the GPU unstable");
    assert_eq!(stored.values.vf_curve.map(|curve| curve.text()), Some("a curve changed at 2 points".to_owned()));
    let mut marked = rig.example_params("put_profile_vf_curve.request.json");
    marked["profile"]["id"] = json!(stored.id);
    marked["profile"]["gpu"] = Value::Null;
    marked["profile"]["automatic"] = json!({ "mains": true, "battery": true });
    let refused = client.call(m::PutProfile::NAME, marked).outcome.unwrap_err();
    assert_eq!(refused.code, ErrorCode::InvalidParams, "{}", refused.message);
    let applied = client.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": stored.id }));
    assert_eq!(applied.state.applied.and_then(|values| values.vf_curve), stored.values.vf_curve);
    assert_eq!(rig.curve.writes(), [stored.values.vf_curve.and_then(|curve| curve.offsets()).unwrap()]);
    drop(client);
    rig.finish();
}

#[test]
fn a_profile_holds_a_shape_as_it_was_asked_and_makes_its_offsets_at_the_apply() {
    let rig = CurveRig::start("vf-profile-shape", FakeCurve::laptop_first(5));
    let mut client = rig.server.connect();
    let file = "put_profile_vf_curve_shape.request.json";
    let stored = client.ok::<m::PutProfile>(rig.example_params(file)).profile;
    assert!(!stored.can_apply_automatically);
    let asked = VfShapeSetting { offset_khz: 45_000, limit_uv: Some(470_000) };
    assert_eq!(stored.values.vf_curve, Some(asked.into()), "the shape alone");
    let listed = client.ok::<m::ListProfiles>(json!({})).profiles;
    let listed = listed.iter().find(|profile| profile.id == stored.id).unwrap();
    assert_eq!(listed.values.vf_curve, Some(asked.into()));
    let applied = client.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": stored.id }));
    let setting = applied.state.applied.and_then(|values| values.vf_curve).unwrap();
    assert_eq!(setting.shape(), Some(asked));
    assert_eq!(rig.curve.writes(), [setting.offsets().unwrap()]);
    drop(client);
    rig.finish();
}

#[test]
fn a_curve_that_reads_back_otherwise_is_refused_with_what_it_reads() {
    // The short curve's step is 1 MHz: +44 MHz is on it, and the driver
    // rounds it to +45 MHz.
    let rig = CurveRig::start("vf-rounds", FakeCurve::laptop_first(5).with_driver(CurveDriver::RoundsTo15));
    let mut client = rig.server.connect();
    let error = client.call(m::Apply::NAME, rig.apply_params(json!({ "points": points_at(44_000) }))).outcome;
    let error = error.unwrap_err();
    assert_eq!(error.code, ErrorCode::ReadbackMismatch, "{}", error.message);
    assert_eq!(
        error.message,
        "the V/F curve was written as offset +44 MHz but reads back as other offsets at 4 points, \
         the first point 1 (460 mV) at +45 MHz in place of +44 MHz; it was put back and nothing \
         stays applied"
    );
    assert!(rig.curve.offsets().is_own());
    let shown = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let vf = shown["controls"].as_array().unwrap().iter().find(|c| c["id"] == "vf_curve").unwrap().clone();
    assert_eq!(vf["state"], json!("read_only"));
    assert_eq!(vf["id"], json!(ControlId::VfCurve.as_str()));
    drop(client);
    rig.finish();
}

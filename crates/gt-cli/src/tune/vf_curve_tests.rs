//! Tests of the V/F curve on the command line: how `tune set vf-curve` and
//! `profile save --vf-curve` read a form (`+45`, `-30`, `0`,
//! `+45,limit=900`), that it is sent as the shape it names once the control
//! `get_controls` shows was read, and how `tune` names the curve. Nothing
//! here reaches a service or any hardware: the source is the fake of
//! `tests.rs`, and the curve the first five points of the examples in
//! `schemas/`.

use gt_core::{VfOffset, VfOffsets, VfShapeSetting};

use super::parse_tests::{tuned, usage_error};
use super::tests::{example, tune, Answer, Fake, NOW, NVIDIA, NVIDIA_LABEL};
use super::words::parse_vf;
use super::*;
use crate::profile::{self, Action as ProfileAction, ProfileCommand};
use crate::source::CliError;
use crate::{parse as parse_line, Command, Invocation};

fn form(offset_mhz: i32, limit_mv: Option<u32>) -> VfShapeSetting {
    VfShapeSetting { offset_khz: offset_mhz * 1000, limit_uv: limit_mv.map(|mv| mv * 1000) }
}

/// The form `tune set` keeps for these words, and the values beside it.
fn set(words: &[&str]) -> (TuningValues, Option<VfShapeSetting>) {
    let line: Vec<String> = ["tune", "set"].iter().chain(words).map(|w| (*w).to_owned()).collect();
    match parse_line(&line) {
        Ok(Invocation::Client(args)) => match args.command {
            Command::Tune(Tune { action: Action::Set(values), vf_curve, .. }) => (values, vf_curve),
            other => panic!("{words:?}: {other:?}"),
        },
        other => panic!("{words:?}: {other:?}"),
    }
}

/// Offsets at points 1 to 4, in MHz.
fn offsets(mhz: [i32; 4]) -> VfOffsets {
    let points: Vec<VfOffset> =
        (1..=4).zip(mhz).map(|(index, mhz)| VfOffset { index, offset_khz: mhz * 1000 }).collect();
    VfOffsets::new(&points).unwrap()
}

/// `get_controls` with the control `vf_curve` of the examples, holding
/// `now` and with `applied` applied.
fn controls(now: [i32; 4], applied: Option<[i32; 4]>) -> Value {
    let mut reply = example("get_controls_vf_curve.response.json")["result"].clone();
    let shown = &mut reply["controls"][0]["vf_curve"];
    shown["offsets"] = json!(offsets(now));
    shown["applied"] = applied.map_or(Value::Null, |mhz| json!(offsets(mhz)));
    for (point, mhz) in shown["points"].as_array_mut().unwrap()[1..].iter_mut().zip(now) {
        point["offset_khz"] = json!(mhz * 1000);
    }
    reply
}

/// `tune set` with nothing but `shape` for the V/F curve.
fn set_curve(shape: VfShapeSetting) -> Tune {
    Tune { vf_curve: Some(shape), ..tune(Action::Set(TuningValues::default()), None) }
}

#[test]
fn a_form_is_an_offset_in_whole_mhz_with_its_sign_and_maybe_a_voltage_limit_in_mv() {
    assert_eq!(parse_vf("+45"), Some(form(45, None)));
    assert_eq!(parse_vf("45"), Some(form(45, None)));
    assert_eq!(parse_vf("-30"), Some(form(-30, None)));
    assert_eq!(parse_vf("0"), Some(form(0, None)));
    assert_eq!(parse_vf("+45,limit=900"), Some(form(45, Some(900))));
    assert_eq!(parse_vf("-30,limit=850"), Some(form(-30, Some(850))));
    // Off the step is the service's to judge: the form is read all the same.
    assert_eq!(parse_vf("+50"), Some(form(50, None)));
    for bad in ["", "+", "50.5", "+45,", "+45,limit=", "+45,limit=0", "+45,lim=900", "+45,limit=-900", "+45,limit=0.9", "limit=900", "+45 MHz"] {
        assert_eq!(parse_vf(bad), None, "{bad:?}");
    }
    // On the command line, a negative form after vf-curve is a value.
    assert_eq!(set(&["vf-curve", "+45"]), (TuningValues::default(), Some(form(45, None))));
    assert_eq!(set(&["vf-curve", "-30"]).1, Some(form(-30, None)));
    assert_eq!(set(&["vf-curve", "-30,limit=900"]).1, Some(form(-30, Some(900))));
    let (values, vf) = set(&["power-limit", "150", "vf-curve", "0"]);
    assert_eq!((values.power_limit_mw, vf), (Some(150_000), Some(form(0, None))));
    assert_eq!(tuned(&["tune", "set", "temp-limit", "80"]).vf_curve, None);
}

#[test]
fn a_bad_form_is_a_usage_error_that_says_what_to_type() {
    let forms = "an offset in whole MHz for every point, on the GPU's step ('gputuner tune' shows \
                 it), such as +45, -30 or 0, or an offset with a voltage limit in mV, such as \
                 +45,limit=900, which holds the curve flat from that voltage up";
    assert_eq!(
        usage_error(&["tune", "set", "vf-curve", "50.5"]),
        format!("'50.5' is not a form of the V/F curve: give {forms} (for example: gputuner tune set vf-curve +45)")
    );
    assert_eq!(
        usage_error(&["tune", "set", "vf-curve"]),
        format!("tune set vf-curve needs a form of the V/F curve: {forms} (for example: gputuner tune set vf-curve +45)")
    );
    assert_eq!(
        usage_error(&["tune", "set", "vf-curve", "+45", "vf-curve", "0"]),
        "vf-curve was named more than once: each control is given once in a 'tune set'"
    );
    // A negative number after another control is still an option nobody knows.
    assert_eq!(usage_error(&["tune", "set", "power-limit", "-25"]), "unknown option '-25'");
    assert_eq!(usage_error(&["tune", "set", "vf-curve", "-x"]), "unknown option '-x'");
}

#[test]
fn set_reads_the_control_and_sends_the_shape_never_the_points() {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetControls, Answer::Result(controls([0; 4], None)));
    let answer = example("apply_vf_curve_shape.response.json")["result"].clone();
    fake.answer(Method::Apply, Answer::Result(answer));
    let shown = run_at(&mut fake, &set_curve(form(45, Some(470))), false, NOW).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetControls, Method::Apply]);
    let sent = json!({ "gpu": NVIDIA, "values": { "vf_curve": {
        "shape": { "offset_khz": 45000, "limit_uv": 470000 }
    } } });
    assert_eq!(fake.calls[2], (Method::Apply, sent));
    assert!(shown.contains("applied now: V/F curve offset +45 MHz, voltage limit 470 mV\n"), "{shown}");
    assert!(shown.contains("before GPUTuner's first change: V/F curve the GPU's own\n"), "{shown}");
    assert!(shown.contains("first confirmed write of the V/F curve"), "{shown}");

    // An offset alone, and the GPU's own curve, are shapes too.
    for (typed, offset_khz) in [("+45", 45_000), ("0", 0)] {
        let mut fake = Fake::one_gpu();
        fake.answer(Method::GetControls, Answer::Result(controls([0; 4], None)));
        fake.answer(Method::Apply, Answer::Result(example("apply_vf_curve.response.json")["result"].clone()));
        let shape = parse_vf(typed).unwrap();
        run_at(&mut fake, &set_curve(shape), false, NOW).unwrap();
        let sent = json!({ "gpu": NVIDIA, "values": { "vf_curve": {
            "shape": { "offset_khz": offset_khz, "limit_uv": null }
        } } });
        assert_eq!(fake.calls[2], (Method::Apply, sent), "{typed}");
    }
}

#[test]
fn set_is_refused_where_the_gpu_shows_no_curve_to_set_and_passes_the_services_refusal_on() {
    let refused = |fake: &mut Fake, wanted: VfShapeSetting| match run_at(fake, &set_curve(wanted), false, NOW) {
        Err(CliError::Refused(message)) => message,
        other => panic!("{other:?}"),
    };
    // The examples' controls have no V/F curve.
    let mut fake = Fake::one_gpu();
    assert_eq!(refused(&mut fake, form(45, None)), "the V/F curve cannot be set on this GPU: it has no such control");
    assert!(!fake.methods().contains(&Method::Apply));
    // A curve that could not be read.
    let mut reply = controls([0; 4], None);
    reply["controls"][0] = json!({
        "id": "vf_curve", "state": "unavailable", "reason": "the curve could not be read: GPU not found",
        "unit": "kilohertz", "min": null, "max": null, "step": null, "current": null, "applied": null,
        "reduce_only": false, "note": null, "ceiling": null,
    });
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetControls, Answer::Result(reply));
    assert_eq!(
        refused(&mut fake, form(45, None)),
        "the V/F curve cannot be set on this GPU: the curve could not be read: GPU not found"
    );
    assert!(!fake.methods().contains(&Method::Apply));
    // A curve that is read-only, with the service's note.
    let mut reply = controls([0; 4], None);
    reply["controls"][0]["state"] = json!("read_only");
    reply["controls"][0]["note"] = json!("this graphics driver offers no way to set the V/F curve");
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetControls, Answer::Result(reply));
    assert_eq!(
        refused(&mut fake, form(45, None)),
        "the V/F curve cannot be set on this GPU: this graphics driver offers no way to set the V/F curve"
    );
    assert!(!fake.methods().contains(&Method::Apply));
    // A shape the curve does not take is the service's to refuse, and its
    // sentence is passed on.
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetControls, Answer::Result(controls([0; 4], None)));
    let said = "the V/F curve cannot be set to offset +45 MHz, voltage limit 300 mV: no point of the V/F \
                curve that can be changed is at or under 300 mV: the lowest is at 460 mV";
    fake.refuse(Method::Apply, "out_of_range", said);
    assert_eq!(refused(&mut fake, form(45, Some(300))), said);
}

#[test]
fn tune_names_the_curve_by_the_shape_it_was_applied_from_while_its_offsets_stay() {
    let mut fake = Fake::one_gpu();
    let mut reply = example("get_controls_vf_curve_shape.response.json")["result"].clone();
    // The laptop's step, whatever the five points would say.
    reply["controls"][0]["step"] = json!(15_000);
    // The GPU's own frequencies of points 3 and 4 moved since the apply: the
    // offsets made then would not be made now, and stay what was applied.
    for point in &mut reply["controls"][0]["vf_curve"]["points"].as_array_mut().unwrap()[3..] {
        point["frequency_khz"] = json!(point["frequency_khz"].as_i64().unwrap() + 15_000);
    }
    fake.answer(Method::GetControls, Answer::Result(reply));
    let applied = example("apply_vf_curve_shape.response.json")["result"]["state"].clone();
    fake.answer(Method::GetTuningState, Answer::Result(json!({ "state": applied })));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         V/F curve:\n      state: available\n      \
         now: offset +45 MHz, voltage limit 470 mV\n      \
         applied by GPUTuner: offset +45 MHz, voltage limit 470 mV\n      \
         points: 5 (4 can be changed), 450 mV to 490 mV\n      \
         range: -1000 MHz to +1000 MHz\n      step: 15 MHz\n  \
         applied: V/F curve offset +45 MHz, voltage limit 470 mV\n    \
         before GPUTuner's first change: V/F curve the GPU's own\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    \
         requested: by hand (manual)\n  last incident: none\n"
    );
    assert_eq!(shown, expected);
    // Offsets another program changed are named by their form again.
    let mut fake = Fake::one_gpu();
    let mut reply = example("get_controls_vf_curve_shape.response.json")["result"].clone();
    reply["controls"][0]["vf_curve"]["offsets"] = json!(offsets([45, 45, 30, 15]));
    reply["controls"][0]["vf_curve"]["points"][4]["offset_khz"] = json!(15_000);
    fake.answer(Method::GetControls, Answer::Result(reply));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    assert!(shown.contains("      now: changed at 4 points\n"), "{shown}");
    assert!(shown.contains("      applied by GPUTuner: offset +45 MHz, voltage limit 470 mV\n"), "{shown}");
    // Offset alone, and a curve of another shape, from points.
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetControls, Answer::Result(controls([45; 4], None)));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    assert!(shown.contains("      now: offset +45 MHz\n      applied by GPUTuner: nothing\n"), "{shown}");
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetControls, Answer::Result(controls([0, 0, 30, 30], None)));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    assert!(shown.contains("      now: changed at 2 points\n"), "{shown}");
}

#[test]
fn a_profile_stores_the_form_as_its_shape_without_reading_the_curve() {
    let args: Vec<String> =
        ["profile", "save", "Fast", "--vf-curve", "-30"].iter().map(|w| (*w).to_owned()).collect();
    let saved = match parse_line(&args) {
        Ok(Invocation::Client(args)) => match args.command {
            Command::Profile(ProfileCommand { action: ProfileAction::Save { values, vf_curve, .. }, .. }) => {
                assert!(values.is_empty());
                vf_curve
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(saved, Some(form(-30, None)));
    let args: Vec<String> =
        ["profile", "save", "Fast", "--vf-curve=+45,limit=900"].iter().map(|w| (*w).to_owned()).collect();
    assert!(matches!(parse_line(&args), Ok(Invocation::Client(_))));

    let mut fake = Fake::one_gpu();
    for (method, name) in [(Method::ListProfiles, "list_profiles"), (Method::PutProfile, "put_profile")] {
        let reply = example(&format!("{name}.response.json"))["result"].clone();
        fake.answer(method, Answer::Result(reply));
    }
    let action = ProfileAction::Save {
        name: "Fast".to_owned(),
        values: TuningValues::default(),
        vf_curve: Some(form(45, Some(900))),
    };
    let _ = profile::run(&mut fake, &ProfileCommand { action, gpu: None }, false).unwrap();
    assert!(!fake.methods().contains(&Method::GetControls), "the curve is not read");
    let put = fake.calls.iter().find(|(method, _)| *method == Method::PutProfile).unwrap();
    assert_eq!(
        put.1["profile"]["values"],
        json!({ "vf_curve": { "shape": { "offset_khz": 45000, "limit_uv": 900000 } } })
    );
}

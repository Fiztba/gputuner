//! Tests of the fans on the command line: how `tune set fans` and `profile
//! save --fans` read a setting through one parser, what is sent for it, and
//! how `tune` and the profile listing show it, in words. Nothing here
//! reaches a service or any hardware: the source is the fake of `tests.rs`.

use gt_core::{FanCurve, FanPoint, FanSetting};
use serde_json::Value;

use super::parse_tests::{tuned, usage_error};
use super::tests::{example, tune, Answer, Fake, NOW, NVIDIA, NVIDIA_LABEL};
use super::words::parse_fans;
use super::*;
use crate::profile::{Action as ProfileAction, ProfileCommand};
use crate::{parse as parse_line, Command, Invocation};

/// The fans alone.
fn fans(setting: FanSetting) -> TuningValues {
    TuningValues { fans: Some(setting), ..TuningValues::default() }
}

fn curve(points: &[(i32, u32)]) -> FanSetting {
    let points: Vec<FanPoint> =
        points.iter().map(|&(degrees, percent)| FanPoint { temp_mc: degrees * 1000, percent }).collect();
    FanSetting::Curve { points: FanCurve::new(&points).unwrap() }
}

/// The values `tune set` sends for these words.
fn set(words: &[&str]) -> TuningValues {
    let line: Vec<&str> = ["tune", "set"].iter().chain(words).copied().collect();
    match tuned(&line).action {
        Action::Set(values) => values,
        other => panic!("{words:?}: {other:?}"),
    }
}

/// What `profile save Quiet` with these options parses to.
fn saving(options: &[&str]) -> TuningValues {
    let args: Vec<String> =
        ["profile", "save", "Quiet"].iter().chain(options).map(|word| (*word).to_owned()).collect();
    match parse_line(&args) {
        Ok(Invocation::Client(args)) => match args.command {
            Command::Profile(ProfileCommand { action: ProfileAction::Save { values, .. }, .. }) => {
                values
            }
            other => panic!("{options:?}: {other:?}"),
        },
        other => panic!("{options:?}: {other:?}"),
    }
}

#[test]
fn every_form_of_a_fan_setting_is_read_by_one_parser() {
    let forms = [
        ("automatic", FanSetting::Automatic),
        ("max", FanSetting::Max),
        ("60", FanSetting::Fixed { percent: 60 }),
        ("60%", FanSetting::Fixed { percent: 60 }),
        ("curve:40=30,60=55,80=100", curve(&[(40, 30), (60, 55), (80, 100)])),
        ("target:70", FanSetting::Target { temp_mc: 70_000, floor_percent: None }),
        ("target:70,floor=30", FanSetting::Target { temp_mc: 70_000, floor_percent: Some(30) }),
    ];
    for (typed, setting) in forms {
        assert_eq!(parse_fans(typed), Some(setting), "{typed}");
        assert_eq!(set(&["fans", typed]), fans(setting), "{typed}");
        assert_eq!(saving(&["--fans", typed]), fans(setting), "{typed}");
        assert_eq!(saving(&[&format!("--fans={typed}")]), fans(setting), "{typed}");
    }
    // Only the form is checked: a speed or a curve the GPU cannot take is
    // the service's to refuse.
    assert_eq!(parse_fans("0"), Some(FanSetting::Fixed { percent: 0 }));
    assert_eq!(parse_fans("curve:80=30,40=55"), Some(curve(&[(80, 30), (40, 55)])));
    let nine = (1..=9).map(|n| format!("{}={}", 30 + n, 30 + n)).collect::<Vec<_>>().join(",");
    for bad in [
        "", "auto", "Automatic", "maximum", "60.5", "-60", "60 %", "%", "curve:", "curve:40",
        "curve:40=30,", "curve:40.5=30,60=55", "target:", "target:70.5", "target:70,30",
        "target:70,floor=", "target:70,floor=30,", "fixed:60", &format!("curve:{nine}"),
    ] {
        assert_eq!(parse_fans(bad), None, "{bad:?}");
    }
    // With the other controls, in any order.
    let both = TuningValues { power_limit_mw: Some(150_000), ..fans(FanSetting::Max) };
    assert_eq!(set(&["fans", "max", "power-limit", "150"]), both);
    assert_eq!(saving(&["--power-limit", "150", "--fans", "max"]), both);
}

#[test]
fn a_setting_not_of_a_fan_form_is_a_usage_error_that_lists_the_forms() {
    let forms = "automatic, max, a speed in percent such as 60, curve:40=30,60=55,80=100 (degrees \
                 C = percent) or target:70 (target:70,floor=30 with a lowest speed)";
    assert_eq!(
        usage_error(&["tune", "set", "fans", "fast"]),
        format!("'fast' is not a fan setting: give {forms} (for example: gputuner tune set fans 60)")
    );
    assert_eq!(
        usage_error(&["tune", "set", "fans"]),
        format!("tune set fans needs a fan setting: {forms} (for example: gputuner tune set fans 60)")
    );
    assert_eq!(
        usage_error(&["tune", "set", "fans", "60", "fans", "70"]),
        "fans was named more than once: each control is given once in a 'tune set'"
    );
    assert_eq!(
        usage_error(&["tune", "set", "fans", "60", "70"]),
        "too many arguments for 'tune set fans': each control takes one value"
    );
    let message = usage_error(&["profile", "save", "Quiet", "--fans", "loud"]);
    assert!(message.starts_with("'loud' is not a fan setting: give automatic, max"), "{message}");
    assert!(message.ends_with("(for example: gputuner profile save Quiet --temp-limit 80)"), "{message}");
}

#[test]
fn tune_shows_the_fans_in_words_with_a_line_for_each_fan() {
    let mut fake = Fake::one_gpu();
    let controls = json!({ "gpu": NVIDIA, "controls": [
        { "id": "fans", "state": "available", "unit": "percent", "min": 30, "max": 100,
          "step": 1, "current": null, "applied": null, "reduce_only": false, "note": null,
          "ceiling": null, "fans": {
              "setting": { "mode": "fixed", "percent": 60 },
              "applied": { "mode": "fixed", "percent": 60 },
              "fans": [
                  { "index": 0, "policy": "manual", "target_percent": 60 },
                  { "index": 1, "policy": "manual", "target_percent": null },
              ] } },
    ] });
    fake.answer(Method::GetControls, Answer::Result(controls));
    let state = json!({ "state": {
        "gpu": NVIDIA, "status": "applied",
        "applied": { "fans": { "mode": "fixed", "percent": 60 } },
        "before": { "fans": { "mode": "automatic" } },
        "applied_at_unix_s": 1_762_790_401_u64, "source": "manual", "last_incident": null,
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         fan control:\n      state: available\n      now: fixed 60 %\n      \
         applied by GPUTuner: fixed 60 %\n      range: 30 % to 100 %\n      \
         step: 1 %\n      fan 0: manual, 60 %\n      fan 1: manual, n/a\n  \
         applied: fan control fixed 60 %\n    \
         before GPUTuner's first change: fan control automatic\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    \
         requested: by hand (manual)\n  last incident: none\n"
    );
    assert_eq!(shown, expected);
}

/// What `tune` shows of a curve the service runs, with its guard's state.
fn shown_with_loop(holds: bool, times: u32, not_given_back: Value) -> String {
    let mut fake = Fake::one_gpu();
    let curve = json!({ "mode": "curve", "points": [
        { "temp_mc": 40_000, "percent": 30 }, { "temp_mc": 80_000, "percent": 100 } ] });
    let speed = if holds { 100 } else { 55 };
    let controls = json!({ "gpu": NVIDIA, "controls": [
        { "id": "fans", "state": "available", "unit": "percent", "min": 30, "max": 100,
          "step": 1, "current": null, "applied": null, "reduce_only": false, "note": null,
          "ceiling": null, "fans": {
              "setting": { "mode": "fixed", "percent": speed },
              "applied": curve,
              "fans": [ { "index": 0, "policy": "manual", "target_percent": speed } ],
              "commanded_percent": speed, "guard_holds": holds, "guard_times": times,
              "guard_last_at_unix_s": if times > 0 { json!(1_762_790_401_u64) } else { Value::Null },
              "not_given_back": not_given_back } },
    ] });
    fake.answer(Method::GetControls, Answer::Result(controls));
    let state = json!({ "state": {
        "gpu": NVIDIA, "status": "applied",
        "applied": { "fans": curve },
        "before": { "fans": { "mode": "automatic" } },
        "applied_at_unix_s": 1_762_790_401_u64, "source": "manual", "last_incident": null,
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap()
}

#[test]
fn tune_shows_the_speed_the_service_commands_and_the_guard_only_while_it_holds() {
    let quiet = shown_with_loop(false, 2, Value::Null);
    assert!(
        quiet.contains("      applied by GPUTuner: curve 40 C 30 %, 80 C 100 %\n      speed now: 55 %\n      range:"),
        "{quiet}"
    );
    assert!(!quiet.contains("guard"), "a guard that is not holding says nothing: {quiet}");
    let holding = shown_with_loop(true, 3, Value::Null);
    assert!(holding.contains("      speed now: 100 %\n"), "{holding}");
    assert!(
        holding.contains(
            "      guard: every fan is at maximum, because the GPU came within 5 C of its \
             temperature limit\n"
        ),
        "{holding}"
    );
    let owed = shown_with_loop(false, 0, json!("the driver refused it"));
    assert!(
        owed.contains(
            "      the fans could not be given back to the driver's own control yet (the driver \
             refused it); the service tries again every few seconds\n"
        ),
        "{owed}"
    );
}

#[test]
fn fans_at_no_one_setting_and_under_the_driver_are_said_so() {
    let mut fake = Fake::one_gpu();
    let controls = json!({ "gpu": NVIDIA, "controls": [
        { "id": "fans", "state": "unverified", "unit": "percent", "min": 30, "max": 100,
          "step": 1, "current": null, "applied": null, "reduce_only": false, "note": null,
          "ceiling": null, "fans": {
              "setting": null, "applied": null,
              "fans": [
                  { "index": 0, "policy": "driver", "target_percent": 40 },
                  { "index": 1, "policy": { "unknown": 7 }, "target_percent": 40 },
              ] } },
    ] });
    fake.answer(Method::GetControls, Answer::Result(controls));
    let state = json!({ "state": {
        "gpu": NVIDIA, "status": "none", "applied": null, "before": null,
        "applied_at_unix_s": null, "source": null, "last_incident": null,
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    assert!(shown.contains("      now: not at one setting\n      applied by GPUTuner: nothing\n"), "{shown}");
    assert!(shown.contains("      fan 0: the driver's control, 40 %\n"), "{shown}");
    assert!(shown.contains("      fan 1: a policy this build does not know (7), 40 %\n"), "{shown}");
}

#[test]
fn every_fan_mode_is_printed_in_the_words_of_the_contract() {
    let printed = |setting: FanSetting| text::values(&json!({ "fans": setting }));
    assert_eq!(printed(FanSetting::Automatic), "fan control automatic");
    assert_eq!(printed(FanSetting::Fixed { percent: 60 }), "fan control fixed 60 %");
    assert_eq!(printed(FanSetting::Max), "fan control maximum");
    assert_eq!(
        printed(curve(&[(40, 30), (60, 55), (80, 100)])),
        "fan control curve 40 C 30 %, 60 C 55 %, 80 C 100 %"
    );
    let target = FanSetting::Target { temp_mc: 70_000, floor_percent: Some(30) };
    assert_eq!(printed(target), "fan control target 70 C, floor 30 %");
    // After the numbers, in the order the controls are written in.
    let both = json!({ "fans": { "mode": "max" }, "power_limit_mw": 150_000 });
    assert_eq!(text::values(&both), "power limit 150.0 W, fan control maximum");
}

#[test]
fn set_sends_the_setting_and_names_it_in_words() {
    let mut fake = Fake::one_gpu();
    let mut answer = example("apply.response.json")["result"].clone();
    answer["state"]["applied"] = json!({ "fans": { "mode": "fixed", "percent": 60 } });
    answer["state"]["before"] = json!({ "fans": { "mode": "automatic" } });
    answer["first_confirmed"] = json!(["fans"]);
    fake.answer(Method::Apply, Answer::Result(answer));
    let values = fans(FanSetting::Fixed { percent: 60 });
    let shown = run_at(&mut fake, &tune(Action::Set(values), None), false, NOW).unwrap();
    assert!(shown.contains("applied now: fan control fixed 60 %\n"), "{shown}");
    assert!(shown.contains("before GPUTuner's first change: fan control automatic\n"), "{shown}");
    assert!(shown.contains("first confirmed write of fan control"), "{shown}");
    let sent = json!({ "gpu": NVIDIA, "values": { "fans": { "mode": "fixed", "percent": 60 } } });
    assert_eq!(fake.calls[1], (Method::Apply, sent));
}

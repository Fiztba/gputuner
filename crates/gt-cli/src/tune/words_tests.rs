//! Tests of the power limit and the platform power budget in `tune`: how
//! `tune set` reads one or more controls, what is sent for them, and how
//! several controls and several values are shown. Nothing here reaches a
//! service or any hardware: the source is the fake of `tests.rs`.

use super::parse_tests::{parsed, tuned, usage_error};
use super::tests::{error, tune, Answer, Fake, NOW, NVIDIA, NVIDIA_LABEL};
use super::words::{parse_set, parse_watts};
use super::*;

/// The values `tune set` sends for these words.
fn set(words: &[&str]) -> TuningValues {
    let line: Vec<&str> = ["tune", "set"].iter().chain(words).copied().collect();
    match tuned(&line).action {
        Action::Set(values) => values,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn values(temp_mc: Option<i32>, power_mw: Option<u32>, budget_mw: Option<u32>) -> TuningValues {
    TuningValues {
        gpu_temp_limit_mc: temp_mc,
        power_limit_mw: power_mw,
        platform_envelope_mw: budget_mw,
        ..TuningValues::default()
    }
}

#[test]
fn each_control_can_be_set_alone_and_watts_become_milliwatts() {
    assert_eq!(set(&["temp-limit", "85"]), values(Some(85_000), None, None));
    assert_eq!(set(&["power-limit", "150"]), values(None, Some(150_000), None));
    assert_eq!(set(&["platform-budget", "250"]), values(None, None, Some(250_000)));
    // The existing form is unchanged.
    assert_eq!(tuned(&["tune", "set", "temp-limit", "85"]), tune(super::tests::limit(85), None));
}

#[test]
fn two_or_three_controls_go_together_in_any_order() {
    let both = values(None, Some(150_000), Some(250_000));
    assert_eq!(set(&["power-limit", "150", "platform-budget", "250"]), both);
    assert_eq!(set(&["platform-budget", "250", "power-limit", "150"]), both);
    let all = values(Some(80_000), Some(150_000), Some(250_000));
    for words in [
        ["temp-limit", "80", "power-limit", "150", "platform-budget", "250"],
        ["platform-budget", "250", "temp-limit", "80", "power-limit", "150"],
        ["power-limit", "150", "platform-budget", "250", "temp-limit", "80"],
    ] {
        assert_eq!(set(&words), all, "{words:?}");
    }
    // `--gpu` may stand between them.
    let line = ["tune", "set", "power-limit", "150", "--gpu", NVIDIA, "temp-limit", "80"];
    let named = tuned(&line);
    assert_eq!(named.gpu.as_deref(), Some(NVIDIA));
    assert_eq!(named.action, Action::Set(values(Some(80_000), Some(150_000), None)));
}

#[test]
fn watts_may_have_up_to_three_decimals_and_must_be_above_zero() {
    assert_eq!(parse_watts("150"), Some(150_000));
    assert_eq!(parse_watts("150.5"), Some(150_500));
    assert_eq!(parse_watts("150.25"), Some(150_250));
    assert_eq!(parse_watts("150.125"), Some(150_125));
    assert_eq!(parse_watts("0.001"), Some(1));
    assert_eq!(parse_watts("0150"), Some(150_000));
    // No range is built in: the service judges the value by the machine's.
    assert_eq!(parse_watts("5000"), Some(5_000_000));
    assert_eq!(parse_watts("4294967.295"), Some(u32::MAX));
    let bad = [
        "", "0", "0.0", "0.000", "150.1250", "150.", ".5", "-150", "+150", "150W", "150 W",
        "1e2", "0x96", "watts", " 150", "4294967.296", "99999999999", "１５０",
    ];
    for text in bad {
        assert_eq!(parse_watts(text), None, "{text:?}");
    }
    assert_eq!(set(&["power-limit", "150.5"]), values(None, Some(150_500), None));
    assert_eq!(set(&["platform-budget", "87.125"]), values(None, None, Some(87_125)));
}

#[test]
fn a_value_that_is_not_watts_is_a_usage_error_that_says_what_to_type() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
    };
    for watts in ["150.1250", "0", "0.000", "watts", "150W", "+150"] {
        let part = format!("'{watts}' is not a power limit in watts");
        said(&["tune", "set", "power-limit", watts], &part);
        said(&["tune", "set", "power-limit", watts], "a number above 0 with at most three");
        let part = format!("'{watts}' is not a platform power budget in watts");
        said(&["tune", "set", "platform-budget", watts], &part);
    }
    said(&["tune", "set", "power-limit", "x"], "gputuner tune set power-limit 150 platform-budget");
    // A sign makes it an option on the command line, and no such option
    // exists; read as a value, it is not a power at all.
    said(&["tune", "set", "power-limit", "-150"], "unknown option '-150'");
    let refused = parse_set(&["power-limit", "-150"]).unwrap_err().to_string();
    assert!(refused.contains("'-150' is not a power limit in watts"), "{refused}");
    // A temperature is still whole degrees.
    let half = ["tune", "set", "power-limit", "150", "temp-limit", "80.5"];
    said(&half, "'80.5' is not a temperature");
}

#[test]
fn a_control_named_twice_unknown_or_without_its_value_is_a_usage_error() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
    };
    let twice = ["tune", "set", "power-limit", "150", "power-limit", "140"];
    said(&twice, "power-limit was named more");
    let twice = ["tune", "set", "temp-limit", "80", "power-limit", "150", "temp-limit", "81"];
    said(&twice, "temp-limit was named more than once");
    said(&["tune", "set", "platform-budget", "1", "platform-budget", "1"], "named more than once");
    said(&["tune", "set", "fan-speed", "40"], "unknown control 'fan-speed'");
    said(&["tune", "set", "power-limit", "150", "clock", "5"], "unknown control 'clock'");
    said(&["tune", "set", "power_limit", "150"], "unknown control 'power_limit'");
    said(&["tune", "set", "fan-speed", "40"], "(use: temp-limit <degrees C>, power-limit <watts>");
    said(&["tune", "set", "power-limit"], "tune set power-limit needs the power limit in watts");
    let budget = "tune set platform-budget needs the platform power budget in watts";
    said(&["tune", "set", "power-limit", "150", "platform-budget"], budget);
    said(&["tune", "set", "power-limit", "150", "160"], "too many arguments for 'tune set power");
    // Nothing named at all.
    said(&["tune", "set"], "tune set needs a control and its value");
    assert!(matches!(parsed(&["tune", "set"]), Err(CliError::Usage(_))));
}

/// A machine with one GPU whose controls are these.
fn showing(controls: Value, state: Value) -> String {
    let mut fake = Fake::one_gpu();
    let listed = json!({ "gpu": NVIDIA, "controls": controls });
    fake.answer(Method::GetControls, Answer::Result(listed));
    fake.answer(Method::GetTuningState, Answer::Result(json!({ "state": state })));
    run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap()
}

#[test]
fn several_controls_in_different_states_are_each_shown_in_their_unit() {
    let controls = json!([
        { "id": "gpu_temp_limit", "state": "available", "unit": "millidegrees_c", "min": 75_000,
          "max": 87_000, "step": 1_000, "current": 80_000, "applied": 80_000,
          "reduce_only": true, "note": null },
        { "id": "power_limit", "state": "read_only", "unit": "milliwatts", "min": 35_000,
          "max": 140_000, "step": 1_000, "current": 120_500, "applied": null,
          "reduce_only": false, "note": "the driver reports the range, but this build does \
          not set it here" },
        { "id": "platform_envelope", "state": "available", "unit": "milliwatts",
          "min": 100_000, "max": 330_000, "step": 1_000, "current": 250_000,
          "applied": 250_000, "reduce_only": false, "note": null },
        { "id": "fan_curve", "state": "unverified", "unit": "milliwatts", "min": 0,
          "max": 9, "step": 1, "current": 3, "applied": null, "reduce_only": false,
          "note": "a newer control" },
    ]);
    let state = json!({
        "gpu": NVIDIA, "status": "applied",
        "applied": { "gpu_temp_limit_mc": 80_000, "power_limit_mw": 150_500,
                     "platform_envelope_mw": 250_000 },
        "before": { "gpu_temp_limit_mc": 87_000, "power_limit_mw": 115_000,
                    "platform_envelope_mw": 230_000 },
        "applied_at_unix_s": 1_762_790_401_u64, "source": "profile", "last_incident": null,
    });
    let shown = showing(controls, state);
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         GPU temperature limit:\n      state: available\n      now: 80.0 C\n      \
         applied by GPUTuner: 80.0 C\n      range: 75.0 C to 87.0 C\n      step: 1.0 C\n      \
         reduce-only: it can be lowered from the machine's own value, never raised above it\n    \
         power limit:\n      state: read_only (the driver reports the range, but this build \
         does not set it here)\n      now: 120.5 W\n      applied by GPUTuner: nothing\n      \
         range: 35.0 W to 140.0 W\n      step: 1.0 W\n    \
         platform power budget:\n      state: available\n      now: 250.0 W\n      \
         applied by GPUTuner: 250.0 W\n      range: 100.0 W to 330.0 W\n      step: 1.0 W\n    \
         fan curve:\n      state: unverified (a newer control)\n      now: 3 milliwatts\n      \
         applied by GPUTuner: nothing\n      range: 0 milliwatts to 9 milliwatts\n      \
         step: 1 milliwatts\n  \
         applied: GPU temperature limit 80.0 C, power limit 150.5 W, platform power budget \
         250.0 W\n    \
         before GPUTuner's first change: GPU temperature limit 87.0 C, power limit 115.0 W, \
         platform power budget 230.0 W\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    \
         requested: by applying a profile (profile)\n  last incident: none\n"
    );
    assert_eq!(shown, expected);
}

#[test]
fn an_unavailable_control_says_why_and_shows_no_values() {
    let controls = json!([
        { "id": "power_limit", "state": "unavailable",
          "reason": "the driver does not let the power limit be set on this machine",
          "unit": "milliwatts", "min": null, "max": null, "step": null, "current": 90_000,
          "applied": null, "reduce_only": false, "note": null },
    ]);
    let state = json!({ "gpu": NVIDIA, "status": "none", "applied": null, "before": null,
                        "applied_at_unix_s": null, "source": null, "last_incident": null });
    let shown = showing(controls, state);
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         power limit:\n      \
         state: unavailable (the driver does not let the power limit be set on this machine)\n  \
         applied: nothing\n  last incident: none\n"
    );
    assert_eq!(shown, expected);
}

/// The `apply` answer of a service that applied all three, the power limit
/// to a decimal number of watts.
fn applied_three() -> Value {
    let mut answer = example_apply();
    answer["state"]["applied"] = json!({
        "gpu_temp_limit_mc": 80_000, "power_limit_mw": 150_500, "platform_envelope_mw": 250_000,
    });
    answer["state"]["before"] = json!({
        "gpu_temp_limit_mc": 87_000, "power_limit_mw": 115_000, "platform_envelope_mw": 230_000,
    });
    answer["first_confirmed"] = json!(["power_limit", "platform_envelope"]);
    answer
}

fn example_apply() -> Value {
    super::tests::example("apply.response.json")["result"].clone()
}

#[test]
fn set_sends_every_value_in_one_apply_and_names_every_value_applied() {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::Apply, Answer::Result(applied_three()));
    let action = Action::Set(values(Some(80_000), Some(150_500), Some(250_000)));
    let shown = run_at(&mut fake, &tune(action, None), false, NOW).unwrap();
    let expected = format!(
        "applied to GPU {NVIDIA_LABEL}, source: service\n  \
         applied now: GPU temperature limit 80.0 C, power limit 150.5 W, platform power budget \
         250.0 W\n  \
         before GPUTuner's first change: GPU temperature limit 87.0 C, power limit 115.0 W, \
         platform power budget 230.0 W\n\
         This was the first confirmed write of the power limit on this GPU model and driver: it \
         read back as written, and the control is no longer unverified.\n\
         This was the first confirmed write of the platform power budget on this GPU model and \
         driver: it read back as written, and the control is no longer unverified.\n\
         To put back what was there before: gputuner tune revert\n"
    );
    assert_eq!(shown, expected);
    // One `apply`, carrying all three in the milliwatts and milli-degrees of
    // the wire, so that the service checks and applies them together.
    let sent = json!({ "gpu": NVIDIA, "values": {
        "gpu_temp_limit_mc": 80_000, "power_limit_mw": 150_500, "platform_envelope_mw": 250_000,
    } });
    assert_eq!(fake.calls, [(Method::GetSystem, json!({})), (Method::Apply, sent)]);
    // Only what was named is sent.
    let mut fake = Fake::one_gpu();
    fake.answer(Method::Apply, Answer::Result(applied_three()));
    let action = Action::Set(values(None, Some(150_000), Some(250_000)));
    run_at(&mut fake, &tune(action, None), false, NOW).unwrap();
    let sent = json!({ "gpu": NVIDIA, "values": {
        "power_limit_mw": 150_000, "platform_envelope_mw": 250_000,
    } });
    assert_eq!(fake.calls[1], (Method::Apply, sent));
}

#[test]
fn a_refused_power_value_prints_the_services_sentence() {
    let sentence = "200.0 W is outside the 35.0 W to 140.0 W this GPU allows for the power limit";
    for code in ["out_of_range", "not_available", "readback_mismatch"] {
        let mut fake = Fake::one_gpu();
        fake.refuse(Method::Apply, code, sentence);
        let refused = error(&mut fake, Action::Set(values(None, Some(200_000), None)), None);
        assert!(matches!(refused, CliError::Refused(_)), "{code}: {refused:?}");
        assert_eq!(refused.to_string(), sentence, "{code}");
    }
}

#[test]
fn revert_names_every_value_it_put_back() {
    let mut fake = Fake::one_gpu();
    let mut answer = super::tests::example("revert.response.json")["result"].clone();
    answer["restored"] = json!({
        "gpu_temp_limit_mc": 87_000, "power_limit_mw": 115_000, "platform_envelope_mw": 230_000,
    });
    fake.answer(Method::Revert, Answer::Result(answer));
    let shown = run_at(&mut fake, &tune(Action::Revert, None), false, NOW).unwrap();
    let expected = format!(
        "put back on GPU {NVIDIA_LABEL}, source: service\n  \
         put back: GPU temperature limit 87.0 C, power limit 115.0 W, platform power budget \
         230.0 W\n  applied now: nothing\n"
    );
    assert_eq!(shown, expected);
}

//! Tests of the current limits in `tune`: how `tune set` reads
//! `core-current`, `input-current` and `memory-current` in amperes, what is
//! sent for them, and how each is shown in amperes. Nothing here reaches a
//! service or any hardware: the source is the fake of `tests.rs`.

use super::parse_tests::{tuned, usage_error};
use super::tests::{example, tune, Answer, Fake, NOW, NVIDIA, NVIDIA_LABEL};
use super::words::{parse_amperes, parse_set};
use super::*;

/// The values `tune set` sends for these words.
fn set(words: &[&str]) -> TuningValues {
    let line: Vec<&str> = ["tune", "set"].iter().chain(words).copied().collect();
    match tuned(&line).action {
        Action::Set(values) => values,
        other => panic!("{words:?}: {other:?}"),
    }
}

/// The three current limits, in milliamperes.
fn currents(core_ma: Option<u32>, input_ma: Option<u32>, memory_ma: Option<u32>) -> TuningValues {
    TuningValues {
        core_rail_current_limit_ma: core_ma,
        input_current_limit_ma: input_ma,
        memory_rail_current_limit_ma: memory_ma,
        ..TuningValues::default()
    }
}

fn said(words: &[&str], part: &str) {
    let message = usage_error(words);
    assert!(message.contains(part), "{words:?}: {message}");
}

#[test]
fn each_current_can_be_set_alone_and_amperes_become_milliamperes() {
    assert_eq!(set(&["core-current", "180"]), currents(Some(180_000), None, None));
    assert_eq!(set(&["input-current", "12"]), currents(None, Some(12_000), None));
    assert_eq!(set(&["memory-current", "40"]), currents(None, None, Some(40_000)));
}

#[test]
fn all_eight_controls_go_together_in_any_order() {
    let all = TuningValues {
        gpu_temp_limit_mc: Some(80_000),
        power_limit_mw: Some(150_000),
        core_rail_current_limit_ma: Some(180_000),
        input_current_limit_ma: Some(12_400),
        memory_rail_current_limit_ma: Some(40_000),
        platform_envelope_mw: Some(250_000),
        memory_clock_offset_khz: Some(-200_000),
        fans: Some(gt_core::FanSetting::Fixed { percent: 60 }),
        // A form of the V/F curve becomes offsets only against the GPU's
        // curve: `tune set` keeps it apart (see `vf_curve_tests`).
        vf_curve: None,
    };
    for words in [
        [
            "temp-limit", "80", "power-limit", "150", "core-current", "180", "input-current",
            "12.4", "memory-current", "40", "platform-budget", "250", "mem-clock-offset", "-200",
            "fans", "60",
        ],
        [
            "memory-current", "40", "mem-clock-offset", "-200", "platform-budget", "250",
            "fans", "60%", "input-current", "12.4", "temp-limit", "80", "core-current", "180",
            "power-limit", "150",
        ],
        [
            "fans", "60", "mem-clock-offset", "-200", "input-current", "12.4", "core-current",
            "180", "platform-budget", "250", "power-limit", "150", "memory-current", "40",
            "temp-limit", "80",
        ],
    ] {
        assert_eq!(set(&words), all, "{words:?}");
    }
    // The brief's example: watts and amperes together.
    let example = set(&["power-limit", "150", "core-current", "180", "input-current", "12"]);
    let expected = TuningValues {
        power_limit_mw: Some(150_000),
        ..currents(Some(180_000), Some(12_000), None)
    };
    assert_eq!(example, expected);
    // `--gpu` may stand between them.
    let line = ["tune", "set", "core-current", "180", "--gpu", NVIDIA, "input-current", "12"];
    let named = tuned(&line);
    assert_eq!(named.gpu.as_deref(), Some(NVIDIA));
    assert_eq!(named.action, Action::Set(currents(Some(180_000), Some(12_000), None)));
}

#[test]
fn amperes_may_have_up_to_three_decimals_and_must_be_above_zero() {
    assert_eq!(parse_amperes("12"), Some(12_000));
    assert_eq!(parse_amperes("12.4"), Some(12_400));
    assert_eq!(parse_amperes("12.43"), Some(12_430));
    assert_eq!(parse_amperes("12.434"), Some(12_434));
    assert_eq!(parse_amperes("187.223"), Some(187_223));
    assert_eq!(parse_amperes("0.001"), Some(1));
    // No range is built in: the service judges the value by the machine's.
    assert_eq!(parse_amperes("5000"), Some(5_000_000));
    let bad = [
        "", "0", "0.0", "0.000", "12.4340", "12.", ".5", "-12", "+12", "12A", "12 A", "1e2",
        "amps", " 12", "4294967.296",
    ];
    for text in bad {
        assert_eq!(parse_amperes(text), None, "{text:?}");
    }
    assert_eq!(set(&["core-current", "187.223"]), currents(Some(187_223), None, None));
    assert_eq!(set(&["input-current", "12.434"]), currents(None, Some(12_434), None));
    assert_eq!(set(&["memory-current", "9.8"]), currents(None, None, Some(9_800)));
}

#[test]
fn a_value_that_is_not_amperes_is_a_usage_error_that_says_what_to_type() {
    let kinds = [
        ("core-current", "a core rail current limit"),
        ("input-current", "an input current limit"),
        ("memory-current", "a memory rail current limit"),
    ];
    for (word, kind) in kinds {
        // More than three decimals, zero, and something that is not a number.
        for text in ["12.4345", "0", "0.000", "amps", "12A", "+12"] {
            let part = format!("'{text}' is not {kind} in amperes");
            said(&["tune", "set", word, text], &part);
            said(&["tune", "set", word, text], "a number above 0 with at most three decimals");
            said(&["tune", "set", word, text], "gputuner tune set core-current 180 input-current");
        }
        // A sign makes it an option on the command line, and no such option
        // exists; read as a value, it is not a current at all.
        said(&["tune", "set", word, "-12"], "unknown option '-12'");
        let refused = parse_set(&[word, "-12"]).unwrap_err().to_string();
        assert!(refused.contains(&format!("'-12' is not {kind} in amperes")), "{refused}");
    }
}

#[test]
fn a_current_named_twice_or_without_its_value_is_a_usage_error() {
    said(&["tune", "set", "core-current", "180", "core-current", "170"], "core-current was named");
    let twice = ["tune", "set", "input-current", "12", "power-limit", "150", "input-current", "11"];
    said(&twice, "input-current was named more than once");
    let twice = ["tune", "set", "memory-current", "1", "memory-current", "1"];
    said(&twice, "memory-current was named more than once");
    let needs = [
        ("core-current", "the core rail current limit in amperes"),
        ("input-current", "the input current limit in amperes"),
        ("memory-current", "the memory rail current limit in amperes"),
    ];
    for (word, what) in needs {
        said(&["tune", "set", word], &format!("tune set {word} needs {what}"));
    }
    said(&["tune", "set", "core-current", "180", "170"], "too many arguments for 'tune set core");
    said(&["tune", "set", "core_current", "180"], "unknown control 'core_current'");
    said(&["tune", "set", "fan-speed", "40"], "core-current <amperes>, input-current <amperes>");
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
fn a_control_in_amperes_is_shown_in_amperes_in_each_state() {
    let controls = json!([
        { "id": "core_rail_current_limit", "state": "available", "unit": "milliamperes",
          "min": 1, "max": 189_000, "step": 100, "current": 180_000, "applied": 180_000,
          "reduce_only": false, "note": null },
        { "id": "input_current_limit", "state": "unverified", "unit": "milliamperes",
          "min": 1, "max": 12_434, "step": 100, "current": 12_434, "applied": null,
          "reduce_only": false, "note": "not yet confirmed on this GPU model and driver" },
        { "id": "memory_rail_current_limit", "state": "unavailable",
          "reason": "no power policy of this GPU has the role memory_rail",
          "unit": "milliamperes", "min": null, "max": null, "step": null, "current": null,
          "applied": null, "reduce_only": false, "note": null },
    ]);
    let state = json!({
        "gpu": NVIDIA, "status": "applied",
        "applied": { "core_rail_current_limit_ma": 180_000 },
        "before": { "core_rail_current_limit_ma": 189_000 },
        "applied_at_unix_s": 1_762_790_401_u64, "source": "manual", "last_incident": null,
    });
    let shown = showing(controls, state);
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         core rail current limit:\n      state: available\n      now: 180.0 A\n      \
         applied by GPUTuner: 180.0 A\n      range: 0.001 A to 189.0 A\n      step: 0.1 A\n    \
         input current limit:\n      \
         state: unverified (not yet confirmed on this GPU model and driver)\n      \
         now: 12.434 A\n      applied by GPUTuner: nothing\n      \
         range: 0.001 A to 12.434 A\n      step: 0.1 A\n    \
         memory rail current limit:\n      \
         state: unavailable (no power policy of this GPU has the role memory_rail)\n  \
         applied: core rail current limit 180.0 A\n    \
         before GPUTuner's first change: core rail current limit 189.0 A\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    requested: by hand (manual)\n  \
         last incident: none\n"
    );
    assert_eq!(shown, expected);

    // A read-only one says why, and still shows its values.
    let controls = json!([
        { "id": "input_current_limit", "state": "read_only", "unit": "milliamperes",
          "min": 1, "max": 12_434, "step": 100, "current": 12_434, "applied": null,
          "reduce_only": false, "note": "its power policy holds no limit of its own" },
    ]);
    let state = json!({ "gpu": NVIDIA, "status": "none", "applied": null, "before": null,
                        "applied_at_unix_s": null, "source": null, "last_incident": null });
    let shown = showing(controls, state);
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         input current limit:\n      \
         state: read_only (its power policy holds no limit of its own)\n      \
         now: 12.434 A\n      applied by GPUTuner: nothing\n      \
         range: 0.001 A to 12.434 A\n      step: 0.1 A\n  \
         applied: nothing\n  last incident: none\n"
    );
    assert_eq!(shown, expected);
}

/// The `apply` answer of a service that applied the power limit and the
/// three current limits.
fn applied_four() -> Value {
    let mut answer = example("apply.response.json")["result"].clone();
    answer["state"]["applied"] = json!({
        "power_limit_mw": 150_000, "core_rail_current_limit_ma": 180_000,
        "input_current_limit_ma": 12_400, "memory_rail_current_limit_ma": 40_000,
    });
    answer["state"]["before"] = json!({
        "power_limit_mw": 175_000, "core_rail_current_limit_ma": 189_000,
        "input_current_limit_ma": 12_434, "memory_rail_current_limit_ma": 45_000,
    });
    answer["first_confirmed"] = json!(["core_rail_current_limit", "input_current_limit"]);
    answer
}

#[test]
fn set_sends_the_currents_in_milliamperes_in_one_apply_and_names_each_in_amperes() {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::Apply, Answer::Result(applied_four()));
    let values = TuningValues {
        power_limit_mw: Some(150_000),
        ..currents(Some(180_000), Some(12_400), Some(40_000))
    };
    let shown = run_at(&mut fake, &tune(Action::Set(values), None), false, NOW).unwrap();
    let expected = format!(
        "applied to GPU {NVIDIA_LABEL}, source: service\n  \
         applied now: power limit 150.0 W, core rail current limit 180.0 A, input current limit \
         12.4 A, memory rail current limit 40.0 A\n  \
         before GPUTuner's first change: power limit 175.0 W, core rail current limit 189.0 A, \
         input current limit 12.434 A, memory rail current limit 45.0 A\n\
         This was the first confirmed write of the core rail current limit on this GPU model and \
         driver: it read back as written, and the control is no longer unverified.\n\
         This was the first confirmed write of the input current limit on this GPU model and \
         driver: it read back as written, and the control is no longer unverified.\n\
         To put back what was there before: gputuner tune revert\n"
    );
    assert_eq!(shown, expected);
    let sent = json!({ "gpu": NVIDIA, "values": {
        "power_limit_mw": 150_000, "core_rail_current_limit_ma": 180_000,
        "input_current_limit_ma": 12_400, "memory_rail_current_limit_ma": 40_000,
    } });
    assert_eq!(fake.calls, [(Method::GetSystem, json!({})), (Method::Apply, sent)]);
}

#[test]
fn a_refused_current_prints_the_services_sentence() {
    let sentence =
        "190.0 A is outside the 0.001 A to 189.0 A this GPU allows for the core rail current limit";
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::Apply, "out_of_range", sentence);
    let refused =
        super::tests::error(&mut fake, Action::Set(currents(Some(190_000), None, None)), None);
    assert!(matches!(refused, CliError::Refused(_)), "{refused:?}");
    assert_eq!(refused.to_string(), sentence);
}

#[test]
fn revert_names_every_current_it_put_back_in_amperes() {
    let mut fake = Fake::one_gpu();
    let mut answer = example("revert.response.json")["result"].clone();
    answer["restored"] = json!({
        "core_rail_current_limit_ma": 189_000, "input_current_limit_ma": 12_434,
        "memory_rail_current_limit_ma": 45_000,
    });
    fake.answer(Method::Revert, Answer::Result(answer));
    let shown = run_at(&mut fake, &tune(Action::Revert, None), false, NOW).unwrap();
    let expected = format!(
        "put back on GPU {NVIDIA_LABEL}, source: service\n  \
         put back: core rail current limit 189.0 A, input current limit 12.434 A, memory rail \
         current limit 45.0 A\n  applied now: nothing\n"
    );
    assert_eq!(shown, expected);
}

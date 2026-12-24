//! Tests of the memory clock offset on the command line: how `tune set` and
//! `profile save` read it in whole MHz with its sign, what is sent for it,
//! and how `tune` shows it, in MHz with its sign. Nothing here reaches a
//! service or any hardware: the source is the fake of `tests.rs`.

use super::parse_tests::{tuned, usage_error};
use super::tests::{example, tune, Answer, Fake, NOW, NVIDIA, NVIDIA_LABEL};
use super::words::parse_mhz;
use super::*;
use crate::profile::{Action as ProfileAction, ProfileCommand};
use crate::{parse as parse_line, Command, Invocation};

/// An offset alone, in kHz.
fn offset(khz: i32) -> TuningValues {
    TuningValues { memory_clock_offset_khz: Some(khz), ..TuningValues::default() }
}

/// The values `tune set` sends for these words.
fn set(words: &[&str]) -> TuningValues {
    let line: Vec<&str> = ["tune", "set"].iter().chain(words).copied().collect();
    match tuned(&line).action {
        Action::Set(values) => values,
        other => panic!("{words:?}: {other:?}"),
    }
}

/// What `profile save Fast` with these options parses to.
fn saving(options: &[&str]) -> TuningValues {
    let args: Vec<String> =
        ["profile", "save", "Fast"].iter().chain(options).map(|word| (*word).to_owned()).collect();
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
fn an_offset_is_typed_in_whole_mhz_with_or_without_its_sign() {
    assert_eq!(set(&["mem-clock-offset", "+150"]), offset(150_000));
    assert_eq!(set(&["mem-clock-offset", "150"]), offset(150_000));
    assert_eq!(set(&["mem-clock-offset", "-200"]), offset(-200_000));
    assert_eq!(set(&["mem-clock-offset", "0"]), offset(0));
    assert_eq!(set(&["mem-clock-offset", "-0"]), offset(0));
    // With the others, in any order.
    let both = TuningValues { power_limit_mw: Some(150_000), ..offset(-200_000) };
    assert_eq!(set(&["mem-clock-offset", "-200", "power-limit", "150"]), both);
    assert_eq!(set(&["power-limit", "150", "mem-clock-offset", "-200"]), both);
    // The parser alone.
    assert_eq!(parse_mhz("+3000"), Some(3_000_000));
    assert_eq!(parse_mhz("-2147483"), Some(-2_147_483_000));
    for bad in ["", "+", "-", "150.5", "1e3", "+-1", "150MHz", " 150", "2147484", "-2147484"] {
        assert_eq!(parse_mhz(bad), None, "{bad:?}");
    }
}

#[test]
fn an_offset_not_in_whole_mhz_is_a_usage_error_that_says_what_to_type() {
    let message = usage_error(&["tune", "set", "mem-clock-offset", "150.5"]);
    assert_eq!(
        message,
        "'150.5' is not a memory clock offset in whole MHz: give a whole number, with + or - \
         before it if you like, such as +150, -200 or 0 (for example: gputuner tune set \
         mem-clock-offset +150)"
    );
    let message = usage_error(&["tune", "set", "mem-clock-offset"]);
    assert_eq!(
        message,
        "tune set mem-clock-offset needs the memory clock offset in whole MHz (for example: \
         gputuner tune set mem-clock-offset +150)"
    );
    // A negative number anywhere else is still an option nobody knows.
    let message = usage_error(&["tune", "set", "power-limit", "-150"]);
    assert_eq!(message, "unknown option '-150'");
    let message = usage_error(&["tune", "set", "mem-clock-offset", "-x"]);
    assert_eq!(message, "unknown option '-x'");
}

#[test]
fn a_profile_takes_the_offset_with_its_sign() {
    assert_eq!(saving(&["--mem-clock-offset", "+150"]), offset(150_000));
    assert_eq!(saving(&["--mem-clock-offset", "-200"]), offset(-200_000));
    assert_eq!(saving(&["--mem-clock-offset=-200"]), offset(-200_000));
    assert_eq!(saving(&["--mem-clock-offset", "0"]), offset(0));
    let both = TuningValues { gpu_temp_limit_mc: Some(80_000), ..offset(-200_000) };
    assert_eq!(saving(&["--mem-clock-offset", "-200", "--temp-limit", "80"]), both);
    // Another option is no value; a negative value of another option is
    // refused as before.
    let args = |words: &[&str]| -> Vec<String> {
        ["profile", "save", "Fast"].iter().chain(words).map(|w| (*w).to_owned()).collect()
    };
    for words in [&["--mem-clock-offset", "--json"][..], &["--power-limit", "-150"][..]] {
        assert!(matches!(parse_line(&args(words)), Err(crate::source::CliError::Usage(_))), "{words:?}");
    }
}

#[test]
fn tune_shows_the_offset_in_mhz_with_its_sign_and_the_step_without_one() {
    let mut fake = Fake::one_gpu();
    let controls = json!({ "gpu": NVIDIA, "controls": [
        { "id": "mem_clock_offset", "state": "available", "unit": "kilohertz",
          "min": -1_000_000, "max": 3_000_000, "step": 1_000, "current": -200_000,
          "applied": -200_000, "reduce_only": false, "note": null },
    ] });
    fake.answer(Method::GetControls, Answer::Result(controls));
    let state = json!({ "state": {
        "gpu": NVIDIA, "status": "applied",
        "applied": { "memory_clock_offset_khz": -200_000 }, "before": { "memory_clock_offset_khz": 0 },
        "applied_at_unix_s": 1_762_790_401_u64, "source": "manual", "last_incident": null,
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let shown = run_at(&mut fake, &tune(Action::Show, None), false, NOW).unwrap();
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         memory clock offset:\n      state: available\n      now: -200 MHz\n      \
         applied by GPUTuner: -200 MHz\n      range: -1000 MHz to +3000 MHz\n      \
         step: 1 MHz\n  \
         applied: memory clock offset -200 MHz\n    \
         before GPUTuner's first change: memory clock offset 0 MHz\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    \
         requested: by hand (manual)\n  last incident: none\n"
    );
    assert_eq!(shown, expected);
}

#[test]
fn set_sends_the_offset_in_khz_and_names_it_with_its_sign() {
    let mut fake = Fake::one_gpu();
    let mut answer = example("apply.response.json")["result"].clone();
    answer["state"]["applied"] = json!({ "memory_clock_offset_khz": 150_000 });
    answer["state"]["before"] = json!({ "memory_clock_offset_khz": 0 });
    answer["first_confirmed"] = json!([]);
    fake.answer(Method::Apply, Answer::Result(answer));
    let shown = run_at(&mut fake, &tune(Action::Set(offset(150_000)), None), false, NOW).unwrap();
    assert!(shown.contains("applied now: memory clock offset +150 MHz\n"), "{shown}");
    assert!(shown.contains("before GPUTuner's first change: memory clock offset 0 MHz\n"), "{shown}");
    let sent = json!({ "gpu": NVIDIA, "values": { "memory_clock_offset_khz": 150_000 } });
    assert_eq!(fake.calls[1], (Method::Apply, sent));
}

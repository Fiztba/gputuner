//! Tests of `override keep`: how it is read, each usage error, the
//! elevation check, the routing, what is sent, what it prints (from the wire
//! example `keep_override.response.json`), `--json`, and each refusal. A fake
//! source answers; nothing here reaches a service, the registry or any
//! hardware.

use std::cell::Cell;

use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::{kept, KEEP_COMMAND};
use crate::ceiling::check::TAKE_BACK_IN_FORCE;
use crate::ceiling::text::{JSON_NOTE, OWN_MARK};
use crate::ceiling::{run as run_override, Action, Override};
use crate::source::CliError;
use crate::tune::tests::{example, Answer, Fake, INTEL, NVIDIA_LABEL};
use crate::{failure_code, open_checked, parse as parse_line, pipe, Command, Invocation, USAGE};

/// The result of the `keep_override` example: ceilings, kept.
fn example_result() -> Value {
    example("keep_override.response.json")["result"].clone()
}

/// The state of the `keep_override` example.
fn example_state() -> OverrideState {
    serde_json::from_value(example_result()["state"].clone()).unwrap()
}

/// A source with one GPU that answers `keep_override` with its example.
fn keeping() -> Fake {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::KeepOverride, Answer::Result(example_result()));
    fake
}

fn keep_command(gpu: Option<&str>) -> Override {
    Override { action: Action::Keep, gpu: gpu.map(str::to_owned) }
}

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    parse_line(&args)
}

fn usage_error(words: &[&str]) -> String {
    match parsed(words) {
        Err(error @ CliError::Usage(_)) => {
            assert_eq!(failure_code(&error), 2);
            error.to_string()
        }
        other => panic!("{words:?}: {other:?}"),
    }
}

#[test]
fn it_is_read_with_and_without_gpu() {
    let Ok(Invocation::Client(args)) = parsed(&["override", "keep"]) else { panic!() };
    assert_eq!(args.command, Command::Override(keep_command(None)));
    let Ok(Invocation::Client(args)) = parsed(&["--json", "override", "keep", "--gpu", INTEL])
    else {
        panic!()
    };
    assert_eq!(args.command, Command::Override(keep_command(Some(INTEL))));
    assert!(args.json && !args.direct);
    assert!(args.command.needs_override() && !args.command.direct_answers());
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    assert_eq!(usage_error(&["override", "keep", "now"]), "too many arguments for 'override keep'");
    assert_eq!(
        usage_error(&["override", "keep", "--yes"]),
        "--yes applies only to 'override apply', 'override reload', 'override remove --now', \
         'override remove --offline' and 'override remove-foreign'"
    );
    assert_eq!(
        usage_error(&["override", "keep", "--proof"]),
        "--proof applies only to 'override plan' and 'override apply'"
    );
    assert_eq!(
        usage_error(&["--direct", "override", "keep"]),
        "--direct does not apply to 'override keep': only the installed service keeps a \
         power-ceiling override"
    );
}

#[test]
fn the_usage_text_lists_it_within_100_columns() {
    for part in [
        "\n  override keep      keep raised ceilings that are on trial",
        "the proof cannot be kept (needs the service and an elevated",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

#[test]
fn a_terminal_that_is_not_elevated_stops_with_exit_code_3_before_connecting() {
    let chosen = Command::Override(keep_command(None));
    let opened = open_checked(
        false,
        &chosen,
        || Some(false),
        |_| panic!("nothing may be connected"),
        || panic!("no engine may be started"),
    );
    let Err(error) = opened else { panic!("an unelevated terminal was let through") };
    assert!(
        matches!(error, CliError::OverrideNeedsElevation { command: KEEP_COMMAND, said: None }),
        "{error:?}"
    );
    assert_eq!(failure_code(&error), 3);
    assert_eq!(
        error.to_string(),
        "'gputuner override keep' needs an elevated administrator terminal: the service keeps a \
         power-ceiling override only for an administrator whose terminal runs elevated. Run it \
         from an administrator terminal. Nothing was sent to the service and nothing was changed"
    );
}

#[test]
fn it_goes_at_the_impersonation_level_and_never_falls_back() {
    let chosen = Command::Override(keep_command(None));
    let level = Cell::new(None);
    let opened = open_checked(
        false,
        &chosen,
        || Some(true),
        |asked| {
            level.set(Some(asked));
            Err(CliError::ServiceNotRunning)
        },
        || panic!("the in-process engine must not take over"),
    );
    let Err(error) = opened else { panic!("opened without a service") };
    assert!(matches!(error, CliError::OverrideNeedsService { command: KEEP_COMMAND }));
    assert_eq!(level.get(), Some(pipe::Level::Impersonation));
    let text = error.to_string();
    assert!(text.contains("only the service keeps a power-ceiling override, and it has no --direct"));
    assert!(text.contains("gputuner service install"), "{text}");
}

#[test]
fn keep_override_is_sent_as_the_wire_example_has_it_and_the_state_is_printed() {
    let mut fake = keeping();
    let text = run_override(&mut fake, &keep_command(None), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::KeepOverride]);
    assert_eq!(fake.calls[1].1, example("keep_override.request.json")["params"]);
    assert_eq!(text, kept("service", NVIDIA_LABEL, &example_state()));
    // --json prints the result as it came.
    fake.calls.clear();
    let printed = run_override(&mut fake, &keep_command(None), true).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), example_result());
    assert_eq!(fake.methods(), [Method::GetSystem, Method::KeepOverride]);
    // An answer that carries no state is said to be one.
    fake.answer(Method::KeepOverride, Answer::Result(json!({ "state": 5 })));
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    assert!(matches!(error, CliError::Data(_)), "{error:?}");
}

#[test]
fn the_wire_example_kept_raised_ceilings() {
    let text = kept("service", NVIDIA_LABEL, &example_state());
    let expected = format!(
        "GPUTuner power-ceiling override keep (source: service)
Kept: GPUTuner's override stays in place, and it is no longer on trial.

GPU {NVIDIA_LABEL}
  what this app has done: kept: the driver loaded its override values and reported exactly what \
was planned, and the override was kept after its trial (kept)
  what was written: raised ceilings, at 2025-11-19 12:00:00 UTC
    romOverride00: total board power maximum: factory value 140.0 W, new value 150.0 W
      bytes 950625004af4a3080004f0490200
  load of the driver: done: the driver has loaded again since the values were written
  check after the driver loaded the values: passed, at 2025-11-19 13:02:00 UTC
    The check after the driver loaded passed: the maximum of policy 2 (total board power) reads \
150.0 W, as written (140.0 W in the firmware); every other minimum, default and maximum of the 3 \
policies reads as before, and no policy appeared or went.
    platform controller when the values were written: budget 230.0 W, GPU target 140.0 W, beside \
the target 115.0 W (the lower) and 115.0 W (the higher)
    platform controller at the check: budget 230.0 W, GPU target 150.0 W, beside the target \
115.0 W (the lower) and 115.0 W (the higher)
    limit enforced at the check: 140.0 W
  proof on this GPU model, firmware version and driver: passed, at 2025-11-18 13:02:00 UTC
    The check after the driver loaded passed: the maximum of policy 2 (total board power) reads \
139.0 W, as written (140.0 W in the firmware).
  in force: raised ceilings, kept
    {TAKE_BACK_IN_FORCE}
  firmware image: 262148 bytes, SHA-256 \
5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, taken 2025-11-10 16:00:00 UTC, \
kept in the data folder
  factory values (firmware version 95.06.25.00.4A):
    total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W (not confirmed by the \
driver)
    board input current: minimum 1.0 A, default 9.8 A, maximum 9.8 A
    core rail: minimum 0.001 A, default 150.0 A, maximum 150.0 A
    {unconfirmed}
  values in the GPU's driver key:
    romOverride00{OWN_MARK}: sets the maximum of the total board power policy to 150.0 W; the \
factory value is 140.0 W (only for the firmware version whose bytes are 950625004a)
    they are in effect: the driver reports what the firmware image holds with every value applied

{JSON_NOTE}
",
        unconfirmed = crate::ceiling::text::UNCONFIRMED_NOTE
    );
    assert_eq!(text, expected);
}

#[test]
fn a_keep_that_did_not_keep_says_so() {
    let mut state = example_state();
    state.status = OverrideStatus::OnTrial;
    let text = kept("service", NVIDIA_LABEL, &state);
    assert_eq!(
        text.lines().nth(1).unwrap(),
        "The override is still on trial: the service did not keep it."
    );
    assert!(text.contains("\n  in force: raised ceilings, on trial\n    To keep it, run "));
    state.status = OverrideStatus::RemovalPending;
    let text = kept("service", NVIDIA_LABEL, &state);
    assert_eq!(
        text.lines().nth(1).unwrap(),
        "The override was not kept: what holds now is said below."
    );
    assert!(!text.contains("in force:"), "{text}");
}

/// Brief P41-R, R1: inside the two minutes after a reload the state says in
/// how many seconds Keep becomes possible, in place of how to keep it now,
/// and the service's refusal names the seconds left.
#[test]
fn inside_the_two_minutes_after_a_reload_the_state_and_the_refusal_say_when_keep_is_possible() {
    let mut state = example_state();
    state.status = OverrideStatus::OnTrial;
    state.keep_possible_in_s = Some(95);
    let text = kept("service", NVIDIA_LABEL, &state);
    let later = "\n  in force: raised ceilings, on trial\n    It can be kept in 95 s, once the two \
                 minutes after the reload of the graphics driver are over: then run 'gputuner \
                 override keep' from an elevated administrator terminal. ";
    assert!(text.contains(later), "{text}");
    assert!(!text.contains("To keep it, run "), "{text}");
    // Once nothing is waited for, as before.
    state.keep_possible_in_s = None;
    assert!(kept("service", NVIDIA_LABEL, &state).contains("on trial\n    To keep it, run "));
    // The refusal is the service's sentence, with the seconds left.
    let sentence = "the override is on trial, and 95 s of the two minutes after the reload of the \
                    graphics driver are left; keep it then";
    let mut fake = keeping();
    fake.refuse(Method::KeepOverride, "not_available", sentence);
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    assert_eq!(error.to_string(), sentence);
    assert_eq!(failure_code(&error), 1);
}

#[test]
fn each_refusal_prints_the_services_sentence_and_exits_with_code_1() {
    let sentence = "the proof cannot be kept: remove it, restart Windows, then write a ceiling";
    for code in [
        "no_map",
        "foreign_values",
        "proof_needed",
        "restart_needed",
        "unacknowledged_warning",
        "not_available",
        "invalid_params",
        "out_of_range",
        "not_found",
    ] {
        let mut fake = keeping();
        fake.refuse(Method::KeepOverride, code, sentence);
        let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
        assert!(matches!(&error, CliError::Refused(told) if told == sentence), "{code}");
        assert_eq!(error.to_string(), sentence);
        assert_eq!(failure_code(&error), 1);
    }
}

#[test]
fn rights_an_older_service_and_other_failures_are_each_said() {
    let mut fake = keeping();
    fake.refuse(Method::KeepOverride, "access_denied", "this needs the override level");
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    assert!(
        matches!(&error, CliError::OverrideNeedsElevation { command: KEEP_COMMAND, said: Some(s) }
            if s == "this needs the override level"),
        "{error:?}"
    );
    assert_eq!(failure_code(&error), 3);

    fake.refuse(Method::KeepOverride, "unknown_method", "unknown method");
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    let text = error.to_string();
    assert!(
        text.contains("does not know 'keep_override' and cannot keep a power-ceiling override. \
                       Nothing was changed."),
        "{text}"
    );
    assert_eq!(failure_code(&error), 1);

    fake.refuse(Method::KeepOverride, "internal", "broke");
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the service could not complete 'gputuner override keep': broke (internal). 'gputuner \
         override' shows the override's state now"
    );

    fake.answer(Method::KeepOverride, Answer::Pipe("the pipe was closed"));
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "could not talk to the service: the pipe was closed. Whether 'gputuner override keep' \
         kept the override is not known: 'gputuner override' shows it"
    );
}

#[test]
fn with_several_gpus_it_has_to_be_told_which_one() {
    let mut fake = Fake::two_to_tune();
    let error = run_override(&mut fake, &keep_command(None), false).unwrap_err();
    assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
    assert!(error.to_string().contains("'override keep' has to be told which one"));
    assert_eq!(fake.methods(), [Method::GetSystem], "nothing is sent");
    let error = run_override(&mut fake, &keep_command(Some("nope")), false).unwrap_err();
    assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
    assert!(!fake.methods().contains(&Method::KeepOverride));
}

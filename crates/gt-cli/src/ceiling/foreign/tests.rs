//! Tests of `override remove-foreign`: how it is read, each usage error, the
//! elevation check, the routing, that without `--yes` nothing that changes
//! anything is sent, what it prints (from the wire examples
//! `get_override.response.json` and `remove_foreign_override.response.json`),
//! nothing foreign, `--json`, and each refusal. A fake source answers;
//! nothing here reaches a service, the registry or any hardware.

use std::cell::Cell;

use gt_ipc::methods::RemoveForeignOverrideResult;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::{
    command_line, removed, removed_with, shown, ANOTHER_TOOL, FOREIGN_COMMAND, LOAD_NOW,
    NOTHING_FOREIGN, NOTHING_HELD, OWN_STAY,
    RESTART_AFTER, RESTART_NOW, WHAT_YES_DOES,
};
use crate::ceiling::apply::REFUSALS;
use crate::ceiling::tests::{clean_state, example_state, one_gpu};
use crate::ceiling::text::{BOTH_WAYS, JSON_NOTE};
use crate::ceiling::{run as run_override, Action, Override};
use crate::source::CliError;
use crate::tune::tests::{example, Answer, Fake, INTEL, NVIDIA, NVIDIA_LABEL};
use crate::{failure_code, open_checked, parse as parse_line, pipe, Command, Invocation, USAGE};

/// The result of the `remove_foreign_override` example: two values
/// removed, saved to a file first.
fn example_result() -> Value {
    example("remove_foreign_override.response.json")["result"].clone()
}

/// The same, typed.
fn typed_result() -> RemoveForeignOverrideResult {
    serde_json::from_value(example_result()).unwrap()
}

/// A source with one GPU whose state is the `get_override` example (two
/// values another tool wrote) and that answers `remove_foreign_override`
/// with its example.
fn removing() -> Fake {
    let mut fake = one_gpu(&example_state());
    fake.answer(Method::RemoveForeignOverride, Answer::Result(example_result()));
    fake
}

fn foreign_command(delete: bool, gpu: Option<&str>) -> Override {
    Override { action: Action::RemoveForeign { delete }, gpu: gpu.map(str::to_owned) }
}

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    parse_line(&args)
}

fn command(words: &[&str]) -> Command {
    match parsed(words) {
        Ok(Invocation::Client(args)) => args.command,
        other => panic!("{words:?}: {other:?}"),
    }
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
fn it_is_read_with_and_without_yes_and_gpu() {
    assert_eq!(
        command(&["override", "remove-foreign"]),
        Command::Override(foreign_command(false, None))
    );
    assert_eq!(
        command(&["override", "remove-foreign", "--yes"]),
        Command::Override(foreign_command(true, None))
    );
    assert_eq!(
        command(&["--yes", "--gpu", INTEL, "override", "remove-foreign"]),
        Command::Override(foreign_command(true, Some(INTEL)))
    );
    let Ok(Invocation::Client(args)) = parsed(&["override", "remove-foreign", "--json"]) else {
        panic!()
    };
    assert!(args.json && !args.direct);
    // Both forms need the `override` level and have no --direct form.
    for delete in [false, true] {
        let chosen = Command::Override(foreign_command(delete, None));
        assert!(chosen.needs_override() && !chosen.direct_answers() && !chosen.needs_configure());
        assert_eq!(chosen.override_command(), Some(FOREIGN_COMMAND));
    }
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    assert_eq!(
        usage_error(&["override", "remove-foreign", "now"]),
        "too many arguments for 'override remove-foreign'"
    );
    assert_eq!(
        usage_error(&["override", "remove-foreign", "--yes=1"]),
        "--yes takes no value"
    );
    assert_eq!(
        usage_error(&["override", "remove-foreign", "--offline"]),
        "--offline applies only to 'override remove'"
    );
    assert_eq!(
        usage_error(&["override", "remove-foreign", "--all"]),
        "--all applies only to 'override remove --offline'"
    );
    assert_eq!(
        usage_error(&["override", "remove-foreign", "--power", "200"]),
        "--power applies only to 'override plan' and 'override apply'"
    );
    assert_eq!(
        usage_error(&["override", "remove-foreign", "--proof"]),
        "--proof applies only to 'override plan' and 'override apply'"
    );
    assert_eq!(
        usage_error(&["--direct", "override", "remove-foreign"]),
        "--direct does not apply to 'override remove-foreign': only the installed service saves \
         and removes override values another tool wrote"
    );
    assert_eq!(
        usage_error(&["--direct", "override", "remove-foreign", "--yes"]),
        "--direct does not apply to 'override remove-foreign': only the installed service saves \
         and removes override values another tool wrote"
    );
    // `--yes` still belongs to these three alone.
    assert_eq!(usage_error(&["override", "keep", "--yes"]), crate::ceiling::plan::YES_ONLY);
    assert!(crate::ceiling::plan::YES_ONLY.ends_with("and 'override remove-foreign'"));
    // The list of actions names it.
    assert!(usage_error(&["override", "nope"]).contains("remove, remove-foreign, keep"));
}

#[test]
fn the_usage_text_lists_it_within_100_columns() {
    for part in [
        "\n  override remove-foreign [--yes]\n",
        "that GPUTuner did\n                     not write, another tool's",
        "Without --yes it writes nothing: it shows them.",
        "With\n                     --yes the service saves them to a file in its data folder first, \
         then\n                     deletes them.",
        "Where the other tool has its own way back to the factory\n                     values, \
         that is the better one.",
        "Restart Windows afterwards, before\n                     GPUTuner writes an override.",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

#[test]
fn a_terminal_that_is_not_elevated_stops_with_exit_code_3_before_connecting() {
    for delete in [false, true] {
        let chosen = Command::Override(foreign_command(delete, None));
        let opened = open_checked(
            false,
            &chosen,
            || Some(false),
            |_| panic!("nothing may be connected"),
            || panic!("no engine may be started"),
        );
        let Err(error) = opened else { panic!("an unelevated terminal was let through") };
        assert!(
            matches!(error, CliError::OverrideNeedsElevation { command: FOREIGN_COMMAND, said: None }),
            "{error:?}"
        );
        assert_eq!(failure_code(&error), 3);
        assert_eq!(
            error.to_string(),
            "'gputuner override remove-foreign' needs an elevated administrator terminal: the \
             service shows and removes override values another tool wrote only for an \
             administrator whose terminal runs elevated. Run it from an administrator terminal. \
             Nothing was sent to the service and nothing was changed"
        );
    }
}

#[test]
fn it_goes_at_the_impersonation_level_and_never_falls_back() {
    let chosen = Command::Override(foreign_command(true, None));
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
    assert!(matches!(error, CliError::OverrideNeedsService { command: FOREIGN_COMMAND }));
    assert_eq!(level.get(), Some(pipe::Level::Impersonation));
    let text = error.to_string();
    assert!(
        text.contains("only the service saves and removes override values another tool wrote, \
                       and the command has no --direct form"),
        "{text}"
    );
    assert!(text.contains("gputuner service install"), "{text}");
}

#[test]
fn without_yes_only_the_state_is_read_and_the_values_are_shown() {
    let mut fake = removing();
    let text = run_override(&mut fake, &foreign_command(false, None), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetOverride], "nothing else is sent");
    assert_eq!(fake.calls[1].1, json!({ "gpu": NVIDIA }));
    let expected = format!(
        "GPUTuner power-ceiling override remove-foreign (source: service)

GPU {NVIDIA_LABEL}
  values in the GPU's driver key that GPUTuner did not write (2):
    romOverride00: sets the maximum of the total board power policy to 175.0 W; the factory value \
is 140.0 W (for any firmware version)
      bytes 0000000000f4a308000498ab0200
    romOverride01: puts 175000 at offset 0x8A441, a place the map does not describe (for any \
firmware version)
      bytes 000000000041a408000498ab0200

{WHAT_YES_DOES}
{ANOTHER_TOOL}
{RESTART_AFTER}

Nothing was changed. To remove them, run from this terminal:
  gputuner override remove-foreign --yes
"
    );
    assert_eq!(text, expected);
    // What the parts say, as the brief has them.
    assert!(WHAT_YES_DOES.contains("saves these values to a file in its data folder"));
    assert!(WHAT_YES_DOES.contains("deletes them only once that file is written"));
    assert!(ANOTHER_TOOL.contains("Another tool wrote them"));
    assert!(ANOTHER_TOOL.contains("its own way of going back to the factory values"));
    assert!(RESTART_AFTER.contains("gputuner override reload") && RESTART_AFTER.contains("a restart of Windows"));
    assert!(RESTART_AFTER.contains("GPUTuner writes no override before that"));

    // --json gives the values it would remove, and still sends nothing else.
    fake.calls.clear();
    let printed = run_override(&mut fake, &foreign_command(false, None), true).unwrap();
    let printed: Value = serde_json::from_str(&printed).unwrap();
    let in_key = example("get_override.response.json")["result"]["state"]["key_values"].clone();
    assert_eq!(printed, json!({ "gpu": NVIDIA, "foreign": in_key }));
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetOverride]);
}

#[test]
fn without_yes_a_named_gpu_and_own_values_are_said() {
    let mut state = example_state();
    state.key_values[1].own = true;
    let text = shown("service", NVIDIA_LABEL, Some(NVIDIA), &state);
    assert!(text.contains("did not write (1):\n    romOverride00: "), "{text}");
    assert!(!text.contains("romOverride01"), "an own value is not shown: {text}");
    assert!(text.contains(&format!("{RESTART_AFTER}\n{OWN_STAY}\n")), "{text}");
    assert!(text.ends_with(&format!("  gputuner override remove-foreign --gpu {NVIDIA} --yes\n")));
    assert_eq!(command_line(Some("g1")), "gputuner override remove-foreign --gpu g1 --yes");
    // The command line it prints reads back as the command with --yes.
    let line = command_line(Some(INTEL));
    let args: Vec<String> = line.split(' ').skip(1).map(str::to_owned).collect();
    let Ok(Invocation::Client(parsed)) = crate::parse(&args) else { panic!("{line}") };
    assert_eq!(parsed.command, Command::Override(foreign_command(true, Some(INTEL))));
}

#[test]
fn with_nothing_foreign_it_says_so_and_exits_with_0() {
    // Without --yes: nothing is in the key, or only GPUTuner's own.
    let mut fake = one_gpu(&clean_state());
    let text = run_override(&mut fake, &foreign_command(false, None), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetOverride]);
    assert_eq!(
        text,
        format!(
            "GPUTuner power-ceiling override remove-foreign (source: service)

GPU {NVIDIA_LABEL}
  values in the GPU's driver key that GPUTuner did not write: none

{NOTHING_FOREIGN}
"
        )
    );
    let mut own = example_state();
    for value in &mut own.key_values {
        value.own = true;
    }
    let text = shown("service", NVIDIA_LABEL, None, &own);
    assert!(text.ends_with(&format!("\n{NOTHING_FOREIGN}\n")), "{text}");
    assert!(!text.contains("--yes"), "{text}");

    // With --yes: the service removed nothing and saved nothing.
    let mut result = typed_result();
    result.removed.clear();
    result.saved_as = None;
    let mut fake = Fake::one_gpu();
    fake.answer(Method::RemoveForeignOverride, Answer::Result(json!(result)));
    let text = run_override(&mut fake, &foreign_command(true, None), false).unwrap();
    assert!(
        text.starts_with(&format!(
            "GPUTuner power-ceiling override remove-foreign (source: service)\n{NOTHING_FOREIGN}\n\
             \nGPU {NVIDIA_LABEL}\n"
        )),
        "{text}"
    );
    assert!(!text.contains("Restart Windows now"), "{text}");
}

#[test]
fn a_key_that_cannot_be_read_is_not_taken_for_an_empty_one() {
    let mut state = clean_state();
    state.key_error = Some("access is denied".into());
    let mut fake = one_gpu(&state);
    let error = run_override(&mut fake, &foreign_command(false, None), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the values in the GPU's driver key could not be read (access is denied), so what \
         'gputuner override remove-foreign' would remove is not known. Nothing was changed"
    );
    assert_eq!(failure_code(&error), 1);
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetOverride]);
}

#[test]
fn with_yes_the_method_is_sent_as_the_wire_example_has_it() {
    let mut fake = removing();
    let text = run_override(&mut fake, &foreign_command(true, None), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::RemoveForeignOverride]);
    assert_eq!(fake.calls[1].1, example("remove_foreign_override.request.json")["params"]);
    assert_eq!(text, removed("service", NVIDIA_LABEL, &typed_result()));
    // --json prints the result as it came.
    fake.calls.clear();
    let printed = run_override(&mut fake, &foreign_command(true, None), true).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), example_result());
    // An answer that is not the method's is said to be one.
    fake.answer(Method::RemoveForeignOverride, Answer::Result(json!({ "state": 5 })));
    let error = run_override(&mut fake, &foreign_command(true, None), false).unwrap_err();
    assert!(matches!(error, CliError::Data(_)), "{error:?}");
}

#[test]
fn the_wire_example_removed_two_values_and_saved_them_first() {
    let text = removed("service", NVIDIA_LABEL, &typed_result());
    let expected = format!(
        "GPUTuner power-ceiling override remove-foreign (source: service)
Removed 2 values that GPUTuner did not write from the GPU's driver key:
  romOverride00: sets the maximum of the total board power policy to 175.0 W; the factory value \
is 140.0 W (for any firmware version)
    bytes 0000000000f4a308000498ab0200
  romOverride01: puts 175000 at offset 0x8A441; with no map, what is there is not known (for \
any firmware version)
    bytes 000000000041a408000498ab0200
They were saved first, to saved-overrides-1763640000000.json in the service's data folder.
{LOAD_NOW}

GPU {NVIDIA_LABEL}
  what this app has done: removal pending: it has deleted override values it did not write, but \
the driver holds what it loaded from them until it loads again: gputuner override reload, which \
reloads the graphics driver now (the screen may go black for a moment), or the next restart of \
Windows (removal_pending)
  values GPUTuner did not write, removed at 2025-11-20 12:00:00 UTC: romOverride00, romOverride01
  load of the driver after that removal: still needed: the driver holds what it loaded from them \
until it loads again with {BOTH_WAYS}
  firmware image: 262148 bytes, SHA-256 \
5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, taken 2025-11-10 16:00:00 UTC, \
kept in the data folder
  factory values: no map (the firmware image does not reconcile with what the driver reports \
now: the maximum of policy 2 reads 175.0 W, where the image holds 140.0 W and the key holds no \
value that covers it)
  values in the GPU's driver key: none

{JSON_NOTE}
"
    );
    assert_eq!(text, expected);
    assert!(LOAD_NOW.contains("gputuner override reload") && LOAD_NOW.contains("restart of Windows"));
    assert!(RESTART_NOW.starts_with("Restart Windows now"));
    assert!(RESTART_NOW.contains("GPUTuner writes no override before Windows has been restarted"));

    // One value, and an answer that names no file.
    let mut result = typed_result();
    result.removed.truncate(1);
    result.saved_as = None;
    let text = removed("service", NVIDIA_LABEL, &result);
    assert!(text.contains("\nRemoved 1 value that GPUTuner did not write"), "{text}");
    assert!(
        text.contains(&format!(
            "\nThe service's answer names no file they were saved to.\n{LOAD_NOW}\n"
        )),
        "{text}"
    );
}

#[test]
fn the_load_after_a_removal_is_a_reload_only_where_the_state_offers_one() {
    // An override of GPUTuner's beside them: a restart, as before.
    let mut result = typed_result();
    result.state.status = gt_core::OverrideStatus::OnTrial;
    result.state.foreign_removed = None;
    assert!(removed("service", NVIDIA_LABEL, &result).contains(&format!("\n{RESTART_NOW}\n")));
    // The driver reports the factory values: nothing to load.
    let mut result = typed_result();
    result.load_needed = false;
    result.state.status = gt_core::OverrideStatus::None;
    result.state.foreign_removed = None;
    assert!(removed("service", NVIDIA_LABEL, &result).contains(&format!("\n{NOTHING_HELD}\n")));
    // An older service says nothing of it: a restart, as before.
    let text = removed_with("service", NVIDIA_LABEL, &result, false);
    assert!(text.contains(&format!("\n{RESTART_NOW}\n")), "{text}");
}

#[test]
fn each_refusal_prints_the_services_sentence_and_exits_with_code_1() {
    let sentence = "the values could not be saved to the data folder, so nothing was deleted";
    for code in REFUSALS {
        let mut fake = removing();
        fake.refuse(Method::RemoveForeignOverride, code, sentence);
        let error = run_override(&mut fake, &foreign_command(true, None), false).unwrap_err();
        assert!(matches!(&error, CliError::Refused(told) if told == sentence), "{code}");
        assert_eq!(error.to_string(), sentence);
        assert_eq!(failure_code(&error), 1);
    }
}

#[test]
fn rights_an_older_service_and_other_failures_are_each_said() {
    let mut fake = removing();
    fake.refuse(Method::RemoveForeignOverride, "access_denied", "this needs the override level");
    let error = run_override(&mut fake, &foreign_command(true, None), false).unwrap_err();
    assert!(
        matches!(&error, CliError::OverrideNeedsElevation { command: FOREIGN_COMMAND, said: Some(s) }
            if s == "this needs the override level"),
        "{error:?}"
    );
    assert_eq!(failure_code(&error), 3);

    fake.refuse(Method::RemoveForeignOverride, "unknown_method", "unknown method");
    let error = run_override(&mut fake, &foreign_command(true, None), false).unwrap_err();
    let text = error.to_string();
    assert!(
        text.contains("does not know 'remove_foreign_override' and cannot remove override values \
                       another tool wrote. Nothing was changed."),
        "{text}"
    );
    assert_eq!(failure_code(&error), 1);

    fake.refuse(Method::RemoveForeignOverride, "internal", "broke");
    let error = run_override(&mut fake, &foreign_command(true, None), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the service could not complete 'gputuner override remove-foreign': broke (internal). \
         'gputuner override' shows what is in the GPU's driver key now"
    );

    fake.answer(Method::RemoveForeignOverride, Answer::Pipe("the pipe was closed"));
    let error = run_override(&mut fake, &foreign_command(true, None), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "could not talk to the service: the pipe was closed. Whether 'gputuner override \
         remove-foreign' changed the GPU's driver key is not known: 'gputuner override' shows it"
    );

    // Without --yes a refusal of the read is the read's.
    let mut fake = removing();
    fake.refuse(Method::GetOverride, "unknown_method", "unknown method");
    let error = run_override(&mut fake, &foreign_command(false, None), false).unwrap_err();
    assert!(matches!(error, CliError::OverrideServiceTooOld { .. }), "{error:?}");
    assert!(!fake.methods().contains(&Method::RemoveForeignOverride));
}

#[test]
fn with_several_gpus_it_has_to_be_told_which_one() {
    for delete in [false, true] {
        let mut fake = Fake::two_to_tune();
        let error = run_override(&mut fake, &foreign_command(delete, None), false).unwrap_err();
        assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
        assert!(error.to_string().contains("'override remove-foreign' has to be told which one"));
        assert_eq!(fake.methods(), [Method::GetSystem], "nothing is sent");
        let error =
            run_override(&mut fake, &foreign_command(delete, Some("nope")), false).unwrap_err();
        assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
        assert!(!fake.methods().contains(&Method::RemoveForeignOverride));
    }
}

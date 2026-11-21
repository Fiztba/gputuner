//! Tests of `override allow-unvalidated` and of how `override` shows the
//! switch: how the command is read, each usage error, the elevation check,
//! the routing, what is sent, what it prints (from the wire example
//! `set_allow_unvalidated_overrides.response.json`), `--json`, each refusal,
//! and the state with the switch on, off and unreadable. A fake source
//! answers; nothing here reaches a service, the settings file or any
//! hardware.

use std::cell::Cell;

use gt_core::MachineSettings;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::{switched, OFF_LEAVES, ON_MEANS, SWITCH_COMMAND};
use crate::ceiling::tests::{example_state, one_gpu};
use crate::ceiling::{run as run_override, Action, Override};
use crate::source::CliError;
use crate::tune::tests::{example, Answer, Fake, NVIDIA_LABEL};
use crate::{failure_code, open_checked, parse as parse_line, pipe, Command, Invocation, USAGE};

/// The result of the `set_allow_unvalidated_overrides` example: switched on,
/// with an adapter rating stored.
fn example_result() -> Value {
    example("set_allow_unvalidated_overrides.response.json")["result"].clone()
}

/// A source that answers `set_allow_unvalidated_overrides` with `result`.
fn switching(result: Value) -> Fake {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::SetAllowUnvalidatedOverrides, Answer::Result(result));
    fake
}

fn switch_command(allow: bool) -> Override {
    Override { action: Action::AllowUnvalidated(allow), gpu: None }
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
fn on_and_off_are_read() {
    for (word, allow) in [("on", true), ("off", false)] {
        let Ok(Invocation::Client(args)) = parsed(&["override", "allow-unvalidated", word]) else {
            panic!("{word}")
        };
        assert_eq!(args.command, Command::Override(switch_command(allow)));
        assert!(args.command.needs_override() && !args.command.direct_answers());
    }
    let Ok(Invocation::Client(args)) = parsed(&["override", "--json", "allow-unvalidated", "on"])
    else {
        panic!()
    };
    assert!(args.json);
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    assert_eq!(
        usage_error(&["override", "allow-unvalidated"]),
        "override allow-unvalidated needs on or off (for example: gputuner override \
         allow-unvalidated on)"
    );
    assert_eq!(
        usage_error(&["override", "allow-unvalidated", "yes"]),
        "'yes' is not on or off (for example: gputuner override allow-unvalidated on)"
    );
    assert_eq!(
        usage_error(&["override", "allow-unvalidated", "ON"]),
        "'ON' is not on or off (for example: gputuner override allow-unvalidated on)"
    );
    assert_eq!(
        usage_error(&["override", "allow-unvalidated", "on", "off"]),
        "too many arguments for 'override allow-unvalidated'"
    );
    assert_eq!(
        usage_error(&["override", "allow-unvalidated", "on", "--gpu", "g1"]),
        "--gpu does not apply to 'override allow-unvalidated': it is a setting of the whole machine"
    );
    assert_eq!(
        usage_error(&["--direct", "override", "allow-unvalidated", "off"]),
        "--direct does not apply to 'override allow-unvalidated': only the installed service \
         stores the machine settings"
    );
    assert_eq!(
        usage_error(&["override", "allow-unvalidated", "on", "--yes"]),
        "--yes applies only to 'override apply', 'override reload', 'override remove --now', \
         'override remove --offline' and 'override remove-foreign'"
    );
    assert_eq!(
        usage_error(&["override", "allow-unvalidated", "on", "--power", "200"]),
        "--power applies only to 'override plan' and 'override apply'"
    );
}

#[test]
fn the_usage_text_lists_it_within_100_columns() {
    for part in [
        "\n  override allow-unvalidated <on|off>\n",
        "switch \"allow unvalidated overrides\" for this machine. While it is on, a\n                     \
         power ceiling may be raised here although no validation of it exists",
        "Switching it off leaves an\n                     override already written alone",
        "whether \"allow unvalidated overrides\" is on for\n                     this machine",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

#[test]
fn a_terminal_that_is_not_elevated_stops_with_exit_code_3_before_connecting() {
    for allow in [true, false] {
        let chosen = Command::Override(switch_command(allow));
        let opened = open_checked(
            false,
            &chosen,
            || Some(false),
            |_| panic!("nothing may be connected"),
            || panic!("no engine may be started"),
        );
        let Err(error) = opened else { panic!("an unelevated terminal was let through") };
        assert!(
            matches!(error, CliError::OverrideNeedsElevation { command: SWITCH_COMMAND, said: None }),
            "{error:?}"
        );
        assert_eq!(failure_code(&error), 3);
        assert_eq!(
            error.to_string(),
            "'gputuner override allow-unvalidated' needs an elevated administrator terminal: the \
             service switches \"allow unvalidated overrides\" only for an administrator whose \
             terminal runs elevated. Run it from an administrator terminal. Nothing was sent to \
             the service and nothing was changed"
        );
    }
}

#[test]
fn it_goes_at_the_impersonation_level_and_never_falls_back() {
    let chosen = Command::Override(switch_command(true));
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
    assert!(matches!(error, CliError::OverrideNeedsService { command: SWITCH_COMMAND }));
    assert_eq!(level.get(), Some(pipe::Level::Impersonation));
    let text = error.to_string();
    assert!(text.contains("only the service stores the machine settings"), "{text}");
}

#[test]
fn the_switch_is_sent_as_the_wire_example_has_it_and_no_gpu_is_asked_for() {
    let mut fake = switching(example_result());
    let text = run_override(&mut fake, &switch_command(true), false).unwrap();
    assert_eq!(fake.methods(), [Method::SetAllowUnvalidatedOverrides]);
    assert_eq!(
        fake.calls[0].1,
        example("set_allow_unvalidated_overrides.request.json")["params"]
    );
    assert!(text.starts_with("GPUTuner allow unvalidated overrides (source: service)\n"));
    // Off sends false.
    fake.calls.clear();
    let mut off = example_result();
    off["settings"]["allow_unvalidated_overrides"] = json!(false);
    fake.answer(Method::SetAllowUnvalidatedOverrides, Answer::Result(off));
    run_override(&mut fake, &switch_command(false), false).unwrap();
    assert_eq!(fake.calls[0], (Method::SetAllowUnvalidatedOverrides, json!({ "allow": false })));
    // --json prints the result as it came.
    let mut fake = switching(example_result());
    let printed = run_override(&mut fake, &switch_command(true), true).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), example_result());
    // An answer that carries no settings is said to be one.
    let mut fake = switching(json!({ "settings": null }));
    let error = run_override(&mut fake, &switch_command(true), false).unwrap_err();
    assert_eq!(error.to_string(), "unexpected data: the reply carries no settings");
}

#[test]
fn switching_on_says_what_it_means_and_the_settings_afterwards() {
    let mut fake = switching(example_result());
    let text = run_override(&mut fake, &switch_command(true), false).unwrap();
    assert_eq!(
        text,
        "GPUTuner allow unvalidated overrides (source: service)
Switched on for this machine.
While it is on, a power ceiling may be raised on this machine although no validation of it
exists yet. It is a setting of the machine, not of a GPU or of a user, and it stays on until
it is switched off: gputuner override allow-unvalidated off

Settings of this machine now:
  allow unvalidated overrides: on
  adapter rating: 330.0 W
"
    );
    assert!(text.contains(ON_MEANS) && !text.contains(OFF_LEAVES));
}

#[test]
fn switching_off_says_that_an_override_already_written_is_not_touched() {
    let raw = example("get_settings.response.json")["result"]["settings"].clone();
    let settings: MachineSettings = serde_json::from_value(raw.clone()).unwrap();
    let text = switched("service", false, &raw, &settings);
    assert_eq!(
        text,
        "GPUTuner allow unvalidated overrides (source: service)
Switched off for this machine.
No new power ceiling can be written on this machine while it is off. An override already
written is not touched by this: its values stay in the GPU's driver key until 'gputuner
override remove' deletes them.

Settings of this machine now:
  allow unvalidated overrides: off
  adapter rating: not set (set it with: gputuner adapter set <watts>)
"
    );
    // The reply is the truth: what it says is printed, not what was asked.
    let text = switched("service", true, &raw, &settings);
    assert!(
        text.contains("\nThe service was asked to switch it on, but its settings say it is off.\n"),
        "{text}"
    );
    assert!(text.contains(OFF_LEAVES) && text.contains("allow unvalidated overrides: off"));
}

#[test]
fn each_refusal_is_said() {
    for code in ["invalid_params", "not_available"] {
        let mut fake = switching(example_result());
        fake.refuse(Method::SetAllowUnvalidatedOverrides, code, "it cannot be switched here");
        let error = run_override(&mut fake, &switch_command(true), false).unwrap_err();
        assert!(matches!(&error, CliError::Refused(told) if told == "it cannot be switched here"));
        assert_eq!(failure_code(&error), 1);
    }
    let mut fake = switching(example_result());
    let method = Method::SetAllowUnvalidatedOverrides;
    fake.refuse(method, "access_denied", "this needs the override level");
    let error = run_override(&mut fake, &switch_command(true), false).unwrap_err();
    assert!(
        matches!(&error, CliError::OverrideNeedsElevation { command: SWITCH_COMMAND, said: Some(s) }
            if s == "this needs the override level"),
        "{error:?}"
    );
    assert_eq!(failure_code(&error), 3);
    assert!(error.to_string().ends_with("(the service said: this needs the override level)"));

    fake.refuse(method, "service_not_elevated", "technical detail");
    let error = run_override(&mut fake, &switch_command(true), false).unwrap_err();
    assert!(matches!(error, CliError::SwitchServiceNotElevated), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("cannot store the machine settings, and nothing was changed"));
    assert!(!text.contains("technical detail"), "{text}");

    fake.refuse(method, "unknown_method", "unknown method");
    let error = run_override(&mut fake, &switch_command(false), false).unwrap_err();
    assert!(
        error.to_string().contains(
            "does not know 'set_allow_unvalidated_overrides' and cannot switch \"allow \
             unvalidated overrides\". Nothing was changed."
        ),
        "{error}"
    );

    fake.refuse(method, "internal", "broke");
    let error = run_override(&mut fake, &switch_command(true), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the service could not complete 'gputuner override allow-unvalidated': broke (internal). \
         'gputuner override' shows whether \"allow unvalidated overrides\" is on now"
    );

    fake.answer(method, Answer::Pipe("the pipe was closed"));
    let error = run_override(&mut fake, &switch_command(true), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "could not talk to the service: the pipe was closed. Whether 'gputuner override \
         allow-unvalidated' changed the setting is not known: 'gputuner override' shows it"
    );
}

/// `override` on one GPU, with `get_settings` answered by `settings`.
fn shown_with(settings: Answer) -> (String, Fake) {
    let mut fake = one_gpu(&example_state());
    fake.answer(Method::GetSettings, settings);
    let show = Override { action: Action::Show, gpu: None };
    let text = run_override(&mut fake, &show, false).unwrap();
    (text, fake)
}

/// The settings of the `get_settings` example with the switch as `on`.
fn settings_reply(on: bool) -> Answer {
    let mut result = example("get_settings.response.json")["result"].clone();
    result["settings"]["allow_unvalidated_overrides"] = json!(on);
    Answer::Result(result)
}

#[test]
fn the_state_says_whether_the_switch_is_on_off_or_not_known() {
    let heading = "GPUTuner power-ceiling override (source: service)\n";
    let gpu = format!("\nGPU {NVIDIA_LABEL}\n");
    let (text, fake) = shown_with(settings_reply(true));
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetOverride, Method::GetSettings]);
    let on = "allow unvalidated overrides (this machine): on: a power ceiling may be raised on \
              this machine although no validation of it exists yet; to switch it off: gputuner \
              override allow-unvalidated off\n";
    assert!(text.starts_with(&format!("{heading}{on}{gpu}")), "{text}");

    let (text, _) = shown_with(settings_reply(false));
    let off = "allow unvalidated overrides (this machine): off: no power ceiling can be written \
               on this machine while it is off (the proof needs no switch); to switch it on: \
               gputuner override allow-unvalidated on (from an elevated administrator terminal)\n";
    assert!(text.starts_with(&format!("{heading}{off}{gpu}")), "{text}");

    // Settings that cannot be read are said to be so, and the rest is shown.
    let (text, _) = shown_with(Answer::Refused("internal".into(), "broke".into()));
    let unknown = "allow unvalidated overrides (this machine): not known: the machine settings \
                   could not be read (the service refused 'get_settings': broke (internal))\n";
    assert!(text.starts_with(&format!("{heading}{unknown}{gpu}")), "{text}");
    assert!(text.contains("  factory values (firmware version 95.06.25.00.4A):\n"), "{text}");
    let (text, _) = shown_with(Answer::Pipe("the pipe was closed"));
    assert!(text.contains("not known: the machine settings could not be read (could not talk"));
    let (text, _) = shown_with(Answer::Result(json!({})));
    assert!(text.contains("could not be read (unexpected data: the reply carries no settings)"));
    // Settings stored before the switch existed read as off.
    let (text, _) = shown_with(Answer::Result(json!({ "settings": { "adapter_rating_mw": null } })));
    assert!(text.starts_with(&format!("{heading}{off}")), "{text}");
}

#[test]
fn the_json_state_carries_the_settings_or_why_they_could_not_be_read() {
    let mut fake = one_gpu(&example_state());
    fake.answer(Method::GetSettings, settings_reply(true));
    let show = Override { action: Action::Show, gpu: None };
    let out: Value = serde_json::from_str(&run_override(&mut fake, &show, true).unwrap()).unwrap();
    assert_eq!(out["settings"]["allow_unvalidated_overrides"], true);
    assert_eq!(out["settings_error"], Value::Null);
    fake.refuse(Method::GetSettings, "internal", "broke");
    let out: Value = serde_json::from_str(&run_override(&mut fake, &show, true).unwrap()).unwrap();
    assert_eq!(out["settings"], Value::Null);
    assert_eq!(out["settings_error"], "the service refused 'get_settings': broke (internal)");
    assert_eq!(out["gpus"].as_array().unwrap().len(), 1);
}

#[test]
fn with_no_gpu_the_settings_are_not_asked_for() {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetSystem, Answer::Result(json!({ "gpus": [] })));
    let show = Override { action: Action::Show, gpu: None };
    let text = run_override(&mut fake, &show, false).unwrap();
    assert_eq!(text, "GPUTuner power-ceiling override (source: service)\nNo GPUs found.\n");
    assert_eq!(fake.methods(), [Method::GetSystem]);
}

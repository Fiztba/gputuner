//! Tests of `override reload` and `--now` as the command line has them: how
//! they are read and each usage error, the elevation check, the routing,
//! and that nothing is sent without `--yes` but what reads (the `--now`
//! steps are in `now_tests.rs`). A scripted service answers; nothing here
//! reaches a service, the registry or any hardware.

use std::cell::Cell;

use gt_core::{OverrideRequest, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::script::Script;
use super::wait_tests::ended;
use super::RELOAD_COMMAND;
use crate::ceiling::apply::tests::written_state;
use crate::ceiling::apply::APPLY_COMMAND;
use crate::ceiling::plan::tests::example_plan;
use crate::ceiling::remove::REMOVE_COMMAND;
use crate::ceiling::{Action, Override};
use crate::source::CliError;
use crate::tune::tests::{example, NVIDIA};
use crate::{failure_code, open_checked, parse as parse_line, pipe, Command, Invocation};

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

fn action(words: &[&str]) -> Action {
    match command(words) {
        Command::Override(chosen) => chosen.action,
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_form_is_read() {
    assert_eq!(action(&["override", "reload"]), Action::Reload { yes: false });
    assert_eq!(action(&["override", "reload", "--yes"]), Action::Reload { yes: true });
    let named = Override { action: Action::Reload { yes: true }, gpu: Some(NVIDIA.into()) };
    assert_eq!(command(&["--yes", "override", "--gpu", NVIDIA, "reload"]), Command::Override(named));
    let proof = OverrideRequest::proof();
    assert_eq!(
        action(&["override", "apply", "--proof", "--now"]),
        Action::ApplyNow { request: proof.clone(), write: false }
    );
    assert_eq!(
        action(&["override", "--now", "apply", "--yes", "--proof"]),
        Action::ApplyNow { request: proof, write: true }
    );
    let ceilings = OverrideRequest { power_ceiling_mw: Some(230_000), ..Default::default() };
    assert_eq!(
        action(&["override", "apply", "--power", "230", "--now", "--yes"]),
        Action::ApplyNow { request: ceilings, write: true }
    );
    assert_eq!(action(&["override", "remove", "--now"]), Action::RemoveNow { yes: false });
    assert_eq!(action(&["override", "remove", "--yes", "--now"]), Action::RemoveNow { yes: true });
    // Without --now nothing changes.
    assert_eq!(action(&["override", "remove"]), Action::Remove);
    assert!(matches!(action(&["override", "apply", "--proof"]), Action::Apply { .. }));
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    assert_eq!(usage_error(&["override", "reload", "now"]), "too many arguments for 'override reload'");
    let now_only = "--now applies only to 'override apply' and 'override remove'; 'override \
                    reload' reloads the graphics driver by itself";
    for line in [
        &["override", "reload", "--now"][..],
        &["override", "--now"],
        &["override", "keep", "--now"],
        &["override", "plan", "--proof", "--now"],
        &["override", "remove-foreign", "--now"],
        &["tune", "--now"],
    ] {
        assert_eq!(usage_error(line), now_only, "{line:?}");
    }
    assert_eq!(usage_error(&["override", "reload", "--now=1"]), "--now takes no value");
    let yes_only = "--yes applies only to 'override apply', 'override reload', 'override remove \
                    --now', 'override remove --offline' and 'override remove-foreign'";
    assert_eq!(usage_error(&["override", "keep", "--yes"]), yes_only);
    assert_eq!(usage_error(&["override", "reload", "--power", "200"]),
        "--power applies only to 'override plan' and 'override apply'");
    assert!(usage_error(&["override", "remove", "--yes"]).starts_with(
        "--yes goes with 'override remove' only together with --now or --offline"
    ));
    assert!(usage_error(&["override", "remove", "--offline", "--now"])
        .starts_with("--now does not go with --offline"));
    assert!(usage_error(&["override", "remove", "--now", "--all"]).starts_with("--all goes only"));
    // --direct has no service and reloads nothing.
    for (line, typed) in [
        (&["--direct", "override", "reload"][..], "override reload"),
        (&["--direct", "override", "reload", "--yes"], "override reload"),
        (&["--direct", "override", "apply", "--proof", "--now"], "override apply --now"),
        (&["override", "remove", "--now", "--yes", "--direct"], "override remove --now"),
    ] {
        assert_eq!(
            usage_error(line),
            format!(
                "--direct does not apply to '{typed}': it needs the installed service, which alone \
                 reloads the graphics driver; --direct has no service and reloads nothing"
            ),
            "{line:?}"
        );
    }
}

#[test]
fn the_usage_text_lists_the_new_forms_within_100_columns() {
    let usage = crate::USAGE;
    for part in [
        "\n  override apply --proof [--now] [--yes]\n",
        "\n                 [--acknowledge <warning>]... [--now] [--yes]\n",
        "\n  override remove --now [--yes]\n",
        "\n  override reload [--yes]\n",
        "the screen may go black for\n                     a moment",
        "--proof --now runs the whole proof",
        "With --yes it reloads and waits up to 90 s for what came of it",
    ] {
        assert!(usage.contains(part), "{part:?} missing from the usage text:\n{usage}");
    }
    let widest = usage.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

/// Every form that reloads, or would with --yes, with the command it names.
fn reloading() -> Vec<(Command, &'static str)> {
    vec![
        (command(&["override", "reload"]), RELOAD_COMMAND),
        (command(&["override", "reload", "--yes"]), RELOAD_COMMAND),
        (command(&["override", "apply", "--proof", "--now"]), APPLY_COMMAND),
        (command(&["override", "apply", "--proof", "--now", "--yes"]), APPLY_COMMAND),
        (command(&["override", "remove", "--now"]), REMOVE_COMMAND),
        (command(&["override", "remove", "--now", "--yes"]), REMOVE_COMMAND),
    ]
}

#[test]
fn a_terminal_that_is_not_elevated_stops_with_exit_code_3_before_connecting() {
    for (chosen, name) in reloading() {
        let opened = open_checked(
            false,
            &chosen,
            || Some(false),
            |_| panic!("nothing may be connected"),
            || panic!("no engine may be started"),
        );
        let Err(error) = opened else { panic!("{name}: an unelevated terminal was let through") };
        assert!(
            matches!(&error, CliError::OverrideNeedsElevation { command, said: None } if *command == name),
            "{error:?}"
        );
        assert_eq!(failure_code(&error), 3);
    }
    let text = CliError::OverrideNeedsElevation { command: RELOAD_COMMAND, said: None }.to_string();
    assert!(text.starts_with(
        "'gputuner override reload' needs an elevated administrator terminal: the service reloads \
         the graphics driver only for an administrator whose terminal runs elevated"
    ), "{text}");
}

#[test]
fn every_form_goes_at_the_impersonation_level_and_never_falls_back() {
    for (chosen, name) in reloading() {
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
        let Err(error) = opened else { panic!("{name}: opened without a service") };
        assert!(matches!(&error, CliError::OverrideNeedsService { command } if *command == name));
        assert_eq!(level.get(), Some(pipe::Level::Impersonation), "{name}");
    }
    let text = CliError::OverrideNeedsService { command: RELOAD_COMMAND }.to_string();
    assert!(text.contains("only the service reloads the graphics driver"), "{text}");
}

/// `override reload` without --yes.
fn reload_no() -> Override {
    Override { action: Action::Reload { yes: false }, gpu: None }
}

/// The `get_telemetry` example, with the GPU's graphics engine `percent`
/// busy and the encoders idle.
fn telemetry(percent: u32) -> Value {
    let mut result = example("get_telemetry.response.json")["result"].clone();
    result["gpus"][0]["sample"]["gpu_util_percent"] = json!(percent);
    result
}

#[test]
fn without_yes_nothing_is_sent_but_what_reads() {
    // override reload
    let script = Script::one_gpu();
    script.state(&written_state()).answer(Method::GetTelemetry, telemetry(97));
    let text = script.run(&reload_no(), false).unwrap();
    assert!(script.done());
    let sent: Vec<Method> = script.methods().into_iter().map(|(_, m)| m).collect();
    assert_eq!(sent, [Method::GetSystem, Method::GetOverride, Method::GetTelemetry]);
    assert!(text.contains("\nThe GPU is not idle in the latest telemetry: graphics 97 %."), "{text}");
    assert!(text.ends_with(
        "\nNothing was changed. To reload the graphics driver now, run from this terminal:\n  \
         gputuner override reload --yes\nOr restart Windows instead, which loads the graphics \
         driver as well.\n"
    ), "{text}");

    // override remove --now
    let script = Script::one_gpu();
    script.state(&ended(OverrideStatus::OnTrial, true)).answer(Method::GetTelemetry, telemetry(0));
    let remove = Override { action: Action::RemoveNow { yes: false }, gpu: Some(NVIDIA.into()) };
    let text = script.run(&remove, false).unwrap();
    assert!(script.done());
    let sent: Vec<Method> = script.methods().into_iter().map(|(_, m)| m).collect();
    assert_eq!(sent, [Method::GetSystem, Method::GetOverride, Method::GetTelemetry]);
    assert!(!text.contains("not idle"), "an idle GPU is not named: {text}");
    assert!(text.contains(&format!("  gputuner override remove --now --yes --gpu {NVIDIA}\n")));

    // override apply --now: the plan, with what the reload does.
    let script = Script::one_gpu();
    let mut plan = example_plan();
    plan.blockers.clear();
    script.answer(Method::GetTelemetry, telemetry(12));
    script.answer(Method::PlanOverride, json!({ "plan": plan }));
    let apply = Override {
        action: Action::ApplyNow { request: OverrideRequest::proof(), write: false },
        gpu: None,
    };
    let text = script.run(&apply, false).unwrap();
    assert!(script.done());
    let sent: Vec<Method> = script.methods().into_iter().map(|(_, m)| m).collect();
    assert_eq!(sent, [Method::GetSystem, Method::GetTelemetry, Method::PlanOverride]);
    assert!(text.contains("\nWith --now the whole proof runs at once:"), "{text}");
    assert!(text.contains("The screen may go black for a moment"), "{text}");
    assert!(text.contains("graphics 12 %"), "{text}");
    assert!(text.ends_with("\n  gputuner override apply --proof --now --yes\n"), "{text}");

    // --json: the state and the utilisation, and still nothing more.
    let script = Script::one_gpu();
    script.state(&written_state()).answer(Method::GetTelemetry, telemetry(97));
    let out: Value = serde_json::from_str(&script.run(&reload_no(), true).unwrap()).unwrap();
    assert_eq!(out["state"], json!(written_state()));
    assert_eq!(out["utilisation"]["gpu_util_percent"], 97);
    assert_eq!(out["utilisation_error"], Value::Null);
}


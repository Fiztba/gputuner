//! Tests of `override apply` and `override remove` as the command line has
//! them: how they are read, each usage error, the elevation check, the
//! routing, what is sent (and that `override apply` without `--yes` never
//! sends `apply_override`), `--json`, and each refusal. A fake source
//! answers with the examples in `schemas/`; nothing here reaches a service,
//! the registry or any hardware.

use std::cell::Cell;

use gt_core::{OverrideRequest, OverrideState, OverrideWarningId};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::text::RECOVERY;
use super::APPLY_COMMAND;
use crate::ceiling::plan::tests::{example_plan, planning};
use crate::ceiling::remove::REMOVE_COMMAND;
use crate::ceiling::{run as run_override, Action, Override};
use crate::source::CliError;
use crate::tune::tests::{example, Answer, Fake, INTEL, NVIDIA, NVIDIA_LABEL};
use crate::{failure_code, open_checked, parse as parse_line, pipe, Command, Invocation, USAGE};

/// The state of the `apply_override` example: the proof, written.
pub(crate) fn written_state() -> OverrideState {
    let result = example("apply_override.response.json")["result"].clone();
    serde_json::from_value(result["state"].clone()).unwrap()
}

/// A source with one GPU that answers `apply_override` with its example.
pub(crate) fn applying() -> Fake {
    let mut fake = planning(&example_plan());
    let result = example("apply_override.response.json")["result"].clone();
    fake.answer(Method::ApplyOverride, Answer::Result(result));
    fake
}

pub(crate) fn apply_command(request: OverrideRequest, write: bool, gpu: Option<&str>) -> Override {
    Override { action: Action::Apply { request, write }, gpu: gpu.map(str::to_owned) }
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
fn each_form_is_read_and_yes_may_stand_anywhere() {
    let proof = |write| Command::Override(apply_command(OverrideRequest::proof(), write, None));
    assert_eq!(command(&["override", "apply", "--proof"]), proof(false));
    assert_eq!(command(&["override", "apply", "--proof", "--yes"]), proof(true));
    assert_eq!(command(&["--yes", "override", "--proof", "apply"]), proof(true));

    let ceilings = OverrideRequest {
        proof: false,
        power_ceiling_mw: Some(230_000),
        core_rail_ceiling_ma: Some(250_000),
        input_current_ceiling_ma: Some(14_300),
        acknowledged: vec![OverrideWarningId::FarAboveFactory],
    };
    let line = [
        "override",
        "apply",
        "--power=230",
        "--core-amps",
        "250",
        "--input-amps",
        "14.3",
        "--acknowledge",
        "far_above_factory",
        "--gpu",
        "g1",
        "--json",
    ];
    assert_eq!(command(&line), Command::Override(apply_command(ceilings.clone(), false, Some("g1"))));
    let mut with_yes = line.to_vec();
    with_yes.push("--yes");
    assert_eq!(command(&with_yes), Command::Override(apply_command(ceilings, true, Some("g1"))));
    let Ok(Invocation::Client(args)) = parsed(&with_yes) else { panic!() };
    assert!(args.json && !args.direct);

    let remove = Override { action: Action::Remove, gpu: None };
    assert_eq!(command(&["override", "remove"]), Command::Override(remove));
    let remove = Override { action: Action::Remove, gpu: Some(INTEL.into()) };
    assert_eq!(command(&["override", "remove", "--gpu", INTEL]), Command::Override(remove));
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    assert_eq!(
        usage_error(&["override", "apply"]),
        "override apply needs --proof, or at least one of --power <watts>, --core-amps <amperes> \
         and --input-amps <amperes> (for example: gputuner override apply --power 200)"
    );
    assert_eq!(
        usage_error(&["override", "apply", "--yes"]),
        usage_error(&["override", "apply"]),
        "--yes alone names nothing to write"
    );
    let told = usage_error(&["override", "apply", "--proof", "--power", "200", "--yes"]);
    assert!(told.starts_with("--proof cannot be given together with --power"), "{told}");
    assert_eq!(
        usage_error(&["override", "apply", "--proof", "now"]),
        "too many arguments for 'override apply'"
    );
    assert_eq!(usage_error(&["override", "apply", "--proof", "--yes=1"]), "--yes takes no value");
    let yes_only = "--yes applies only to 'override apply', 'override reload', 'override remove \
                    --now', 'override remove --offline' and 'override remove-foreign'";
    for line in [
        &["override", "--yes"][..],
        &["override", "image", "a.rom", "--yes"],
        &["override", "plan", "--power", "200", "--yes"],
        &["tune", "--yes"],
        &["status", "--yes"],
    ] {
        assert_eq!(usage_error(line), yes_only, "{line:?}");
    }
    let only = "--power applies only to 'override plan' and 'override apply'";
    assert_eq!(usage_error(&["override", "remove", "--power", "200"]), only);
    assert_eq!(
        usage_error(&["override", "remove", "now"]),
        "too many arguments for 'override remove'"
    );
    // Neither has a --direct form: only the service writes.
    assert_eq!(
        usage_error(&["--direct", "override", "apply", "--proof", "--yes"]),
        "--direct does not apply to 'override apply': only the installed service writes or \
         removes a power-ceiling override"
    );
    assert_eq!(
        usage_error(&["override", "apply", "--proof", "--direct"]),
        usage_error(&["--direct", "override", "apply", "--proof", "--yes"])
    );
    assert_eq!(
        usage_error(&["override", "remove", "--direct"]),
        "--direct does not apply to 'override remove': only the installed service writes or \
         removes a power-ceiling override"
    );
    // The service's removal takes neither --yes nor --all; they go with
    // --offline (whose own tests are in `ceiling/offline/parse_tests.rs`).
    assert!(usage_error(&["override", "remove", "--yes"]).starts_with("--yes goes with"));
    assert!(usage_error(&["override", "remove", "--all"]).starts_with("--all goes only with"));
}

#[test]
fn the_usage_text_lists_both_commands_within_100_columns() {
    for part in [
        "\n  override apply --proof [--now] [--yes]\n",
        "\n  override apply [--power <watts>] [--core-amps <amperes>] [--input-amps <amperes>]\n",
        "\n                 [--acknowledge <warning>]... [--now] [--yes]\n",
        "Without --yes it writes nothing",
        "nothing changes for the GPU until the\n                     driver loads again",
        "It has no --direct form",
        "\n  override remove    delete this app's override values from the GPU's driver key",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

/// Every form of the two commands.
fn both() -> [(Command, &'static str); 3] {
    [
        (command(&["override", "apply", "--proof"]), APPLY_COMMAND),
        (command(&["override", "apply", "--proof", "--yes"]), APPLY_COMMAND),
        (command(&["override", "remove"]), REMOVE_COMMAND),
    ]
}

#[test]
fn a_terminal_that_is_not_elevated_stops_with_exit_code_3_before_connecting() {
    for (chosen, name) in both() {
        assert!(chosen.needs_override() && !chosen.direct_answers(), "{name}");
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
        let text = error.to_string();
        for part in [
            format!("'gputuner {name}' needs an elevated administrator terminal"),
            "Run it from an administrator terminal".to_owned(),
            "Nothing was sent to the service and nothing was changed".to_owned(),
        ] {
            assert!(text.contains(&part), "{part:?} missing from: {text}");
        }
        assert!(!text.contains("--direct"), "{text}");
    }
}

#[test]
fn both_go_at_the_impersonation_level_and_never_fall_back() {
    for (chosen, name) in both() {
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
        assert!(
            matches!(&error, CliError::OverrideNeedsService { command } if *command == name),
            "{error:?}"
        );
        assert_eq!(level.get(), Some(pipe::Level::Impersonation), "{name}");
        let text = error.to_string();
        assert!(text.contains("gputuner service install") && text.contains("no --direct form"));
        assert!(!text.contains("--direct override"), "{text}");
        // When Windows does not say whether the terminal is elevated, the
        // service decides.
        let opened = open_checked(
            false,
            &chosen,
            || None,
            |asked| {
                assert_eq!(asked, pipe::Level::Impersonation);
                Ok(Box::new(Fake::one_gpu()))
            },
            || panic!("no fallback"),
        );
        assert!(opened.is_ok(), "{name}");
    }
}

#[test]
fn without_yes_only_the_plan_is_asked_and_apply_override_is_never_sent() {
    let mut fake = applying();
    let request = OverrideRequest::proof();
    let text = run_override(&mut fake, &apply_command(request.clone(), false, None), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::PlanOverride]);
    assert_eq!(fake.calls[1].1, json!({ "gpu": NVIDIA, "request": { "proof": true } }));
    assert!(!fake.methods().contains(&Method::ApplyOverride));
    assert!(text.starts_with("GPUTuner power-ceiling override apply (source: service)\n"), "{text}");
    assert!(text.contains(&format!("\n{RECOVERY}\n")), "{text}");
    assert!(text.contains("\nNothing was written."), "{text}");
    // --json prints the plan alone, and still sends nothing more.
    fake.calls.clear();
    let printed = run_override(&mut fake, &apply_command(request, false, None), true).unwrap();
    let out: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(out, example("plan_override.response.json")["result"]["plan"]);
    assert_eq!(fake.methods(), [Method::GetSystem, Method::PlanOverride]);
}

#[test]
fn with_yes_apply_override_is_sent_as_the_wire_example_has_it() {
    let mut fake = applying();
    let text =
        run_override(&mut fake, &apply_command(OverrideRequest::proof(), true, None), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::ApplyOverride]);
    assert_eq!(fake.calls[1].1, example("apply_override.request.json")["params"]);
    assert!(text.contains(&format!("\nGPU {NVIDIA_LABEL}\n")), "{text}");
    // --json prints the result as it came.
    fake.calls.clear();
    let printed =
        run_override(&mut fake, &apply_command(OverrideRequest::proof(), true, None), true).unwrap();
    let out: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(out, example("apply_override.response.json")["result"]);
    assert_eq!(fake.methods(), [Method::GetSystem, Method::ApplyOverride]);
    // An answer that carries no state is said to be one.
    fake.answer(Method::ApplyOverride, Answer::Result(json!({ "state": { "gpu": NVIDIA } })));
    let error = run_override(&mut fake, &apply_command(OverrideRequest::proof(), true, None), false)
        .unwrap_err();
    assert!(matches!(error, CliError::Data(_)), "{error:?}");
}

#[test]
fn remove_sends_remove_override_as_the_wire_example_has_it() {
    let mut fake = Fake::one_gpu();
    let result = example("remove_override.response.json")["result"].clone();
    fake.answer(Method::RemoveOverride, Answer::Result(result.clone()));
    let remove = Override { action: Action::Remove, gpu: None };
    let text = run_override(&mut fake, &remove, false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::RemoveOverride]);
    assert_eq!(fake.calls[1].1, example("remove_override.request.json")["params"]);
    assert!(text.starts_with("GPUTuner power-ceiling override remove (source: service)\n"));
    fake.calls.clear();
    let printed = run_override(&mut fake, &remove, true).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), result);
    assert_eq!(fake.methods(), [Method::GetSystem, Method::RemoveOverride]);
}

/// A source with one GPU on which `method` is refused with `code`.
fn refusing(method: Method, code: &str, sentence: &str) -> Fake {
    let mut fake = applying();
    fake.refuse(method, code, sentence);
    fake
}

/// Both commands that write, each with the method it sends.
fn writers() -> [(Override, Method, &'static str); 2] {
    [
        (apply_command(OverrideRequest::proof(), true, None), Method::ApplyOverride, APPLY_COMMAND),
        (Override { action: Action::Remove, gpu: None }, Method::RemoveOverride, REMOVE_COMMAND),
    ]
}

#[test]
fn each_refusal_prints_the_services_sentence_and_exits_with_code_1() {
    let sentence = "no proof has passed on this GPU model, firmware version and driver yet";
    for (chosen, method, name) in writers() {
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
            let mut fake = refusing(method, code, sentence);
            let error = run_override(&mut fake, &chosen, false).unwrap_err();
            assert!(matches!(&error, CliError::Refused(told) if told == sentence), "{name} {code}");
            assert_eq!(error.to_string(), sentence);
            assert_eq!(failure_code(&error), 1);
        }
    }
}

#[test]
fn rights_an_older_service_and_other_failures_are_each_said() {
    for (chosen, method, name) in writers() {
        // The service's own check of the rights: exit code 3, with its sentence.
        let mut fake = refusing(method, "access_denied", "this needs the override level");
        let error = run_override(&mut fake, &chosen, false).unwrap_err();
        assert!(
            matches!(&error, CliError::OverrideNeedsElevation { command, said: Some(said) }
                if *command == name && said == "this needs the override level"),
            "{error:?}"
        );
        assert_eq!(failure_code(&error), 3);
        assert!(error.to_string().ends_with("(the service said: this needs the override level)"));

        let mut fake = refusing(method, "unknown_method", "unknown method");
        let error = run_override(&mut fake, &chosen, false).unwrap_err();
        assert!(matches!(error, CliError::OverrideWriteServiceTooOld { .. }), "{error:?}");
        let text = error.to_string();
        assert!(text.contains(&format!("does not know '{}'", method.name())), "{text}");
        assert!(text.contains("run 'gputuner service install' again") && text.contains("Nothing"));
        assert_eq!(failure_code(&error), 1);

        for code in ["internal", "readback_mismatch", "service_not_elevated"] {
            let mut fake = refusing(method, code, "broke");
            let error = run_override(&mut fake, &chosen, false).unwrap_err();
            assert!(matches!(error, CliError::OverrideChangeFailed { .. }), "{code}: {error:?}");
            assert_eq!(
                error.to_string(),
                format!(
                    "the service could not complete 'gputuner {name}': broke ({code}). 'gputuner \
                     override' shows what is in the GPU's driver key now"
                )
            );
        }

        let mut fake = applying();
        fake.answer(method, Answer::Pipe("the pipe was closed"));
        let error = run_override(&mut fake, &chosen, false).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("the pipe was closed. Whether 'gputuner "), "{text}");
        assert!(text.contains("is not known: 'gputuner override' shows it"), "{text}");
    }
}

#[test]
fn with_several_gpus_each_has_to_be_told_which_one() {
    for (chosen, method, name) in writers() {
        let mut fake = Fake::two_to_tune();
        let error = run_override(&mut fake, &chosen, false).unwrap_err();
        assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
        assert!(error.to_string().contains(&format!("'{name}' has to be told which one")));
        assert_eq!(failure_code(&error), 2);
        assert_eq!(fake.methods(), [Method::GetSystem], "nothing is sent");
        // An id that is not there is refused before anything is sent.
        let mut named = chosen.clone();
        named.gpu = Some("nope".into());
        let error = run_override(&mut fake, &named, false).unwrap_err();
        assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
        assert!(!fake.methods().contains(&method));
    }
}

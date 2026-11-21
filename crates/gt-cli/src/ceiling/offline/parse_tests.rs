//! Tests of how `override remove --offline` is read and routed: each form,
//! each usage error, that it never opens the service's pipe nor starts the
//! in-process engine, and the usage text. A fake machine answers; nothing
//! here reads or changes the registry.

use super::tests::{FakeMachine, DATA};
use crate::ceiling::{Action, Override};
use crate::source::CliError;
use crate::{failure_code, parse, run_client, Args, Command, Invocation, USAGE};

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    parse(&args)
}

fn client(words: &[&str]) -> Args {
    match parsed(words) {
        Ok(Invocation::Client(args)) => args,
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

fn offline(all: bool, delete: bool) -> Command {
    Command::Override(Override { action: Action::RemoveOffline { all, delete }, gpu: None })
}

#[test]
fn each_form_is_read_and_the_flags_may_stand_anywhere() {
    let command = |words: &[&str]| client(words).command;
    assert_eq!(command(&["override", "remove", "--offline"]), offline(false, false));
    assert_eq!(command(&["override", "remove", "--offline", "--yes"]), offline(false, true));
    assert_eq!(command(&["override", "remove", "--offline", "--all"]), offline(true, false));
    assert_eq!(command(&["--all", "--yes", "override", "--offline", "remove"]), offline(true, true));
    // It needs no level of the service, goes to none and has no service form.
    let Command::Override(chosen) = command(&["override", "remove", "--offline", "--yes"]) else {
        panic!()
    };
    assert_eq!(chosen.offline(), Some((false, true)));
    assert_eq!(chosen.override_command(), None);
    assert_eq!(chosen.service_only(), None);
    // Without --offline it is the service's removal, as before.
    let Command::Override(service) = command(&["override", "remove"]) else { panic!() };
    assert_eq!(service.offline(), None);
    assert_eq!(service.action, Action::Remove);
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    assert_eq!(
        usage_error(&["override", "remove", "--offline", "--gpu", "g1"]),
        "--gpu does not apply to 'override remove --offline': it looks at every NVIDIA adapter in \
         the registry"
    );
    assert_eq!(
        usage_error(&["--direct", "override", "remove", "--offline"]),
        "--direct does not apply to 'override remove --offline': it asks neither the service nor \
         the in-process engine, and works on the registry itself"
    );
    assert_eq!(
        usage_error(&["override", "remove", "--offline", "--yes", "--json"]),
        "--json is not available for 'override remove --offline'"
    );
    assert_eq!(
        usage_error(&["override", "remove", "--all"]),
        "--all goes only with --offline: gputuner override remove --offline --all"
    );
    assert_eq!(
        usage_error(&["override", "remove", "--yes"]),
        "--yes goes with 'override remove' only together with --now or --offline; the service's \
         removal alone asks for no --yes"
    );
    assert_eq!(usage_error(&["override", "remove", "--offline=1"]), "--offline takes no value");
    assert_eq!(usage_error(&["override", "remove", "--offline", "--all=yes"]), "--all takes no value");
    assert_eq!(
        usage_error(&["override", "remove", "--offline", "now"]),
        "too many arguments for 'override remove'"
    );
    assert_eq!(
        usage_error(&["override", "remove", "--offline", "--power", "200"]),
        "--power applies only to 'override plan' and 'override apply'"
    );
    for line in [
        &["override", "--offline"][..],
        &["override", "keep", "--offline"],
        &["override", "apply", "--proof", "--offline"],
        &["status", "--offline"],
    ] {
        assert_eq!(usage_error(line), "--offline applies only to 'override remove'", "{line:?}");
    }
    for line in [&["override", "plan", "--proof", "--all"][..], &["tune", "--all"]] {
        assert_eq!(
            usage_error(line),
            "--all applies only to 'override remove --offline'",
            "{line:?}"
        );
    }
}

#[test]
fn it_never_opens_the_pipe_nor_starts_the_engine() {
    for words in [
        &["override", "remove", "--offline"][..],
        &["override", "remove", "--offline", "--yes"],
        &["override", "remove", "--offline", "--all", "--yes"],
    ] {
        let machine = FakeMachine::new();
        let args = client(words);
        let (text, complete) =
            run_client(&args, &machine, |_, _| panic!("{words:?} opened a source")).unwrap();
        assert!(complete && text.starts_with(super::text::HEADING), "{text}");
        assert_eq!(machine.asked()[..2], ["elevated", "data_dir"]);
    }
}

#[test]
fn an_unelevated_terminal_gets_exit_code_3_without_a_source() {
    let machine = FakeMachine { elevated: Some(false), ..FakeMachine::new() };
    let args = client(&["override", "remove", "--offline", "--yes"]);
    let error = run_client(&args, &machine, |_, _| panic!("opened a source")).unwrap_err();
    assert_eq!(failure_code(&error), 3);
    assert_eq!(machine.asked(), ["elevated"]);
}

#[test]
fn a_removal_that_did_not_finish_is_not_complete_and_fails_with_exit_code_1() {
    let mut machine = FakeMachine::new();
    machine.removal.complete = false;
    let args = client(&["override", "remove", "--offline", "--yes"]);
    let (text, complete) = run_client(&args, &machine, |_, _| panic!("opened a source")).unwrap();
    assert!(!complete);
    assert!(text.contains(&format!("Data folder: {DATA}")), "{text}");
    // What `main` reports after printing the text.
    let error = CliError::OfflineIncomplete;
    assert_eq!(failure_code(&error), 1);
    assert!(error.to_string().starts_with("the offline removal did not finish"));
}

#[test]
fn every_other_command_still_gets_its_source() {
    let machine = FakeMachine::new();
    let args = client(&["override", "remove"]);
    let error = run_client(&args, &machine, |_, _| Err(CliError::ServiceNotRunning)).unwrap_err();
    assert!(matches!(error, CliError::ServiceNotRunning), "{error:?}");
    assert!(machine.asked().is_empty());
}

#[test]
fn the_usage_text_lists_the_new_forms_within_100_columns() {
    for part in [
        "\n  override remove --offline [--all] [--yes]\n",
        "the one command that changes something\n                     without the service",
        "needs an elevated administrator terminal; no --gpu,\n                     no --direct, no \
         --json",
        "Without --yes it only reads",
        "With --all it deletes every\n                     romOverride value of every NVIDIA \
         adapter, another tool's included,\n                     after saving them all to a file",
        "register it for Safe Mode",
        "remove GPUTuner's override values, the registration,\n                     the Safe Mode \
         registration",
        "whether it is registered for Safe Mode",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

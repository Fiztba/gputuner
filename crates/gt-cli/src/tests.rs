//! Tests of how the command line is read.

use super::*;

fn parsed(words: &[&str]) -> Result<Invocation, String> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    parse(&args).map_err(|e| e.to_string())
}

fn client(words: &[&str]) -> Args {
    match parsed(words).unwrap() {
        Invocation::Client(args) => args,
        other => panic!("{other:?}"),
    }
}

fn command(words: &[&str]) -> Command {
    client(words).command
}

#[test]
fn watts_become_exact_milliwatts_within_the_accepted_range() {
    assert_eq!(parse_watts("330"), Some(330_000));
    assert_eq!(parse_watts("20"), Some(20_000));
    assert_eq!(parse_watts("1000"), Some(1_000_000));
    assert_eq!(parse_watts("1000.000"), Some(1_000_000));
    assert_eq!(parse_watts("99.999"), Some(99_999));
    assert_eq!(parse_watts("230.5"), Some(230_500));
    assert_eq!(parse_watts("0330"), Some(330_000));
    let bad = [
        "", "0", "19", "19.999", "1000.001", "1001", "330W", "-330", "+330", "3e2", "330.",
        ".5", "1.2345", "330000", "99999999999", "abc", "33 0",
    ];
    for text in bad {
        assert_eq!(parse_watts(text), None, "{text}");
    }
}

#[test]
fn adapter_actions_parse() {
    assert_eq!(command(&["adapter"]), Command::Adapter(AdapterAction::Show));
    assert_eq!(command(&["adapter", "clear"]), Command::Adapter(AdapterAction::Clear));
    assert_eq!(
        command(&["adapter", "set", "330"]),
        Command::Adapter(AdapterAction::Set(330_000))
    );
    let args = client(&["--direct", "adapter", "set", "230.5", "--json"]);
    assert_eq!(args.command, Command::Adapter(AdapterAction::Set(230_500)));
    assert!(args.json && args.direct);
    let plain = client(&["adapter"]);
    assert!(!plain.json && !plain.direct);
}

#[test]
fn bad_adapter_arguments_are_usage_errors() {
    let error = |words: &[&str]| parsed(words).unwrap_err();
    assert!(error(&["adapter", "set"]).contains("needs the adapter's rating in watts"));
    assert!(error(&["adapter", "set", "5"]).contains("between 20 and 1000"));
    assert!(error(&["adapter", "set", "330000"]).contains("'330000' is not an adapter rating"));
    assert!(error(&["adapter", "set", "330", "x"]).contains("too many arguments"));
    assert!(error(&["adapter", "clear", "x"]).contains("too many arguments"));
    assert!(error(&["adapter", "show"]).contains("unknown adapter action 'show'"));
    assert!(error(&["adapter", "--force"]).contains("unknown option"));
}

#[test]
fn existing_commands_still_parse() {
    assert_eq!(command(&["status"]), Command::Status);
    assert_eq!(command(&["monitor", "5"]), Command::Monitor(5));
    assert_eq!(command(&["baseline"]), Command::Baseline);
    assert_eq!(command(&["report"]), Command::Report);
    assert_eq!(parsed(&["--help"]), Ok(Invocation::Help));
    assert!(parsed(&[]).unwrap_err().contains("no command given"));
    assert!(parsed(&["monitor", "0"]).unwrap_err().contains("not a duration"));
    assert!(parsed(&["status", "x"]).unwrap_err().contains("too many arguments"));
    assert!(parsed(&["overclock"]).unwrap_err().contains("unknown command 'overclock'"));
}

#[test]
fn only_changing_the_adapter_rating_needs_the_configure_level() {
    assert!(command(&["adapter", "set", "330"]).needs_configure());
    assert!(command(&["adapter", "clear"]).needs_configure());
    // The `tune` commands are in `tune/parse_tests.rs`: they need `tune`.
    let others: [&[&str]; 8] = [
        &["adapter"],
        &["status"],
        &["baseline"],
        &["report"],
        &["monitor", "5"],
        &["tune"],
        &["tune", "set", "temp-limit", "80"],
        &["tune", "revert"],
    ];
    for words in others {
        assert!(!command(words).needs_configure(), "{words:?}");
    }
}

#[test]
fn service_actions_parse() {
    use service::Action;
    let service = |words: &[&str]| match parsed(words).unwrap() {
        Invocation::Service(action) => action,
        other => panic!("{other:?}"),
    };
    assert_eq!(service(&["service", "status"]), Action::Status { json: false });
    assert_eq!(service(&["service", "status", "--json"]), Action::Status { json: true });
    assert_eq!(service(&["--json", "service", "status"]), Action::Status { json: true });
    assert_eq!(service(&["service", "stage"]), Action::Stage { json: false, from: None });
    assert_eq!(service(&["service", "stage", "--json"]), Action::Stage { json: true, from: None });
    let from = || Some(std::path::PathBuf::from(r"C:\Builds\new one"));
    assert_eq!(
        service(&["service", "stage", "--from", r"C:\Builds\new one"]),
        Action::Stage { json: false, from: from() }
    );
    assert_eq!(
        service(&["service", "stage", r"--from=C:\Builds\new one", "--json"]),
        Action::Stage { json: true, from: from() }
    );
    // It belongs to stage alone, and needs its folder.
    for wrong in [
        &["service", "install", "--from", "x"][..],
        &["status", "--from", "x"],
        &["service", "stage", "--from"],
        &["service", "stage", "--from="],
    ] {
        let args: Vec<String> = wrong.iter().map(|word| (*word).to_owned()).collect();
        assert!(matches!(parse(&args), Err(CliError::Usage(_))), "{wrong:?}");
    }
    assert_eq!(service(&["service", "install"]), Action::Install);
    assert_eq!(
        service(&["service", "uninstall"]),
        Action::Uninstall { at_restart: false, reload_driver: false }
    );
    assert_eq!(
        service(&["service", "uninstall", "--at-restart"]),
        Action::Uninstall { at_restart: true, reload_driver: false }
    );
    assert_eq!(
        service(&["--at-restart", "service", "uninstall"]),
        Action::Uninstall { at_restart: true, reload_driver: false }
    );
    // It belongs to uninstall alone.
    for wrong in [
        &["service", "install", "--at-restart"][..],
        &["service", "stage", "--at-restart"],
        &["service", "status", "--at-restart"],
        &["service", "--at-restart"],
        &["status", "--at-restart"],
    ] {
        let args: Vec<String> = wrong.iter().map(|word| (*word).to_owned()).collect();
        match parse(&args) {
            Err(CliError::Usage(message)) => {
                assert!(message.contains("--at-restart applies only to"), "{wrong:?}: {message}");
            }
            other => panic!("{wrong:?}: {other:?}"),
        }
    }
    assert_eq!(service(&["service", "start"]), Action::Start);
    assert_eq!(service(&["service", "stop"]), Action::Stop);
    assert_eq!(parsed(&["service", "--help"]), Ok(Invocation::Help));
}

#[test]
fn reload_driver_and_will_reload_parse_on_uninstall_alone() {
    use service::Action;
    let service = |words: &[&str]| match parsed(words).unwrap() {
        Invocation::Service(action) => action,
        other => panic!("{other:?}"),
    };
    let both = Action::Uninstall { at_restart: true, reload_driver: true };
    for words in [
        &["service", "uninstall", "--at-restart", "--reload-driver"][..],
        &["service", "uninstall", "--reload-driver", "--at-restart"],
        &["--reload-driver", "service", "--at-restart", "uninstall"],
    ] {
        assert_eq!(service(words), both, "{words:?}");
    }
    assert_eq!(
        service(&["service", "uninstall", "--reload-driver"]),
        Action::Uninstall { at_restart: false, reload_driver: true }
    );
    assert_eq!(service(&["service", "uninstall", "--will-reload"]), Action::WillReload);
    assert_eq!(service(&["--will-reload", "service", "uninstall"]), Action::WillReload);
    // `--will-reload` only reads: beside an option that changes something it
    // is refused, wrong usage, so that nothing is changed.
    for words in [
        &["service", "uninstall", "--will-reload", "--reload-driver"][..],
        &["service", "uninstall", "--at-restart", "--will-reload"],
        &["service", "uninstall", "--will-reload", "--at-restart", "--reload-driver"],
    ] {
        let message = parsed(words).unwrap_err();
        assert_eq!(
            message,
            "--will-reload only reads and changes nothing, so it cannot be combined with \
             --at-restart or --reload-driver"
        );
    }
    // Both belong to uninstall alone.
    for (option, words) in [
        ("--reload-driver", &["service", "install", "--reload-driver"][..]),
        ("--reload-driver", &["service", "stop", "--reload-driver"]),
        ("--reload-driver", &["override", "remove", "--reload-driver"]),
        ("--will-reload", &["service", "status", "--will-reload"]),
        ("--will-reload", &["service", "--will-reload"]),
        ("--will-reload", &["status", "--will-reload"]),
    ] {
        let message = parsed(words).unwrap_err();
        assert!(
            message.contains(&format!("{option} applies only to 'service uninstall'")),
            "{words:?}: {message}"
        );
    }
    let message = parsed(&["service", "uninstall", "--will-reload", "--json"]).unwrap_err();
    assert!(message.contains("only available for 'service status'"), "{message}");
    // A usage error is exit code 2, which a caller of `--will-reload` takes
    // as "cannot be told": nothing else of it can mean 0 or 1.
    let args: Vec<String> = ["service", "uninstall", "--will-reload", "--at-restart"]
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
    assert_eq!(failure_code(&parse(&args).unwrap_err()), 2);
}

#[test]
fn bad_service_arguments_are_usage_errors() {
    let error = |words: &[&str]| parsed(words).unwrap_err();
    assert!(error(&["service"]).contains("service needs an action: status, stage, install"));
    assert!(error(&["service", "remove"]).contains("unknown service action 'remove'"));
    assert!(error(&["service", "install", "now"]).contains("too many arguments"));
    assert!(error(&["service", "stage", "now"]).contains("too many arguments"));
    assert!(error(&["service", "status", "x"]).contains("too many arguments"));
    for action in ["install", "uninstall", "start", "stop"] {
        let refused = error(&["service", action, "--json"]);
        assert!(refused.contains("only available for 'service status'"), "{refused}");
    }
    assert!(error(&["service", "status", "--direct"]).contains("--direct does not apply"));
    assert!(error(&["service", "install", "--force"]).contains("unknown option"));
    // `service` is a command of its own, not an argument of another one.
    assert!(error(&["status", "service"]).contains("too many arguments"));
}

#[test]
fn the_usage_text_lists_the_service_actions_and_the_exit_codes() {
    for part in [
        "service status",
        "service stage",
        "SHA-256",
        "service install",
        "SYSTEM or Administrators own and nobody else can write",
        "service uninstall",
        "--at-restart",
        "service uninstall [--at-restart] [--reload-driver]",
        "service uninstall --will-reload",
        "Installed apps",
        "service start",
        "service stop",
        "administrator terminal",
        "3 administrator rights needed",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text");
    }
}

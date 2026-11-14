//! Tests of how the `profile` commands are read from the command line, and
//! of where each is sent: everything but the list goes to the service at
//! the impersonation level, or nowhere.

use std::cell::Cell;

use super::*;
use crate::tune::tests::Fake;
use crate::{open_with, parse as parse_line, pipe, Command, Invocation, USAGE};

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    parse_line(&args)
}

fn command(words: &[&str]) -> Command {
    match parsed(words) {
        Ok(Invocation::Client(args)) => args.command,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn profiled(words: &[&str]) -> ProfileCommand {
    match command(words) {
        Command::Profile(profile) => profile,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn usage_error(words: &[&str]) -> String {
    match parsed(words) {
        Err(CliError::Usage(message)) => message,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn of(action: Action, gpu: Option<&str>) -> ProfileCommand {
    ProfileCommand { action, gpu: gpu.map(str::to_owned) }
}

fn save(name: &str, degrees: i32) -> Action {
    let values = TuningValues { gpu_temp_limit_mc: Some(degrees * 1000) };
    Action::Save { name: name.to_owned(), values }
}

/// One of each command that changes something.
const CHANGES: [&[&str]; 5] = [
    &["profile", "save", "Quiet", "--temp-limit", "80"],
    &["profile", "apply", "Quiet"],
    &["profile", "keep"],
    &["profile", "delete", "Quiet"],
    &["profile", "at-start", "Quiet", "on"],
];

#[test]
fn the_profile_commands_parse() {
    assert_eq!(profiled(&["profile"]), of(Action::List, None));
    assert_eq!(profiled(&["profile", "--gpu", "g1"]), of(Action::List, Some("g1")));
    assert_eq!(profiled(CHANGES[0]), of(save("Quiet", 80), None));
    assert_eq!(
        profiled(&["profile", "save", "--temp-limit=82", "Late night", "--gpu=g1"]),
        of(save("Late night", 82), Some("g1"))
    );
    // The name is taken trimmed, as the service stores it.
    assert_eq!(
        profiled(&["--temp-limit", "80", "profile", "save", "  Quiet "]),
        of(save("Quiet", 80), None)
    );
    assert_eq!(profiled(CHANGES[1]), of(Action::Apply("Quiet".into()), None));
    assert_eq!(profiled(CHANGES[2]), of(Action::Keep, None));
    assert_eq!(profiled(&["profile", "keep", "--gpu", "g1"]), of(Action::Keep, Some("g1")));
    assert_eq!(profiled(CHANGES[3]), of(Action::Delete("Quiet".into()), None));
    let on = Action::AtStart { name: "Quiet".into(), on: true };
    assert_eq!(profiled(CHANGES[4]), of(on, None));
    let off = Action::AtStart { name: "quiet".into(), on: false };
    assert_eq!(profiled(&["profile", "at-start", "quiet", "off"]), of(off, None));
    match parsed(&["profile", "--json", "--direct"]) {
        Ok(Invocation::Client(args)) => assert!(args.json && args.direct),
        other => panic!("{other:?}"),
    }
}

#[test]
fn bad_profile_arguments_are_usage_errors() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
    };
    said(&["profile", "save"], "profile save needs a name and --temp-limit <degrees C>");
    said(&["profile", "save", "Quiet"], "profile save needs the values to store: --temp-limit");
    said(&["profile", "save", "Quiet", "--temp-limit", "80.5"], "'80.5' is not a temperature");
    said(&["profile", "save", "Quiet", "--temp-limit"], "--temp-limit needs the limit");
    said(&["profile", "save", "Quiet", "--temp-limit", "-5"], "--temp-limit needs the limit");
    let twice = ["profile", "save", "Q", "--temp-limit", "80", "--temp-limit=81"];
    said(&twice, "--temp-limit was given more than once");
    said(&["profile", "save", "Quiet", "Two", "--temp-limit", "80"], "too many arguments");
    said(&["profile", "save", "Quiet", "Two", "--temp-limit", "80"], "goes in quotes");
    said(&["profile", "save", "   ", "--temp-limit", "80"], "a profile needs a name");
    let long = "x".repeat(65);
    said(&["profile", "save", &long, "--temp-limit", "80"], "at most 64");
    said(&["profile", "apply", "a\tb"], "control characters");
    said(&["profile", "apply"], "profile apply needs a profile's name");
    said(&["profile", "delete"], "profile delete needs a profile's name");
    said(&["profile", "at-start"], "profile at-start needs a profile's name");
    said(&["profile", "at-start", "Quiet"], "needs on or off after the name");
    said(&["profile", "at-start", "Quiet", "yes"], "'yes' is not on or off");
    said(&["profile", "keep", "Quiet"], "too many arguments for 'profile keep'");
    said(&["profile", "apply", "Quiet", "now"], "too many arguments for 'profile apply'");
    said(&["profile", "rename", "Quiet"], "unknown profile action 'rename'");
    // `--temp-limit` belongs to `profile save` alone.
    said(&["profile", "apply", "Quiet", "--temp-limit", "80"], "only to 'profile save'");
    said(&["tune", "--temp-limit", "80"], "only to 'profile save'");
    said(&["status", "--temp-limit=80"], "only to 'profile save'");
}

#[test]
fn the_usage_text_lists_the_profile_commands() {
    for part in [
        "\n  profile            the stored profiles",
        "\n  profile save <name> --temp-limit <degrees C>\n",
        "\n  profile apply <name>\n",
        "\n  profile keep ",
        "\n  profile at-start <name> on|off\n",
        "\n  profile delete <name>\n",
        "Every profile command but the list needs the service",
        "without regard to case",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

/// The level asked for, whether the engine was started, and the source.
type Routed = (Option<pipe::Level>, bool, Result<&'static str, CliError>);

/// What `open_with` did: the level it asked the service at, whether it
/// started the in-process engine, and the source it came to.
fn route(direct: bool, command: &Command, service_runs: bool) -> Routed {
    let (level, engine_started) = (Cell::new(None), Cell::new(false));
    let opened = open_with(
        direct,
        command,
        |asked| {
            level.set(Some(asked));
            if service_runs {
                Ok(Box::new(Fake::service()))
            } else {
                Err(CliError::ServiceNotRunning)
            }
        },
        || {
            engine_started.set(true);
            let mut engine = Fake::service();
            engine.name = crate::source::DIRECT;
            Ok(Box::new(engine))
        },
    );
    (level.get(), engine_started.get(), opened.map(|source| source.name()))
}

#[test]
fn every_change_refuses_direct_mode_and_never_falls_back_to_the_engine() {
    let impersonation = Some(pipe::Level::Impersonation);
    for words in CHANGES {
        let command = command(words);
        let typed = words[..2].join(" ");
        for service_runs in [true, false] {
            // `--direct`: refused before anything is connected or started.
            let (level, started, source) = route(true, &command, service_runs);
            let refused = source.unwrap_err();
            assert!(
                matches!(&refused, CliError::ProfilesNeedService(c) if *c == typed),
                "{words:?}: {refused:?}"
            );
            assert_eq!((level, started), (None, false), "{words:?}");
        }
        // No service: refused, after asking at the level `tune` needs.
        let (level, started, source) = route(false, &command, false);
        assert!(matches!(source, Err(CliError::ProfilesNeedService(_))), "{words:?}");
        assert_eq!((level, started), (impersonation, false), "{words:?}");
        // With the service, the service answers, at the impersonation level.
        let (level, started, source) = route(false, &command, true);
        assert_eq!(source.unwrap(), "service");
        assert_eq!((level, started), (impersonation, false), "{words:?}");
        let text = CliError::ProfilesNeedService(command_name(&command)).to_string();
        assert!(text.starts_with(&format!("'{typed}' needs the installed GPUTuner service")));
        for part in ["gputuner service install", "administrator terminal", "gputuner profile"] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        assert!(!text.contains("  ") && text.lines().count() == 1, "{text}");
    }
    // The protocol says the same of the methods they call.
    for method in [Method::PutProfile, Method::DeleteProfile, Method::Keep, Method::Apply] {
        assert_eq!(method.access(), gt_ipc::Access::Tune, "{}", method.name());
    }
    assert_eq!(Method::ListProfiles.access(), gt_ipc::Access::Read);
}

fn command_name(command: &Command) -> &'static str {
    match command {
        Command::Profile(profile) => profile.action.command(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_list_only_identifies_the_caller_and_works_without_the_service() {
    let list = command(&["profile"]);
    let identification = Some(pipe::Level::Identification);
    let (level, started, source) = route(false, &list, true);
    assert_eq!((level, started, source.unwrap()), (identification, false, "service"));
    let (level, started, source) = route(false, &list, false);
    assert_eq!((level, started, source.unwrap()), (identification, true, "direct"));
    let (level, started, source) = route(true, &list, true);
    assert_eq!((level, started, source.unwrap()), (None, true, "direct"));
}

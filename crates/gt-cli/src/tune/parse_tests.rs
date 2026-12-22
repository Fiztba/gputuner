//! Tests of how the `tune` commands are read from the command line, and of
//! where each is sent: `set` and `revert` go to the service or nowhere.

use std::cell::Cell;

use super::tests::{limit, tune, Fake};
use super::words::parse_degrees;
use super::*;
use crate::{open_with, parse, pipe, Args, Command, Invocation, USAGE};

pub(super) fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    parse(&args)
}

fn client(words: &[&str]) -> Args {
    match parsed(words) {
        Ok(Invocation::Client(args)) => args,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn command(words: &[&str]) -> Command {
    client(words).command
}

pub(super) fn tuned(words: &[&str]) -> Tune {
    match command(words) {
        Command::Tune(tune) => tune,
        other => panic!("{words:?}: {other:?}"),
    }
}

/// The message of the usage error `words` end in.
pub(super) fn usage_error(words: &[&str]) -> String {
    match parsed(words) {
        Err(CliError::Usage(message)) => message,
        other => panic!("{words:?}: {other:?}"),
    }
}

const SET: &[&str] = &["tune", "set", "temp-limit", "80"];
const REVERT: &[&str] = &["tune", "revert"];

#[test]
fn the_tune_commands_parse() {
    assert_eq!(tuned(&["tune"]), tune(Action::Show, None));
    assert_eq!(tuned(&["tune", "--gpu", "g1"]), tune(Action::Show, Some("g1")));
    assert_eq!(tuned(SET), tune(limit(80), None));
    assert_eq!(tuned(REVERT), tune(Action::Revert, None));
    // The option may stand anywhere, and may be written with `=`.
    let named = tune(limit(80), Some("pci-10de-2860-0100"));
    assert_eq!(tuned(&["tune", "set", "temp-limit", "80", "--gpu", "pci-10de-2860-0100"]), named);
    assert_eq!(tuned(&["--gpu", "pci-10de-2860-0100", "tune", "set", "temp-limit", "80"]), named);
    assert_eq!(tuned(&["tune", "set", "--gpu=pci-10de-2860-0100", "temp-limit", "80"]), named);
    assert_eq!(tuned(&["tune", "--gpu=g1", "revert"]), tune(Action::Revert, Some("g1")));
    // A GPU id is taken as it is, even one that reads like a command.
    assert_eq!(tuned(&["tune", "--gpu", "help"]), tune(Action::Show, Some("help")));
    let args = client(&["--direct", "tune", "--json", "--gpu", "g1"]);
    assert!(args.json && args.direct);
    assert_eq!(args.command, Command::Tune(tune(Action::Show, Some("g1"))));
    let plain = client(SET);
    assert!(!plain.json && !plain.direct);
    // Degrees as typed become exactly that many milli-degrees.
    let sent = TuningValues { gpu_temp_limit_mc: Some(87_000), ..TuningValues::default() };
    assert_eq!(tuned(&["tune", "set", "temp-limit", "87"]).action, Action::Set(sent));
}

#[test]
fn a_limit_is_whole_degrees_and_nothing_else() {
    assert_eq!(parse_degrees("80"), Some(80_000));
    assert_eq!(parse_degrees("75"), Some(75_000));
    assert_eq!(parse_degrees("087"), Some(87_000));
    // No range is built in: the GPU reports it and the service judges by it.
    assert_eq!(parse_degrees("0"), Some(0));
    assert_eq!(parse_degrees("300"), Some(300_000));
    // The most degrees that fit in the milli-degrees of the wire.
    assert_eq!(parse_degrees("2147483"), Some(2_147_483_000));
    let bad = [
        "", "80.5", "80.0", "80.", ".5", "80C", "80 C", "+80", "-80", "8e1", "0x50", "eighty",
        " 80", "80 ", "2147484", "८०",
    ];
    for text in bad {
        assert_eq!(parse_degrees(text), None, "{text:?}");
    }
    assert_eq!(parse_degrees("99999999999"), None);
}

#[test]
fn bad_tune_arguments_are_usage_errors() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
    };
    said(&["tune", "set"], "tune set needs a control and its value");
    let controls = "temp-limit <degrees C>, power-limit <watts>, core-current <amperes>, \
                    input-current <amperes>, memory-current <amperes>, platform-budget <watts>";
    said(&["tune", "set"], controls);
    said(&["tune", "set", "temp-limit"], "tune set temp-limit needs the limit in whole degrees C");
    for degrees in ["80.5", "80.0", "80C", "+80", "eighty", "99999999999"] {
        let part = format!("'{degrees}' is not a temperature limit in whole degrees C");
        said(&["tune", "set", "temp-limit", degrees], &part);
        said(&["tune", "set", "temp-limit", degrees], "gputuner tune set temp-limit 80");
    }
    // A sign makes it an option, and no such option exists.
    said(&["tune", "set", "temp-limit", "-5"], "unknown option '-5'");
    let two_values = ["tune", "set", "temp-limit", "80", "90"];
    said(&two_values, "too many arguments for 'tune set temp-limit'");
    said(&["tune", "set", "80"], "unknown control '80'");
    said(&["tune", "apply"], "unknown tune action 'apply'");
    said(&["tune", "80"], "unknown tune action '80'");
    said(&["tune", "revert", "now"], "too many arguments for 'tune revert'");
    said(&["tune", "--force"], "unknown option '--force'");
    // `--gpu` needs a value, is given once, and belongs to `tune` alone.
    said(&["tune", "--gpu"], "--gpu needs a GPU id");
    said(&["tune", "--gpu", "--json"], "--gpu needs a GPU id");
    said(&["tune", "--gpu="], "--gpu needs a GPU id");
    said(&["tune", "--gpu", "g1", "--gpu", "g2"], "--gpu was given more than once");
    said(&["tune", "--gpu=g1", "revert", "--gpu", "g1"], "--gpu was given more than once");
    said(&["status", "--gpu", "g1"], "--gpu applies only to the 'tune', 'profile', 'policies', 'override' and 'test' commands");
    said(&["adapter", "set", "330", "--gpu=g1"], "--gpu applies only to the 'tune', 'profile', 'policies', 'override' and 'test' commands");
    said(&["service", "status", "--gpu", "g1"], "--gpu applies only to the 'tune', 'profile', 'policies', 'override' and 'test' commands");
    // `tune` is a command of its own, not an argument of another one.
    said(&["status", "tune"], "too many arguments");
}

#[test]
fn the_usage_text_lists_the_tune_commands_and_the_gpu_option() {
    for part in [
        "\n  tune               the controls of every GPU",
        "\n  tune set temp-limit <degrees C>\n",
        "whole degrees C",
        "\n  tune set power-limit <watts>\n",
        "\n  tune set core-current <amperes>\n",
        "set the core rail current limit, in amperes (up to three decimals: 180,",
        "\n  tune set input-current <amperes>\n",
        "set the input current limit, in amperes",
        "\n  tune set memory-current <amperes>\n",
        "set the memory rail current limit, in amperes",
        "\n  tune set platform-budget <watts>\n",
        "up to three decimals",
        "Several go in one command, in any order, and are checked and applied",
        "\n                     tune set power-limit 150 core-current 180 input-current 12\n",
        "\n  tune revert        put back what was there before",
        "needs the service",
        "\n  --gpu <id> the GPU a tune, profile, policies or override command is about",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

#[test]
fn only_set_and_revert_among_the_tune_commands_need_the_service() {
    let needs = |words: &[&str]| command(words).without_service();
    assert!(matches!(needs(SET), Some(CliError::TuningNeedsService("tune set"))));
    assert!(matches!(needs(REVERT), Some(CliError::TuningNeedsService("tune revert"))));
    assert!(matches!(needs(&["adapter", "set", "330"]), Some(CliError::NeedsService(_))));
    assert!(matches!(needs(&["adapter", "clear"]), Some(CliError::NeedsService(_))));
    let reading: [&[&str]; 7] = [
        &["tune"],
        &["tune", "--gpu", "g1"],
        &["adapter"],
        &["status"],
        &["baseline"],
        &["report"],
        &["monitor", "5"],
    ];
    for words in reading {
        assert!(needs(words).is_none(), "{words:?}");
    }
    // The protocol says the same of the methods these commands call.
    assert_eq!(Method::Apply.access(), gt_ipc::Access::Tune);
    assert_eq!(Method::Revert.access(), gt_ipc::Access::Tune);
    assert_eq!(Method::GetControls.access(), gt_ipc::Access::Read);
    assert_eq!(Method::GetTuningState.access(), gt_ipc::Access::Read);
    // What they say without the service: where to get it, and how to look.
    for words in [SET, REVERT] {
        let text = needs(words).unwrap().to_string();
        let start = format!("'{}' needs the installed GPUTuner service", words[..2].join(" "));
        assert!(text.starts_with(&start), "{text}");
        for part in ["gputuner service install", "administrator terminal", "gputuner --direct tune"]
        {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        assert!(!text.contains("  ") && text.lines().count() == 1, "{text}");
    }
}

/// What `open_with` did for a command: the level it asked the service at,
/// whether it started the in-process engine, and the source it came to.
struct Routed {
    level: Option<pipe::Level>,
    engine_started: bool,
    source: Result<&'static str, CliError>,
}

/// Opens a source for `command` with a service that runs, or does not, and
/// an in-process engine that always starts. Both are fakes.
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
    Routed {
        level: level.get(),
        engine_started: engine_started.get(),
        source: opened.map(|source| source.name()),
    }
}

#[test]
fn set_and_revert_refuse_direct_mode_before_anything_is_connected_or_started() {
    for words in [SET, REVERT] {
        for service_runs in [true, false] {
            let routed = route(true, &command(words), service_runs);
            let refused = routed.source.unwrap_err();
            assert!(matches!(refused, CliError::TuningNeedsService(_)), "{refused:?}");
            assert_eq!((routed.level, routed.engine_started), (None, false), "{words:?}");
        }
    }
}

#[test]
fn without_a_service_set_and_revert_say_that_tuning_needs_it_and_never_fall_back() {
    let impersonation = Some(pipe::Level::Impersonation);
    for words in [SET, REVERT] {
        let routed = route(false, &command(words), false);
        let refused = routed.source.unwrap_err();
        assert!(matches!(refused, CliError::TuningNeedsService(_)), "{refused:?}");
        // The service was asked for, at the level `tune` needs, and the
        // in-process engine was not started in its place.
        assert_eq!((routed.level, routed.engine_started), (impersonation, false), "{words:?}");
        // With the service, they are the service's to answer.
        let routed = route(false, &command(words), true);
        assert_eq!(routed.source.unwrap(), "service");
        assert_eq!((routed.level, routed.engine_started), (impersonation, false), "{words:?}");
    }
}

#[test]
fn showing_only_identifies_the_caller_and_works_without_the_service() {
    let identification = Some(pipe::Level::Identification);
    for words in [&["tune"][..], &["tune", "--gpu", "g1"]] {
        let show = command(words);
        let routed = route(false, &show, true);
        assert_eq!(routed.source.unwrap(), "service");
        assert_eq!((routed.level, routed.engine_started), (identification, false));
        // No service: the in-process engine answers.
        let routed = route(false, &show, false);
        assert_eq!(routed.source.unwrap(), "direct");
        assert_eq!((routed.level, routed.engine_started), (identification, true));
        // `--direct`: the service is not even looked for.
        let routed = route(true, &show, true);
        assert_eq!(routed.source.unwrap(), "direct");
        assert_eq!((routed.level, routed.engine_started), (None, true));
    }
}

#[test]
fn a_pipe_that_is_not_the_services_is_never_answered_by_starting_the_engine() {
    for words in [&["tune"][..], SET, REVERT] {
        let opened = open_with(
            false,
            &command(words),
            |_| {
                Err(CliError::UntrustedPipe {
                    owner: "S-1-5-21-1-2-3-1002".to_owned(),
                    server: "process 4321".to_owned(),
                })
            },
            || panic!("the in-process engine must not be started"),
        );
        assert!(matches!(opened, Err(CliError::UntrustedPipe { .. })), "{words:?}");
    }
}

//! How the `cpu-cap` commands are read from the command line, each usage
//! error, where each form is sent (`set` and `clear` to the service or
//! nowhere), what `--direct` says, and the usage text.

use std::cell::Cell;

use super::*;
use crate::tune::tests::Fake;
use crate::{check_rights, open_with, parse as parse_line, pipe, Args, Command, Invocation, USAGE};

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    parse_line(&args)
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

fn usage_error(words: &[&str]) -> String {
    match parsed(words) {
        Err(CliError::Usage(message)) => message,
        other => panic!("{words:?}: {other:?}"),
    }
}

const SHOW_WORDS: &[&str] = &["cpu-cap"];
const SET_WORDS: &[&str] = &["cpu-cap", "set", "3000"];
const CLEAR_WORDS: &[&str] = &["cpu-cap", "clear"];

#[test]
fn the_cpu_cap_commands_parse() {
    assert_eq!(command(SHOW_WORDS), Command::CpuCap(Action::Show));
    assert_eq!(command(SET_WORDS), Command::CpuCap(Action::Set(3000)));
    assert_eq!(command(CLEAR_WORDS), Command::CpuCap(Action::Clear));
    let args = client(&["--direct", "cpu-cap", "--json"]);
    assert!(args.json && args.direct);
    assert_eq!(args.command, Command::CpuCap(Action::Show));
    let args = client(&["cpu-cap", "set", "2600", "--json"]);
    assert!(args.json && !args.direct);
    assert_eq!(args.command, Command::CpuCap(Action::Set(2600)));
    assert!(client(&["--json", "cpu-cap", "clear"]).json);
}

#[test]
fn a_limit_for_each_group_parses_and_each_mistake_is_a_usage_error() {
    use gt_core::cpu_cap::CoreGroupKind::{All, Efficiency, Middle, Performance};
    let groups = |words: &[&str]| command(&[&["cpu-cap", "set"], words].concat());
    assert_eq!(
        groups(&["performance", "4500", "efficiency", "3000"]),
        Command::CpuCap(Action::SetGroups(vec![(Performance, Some(4500)), (Efficiency, Some(3000))]))
    );
    assert_eq!(
        groups(&["Middle", "none", "efficiency", "NONE"]),
        Command::CpuCap(Action::SetGroups(vec![(Middle, None), (Efficiency, None)]))
    );
    assert_eq!(groups(&["all", "3000"]), Command::CpuCap(Action::SetGroups(vec![(All, Some(3000))])));
    assert!(command(&["cpu-cap", "set", "efficiency", "3000"]).without_service().is_some());
    let said = |words: &[&str], part: &str| {
        let message = usage_error(&[&["cpu-cap", "set"], words].concat());
        assert!(message.contains(part), "{words:?}: {message}");
    };
    said(&["performance"], "'performance' needs a limit in MHz, or none");
    said(&["performance", "fast"], "'fast' is not a whole number of megahertz");
    said(&["performance", "4500", "big", "3000"], "'big' is not a group of cores");
    said(&["performance", "4500", "performance", "3000"], "'performance' is named twice");
    said(&["efficiency", "3000", "efficiency"], "'efficiency' is named twice");
}

#[test]
fn a_cap_is_a_whole_number_of_megahertz_and_the_service_judges_the_rest() {
    // Numbers outside the range are the service's to refuse, with its sentence.
    for (typed, mhz) in [("3000", 3000), ("0", 0), ("950", 950), ("3050", 3050), ("03000", 3000)] {
        assert_eq!(parse_mhz(typed), Some(mhz), "{typed}");
    }
    assert_eq!(parse_mhz("4294967295"), Some(u32::MAX));
    for typed in [
        "", "3000.0", "3000.", "3.5", "3000MHz", "3000 MHz", "3 GHz", "+3000", "-3000", "3e3",
        "0x0bb8", "three thousand", " 3000", "3000 ", "4294967296", "३०००",
    ] {
        assert_eq!(parse_mhz(typed), None, "{typed:?}");
    }
}

#[test]
fn bad_cpu_cap_arguments_are_usage_errors() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
        assert_eq!(crate::failure_code(&CliError::Usage(message)), 2);
    };
    said(&["cpu-cap", "set"], "cpu-cap set needs the cap in whole megahertz");
    for typed in ["3000.5", "3000MHz", "3GHz", "+3000", "fast", ""] {
        let part = format!("'{typed}' is not a whole number of megahertz");
        said(&["cpu-cap", "set", typed], &part);
        said(&["cpu-cap", "set", typed], "gputuner cpu-cap set 3000");
    }
    // Digits too many for the wire's number: no frequency either.
    said(&["cpu-cap", "set", "99999999999"], "'99999999999' is too large to be a number of megahertz");
    // A sign makes it an option, and no such option exists.
    said(&["cpu-cap", "set", "-3000"], "unknown option '-3000'");
    said(&["cpu-cap", "set", "3000", "2600"], "too many arguments for 'cpu-cap set'");
    said(&["cpu-cap", "clear", "now"], "too many arguments for 'cpu-cap clear'");
    said(&["cpu-cap", "3000"], "unknown cpu-cap action '3000' (use: set <MHz>, clear)");
    said(&["cpu-cap", "revert"], "unknown cpu-cap action 'revert'");
    // The cap is not a GPU's: `--gpu` does not apply to it.
    said(&["cpu-cap", "--gpu", "g1"], "--gpu applies only to the 'tune', 'profile', 'policies'");
    said(&["cpu-cap", "set", "3000", "--gpu=g1"], "--gpu applies only to");
    // Nor do the options of other commands.
    said(&["cpu-cap", "set", "3000", "--power-limit", "150"], "applies only to 'profile save'");
    said(&["cpu-cap", "--proof"], "--proof");
}

#[test]
fn only_set_and_clear_need_the_service_and_no_form_needs_elevation() {
    let needs = |words: &[&str]| command(words).without_service();
    assert!(needs(SHOW_WORDS).is_none());
    assert!(matches!(needs(SET_WORDS), Some(CliError::CpuCapNeedsService(SET))));
    assert!(matches!(needs(CLEAR_WORDS), Some(CliError::CpuCapNeedsService(CLEAR))));
    for words in [SHOW_WORDS, SET_WORDS, CLEAR_WORDS] {
        let chosen = command(words);
        assert!(!chosen.needs_override() && !chosen.needs_configure(), "{words:?}");
        assert!(!chosen.direct_answers(), "{words:?}");
        // Refused for its rights only at the `override` level, which none needs.
        let checked = check_rights(false, &chosen, || panic!("elevation is not asked"));
        assert!(checked.is_ok(), "{words:?}");
    }
    // The protocol says the same of the methods these commands call.
    assert_eq!(Method::GetCpuCap.access(), gt_ipc::Access::Read);
    assert_eq!(Method::SetCpuCap.access(), gt_ipc::Access::Tune);
    assert_eq!(Method::ClearCpuCap.access(), gt_ipc::Access::Tune);
    // What they say without the service: where to get it, and how to look.
    for (words, typed) in [(SET_WORDS, SET), (CLEAR_WORDS, CLEAR)] {
        let text = needs(words).unwrap().to_string();
        let start = format!("'gputuner {typed}' needs the installed GPUTuner service");
        assert!(text.starts_with(&start), "{text}");
        for part in [
            "--direct (or running without the service) sets no cap",
            "gputuner service install",
            "administrator terminal",
            "gputuner --direct cpu-cap",
        ] {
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
fn direct_mode_refuses_set_and_clear_before_anything_is_connected_or_started() {
    for words in [SET_WORDS, CLEAR_WORDS] {
        for service_runs in [true, false] {
            let routed = route(true, &command(words), service_runs);
            let refused = routed.source.unwrap_err();
            assert!(matches!(refused, CliError::CpuCapNeedsService(_)), "{refused:?}");
            assert_eq!((routed.level, routed.engine_started), (None, false), "{words:?}");
            assert_eq!(crate::failure_code(&refused), 1);
        }
    }
}

#[test]
fn set_and_clear_go_to_the_service_at_the_tune_level_and_never_fall_back() {
    let impersonation = Some(pipe::Level::Impersonation);
    for words in [SET_WORDS, CLEAR_WORDS] {
        let routed = route(false, &command(words), false);
        let refused = routed.source.unwrap_err();
        assert!(matches!(refused, CliError::CpuCapNeedsService(_)), "{refused:?}");
        assert_eq!((routed.level, routed.engine_started), (impersonation, false), "{words:?}");
        let routed = route(false, &command(words), true);
        assert_eq!(routed.source.unwrap(), "service");
        assert_eq!((routed.level, routed.engine_started), (impersonation, false), "{words:?}");
    }
}

#[test]
fn showing_only_identifies_the_caller_and_the_engine_answers_without_the_service() {
    let identification = Some(pipe::Level::Identification);
    let show = command(SHOW_WORDS);
    let routed = route(false, &show, true);
    assert_eq!(routed.source.unwrap(), "service");
    assert_eq!((routed.level, routed.engine_started), (identification, false));
    let routed = route(false, &show, false);
    assert_eq!(routed.source.unwrap(), "direct");
    assert_eq!((routed.level, routed.engine_started), (identification, true));
    let routed = route(true, &show, true);
    assert_eq!(routed.source.unwrap(), "direct");
    assert_eq!((routed.level, routed.engine_started), (None, true));
}

#[test]
fn the_usage_text_lists_the_three_forms_within_100_columns() {
    for part in [
        "\n  cpu-cap            the cap on the processor's frequency on mains, which lowers what the CPU\n",
        "(not a limit in watts)",
        "\n  cpu-cap set <MHz>  cap the processor's frequency on mains, in whole megahertz",
        "GPUTuner only lowers what the plan holds (needs the service)",
        "\n  cpu-cap clear      put back what the power plan held before GPUTuner's first change",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

//! How the `budget` commands are read from the command line, each usage
//! error, where each form is sent (the changes to the service at the
//! `configure` level or nowhere), that a calibration without `--yes` sends
//! nothing, what `--direct` says, and the usage text.

use std::cell::Cell;

use super::*;
use crate::ceiling::offline::OfflineMachine;
use crate::source::Source;
use crate::tune::tests::Fake;
use crate::{
    check_rights, open_with, parse as parse_line, pipe, run_client, Args, Command, Invocation, USAGE,
};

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

const CPU: CalibrationStep = CalibrationStep::CpuMinimum;
const RES: CalibrationStep = CalibrationStep::Reserve;

const SHOW_WORDS: &[&str] = &["budget"];
const CPU_WORDS: &[&str] = &["budget", "calibrate", "cpu-minimum"];
const RESERVE_WORDS: &[&str] = &["budget", "calibrate", "reserve"];
const CPU_YES: &[&str] = &["budget", "calibrate", "cpu-minimum", "--yes"];
const RESERVE_YES: &[&str] = &["budget", "calibrate", "reserve", "--yes"];
const CANCEL_WORDS: &[&str] = &["budget", "cancel"];
const ENTER_WORDS: &[&str] = &["budget", "reserve", "35.5"];
const CLEAR_WORDS: &[&str] = &["budget", "reserve", "clear"];

/// The forms that change something.
const CHANGES: [&[&str]; 5] = [CPU_YES, RESERVE_YES, CANCEL_WORDS, ENTER_WORDS, CLEAR_WORDS];

#[test]
fn the_budget_commands_parse() {
    assert_eq!(command(SHOW_WORDS), Command::Budget(Action::Show));
    assert_eq!(command(CPU_WORDS), Command::Budget(Action::Calibrate { step: CPU, yes: false }));
    assert_eq!(command(RESERVE_WORDS), Command::Budget(Action::Calibrate { step: RES, yes: false }));
    assert_eq!(command(CPU_YES), Command::Budget(Action::Calibrate { step: CPU, yes: true }));
    assert_eq!(command(RESERVE_YES), Command::Budget(Action::Calibrate { step: RES, yes: true }));
    assert_eq!(command(CANCEL_WORDS), Command::Budget(Action::Cancel));
    assert_eq!(command(ENTER_WORDS), Command::Budget(Action::Reserve(Some(35_500))));
    assert_eq!(command(CLEAR_WORDS), Command::Budget(Action::Reserve(None)));
    // `--yes` and `--json` may stand anywhere.
    let args = client(&["--yes", "--json", "budget", "calibrate", "reserve"]);
    assert!(args.json && !args.direct);
    assert_eq!(args.command, Command::Budget(Action::Calibrate { step: RES, yes: true }));
    let args = client(&["--direct", "budget", "--json"]);
    assert!(args.json && args.direct);
    assert_eq!(args.command, Command::Budget(Action::Show));
}

#[test]
fn a_reserve_is_watts_with_at_most_one_decimal_and_the_service_judges_the_rest() {
    for (typed, mw) in [
        ("35", 35_000),
        ("35.5", 35_500),
        ("35.0", 35_000),
        ("0", 0),
        ("1.9", 1_900),
        ("500", 500_000),
        ("035", 35_000),
        ("4294967", 4_294_967_000),
    ] {
        assert_eq!(parse_reserve_watts(typed), Some(mw), "{typed}");
    }
    for typed in [
        "", "35.", ".5", "35.55", "35,5", "35W", "35 W", "+35", "-35", "3e1", "thirty", " 35",
        "4294968", "99999999999", "३५",
    ] {
        assert_eq!(parse_reserve_watts(typed), None, "{typed:?}");
    }
}

#[test]
fn bad_budget_arguments_are_usage_errors() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
        assert_eq!(crate::failure_code(&CliError::Usage(message)), 2);
    };
    said(
        &["budget", "calibrate"],
        "budget calibrate needs the step: cpu-minimum (on mains) or reserve (on battery)",
    );
    said(&["budget", "calibrate", "gpu"], "unknown calibration step 'gpu' (use: cpu-minimum, reserve)");
    said(&["budget", "calibrate", "reserve", "now"], "too many arguments for 'budget calibrate reserve'");
    said(&["budget", "calibrate", "cpu-minimum", "x"], "too many arguments for 'budget calibrate cpu");
    said(&["budget", "cancel", "now"], "too many arguments for 'budget cancel'");
    said(&["budget", "reserve"], "budget reserve needs the reserve in watts, or 'clear'");
    for typed in ["35.55", "35W", "thirty", "35,5", "4294968"] {
        let part = format!("'{typed}' is not a number of watts with at most one decimal");
        said(&["budget", "reserve", typed], &part);
        said(&["budget", "reserve", typed], "gputuner budget reserve 35.5");
    }
    // A sign makes it an option, and no such option exists.
    said(&["budget", "reserve", "-35"], "unknown option '-35'");
    said(&["budget", "reserve", "35", "36"], "too many arguments for 'budget reserve'");
    said(&["budget", "reserve", "clear", "now"], "too many arguments for 'budget reserve'");
    said(&["budget", "measure"], "unknown budget action 'measure' (use: calibrate cpu-minimum");
    // `--yes` belongs to the two calibrations alone.
    for words in [
        &["budget", "--yes"][..],
        &["budget", "cancel", "--yes"],
        &["budget", "reserve", "35", "--yes"],
        &["budget", "reserve", "clear", "--yes"],
    ] {
        assert_eq!(usage_error(words), YES_ONLY, "{words:?}");
    }
    said(&["budget", "calibrate", "reserve", "--yes=1"], "--yes takes no value");
    // The budget is not a GPU's: `--gpu` does not apply to it.
    said(&["budget", "--gpu", "g1"], "--gpu applies only to the 'tune', 'profile', 'policies'");
    // Nor do the options of other commands.
    said(&["budget", "calibrate", "reserve", "--now"], "--now applies only to");
    said(&["budget", "--proof"], "--proof applies only to");
    said(&["budget", "reserve", "35", "--power-limit", "150"], "applies only to 'profile save'");
    said(&["budget", "--force"], "unknown option '--force'");
}

#[test]
fn the_changes_need_the_service_at_the_configure_level_and_no_form_needs_elevation() {
    let needs = |words: &[&str]| command(words).without_service();
    for words in [SHOW_WORDS, CPU_WORDS, RESERVE_WORDS] {
        assert!(needs(words).is_none(), "{words:?}");
        assert!(!command(words).needs_configure(), "{words:?}");
    }
    for (words, typed) in [
        (CPU_YES, CALIBRATE_CPU),
        (RESERVE_YES, CALIBRATE_RESERVE),
        (CANCEL_WORDS, CANCEL),
        (ENTER_WORDS, RESERVE),
        (CLEAR_WORDS, RESERVE),
    ] {
        let chosen = command(words);
        assert!(chosen.needs_configure(), "{words:?}");
        let refused = needs(words).unwrap();
        let named = matches!(refused, CliError::BudgetNeedsService(name) if name == typed);
        assert!(named, "{refused:?}");
        let text = refused.to_string();
        let start = format!("'gputuner {typed}' needs the installed GPUTuner service");
        assert!(text.starts_with(&start), "{text}");
        for part in [
            "stores nothing and runs no calibration",
            "gputuner service install",
            "gputuner --direct budget",
        ] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        assert!(!text.contains("  ") && text.lines().count() == 1, "{text}");
    }
    let all = [SHOW_WORDS, CPU_WORDS, CPU_YES, RESERVE_YES, CANCEL_WORDS, ENTER_WORDS, CLEAR_WORDS];
    for words in all {
        let chosen = command(words);
        assert!(!chosen.needs_override() && !chosen.direct_answers(), "{words:?}");
        let checked = check_rights(false, &chosen, || panic!("elevation is not asked"));
        assert!(checked.is_ok(), "{words:?}");
    }
    // The protocol says the same of the methods these commands call.
    assert_eq!(Method::GetBudget.access(), gt_ipc::Access::Read);
    for method in [Method::StartCalibration, Method::CancelCalibration, Method::SetSystemReserve] {
        assert_eq!(method.access(), gt_ipc::Access::Configure, "{}", method.name());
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
fn direct_mode_refuses_every_change_before_anything_is_connected_or_started() {
    for words in CHANGES {
        for service_runs in [true, false] {
            let routed = route(true, &command(words), service_runs);
            let refused = routed.source.unwrap_err();
            assert!(matches!(refused, CliError::BudgetNeedsService(_)), "{refused:?}");
            assert_eq!((routed.level, routed.engine_started), (None, false), "{words:?}");
            assert_eq!(crate::failure_code(&refused), 1);
        }
    }
}

#[test]
fn the_changes_go_to_the_service_at_the_impersonation_level_and_never_fall_back() {
    let impersonation = Some(pipe::Level::Impersonation);
    for words in CHANGES {
        let routed = route(false, &command(words), false);
        let refused = routed.source.unwrap_err();
        assert!(matches!(refused, CliError::BudgetNeedsService(_)), "{refused:?}");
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

/// An offline machine that no budget command may reach.
struct NoMachine;

impl OfflineMachine for NoMachine {
    fn elevated(&self) -> Option<bool> {
        panic!("a budget command reached the offline machine")
    }
    fn data_dir(&self) -> Result<std::path::PathBuf, String> {
        panic!("a budget command reached the offline machine")
    }
    fn look(&self, _: &std::path::Path) -> crate::ceiling::offline::Look {
        panic!("a budget command reached the offline machine")
    }
    fn remove(&self, _: &std::path::Path, _: bool) -> crate::ceiling::offline::Removal {
        panic!("a budget command reached the offline machine")
    }
}

#[test]
fn a_calibration_without_yes_opens_nothing_and_sends_nothing() {
    for words in [CPU_WORDS, RESERVE_WORDS] {
        for flags in [&[][..], &["--json"], &["--direct"], &["--direct", "--json"]] {
            let mut line = words.to_vec();
            line.extend_from_slice(flags);
            let args = client(&line);
            let open = |_: bool, _: &Command| -> Result<Box<dyn Source>, CliError> {
                panic!("{line:?} opened a source")
            };
            let (printed, complete) = run_client(&args, &NoMachine, open).unwrap();
            assert!(complete);
            let Command::Budget(Action::Calibrate { step, .. }) = args.command else {
                unreachable!()
            };
            if args.json {
                let value: Value = serde_json::from_str(&printed).unwrap();
                assert_eq!(value["started"], false);
                assert_eq!(value["step"], step_wire(step));
            } else {
                assert_eq!(printed, text::before_start(step));
            }
        }
    }
}

#[test]
fn the_usage_text_lists_the_forms_within_100_columns() {
    for part in [
        "\n  budget             the adapter power budget's numbers: the adapter rating, the system reserve,\n",
        "keeping the whole machine within what the",
        "nothing is limited by them yet\n",
        "\n  budget calibrate cpu-minimum [--yes]\n",
        "on mains, about 20 s",
        "\n  budget calibrate reserve [--yes]\n",
        "on\n                     battery (unplug the adapter first), about a minute and a half\n",
        "Without --yes a calibration is not started",
        "Ctrl+C cancels it\n",
        "\n  budget cancel      cancel the calibration under way (needs the service)\n",
        "\n  budget reserve <watts>\n",
        "in watts with at most one decimal",
        "\n  budget reserve clear\n                     forget the stored system reserve (needs the service)\n",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

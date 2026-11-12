//! `gputuner.exe`: command line client. Talks to the service over its pipe, or
//! with `--direct` (or when no service is running) runs the same engine
//! in-process. Every such command only reads, except three kinds that only
//! the service carries out: `adapter set` and `adapter clear` ask it to
//! change its own settings file, and `tune set` and `tune revert` ask it to
//! change a GPU's settings. The in-process engine never changes anything.
//!
//! `gputuner service ...` installs and manages the Windows service. Those
//! actions are dispatched before any connection is made: they never start
//! the in-process engine and never connect as an ordinary client.

mod commands;
mod monitor;
mod pipe;
mod render;
mod service;
mod source;
mod tune;

use std::process::ExitCode;

use source::{CliError, Direct, Source};

const USAGE: &str = "\
Usage: gputuner <command> [--json] [--direct]
       gputuner service <action>

Commands:
  status             system, GPUs, capabilities, limits, baseline trust, latest sample
  monitor <seconds>  watch telemetry, then print power, temperature, clock and limiter summary
  baseline           recorded baseline of every GPU
  report             compatibility report as JSON
  adapter            show the stored power adapter rating
  adapter set <watts>
                     store the rating printed on the adapter's label (20 to 1000 W)
  adapter clear      forget the stored rating
  tune               the controls of every GPU (state, range, step, current, applied) and
                     what is applied to it; --gpu <id> shows one GPU
  tune set temp-limit <degrees C>
                     set the GPU temperature limit, in whole degrees C, at or below the
                     machine's own value (needs the service; with several GPUs, --gpu <id>)
  tune revert        put back what was there before this app's first change (needs the
                     service; with several GPUs, --gpu <id>)

The Windows service (install, uninstall, start and stop need an administrator terminal):
  service status     the registration, the state, who serves the pipe, and whether the
                     folders and the installed programs pass the trust check (--json)
  service install    copy the programs into the program folder, register the service,
                     start it and check that it answers; also the upgrade, safe to repeat
  service uninstall  stop the service, remove the registration and the installed programs;
                     the data folder is kept
  service start      start the installed service
  service stop       stop the installed service

Options:
  --json     machine-readable output
  --direct   read the hardware in-process instead of asking the service
  --gpu <id> the GPU a tune command is about; 'gputuner tune' shows the ids
  --help     show this text

Exit codes: 0 done, 1 failed, 2 wrong usage, 3 administrator rights needed";

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Status,
    Monitor(u64),
    Baseline,
    Report,
    Adapter(AdapterAction),
    Tune(tune::Tune),
}

/// What `adapter` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterAction {
    /// Print the stored rating.
    Show,
    /// Store this rating, in milliwatts.
    Set(u32),
    /// Forget the stored rating.
    Clear,
}

impl Command {
    /// Whether the command asks the service to change its settings, which
    /// the service allows only to a caller it can identify fully (the
    /// `configure` level).
    fn needs_configure(&self) -> bool {
        matches!(self, Self::Adapter(AdapterAction::Set(_) | AdapterAction::Clear))
    }

    /// For a command that only the running service can carry out, what to
    /// say when there is none: `tune set` and `tune revert` change hardware
    /// (the `tune` level), and the `configure` commands change the settings
    /// file. Such a command is sent at the impersonation level, because the
    /// service has to see that the caller holds that level. `None` for a
    /// command that only reads, which the in-process engine can answer too.
    fn without_service(&self) -> Option<CliError> {
        match self {
            Self::Tune(tune) if tune.action.changes_hardware() => {
                Some(CliError::TuningNeedsService(tune.action.command()))
            }
            _ if self.needs_configure() => {
                Some(CliError::NeedsService(source::SETTINGS_COMMANDS.to_owned()))
            }
            _ => None,
        }
    }
}

/// Reads a rating typed in watts ("330", "230.5") as milliwatts. At most
/// three decimals, so the value is exact; no sign and no unit suffix. `None`
/// when it is not such a number or lies outside the accepted input range.
fn parse_watts(text: &str) -> Option<u32> {
    let (whole, fraction) = match text.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (text, ""),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) || fraction.len() > 3 {
        return None;
    }
    let thousandths: u32 = format!("{fraction:0<3}").parse().ok()?;
    let mw = whole.parse::<u32>().ok()?.checked_mul(1000)?.checked_add(thousandths)?;
    gt_core::validate_adapter_rating_mw(mw).ok()
}

/// A command that reads from the service or the in-process engine.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    command: Command,
    json: bool,
    direct: bool,
}

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Invocation {
    /// Print the usage text.
    Help,
    /// A command answered by the service or the in-process engine.
    Client(Args),
    /// `gputuner service <action>`: manage the Windows service.
    Service(service::Action),
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Parses what follows `service`.
fn parse_service(words: &[&str], json: bool, direct: bool) -> Result<service::Action, CliError> {
    use service::Action;
    const ACTIONS: &str = "status, install, uninstall, start, stop";
    if direct {
        return Err(usage("--direct does not apply to 'service': it never reads the hardware"));
    }
    let action = match words {
        [] => return Err(usage(format!("service needs an action: {ACTIONS}"))),
        ["status"] => Action::Status { json },
        ["install"] => Action::Install,
        ["uninstall"] => Action::Uninstall,
        ["start"] => Action::Start,
        ["stop"] => Action::Stop,
        [action, ..] if ["status", "install", "uninstall", "start", "stop"].contains(action) => {
            return Err(usage(format!("too many arguments for 'service {action}'")))
        }
        [other, ..] => {
            return Err(usage(format!("unknown service action '{other}' (use: {ACTIONS})")))
        }
    };
    if json && !matches!(action, Action::Status { .. }) {
        return Err(usage("--json is only available for 'service status'"));
    }
    Ok(action)
}

/// Parses the arguments after the program name.
fn parse(args: &[String]) -> Result<Invocation, CliError> {
    let (mut json, mut direct) = (false, false);
    let mut gpu: Option<&str> = None;
    let mut words: Vec<&str> = Vec::new();
    let mut remaining = args.iter().map(String::as_str);
    while let Some(arg) = remaining.next() {
        match arg {
            "--json" => json = true,
            "--direct" => direct = true,
            "--help" | "-h" | "help" => return Ok(Invocation::Help),
            // The only option that takes a value: `--gpu <id>` or `--gpu=<id>`.
            "--gpu" => tune::gpu_option(remaining.next(), &mut gpu)?,
            flag if flag.starts_with("--gpu=") => {
                tune::gpu_option(flag.strip_prefix("--gpu="), &mut gpu)?;
            }
            flag if flag.starts_with('-') => return Err(usage(format!("unknown option '{flag}'"))),
            word => words.push(word),
        }
    }
    let command = match words.as_slice() {
        [] => return Err(usage("no command given")),
        ["tune", rest @ ..] => Command::Tune(tune::parse(rest, gpu)?),
        _ if gpu.is_some() => return Err(usage("--gpu applies only to the 'tune' commands")),
        ["service", rest @ ..] => {
            return parse_service(rest, json, direct).map(Invocation::Service)
        }
        ["status"] => Command::Status,
        ["baseline"] => Command::Baseline,
        ["report"] => Command::Report,
        ["monitor"] => return Err(usage("monitor needs a duration in seconds")),
        ["monitor", seconds] => match seconds.parse::<u64>() {
            Ok(n) if (1..=86_400).contains(&n) => Command::Monitor(n),
            _ => return Err(usage(format!("'{seconds}' is not a duration between 1 and 86400 seconds"))),
        },
        ["adapter"] => Command::Adapter(AdapterAction::Show),
        ["adapter", "clear"] => Command::Adapter(AdapterAction::Clear),
        ["adapter", "set"] => return Err(usage("adapter set needs the adapter's rating in watts")),
        ["adapter", "set", watts] => match parse_watts(watts) {
            Some(mw) => Command::Adapter(AdapterAction::Set(mw)),
            None => {
                return Err(usage(format!(
                    "'{watts}' is not an adapter rating in watts between {} and {} \
                     (for example: gputuner adapter set 330)",
                    gt_core::ADAPTER_RATING_MIN_MW / 1000,
                    gt_core::ADAPTER_RATING_MAX_MW / 1000
                )))
            }
        },
        ["adapter", "set" | "clear", ..] => return Err(usage("too many arguments for 'adapter'")),
        ["adapter", other, ..] => {
            return Err(usage(format!("unknown adapter action '{other}' (use: set <watts>, clear)")))
        }
        [first, ..] if ["status", "baseline", "report", "monitor"].contains(first) => {
            return Err(usage(format!("too many arguments for '{first}'")))
        }
        [other, ..] => return Err(usage(format!("unknown command '{other}'"))),
    };
    Ok(Invocation::Client(Args { command, json, direct }))
}

/// What looking for a source of answers came to.
type Opened = Result<Box<dyn Source>, CliError>;

/// Picks the service unless `--direct` was given; with no service running,
/// commands fall back to the in-process engine, which only reads. A command
/// that only the service can carry out (`adapter set`, `adapter clear`,
/// `tune set`, `tune revert`) never falls back: without the service it is
/// refused before any hardware is read in-process. The pipe is opened at
/// the identification level, and at the impersonation level only for such a
/// command, which needs `configure` or `tune`.
fn open(direct: bool, command: &Command) -> Opened {
    open_with(
        direct,
        command,
        |level| Ok(Box::new(pipe::Service::connect(level)?)),
        || Ok(Box::new(Direct::start()?)),
    )
}

/// [`open`] with the two ways to a source given by the caller: `connect`
/// reaches the service at a level, and `start_engine` starts the in-process
/// engine.
fn open_with(
    direct: bool,
    command: &Command,
    connect: impl FnOnce(pipe::Level) -> Opened,
    start_engine: impl FnOnce() -> Opened,
) -> Opened {
    let service_only = command.without_service();
    if direct {
        return match service_only {
            Some(needs_service) => Err(needs_service),
            None => start_engine(),
        };
    }
    let level = match service_only {
        Some(_) => pipe::Level::Impersonation,
        None => pipe::Level::Identification,
    };
    match (connect(level), service_only) {
        (Err(CliError::ServiceNotRunning), Some(needs_service)) => Err(needs_service),
        (Err(CliError::ServiceNotRunning), None) => {
            eprintln!(
                "gputuner: the service is not running, reading the hardware in-process. \
                 To install the service: gputuner service install (administrator terminal)."
            );
            start_engine()
        }
        (opened, _) => opened,
    }
}

/// Runs what the command line asks for and returns the exit code.
fn run(args: &[String]) -> Result<u8, CliError> {
    let args = match parse(args)? {
        Invocation::Help => {
            println!("{USAGE}");
            return Ok(0);
        }
        // Before `open`: no engine is started and no client connection made.
        Invocation::Service(action) => return Ok(service::run(&action)),
        Invocation::Client(args) => args,
    };
    let mut source = open(args.direct, &args.command)?;
    let output = commands::run(source.as_mut(), &args.command, args.json)?;
    print!("{output}");
    Ok(0)
}

/// The exit code of a command that failed: 2 for wrong usage, 1 otherwise.
fn failure_code(error: &CliError) -> u8 {
    match error {
        CliError::Usage(_) | CliError::WhichGpu(_) => 2,
        _ => 1,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            match &error {
                // A command line that could not be read gets the usage text.
                // A GPU that was not named, or is not there, is wrong usage
                // too, but its message lists the ids and needs nothing more.
                CliError::Usage(message) => eprintln!("gputuner: {message}\n\n{USAGE}"),
                other => eprintln!("gputuner: {other}"),
            }
            ExitCode::from(failure_code(&error))
        }
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(service(&["service", "install"]), Action::Install);
        assert_eq!(service(&["service", "uninstall"]), Action::Uninstall);
        assert_eq!(service(&["service", "start"]), Action::Start);
        assert_eq!(service(&["service", "stop"]), Action::Stop);
        assert_eq!(parsed(&["service", "--help"]), Ok(Invocation::Help));
    }

    #[test]
    fn bad_service_arguments_are_usage_errors() {
        let error = |words: &[&str]| parsed(words).unwrap_err();
        assert!(error(&["service"]).contains("service needs an action: status, install"));
        assert!(error(&["service", "remove"]).contains("unknown service action 'remove'"));
        assert!(error(&["service", "install", "now"]).contains("too many arguments"));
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
            "service install",
            "service uninstall",
            "service start",
            "service stop",
            "administrator terminal",
            "3 administrator rights needed",
        ] {
            assert!(USAGE.contains(part), "{part:?} missing from the usage text");
        }
    }
}

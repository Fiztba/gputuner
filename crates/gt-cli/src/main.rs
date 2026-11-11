//! `gputuner.exe`: command line client. Talks to the service over its pipe, or
//! with `--direct` (or when no service is running) runs the same engine
//! in-process. Every command here is read-only.

mod commands;
mod monitor;
mod pipe;
mod render;
mod source;

use std::process::ExitCode;

use source::{CliError, Direct, Source};

const USAGE: &str = "\
Usage: gputuner <command> [--json] [--direct]

Commands:
  status             system, GPUs, capabilities, limits, baseline trust, latest sample
  monitor <seconds>  watch telemetry, then print power, temperature, clock and limiter summary
  baseline           recorded baseline of every GPU
  report             compatibility report as JSON

Options:
  --json     machine-readable output
  --direct   read the hardware in-process instead of asking the service
  --help     show this text";

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Status,
    Monitor(u64),
    Baseline,
    Report,
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    command: Command,
    json: bool,
    direct: bool,
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Parses the arguments after the program name. `Ok(None)` means help.
fn parse(args: &[String]) -> Result<Option<Args>, CliError> {
    let (mut json, mut direct) = (false, false);
    let mut words: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--direct" => direct = true,
            "--help" | "-h" | "help" => return Ok(None),
            flag if flag.starts_with('-') => return Err(usage(format!("unknown option '{flag}'"))),
            word => words.push(word),
        }
    }
    let command = match words.as_slice() {
        [] => return Err(usage("no command given")),
        ["status"] => Command::Status,
        ["baseline"] => Command::Baseline,
        ["report"] => Command::Report,
        ["monitor"] => return Err(usage("monitor needs a duration in seconds")),
        ["monitor", seconds] => match seconds.parse::<u64>() {
            Ok(n) if (1..=86_400).contains(&n) => Command::Monitor(n),
            _ => return Err(usage(format!("'{seconds}' is not a duration between 1 and 86400 seconds"))),
        },
        [first, ..] if ["status", "baseline", "report", "monitor"].contains(first) => {
            return Err(usage(format!("too many arguments for '{first}'")))
        }
        [other, ..] => return Err(usage(format!("unknown command '{other}'"))),
    };
    Ok(Some(Args { command, json, direct }))
}

/// Picks the service unless `--direct` was given; with no service running,
/// read-only commands (all of milestone 1) fall back to the in-process engine.
fn open(direct: bool) -> Result<Box<dyn Source>, CliError> {
    if direct {
        return Ok(Box::new(Direct::start()?));
    }
    match pipe::Service::connect() {
        Ok(service) => Ok(Box::new(service)),
        Err(CliError::ServiceNotRunning) => {
            eprintln!("gputuner: service not running, reading the hardware in-process.");
            Ok(Box::new(Direct::start()?))
        }
        Err(other) => Err(other),
    }
}

fn run(args: &[String]) -> Result<(), CliError> {
    let Some(args) = parse(args)? else {
        println!("{USAGE}");
        return Ok(());
    };
    let mut source = open(args.direct)?;
    let output = commands::run(source.as_mut(), &args.command, args.json)?;
    print!("{output}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(message)) => {
            eprintln!("gputuner: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("gputuner: {error}");
            ExitCode::FAILURE
        }
    }
}

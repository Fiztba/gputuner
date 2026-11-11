//! `gputuner.exe`: command line client. Talks to the service over its pipe, or
//! with `--direct` (or when no service is running) runs the same engine
//! in-process. Every command only reads, except `adapter set` and `adapter
//! clear`, which ask the service to change its own settings file.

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
  adapter            show the stored power adapter rating
  adapter set <watts>
                     store the rating printed on the adapter's label (20 to 1000 W)
  adapter clear      forget the stored rating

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
    Adapter(AdapterAction),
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
    Ok(Some(Args { command, json, direct }))
}

/// Picks the service unless `--direct` was given; with no service running,
/// commands fall back to the in-process engine, which only reads (it refuses
/// `adapter set` and `adapter clear`).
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(words: &[&str]) -> Result<Option<Args>, String> {
        let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        parse(&args).map_err(|e| e.to_string())
    }

    fn command(words: &[&str]) -> Command {
        parsed(words).unwrap().unwrap().command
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
        let args = parsed(&["--direct", "adapter", "set", "230.5", "--json"]).unwrap().unwrap();
        assert_eq!(args.command, Command::Adapter(AdapterAction::Set(230_500)));
        assert!(args.json && args.direct);
        let plain = parsed(&["adapter"]).unwrap().unwrap();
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
        assert_eq!(parsed(&["--help"]), Ok(None));
        assert!(parsed(&[]).unwrap_err().contains("no command given"));
        assert!(parsed(&["monitor", "0"]).unwrap_err().contains("not a duration"));
        assert!(parsed(&["status", "x"]).unwrap_err().contains("too many arguments"));
        assert!(parsed(&["tune"]).unwrap_err().contains("unknown command 'tune'"));
    }
}

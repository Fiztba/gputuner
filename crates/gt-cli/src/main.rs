//! `gputuner.exe`: command line client. Talks to the service over its pipe, or
//! with `--direct` (or when no service is running) runs the same engine
//! in-process. Every such command only reads, except those that only the
//! service carries out: `adapter set` and `adapter clear` ask it to change
//! its own settings file, `tune set` and `tune revert` ask it to change a
//! GPU's settings, and every `profile` command but the list asks it to
//! change the stored profiles or to apply or keep one, `override image`
//! hands it a firmware image file to keep, `override apply --yes` and
//! `override remove` ask it to write or delete this app's power-ceiling
//! override values in a GPU's driver key, `override keep` asks it to keep
//! the override on trial, and `override allow-unvalidated` asks it to
//! switch "allow unvalidated overrides" in its settings file. The
//! in-process engine never
//! changes anything: given a firmware image it holds it in memory only.
//!
//! `gputuner service ...` installs and manages the Windows service. Those
//! actions are dispatched before any connection is made: they never start
//! the in-process engine and never connect as an ordinary client.

mod ceiling;
mod commands;
mod monitor;
mod pipe;
mod policies;
mod profile;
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
                     machine's own value
  tune set power-limit <watts>
                     set the power limit, in watts (up to three decimals: 150, 150.5)
  tune set core-current <amperes>
                     set the core rail current limit, in amperes (up to three decimals: 180,
                     12.434)
  tune set input-current <amperes>
                     set the input current limit, in amperes
  tune set memory-current <amperes>
                     set the memory rail current limit, in amperes
  tune set platform-budget <watts>
                     set the platform power budget the CPU and GPU share, in watts
                     Several go in one command, in any order, and are checked and applied
                     together (needs the service; with several GPUs, --gpu <id>):
                     tune set power-limit 150 core-current 180 input-current 12
  tune revert        put back what was there before this app's first change (needs the
                     service; with several GPUs, --gpu <id>)
  profile            the stored profiles: what each sets, its state, whether it applies when
                     Windows starts, and which one is applied now
  profile save <name> [--temp-limit <degrees C>] [--power-limit <watts>]
                     [--core-current <amperes>] [--input-current <amperes>]
                     [--memory-current <amperes>] [--platform-budget <watts>]
                     store a profile for the GPU's model with one or more of these values,
                     or change those values of the one with that name
  profile apply <name>
                     apply a profile; it is on trial until it is kept
  profile keep       keep the profile that is applied, after using it
  profile at-start <name> on|off
                     apply the profile when Windows starts (only once it is kept), or not
  profile delete <name>
                     delete a profile
                     Every profile command but the list needs the service. A name is matched
                     without regard to case among the profiles of the GPU's model; with
                     several GPUs, --gpu <id> where a name alone does not say which.
  policies           what decides each GPU's power limit: the limit in force and where it
                     was read, the limit the driver enforces, the platform power budget and
                     the driver's power policies; --gpu <id> shows one GPU
  override           the power-ceiling override of every GPU: what this app has done, the
                     firmware image, the factory values it gives, and the values in the
                     GPU's driver key, and whether \"allow unvalidated overrides\" is on for
                     this machine; --gpu <id> shows one GPU. It only reads
  override image <file>
                     hand a firmware image file to the service, which keeps it and builds
                     the map of factory values from it (needs the service and an elevated
                     administrator terminal; with several GPUs, --gpu <id>). With --direct
                     nothing is stored and no rights are needed: it only shows what the
                     image gives
  override plan --proof
                     plan the proof, which raises nothing: the total board power maximum
                     goes down by 1 W
  override plan [--power <watts>] [--core-amps <amperes>] [--input-amps <amperes>]
                [--acknowledge <warning>]...
                     plan raised ceilings, with at least one of the three values; acknowledge
                     a warning by its name (far_above_factory, current_beyond_proportion),
                     once for each. A plan shows the values that would be written, every
                     warning, what stands in the way and whether it could be applied now.
                     It only reads and writes nothing (with several GPUs, --gpu <id>)
  override apply --proof [--yes]
  override apply [--power <watts>] [--core-amps <amperes>] [--input-amps <amperes>]
                 [--acknowledge <warning>]... [--yes]
                     write the override that 'override plan' with the same options plans
                     (needs the service and an elevated administrator terminal; with several
                     GPUs, --gpu <id>). Without --yes it writes nothing: it shows the plan and
                     what to do if the machine does not come back. With --yes it writes the
                     values to the GPU's driver key; nothing changes for the GPU until
                     Windows is restarted. It has no --direct form
  override remove    delete this app's override values from the GPU's driver key; a value
                     somebody else has changed is left alone (needs the service and an
                     elevated administrator terminal; with several GPUs, --gpu <id>)
  override keep      keep raised ceilings that are on trial, once the machine has run well
                     with them; the proof cannot be kept (needs the service and an elevated
                     administrator terminal; with several GPUs, --gpu <id>)
  override allow-unvalidated <on|off>
                     switch \"allow unvalidated overrides\" for this machine. While it is on, a
                     power ceiling may be raised here although no validation of it exists
                     yet; it stays on until it is switched off. Switching it off leaves an
                     override already written alone (needs the service and an elevated
                     administrator terminal)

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
  --gpu <id> the GPU a tune, profile, policies or override command is about;
             'gputuner tune' shows the ids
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
    Profile(profile::ProfileCommand),
    Policies(policies::Policies),
    Override(ceiling::Override),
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
    /// say when there is none: `tune set`, `tune revert` and the `profile`
    /// commands but the list change hardware or the stored profiles (the
    /// `tune` level), and the `configure` commands change the settings
    /// file. Such a command is sent at the impersonation level, because the
    /// service has to see that the caller holds that level. `None` for a
    /// command that only reads, which the in-process engine can answer too.
    fn without_service(&self) -> Option<CliError> {
        match self {
            Self::Override(command) => {
                command.override_command().map(|command| CliError::OverrideNeedsService { command })
            }
            Self::Tune(tune) if tune.action.changes_hardware() => {
                Some(CliError::TuningNeedsService(tune.action.command()))
            }
            Self::Profile(profile) if profile.action.changes_something() => {
                Some(CliError::ProfilesNeedService(profile.action.command()))
            }
            _ if self.needs_configure() => {
                Some(CliError::NeedsService(source::SETTINGS_COMMANDS.to_owned()))
            }
            _ => None,
        }
    }

    /// Whether the in-process engine of `--direct` answers a command that
    /// otherwise needs the service: `override image`, which then builds the
    /// map from the image and stores nothing. Never `override apply` or
    /// `override remove`.
    fn direct_answers(&self) -> bool {
        matches!(self, Self::Override(command)
            if command.needs_override() && command.service_only().is_none())
    }

    /// Whether the command needs the `override` level of the service: an
    /// elevated administrator. The program itself asks [`Self::override_command`].
    #[cfg(test)]
    fn needs_override(&self) -> bool {
        self.override_command().is_some()
    }

    /// The command as the user types it, when it needs the `override` level.
    fn override_command(&self) -> Option<&'static str> {
        match self {
            Self::Override(command) => command.override_command(),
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
    let mut values = profile::ValueOptions::default();
    let mut plan = ceiling::PlanOptions::default();
    let mut words: Vec<&str> = Vec::new();
    let mut remaining = args.iter().map(String::as_str);
    while let Some(arg) = remaining.next() {
        // The options of `override plan`: `--proof`, `--power <watts>` and
        // the others, also written as `--power=<watts>`.
        if plan.take(arg, || remaining.next())? {
            continue;
        }
        // The value options of `profile save`: `--power-limit <watts>` or
        // `--power-limit=<watts>`, and the same for the others.
        if let Some((index, written)) = profile::ValueOptions::option_of(arg) {
            let value = match written {
                Some(value) => Some(value),
                None => remaining.next(),
            };
            values.take(index, value)?;
            continue;
        }
        match arg {
            "--json" => json = true,
            "--direct" => direct = true,
            "--help" | "-h" | "help" => return Ok(Invocation::Help),
            // The other option that takes a value: `--gpu <id>` or `--gpu=<id>`.
            "--gpu" => tune::gpu_option(remaining.next(), &mut gpu)?,
            flag if flag.starts_with("--gpu=") => {
                tune::gpu_option(flag.strip_prefix("--gpu="), &mut gpu)?;
            }
            flag if flag.starts_with('-') => return Err(usage(format!("unknown option '{flag}'"))),
            word => words.push(word),
        }
    }
    // The options of `override plan` and `override apply` belong to them
    // alone; `override` itself says so for its other actions.
    if words.first().is_some_and(|first| *first != "override") {
        if let Some(misplaced) = plan.misplaced(None) {
            return Err(usage(misplaced));
        }
    }
    let command = match words.as_slice() {
        [] => return Err(usage("no command given")),
        ["profile", rest @ ..] => Command::Profile(profile::parse(rest, gpu, &values)?),
        _ if values.first_given().is_some() => {
            let option = values.first_given().unwrap_or_default();
            return Err(usage(format!("{option} applies only to 'profile save'")));
        }
        ["tune", rest @ ..] => Command::Tune(tune::parse(rest, gpu)?),
        ["policies", rest @ ..] => Command::Policies(policies::parse(rest, gpu)?),
        ["override", rest @ ..] => Command::Override(ceiling::parse(rest, gpu, &plan)?),
        _ if gpu.is_some() => {
            return Err(usage(
                "--gpu applies only to the 'tune', 'profile', 'policies' and 'override' commands",
            ))
        }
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
    if let (true, Command::Override(chosen)) = (direct, &command) {
        if let Some(name) = chosen.service_only() {
            let only = match chosen.action {
                ceiling::Action::Keep => "keeps a power-ceiling override",
                ceiling::Action::AllowUnvalidated(_) => "stores the machine settings",
                _ => "writes or removes a power-ceiling override",
            };
            return Err(usage(format!(
                "--direct does not apply to '{name}': only the installed service {only}"
            )));
        }
    }
    Ok(Invocation::Client(Args { command, json, direct }))
}

/// What looking for a source of answers came to.
type Opened = Result<Box<dyn Source>, CliError>;

/// Refuses, before anything is connected, a command that needs the
/// `override` level from a terminal that `elevated` says is not elevated.
/// When Windows does not say, the service decides. `--direct` needs no
/// rights: it stores nothing.
fn check_rights(
    direct: bool,
    command: &Command,
    elevated: impl FnOnce() -> Option<bool>,
) -> Result<(), CliError> {
    let Some(name) = command.override_command().filter(|_| !direct) else {
        return Ok(());
    };
    match elevated() {
        Some(false) => Err(CliError::OverrideNeedsElevation { command: name, said: None }),
        Some(true) | None => Ok(()),
    }
}

/// Picks the service unless `--direct` was given; with no service running,
/// commands fall back to the in-process engine, which only reads. A command
/// that only the service can carry out (`adapter set`, `adapter clear`,
/// `tune set`, `tune revert`, the `profile` commands but the list,
/// `override image`, `override apply`, `override remove`, `override keep`,
/// `override allow-unvalidated`) never falls back:
/// without the service it is refused before any hardware is read
/// in-process. The pipe is opened at the identification level, and at the
/// impersonation level only for such a command, which needs `configure`,
/// `tune` or `override`. A command that needs `override` is also refused
/// before connecting from a terminal that is not elevated; with `--direct`
/// the in-process engine takes `override image` and stores nothing.
fn open(direct: bool, command: &Command) -> Opened {
    open_checked(
        direct,
        command,
        gt_platform::elevation::is_elevated,
        |level| Ok(Box::new(pipe::Service::connect(level)?)),
        || Ok(Box::new(Direct::start()?)),
    )
}

/// [`check_rights`] with `elevated`, then [`open_with`]: a command refused
/// for its rights connects to nothing and starts no engine.
fn open_checked(
    direct: bool,
    command: &Command,
    elevated: impl FnOnce() -> Option<bool>,
    connect: impl FnOnce(pipe::Level) -> Opened,
    start_engine: impl FnOnce() -> Opened,
) -> Opened {
    check_rights(direct, command, elevated)?;
    open_with(direct, command, connect, start_engine)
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
            Some(needs_service) if !command.direct_answers() => Err(needs_service),
            _ => start_engine(),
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

/// The exit code of a command that failed: 2 for wrong usage, 3 for
/// administrator rights that are needed, 1 otherwise.
fn failure_code(error: &CliError) -> u8 {
    match error {
        CliError::Usage(_) | CliError::WhichGpu(_) => 2,
        CliError::OverrideNeedsElevation { .. } => 3,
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
mod tests;

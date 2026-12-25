//! `gputuner.exe` ([`run_program`]): command line client. Talks to the service over its pipe, or
//! with `--direct` (or when no service is running) runs the same engine
//! in-process. Every such command only reads, except those that only the
//! service carries out: `adapter set` and `adapter clear` ask it to change
//! its own settings file, `tune set` and `tune revert` ask it to change a
//! GPU's settings, and every `profile` command but the list asks it to
//! change the stored profiles or to apply or keep one, `override image`
//! hands it a firmware image file to keep, `override apply --yes` and
//! `override remove` ask it to write or delete this app's power-ceiling
//! override values in a GPU's driver key, `override reload --yes` (and
//! `--now --yes` on `override apply` and `override remove`) asks it to
//! reload the graphics driver, `override remove-foreign --yes`
//! asks it to save and delete the values in that key that another tool
//! wrote, `override keep` asks it to keep
//! the override on trial, and `cpu-cap
//! set` and `cpu-cap clear` ask it to set or put back the cap on the
//! processor's frequency in Windows' active power plan, and `budget
//! calibrate --yes`, `budget cancel` and `budget reserve` ask it to run or
//! cancel a calibration of the adapter power budget's numbers, or to store
//! a system reserve. The in-process engine never
//! changes anything: given a firmware image it holds it in memory only.
//!
//! The one command that changes something without the service is
//! `override remove --offline --yes`, from an elevated administrator
//! terminal: it deletes override values in the display adapters' registry
//! keys itself, through the engine's offline removal, and connects to
//! nothing.
//!
//! `gputuner service ...` installs and manages the Windows service. Those
//! actions are dispatched before any connection is made: they never start
//! the in-process engine and never connect as an ordinary client.
//!
//! The service program runs the same uninstall ([`run_uninstall`], [`remove_left_behind`]): it
//! is the one program that is sure to be there while the service runs.

mod auto;
mod budget;
mod validate;
mod ceiling;
mod commands;
mod cpu_cap;
mod frames;
mod history;
mod monitor;
mod pipe;
mod policies;
mod profile;
mod render;
mod service;
mod source;
mod tune;
mod usage_text;

use std::io::Write as _;
use std::process::ExitCode;

use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use source::{CliError, Direct, Source};

use usage_text::USAGE;

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Status,
    Monitor(u64),
    Baseline,
    Report,
    Adapter(AdapterAction),
    Tune(tune::Tune),
    Auto(auto::Auto),
    Profile(profile::ProfileCommand),
    Policies(policies::Policies),
    Override(ceiling::Override),
    CpuCap(cpu_cap::Action),
    Budget(budget::Action),
    Test(validate::Test),
    Frames(frames::Frames),
    /// The highest readings of the last hours and what held each GPU back.
    History(gt_core::TrendSpan),
}

/// What `adapter` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdapterAction {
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
        match self {
            Self::Adapter(action) => matches!(action, AdapterAction::Set(_) | AdapterAction::Clear),
            Self::Budget(action) => action.changes_something(),
            _ => false,
        }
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
            Self::Auto(auto) if auto.action.changes_something() => {
                Some(CliError::AutoTuneNeedsService(auto.action.command()))
            }
            Self::Profile(profile) if profile.action.changes_something() => {
                Some(CliError::ProfilesNeedService(profile.action.command()))
            }
            Self::CpuCap(action) if action.changes_something() => {
                Some(CliError::CpuCapNeedsService(action.command()))
            }
            Self::Budget(action) if action.changes_something() => {
                Some(CliError::BudgetNeedsService(action.command()))
            }
            Self::Test(test) if test.action.changes_something() => {
                Some(CliError::TestNeedsService(test.action.command()))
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

/// The options of `service uninstall` alone.
#[derive(Debug, Clone, Copy, Default)]
struct UninstallOptions {
    /// `--at-restart`.
    at_restart: bool,
    /// `--reload-driver`.
    reload_driver: bool,
    /// `--will-reload`.
    will_reload: bool,
}

impl UninstallOptions {
    /// The first of them that was given, as typed, for the message that
    /// refuses it elsewhere.
    fn first_given(self) -> Option<&'static str> {
        [
            (self.at_restart, AT_RESTART_ONLY_FOR_UNINSTALL),
            (self.reload_driver, RELOAD_DRIVER_ONLY_FOR_UNINSTALL),
            (self.will_reload, WILL_RELOAD_ONLY_FOR_UNINSTALL),
        ]
        .into_iter()
        .find_map(|(given, message)| given.then_some(message))
    }
}

/// Parses what follows `service`.
fn parse_service(
    words: &[&str],
    json: bool,
    direct: bool,
    from: Option<&str>,
    uninstall: UninstallOptions,
) -> Result<service::Action, CliError> {
    use service::Action;
    const ACTIONS: &str = "status, stage, install, uninstall, start, stop";
    if direct {
        return Err(usage("--direct does not apply to 'service': it never reads the hardware"));
    }
    if words != ["uninstall"] {
        if let Some(misplaced) = uninstall.first_given() {
            return Err(usage(misplaced));
        }
    }
    // `--will-reload` only reads: it is never combined with an option that
    // changes something, so that it cannot be mistaken for one that does.
    if uninstall.will_reload && (uninstall.at_restart || uninstall.reload_driver) {
        return Err(usage(WILL_RELOAD_ALONE));
    }
    let action = match words {
        [] => return Err(usage(format!("service needs an action: {ACTIONS}"))),
        ["status"] => Action::Status { json },
        ["stage"] => Action::Stage { json, from: from.map(std::path::PathBuf::from) },
        _ if from.is_some() => return Err(usage(FROM_ONLY_FOR_STAGE)),
        ["install"] => Action::Install,
        ["uninstall"] if uninstall.will_reload => Action::WillReload,
        ["uninstall"] => Action::Uninstall {
            at_restart: uninstall.at_restart,
            reload_driver: uninstall.reload_driver,
        },
        ["start"] => Action::Start,
        ["stop"] => Action::Stop,
        [action, ..]
            if ["status", "stage", "install", "uninstall", "start", "stop"].contains(action) =>
        {
            return Err(usage(format!("too many arguments for 'service {action}'")))
        }
        [other, ..] => {
            return Err(usage(format!("unknown service action '{other}' (use: {ACTIONS})")))
        }
    };
    if json && !matches!(action, Action::Status { .. } | Action::Stage { .. }) {
        return Err(usage("--json is only available for 'service status' and 'service stage'"));
    }
    Ok(action)
}

/// What `--from` is refused with anywhere but on `service stage`.
const FROM_ONLY_FOR_STAGE: &str = "--from applies only to 'service stage'";

/// What `--at-restart` is refused with anywhere but on `service uninstall`.
const AT_RESTART_ONLY_FOR_UNINSTALL: &str = "--at-restart applies only to 'service uninstall'";

/// What `--reload-driver` is refused with anywhere but on `service
/// uninstall`.
const RELOAD_DRIVER_ONLY_FOR_UNINSTALL: &str =
    "--reload-driver applies only to 'service uninstall'";

/// What `--will-reload` is refused with anywhere but on `service uninstall`.
const WILL_RELOAD_ONLY_FOR_UNINSTALL: &str = "--will-reload applies only to 'service uninstall'";

/// What `--will-reload` is refused with beside an option that changes
/// something.
const WILL_RELOAD_ALONE: &str =
    "--will-reload only reads and changes nothing, so it cannot be combined with --at-restart or \
     --reload-driver";

/// Parses the arguments after the program name.
fn parse(args: &[String]) -> Result<Invocation, CliError> {
    let (mut json, mut direct) = (false, false);
    let mut gpu: Option<&str> = None;
    // `service stage --from <folder>` or `--from=<folder>`: the folder that
    // holds the build to stage.
    let mut from: Option<&str> = None;
    // `service uninstall --at-restart`: what is in use goes at the next
    // restart of Windows; `--reload-driver`: the graphics driver is reloaded
    // first; `--will-reload`: only says whether it would be.
    let mut uninstall = UninstallOptions::default();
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
            "--at-restart" => uninstall.at_restart = true,
            "--reload-driver" => uninstall.reload_driver = true,
            "--will-reload" => uninstall.will_reload = true,
            "--help" | "-h" | "help" => return Ok(Invocation::Help),
            // The other option that takes a value: `--gpu <id>` or `--gpu=<id>`.
            "--gpu" => tune::gpu_option(remaining.next(), &mut gpu)?,
            flag if flag.starts_with("--gpu=") => {
                tune::gpu_option(flag.strip_prefix("--gpu="), &mut gpu)?;
            }
            "--from" => {
                from = Some(remaining.next().filter(|folder| !folder.is_empty()).ok_or_else(|| {
                    usage("--from needs the folder that holds the build to stage")
                })?);
            }
            flag if flag.starts_with("--from=") => {
                from = Some(flag.strip_prefix("--from=").filter(|folder| !folder.is_empty()).ok_or_else(
                    || usage("--from needs the folder that holds the build to stage"),
                )?);
            }
            // A negative memory clock offset (`tune set mem-clock-offset
            // -200`) or form of the V/F curve (`tune set vf-curve -25`) is a
            // value, not an option; anywhere else a leading `-` is an
            // option, as it always was.
            flag if flag.starts_with('-')
                && !(tune::words::is_negative_number(flag)
                    && words.last() == Some(&tune::words::MEM_CLOCK_WORD))
                && !(tune::words::is_negative_form(flag)
                    && words.last() == Some(&tune::words::VF_WORD)) =>
            {
                return Err(usage(format!("unknown option '{flag}'")))
            }
            word => words.push(word),
        }
    }
    // `--yes` belongs to `budget calibrate` too: `budget` takes it and says
    // itself where it does not belong.
    let budget_yes = words.first() == Some(&"budget") && plan.take_yes();
    let test_yes = words.first() == Some(&"test") && plan.take_yes();
    let auto_yes = words.starts_with(&["tune", "auto"]) && plan.take_yes();
    // The options of `override plan` and `override apply` belong to them
    // alone; `override` itself says so for its other actions.
    if words.first().is_some_and(|first| *first != "override") {
        if let Some(misplaced) = plan.misplaced(None) {
            return Err(usage(misplaced));
        }
    }
    if from.is_some() && words.first() != Some(&"service") {
        return Err(usage(FROM_ONLY_FOR_STAGE));
    }
    if words.first() != Some(&"service") {
        if let Some(misplaced) = uninstall.first_given() {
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
        ["tune", "auto", rest @ ..] => Command::Auto(auto::parse(rest, gpu, auto_yes)?),
        ["tune", rest @ ..] => Command::Tune(tune::parse(rest, gpu)?),
        ["policies", rest @ ..] => Command::Policies(policies::parse(rest, gpu)?),
        ["override", rest @ ..] => Command::Override(ceiling::parse(rest, gpu, &plan)?),
        ["test", rest @ ..] => Command::Test(validate::parse(rest, gpu, test_yes)?),
        _ if gpu.is_some() => {
            return Err(usage(
                "--gpu applies only to the 'tune', 'profile', 'policies', 'override' and 'test' \
                 commands",
            ))
        }
        ["cpu-cap", rest @ ..] => Command::CpuCap(cpu_cap::parse(rest)?),
        ["frames", rest @ ..] => Command::Frames(frames::parse(rest)?),
        ["history", rest @ ..] => Command::History(history::parse(rest)?),
        ["budget", rest @ ..] => Command::Budget(budget::parse(rest, budget_yes)?),
        ["service", rest @ ..] => {
            return parse_service(rest, json, direct, from, uninstall).map(Invocation::Service)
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
    if let Command::Override(chosen) = &command {
        let name = ceiling::offline::OFFLINE_COMMAND;
        if chosen.offline().is_some() && direct {
            return Err(usage(format!(
                "--direct does not apply to '{name}': it asks neither the service nor the \
                 in-process engine, and works on the registry itself"
            )));
        }
        if chosen.offline().is_some() && json {
            return Err(usage(format!("--json is not available for '{name}'")));
        }
    }
    if let (true, Command::Override(chosen)) = (direct, &command) {
        if let Some(name) = chosen.service_only() {
            if chosen.reloads() {
                let typed = match chosen.action {
                    ceiling::Action::Reload { .. } => name.to_owned(),
                    _ => format!("{name} --now"),
                };
                return Err(usage(format!(
                    "--direct does not apply to '{typed}': it needs the installed service, which \
                     alone reloads the graphics driver; --direct has no service and reloads nothing"
                )));
            }
            let only = match chosen.action {
                ceiling::Action::Keep => "keeps a power-ceiling override",
                ceiling::Action::RemoveForeign { .. } => {
                    "saves and removes override values another tool wrote"
                }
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
/// `override image`, `override apply`, `override remove`, `override
/// remove-foreign`, `override keep`, `cpu-cap
/// set`, `cpu-cap clear`, `budget calibrate --yes`, `budget cancel`,
/// `budget reserve`, `budget on`, `budget off`, `budget limit`, `test
/// stability --yes`, `test compare --yes`, `test cancel`, and `tune auto`
/// with `--yes`, `stop` or `discard`) never falls back:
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
    let (output, complete) = run_client(&args, &ceiling::offline::real::RealMachine, open)?;
    // Not `print!`: a test the window started may have outlived the window.
    let _ = write!(std::io::stdout(), "{output}");
    let _ = std::io::stdout().flush();
    if !complete {
        return Err(CliError::OfflineIncomplete);
    }
    Ok(0)
}

/// Runs a client command and returns the text to print, and whether it
/// did all it set out to do. `override remove --offline` goes to
/// `offline`, before and instead of `open`: it never opens the service's
/// pipe and never starts the in-process engine. Every other command gets
/// its source from `open`.
fn run_client(
    args: &Args,
    offline: &dyn ceiling::offline::OfflineMachine,
    open: impl FnOnce(bool, &Command) -> Opened,
) -> Result<(String, bool), CliError> {
    if let Command::Override(command) = &args.command {
        if let Some((all, delete)) = command.offline() {
            let outcome = ceiling::offline::run(offline, all, delete)?;
            return Ok((outcome.text, outcome.complete));
        }
    }
    // A calibration without `--yes` says what it does and sends nothing: it
    // needs neither the service nor the in-process engine.
    if let Command::Budget(action) = &args.command {
        if let Some(text) = budget::without_source(*action, args.json) {
            return Ok((text, true));
        }
    }
    if let Command::Test(test) = &args.command {
        if let Some(text) = validate::without_source(test, args.json) {
            return Ok((text, true));
        }
    }
    let mut source = open(args.direct, &args.command)?;
    let output = commands::run(source.as_mut(), &args.command, args.json)?;
    Ok((output, true))
}

/// The exit code of a command that failed: 2 for wrong usage, 3 for
/// administrator rights that are needed, 1 otherwise.
fn failure_code(error: &CliError) -> u8 {
    match error {
        CliError::Usage(_) | CliError::WhichGpu(_) => 2,
        CliError::OverrideNeedsElevation { .. }
        | CliError::OfflineNeedsElevation
        | CliError::LimitNeedsElevation { .. } => 3,
        _ => 1,
    }
}

/// Limits where this process looks for libraries it loads later to the
/// system directory, as the service does: a library planted beside
/// `gputuner.exe` or in the working folder is not picked up.
///
/// Microsoft Learn, `SetDefaultDllDirectories`:
/// <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-setdefaultdlldirectories>
fn restrict_dll_search() -> windows::core::Result<()> {
    // SAFETY: a plain call with a constant flag; it changes only the DLL
    // search order of this process.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }
}

/// `<program> service uninstall ...` for a program of the build other than
/// `gputuner.exe`: the same uninstall, from the same code, with the same
/// options and exit codes. `args` are the arguments after the program's
/// name; `None` when they are anything but that action, and nothing was done
/// then. The caller has limited its search for libraries already.
///
/// **Removes the service and the programs**, as `gputuner service uninstall`
/// does; `--will-reload` only reads.
pub fn run_uninstall(args: &[String]) -> Option<u8> {
    match parse(args) {
        Ok(Invocation::Service(
            action @ (service::Action::Uninstall { .. } | service::Action::WillReload),
        )) => Some(service::run(&action)),
        _ => None,
    }
}

/// The removal the installed service starts when every program a person
/// could use or remove GPUTuner with is gone: uninstall with
/// `--at-restart`, each line given to `say` and a failure as well. Returns
/// uninstall's exit code.
///
/// **Removes the service and the programs.**
pub fn remove_left_behind(say: &dyn Fn(&str)) -> u8 {
    service::uninstall_saying(say)
}

/// The program `gputuner.exe`, from its command line to its exit code.
pub fn run_program() -> ExitCode {
    // First, before anything can load a library. A failure is said and the
    // command runs on, as the service runs on and logs it. It is said as a
    // warning, so that the setup's page shows it after an install that
    // succeeded ("Quiet success" in docs/ARCHITECTURE.md).
    if let Err(error) = restrict_dll_search() {
        eprintln!(
            "{}the DLL search of this process could not be limited to the system directory: \
             {error}",
            gt_platform::WARNING_PREFIX
        );
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            match &error {
                // A command line that could not be read gets the usage text.
                // A GPU that was not named, or is not there, is wrong usage
                // too, but its message lists the ids and needs nothing more.
                CliError::Usage(message) => eprintln!("gputuner: {message}\n\n{USAGE}"),
                // A reload that did not end where it was meant to: its
                // report, the state included, goes where every report goes.
                CliError::ReloadUnfinished { report, why }
                | CliError::CalibrationUnfinished { report, why }
                | CliError::TestUnfinished { report, why } => {
                    // Not `print!` and `eprintln!`: whoever started the
                    // command may be gone by now, and the exit code still
                    // has to say what it came to.
                    let _ = write!(std::io::stdout(), "{report}");
                    let _ = writeln!(std::io::stderr(), "gputuner: {why}");
                }
                other => eprintln!("gputuner: {other}"),
            }
            ExitCode::from(failure_code(&error))
        }
    }
}

#[cfg(test)]
mod tests;

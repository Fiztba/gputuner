//! A test from its announcement to its result: the service is told that it
//! begins, the load is started, what the load says is handed on, and the
//! service says what the test came to.
//!
//! The load speaks in lines of JSON (`gputuner-load --help`): one that it has
//! started, one a second, and one at its end. A load that ends without that
//! last line has crashed or was closed; its exit code tells the two apart.
//!
//! The auto-tuner's tests are followed in the same way ([`run_load`]); there
//! the service has begun them already ([`crate::auto`]).

use std::time::Duration;

use gt_core::search::LoadWork;
use gt_core::validation::{lasted_words, LoadEnd, Measured, TestKind, TestResult};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::explain;
use crate::source::{CliError, Source};

/// How long one look at the load waits for its next word.
const LOOK: Duration = Duration::from_millis(250);

/// How long the load may say nothing before the service is told that this
/// command is still there. The load says something every second, unless the
/// GPU or its driver hangs.
const QUIET: Duration = Duration::from_secs(2);

/// How long the load may say nothing before it is ended, and the GPU taken
/// to have stopped answering. The load gives up by itself after 20 s, and a
/// reset of the driver takes most of that.
const HUNG_AFTER: Duration = Duration::from_secs(30);

/// How often the command says how far the test is, in seconds of the load.
const SAY_EVERY_S: u64 = 60;

/// A test the service has begun, whose load this command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Begun {
    /// Its number.
    pub id: u64,
    pub kind: TestKind,
    /// What the load does.
    pub work: LoadWork,
    /// How long the load runs at most, in seconds.
    pub seconds: u32,
    /// How long it runs at least, in seconds.
    pub least_s: u32,
    /// How often the command says how far it is, in seconds of the load;
    /// `None` for not at all.
    pub say_every_s: Option<u64>,
}

impl Begun {
    /// How far it is after `said_s` seconds; `None` when that is not worth a
    /// line.
    fn far(&self, said_s: u64, warming_up: bool) -> Option<String> {
        let done = lasted_words(u32::try_from(said_s).unwrap_or(u32::MAX));
        match self.kind {
            TestKind::Stability if said_s <= u64::from(self.least_s) => {
                Some(format!("{done} of {}, no errors", lasted_words(self.least_s)))
            }
            TestKind::Stability => Some(format!("{done}, no errors, until the heat has settled")),
            TestKind::Comparison => warming_up.then(|| format!("{done}, still warming up")),
            TestKind::Check => None,
        }
    }
}

/// What a load said when it was looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Said {
    /// A line.
    Line(String),
    /// Nothing within the wait.
    Nothing,
    /// It has ended, with this exit code, and there is no line left.
    Ended(Option<i32>),
}

/// A load that runs.
pub(crate) trait Load {
    /// Its next line, waited for at most `wait`.
    fn next(&mut self, wait: Duration) -> Said;
    /// Has it stop. One that does not is ended after a while.
    fn stop(&mut self);
    /// Tells it that the settings its next piece measures are in force.
    fn go(&mut self);
    /// Tells it that it has run long enough: it ends as if its time were up.
    fn finish(&mut self);
}

/// What the command needs from the world. Tests give their own.
pub(crate) trait World {
    /// Seconds since 1970.
    fn now_unix_s(&self) -> u64;
    /// Takes Ctrl+C over for the rest of the command.
    fn take_ctrl_c(&mut self);
    /// Whether Ctrl+C was pressed since.
    fn interrupted(&self) -> bool;
    /// Says `line` at once, on standard error.
    fn note(&mut self, line: &str);
    /// Starts the load with `args`; `Err` says why not.
    fn start_load(&mut self, args: &[String]) -> Result<Box<dyn Load>, String>;
}

/// The load's command line for `work` on a GPU with the PCI ids `pci` (as
/// the wire carries them), for `seconds`; a comparison ends by itself.
/// Without ids the load takes the only GPU.
pub(crate) fn load_args(work: LoadWork, pci: &Value, seconds: u32) -> Vec<String> {
    let (work, lasts) = match work {
        LoadWork::Cycle => ("cycle", Some(seconds)),
        LoadWork::Hard => ("hard", Some(seconds)),
        LoadWork::Memory => ("memory-cycle", Some(seconds)),
        LoadWork::Compare => ("compare", None),
    };
    let mut args = ["--work", work, "--until-input-ends"].map(str::to_owned).to_vec();
    if let Some(seconds) = lasts {
        args.extend(["--seconds".to_owned(), seconds.to_string()]);
    }
    let id = |name: &str| pci[name].as_u64();
    if let (Some(vendor), Some(device)) = (id("vendor_id"), id("device_id")) {
        let mut ids = format!("{vendor:04x}:{device:04x}");
        if let (Some(by), Some(board)) = (id("subsystem_vendor_id"), id("subsystem_device_id")) {
            ids.push_str(&format!(":{by:04x}:{board:04x}"));
        }
        args.extend(["--pci".to_owned(), ids]);
    }
    args
}

/// How the load ended, as the service is told.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ended {
    end: LoadEnd,
    detail: Option<String>,
    every_kind_checked: bool,
    /// What a comparison measured.
    measured: Option<Measured>,
    /// How fast the memory was.
    memory_bytes_per_s: Option<u64>,
}

impl Ended {
    /// One that measured nothing.
    fn as_said(end: LoadEnd, detail: Option<String>) -> Self {
        Self { end, detail, every_kind_checked: false, measured: None, memory_bytes_per_s: None }
    }
}

/// The load's own words about a wrong answer.
fn wrong_words(detail: &Value) -> Option<String> {
    let number = |name: &str| detail[name].as_u64();
    let work = match detail["work"].as_str()? {
        "integers" => "integer",
        "floats" | "narrow" => "float",
        "memory" => "memory",
        other => other,
    };
    let (groups, answered) = (number("groups")?, number("answered")?);
    if answered < groups {
        return Some(format!("{} of {groups} pieces of {work} work gave no answer", groups - answered));
    }
    let what = if work == "memory" { "words of memory" } else { "answers" };
    let count = number("count")?;
    Some(if work == "memory" {
        format!("{count} {what} did not read back as written")
    } else {
        format!("{count} of {groups} {work} {what} were wrong")
    })
}

/// How a load ended that said so with its last line.
fn ended_as_said(line: &Value) -> Ended {
    let end = match line["outcome"].as_str() {
        Some("clean") => LoadEnd::Clean,
        Some("wrong") => LoadEnd::Wrong,
        Some("lost") => LoadEnd::Lost,
        Some("stopped") => LoadEnd::Stopped,
        _ => LoadEnd::Unusable,
    };
    let detail = match end {
        LoadEnd::Wrong => wrong_words(&line["detail"]),
        _ => line["detail"].as_str().map(str::to_owned),
    };
    Ended {
        end,
        detail,
        every_kind_checked: line["every_kind_checked"].as_bool().unwrap_or(false),
        measured: serde_json::from_value(line["compared"].clone()).ok(),
        memory_bytes_per_s: line["memory_bytes_per_s"].as_u64(),
    }
}

/// The exit code Windows gives a program that Ctrl+C ended.
const CONTROL_C: u32 = 0xC000_013A;

/// The exit code Windows gives a program it ends itself, as when the user
/// signs out (seen; `DBG_TERMINATE_PROCESS` in the published list of codes).
const ENDED_BY_WINDOWS: u32 = 0x4001_0004;

/// How a load ended that said nothing of it. Windows ends a program that
/// crashed with the number of the exception, which begins with `0xC`; a
/// program somebody closed ends with a number of another kind.
fn ended_without_a_word(code: Option<i32>) -> Ended {
    let code = code.map(|code| code as u32);
    let (end, detail) = match code {
        Some(CONTROL_C | ENDED_BY_WINDOWS) => {
            (LoadEnd::Unusable, "its program was closed".to_owned())
        }
        Some(code) if code >= 0xC000_0000 => {
            (LoadEnd::Crashed, format!("it ended with {code:#010X}"))
        }
        Some(code) => (LoadEnd::Unusable, format!("it ended without a result ({code:#X})")),
        None => (LoadEnd::Unusable, "it ended without a result".to_owned()),
    };
    Ended::as_said(end, Some(detail))
}

/// What the lines of a load come to.
#[derive(Default)]
struct Heard {
    /// What it did when it last said so.
    phase: String,
    memory_bytes: Option<u64>,
    checks: u64,
    ended: Option<Ended>,
}

/// Runs a test of `kind` on `gpu` and returns what the service made of it.
pub(crate) fn test(
    source: &mut dyn Source,
    gpu: &str,
    kind: TestKind,
    world: &mut dyn World,
) -> Result<TestResult, CliError> {
    world.take_ctrl_c();
    let asked = json!({
        "gpu": gpu,
        "kind": kind,
        "load_version": env!("CARGO_PKG_VERSION"),
    });
    let begun = source.call(Method::StartTest, asked).map_err(explain)?;
    let unreadable = || CliError::Data("the service's answer to 'start_test' could not be read".into());
    let id = begun["id"].as_u64().ok_or_else(unreadable)?;
    let seconds = begun["seconds"].as_u64().and_then(|s| u32::try_from(s).ok()).ok_or_else(unreadable)?;
    world.note(&match kind {
        TestKind::Stability => format!(
            "the test runs for {}, and on until the heat has settled, at most {}. The GPU draws \
             full power meanwhile. Ctrl+C stops it",
            lasted_words(kind.least_seconds()),
            lasted_words(seconds)
        ),
        TestKind::Comparison => "the GPU warms up at full power until its speed holds still, at \
                                 most 5 min; then the comparison takes about 3 min. Ctrl+C stops it"
            .to_owned(),
        TestKind::Check => String::new(),
    });
    let work = if kind == TestKind::Comparison { LoadWork::Compare } else { LoadWork::Cycle };
    let (least_s, say_every_s) = (kind.least_seconds(), Some(SAY_EVERY_S));
    let test = Begun { id, kind, work, seconds, least_s, say_every_s };
    let (told, failed) = run_load(source, world, &begun["pci"], &test);
    if let Some(error) = failed {
        return Err(lost(error));
    }
    let reply = source.call(Method::EndTest, told).map_err(|error| lost(error))?;
    serde_json::from_value(reply["result"].clone())
        .map_err(|error| CliError::Data(format!("the test's result could not be read: {error}")))
}

/// Runs the load of `test` on the GPU with the PCI ids `pci`, and returns the
/// params of the `end_test` that says how it ended, and with what a call to
/// the service failed meanwhile: the load was stopped then.
pub(crate) fn run_load(
    source: &mut dyn Source,
    world: &mut dyn World,
    pci: &Value,
    test: &Begun,
) -> (Value, Option<CliError>) {
    let mut heard = Heard::default();
    let mut failed = None;
    let mut ended = match world.start_load(&load_args(test.work, pci, test.seconds)) {
        Ok(mut load) => listen(source, world, load.as_mut(), test, &mut heard, &mut failed),
        Err(why) => Ended::as_said(LoadEnd::Unusable, Some(why)),
    };
    if failed.is_some() && ended.end == LoadEnd::Stopped {
        // Not by the user.
        ended.end = LoadEnd::Unusable;
        ended.detail = Some("the service could not be reached".to_owned());
    }
    let mut told = json!({
        "id": test.id,
        "end": ended.end,
        "detail": ended.detail,
        "every_kind_checked": ended.every_kind_checked,
        "checks": heard.checks,
    });
    if let Some(measured) = ended.measured.filter(|_| test.kind == TestKind::Comparison) {
        told["measured"] = json!(measured);
    }
    if let Some(speed) = ended.memory_bytes_per_s.filter(|_| test.work == LoadWork::Memory) {
        told["memory_bytes_per_s"] = json!(speed);
    }
    (told, failed)
}

/// What the user is told when the service is lost with a test under way.
fn lost(error: CliError) -> CliError {
    match explain(error) {
        CliError::Pipe(reason) => CliError::Pipe(format!(
            "{reason}. The load is stopped, and what the test came to is not known. 'gputuner test' \
             shows the newest result"
        )),
        other => other,
    }
}

/// How a load ended that said nothing for [`HUNG_AFTER`].
fn hung_words() -> Ended {
    let detail = format!("no answer for {} s", HUNG_AFTER.as_secs());
    Ended::as_said(LoadEnd::Lost, Some(detail))
}

/// Tells the service how far the load of the test `id` is. Whether the load
/// is to stop, and whether it has run long enough.
fn report(source: &mut dyn Source, id: u64, heard: &Heard) -> Result<(bool, bool), CliError> {
    let report = json!({
        "id": id,
        "phase": heard.phase,
        "checks": heard.checks,
        "memory_bytes": heard.memory_bytes,
    });
    let reply = source.call(Method::ReportTest, report)?;
    let says = |what: &str| reply[what].as_bool().unwrap_or(false);
    Ok((says("stop"), says("enough")))
}

/// Hands on what the load says until it has ended, and returns how. The load
/// is stopped when the service says so, when Ctrl+C is pressed, and when the
/// service is lost, which `failed` then says. Before each piece of a comparison the service is asked
/// for the settings it measures, and the load is told once they are in force.
fn listen(
    source: &mut dyn Source,
    world: &mut dyn World,
    load: &mut dyn Load,
    test: &Begun,
    heard: &mut Heard,
    failed: &mut Option<CliError>,
) -> Ended {
    let id = test.id;
    let mut stopping = false;
    let mut finishing = false;
    let mut said_s = 0;
    // For how long the load has said nothing, and until when the service has
    // been told that this command is there all the same.
    let (mut quiet, mut told) = (Duration::ZERO, Duration::ZERO);
    let mut hung = false;
    loop {
        if world.interrupted() && !stopping {
            world.note("Ctrl+C: stopping...");
            load.stop();
            stopping = true;
        }
        let line = match load.next(LOOK) {
            Said::Nothing => {
                quiet += LOOK;
                if quiet >= HUNG_AFTER && !stopping {
                    load.stop();
                    (stopping, hung) = (true, true);
                } else if quiet >= told + QUIET && failed.is_none() {
                    told = quiet;
                    match report(source, id, heard) {
                        Ok((true, _)) if !stopping => {
                            load.stop();
                            stopping = true;
                        }
                        Ok(_) => {}
                        Err(error) => {
                            *failed = Some(error);
                            load.stop();
                            stopping = true;
                        }
                    }
                }
                continue;
            }
            Said::Ended(code) => {
                let ended = heard.ended.take();
                return match ended {
                    Some(ended) if !hung || ended.end != LoadEnd::Stopped => ended,
                    _ if hung => hung_words(),
                    _ => ended_without_a_word(code),
                };
            }
            Said::Line(line) => line,
        };
        (quiet, told) = (Duration::ZERO, Duration::ZERO);
        // A line that is not the load's own is passed over.
        let Ok(line) = serde_json::from_str::<Value>(&line) else { continue };
        match line["type"].as_str() {
            Some("started") => heard.memory_bytes = line["memory_bytes"].as_u64(),
            Some("end") => {
                heard.checks = line["counts"]["checks"].as_u64().unwrap_or(heard.checks);
                heard.ended = Some(ended_as_said(&line));
            }
            Some("piece") if failed.is_none() && !stopping => {
                let (number, side) = (&line["number"], &line["side"]);
                world.note(&format!("measuring, {number} of {}", line["of"]));
                let switch = json!({ "id": id, "piece": number, "side": side });
                let stop = match source.call(Method::SwitchTest, switch) {
                    Ok(reply) => reply["stop"].as_bool().unwrap_or(true),
                    Err(error) => {
                        *failed = Some(error);
                        true
                    }
                };
                if stop {
                    load.stop();
                    stopping = true;
                } else {
                    load.go();
                }
            }
            Some("progress") => {
                heard.checks = line["counts"]["checks"].as_u64().unwrap_or(heard.checks);
                heard.phase = line["phase"].as_str().unwrap_or("").to_owned();
                let at_s = line["at_ms"].as_u64().unwrap_or(0) / 1000;
                if let Some(every) = test.say_every_s.filter(|every| at_s >= said_s + every) {
                    said_s = at_s - at_s % every;
                    if let Some(far) = test.far(said_s, line["phase"] == "warm-up") {
                        world.note(&far);
                    }
                }
                if failed.is_some() {
                    continue;
                }
                let (stop, enough) = match report(source, id, heard) {
                    Ok(next) => next,
                    Err(error) => {
                        *failed = Some(error);
                        (true, false)
                    }
                };
                if stop && !stopping {
                    load.stop();
                    stopping = true;
                } else if enough && !stopping && !finishing {
                    load.finish();
                    finishing = true;
                }
            }
            _ => {}
        }
    }
}

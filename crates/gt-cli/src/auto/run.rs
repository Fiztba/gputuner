//! A search from its start to its result: the service says what to run, this
//! runs it and says how it ended, until the service says that it is done.

use std::time::Duration;

use gt_core::search::{LoadWork, SearchGoal, SearchResult, SearchStep};
use gt_core::validation::TestKind;
use gt_ipc::methods::NextSearchStepResult;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::link::{may_pass, Link};
use super::{explain, state_of, text};
use crate::source::{CliError, Source};
use crate::validate::follow::{self, run_load, Begun};
use crate::validate::load::Console;

/// How often a proof says how far it is, in seconds.
const PROOF_SAYS_EVERY_S: u64 = 300;

/// What a search needs from the world, beside what a test does. Tests give
/// their own.
pub(crate) trait World: follow::World {
    /// Connects to the service again, as the command did at first.
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError>;
    /// Pauses for `pause`.
    fn sleep(&mut self, pause: Duration);
    /// Has the machine not go to sleep by itself until this command ends:
    /// the load sees to it only while it runs.
    fn keep_awake(&mut self);
}

/// How the search `id` is known to have ended when the service no longer
/// knows it, as after a crash of the service.
fn forgotten(link: &mut Link<'_>, world: &mut dyn World, error: CliError) -> Result<SearchResult, CliError> {
    let reply = link.call(world, Method::GetSearch, &json!({})).map_err(explain)?;
    state_of(&reply)?.last.ok_or(error)
}

/// What the user is told when the service is not there any more.
fn lost(error: CliError) -> CliError {
    if !may_pass(&error) {
        return explain(error);
    }
    let reason = match error {
        CliError::Pipe(reason) | CliError::Unsent(reason) => reason,
        CliError::ServiceNotRunning => "it is not running any more".to_owned(),
        other => other.to_string(),
    };
    CliError::Pipe(format!(
        "{reason}. The load is stopped, and the service ends the search by itself and applies \
         again what was applied before. 'gputuner tune auto' shows how it ended"
    ))
}

/// Runs a search for `goal` on `gpu`, or with `resume` goes on with the one
/// that was cut short, and returns how it ended.
pub(crate) fn search(
    source: &mut dyn Source,
    gpu: &str,
    goal: SearchGoal,
    resume: bool,
    world: &mut dyn World,
) -> Result<SearchResult, CliError> {
    world.take_ctrl_c();
    let asked = json!({
        "gpu": gpu,
        "goal": goal,
        "load_version": env!("CARGO_PKG_VERSION"),
        "resume": resume,
    });
    let begun = source.call(Method::StartSearch, asked).map_err(explain)?;
    let unreadable = || CliError::Data("the service's answer to 'start_search' could not be read".into());
    let id = begun["id"].as_u64().ok_or_else(unreadable)?;
    let mut said = text::Said::default();
    world.keep_awake();
    let minutes = if goal == SearchGoal::Quieter { 50 } else { 40 };
    world.note(&format!(
        "this takes about {minutes} min at full power, longer when values fail. Ctrl+C stops it"
    ));
    let mut link = Link::new(source);
    let mut cancelled = false;
    loop {
        if world.interrupted() && !cancelled {
            cancelled = true;
            // Between two steps, or while the driver is awaited. One that
            // has ended meanwhile says so next.
            match link.call(world, Method::CancelSearch, &json!({})) {
                Err(error) if may_pass(&error) => return Err(lost(error)),
                _ => {}
            }
        }
        let reply = match link.call(world, Method::NextSearchStep, &json!({ "id": id })) {
            Ok(reply) => reply,
            Err(CliError::Service { code, message, .. }) if code == "not_found" => {
                return forgotten(&mut link, world, CliError::Refused(message));
            }
            Err(error) => return Err(lost(error)),
        };
        let next: NextSearchStepResult = serde_json::from_value(reply).map_err(|error| {
            CliError::Data(format!("the next step of the search could not be read: {error}"))
        })?;
        for line in said.new_lines(&next.state) {
            world.note(&line);
        }
        match next.step {
            SearchStep::Done { result } => return Ok(result),
            SearchStep::Wait => world.sleep(Duration::from_secs(1)),
            SearchStep::Test { id, kind, work, seconds } => {
                run_step(&mut link, world, &begun["pci"], &begun_test(id, kind, work, seconds))?;
            }
        }
    }
}

/// The test of a step. Only a proof is long enough to say how far it is.
fn begun_test(id: u64, kind: TestKind, work: LoadWork, seconds: u32) -> Begun {
    let say_every_s = (kind == TestKind::Stability).then_some(PROOF_SAYS_EVERY_S);
    Begun { id, kind, work, seconds, least_s: seconds, say_every_s }
}

/// Runs the load of `test` and says how it ended. What the service makes of
/// that, the next step says.
fn run_step(
    link: &mut Link<'_>,
    world: &mut dyn World,
    pci: &Value,
    test: &Begun,
) -> Result<(), CliError> {
    let source = link.source(world).map_err(lost)?;
    let (told, failed) = run_load(source, world, pci, test);
    if failed.is_some() {
        link.stale();
    }
    match link.call(world, Method::EndTest, &told) {
        // The service ended it, or was started anew: the next step says it.
        Ok(_) | Err(CliError::Service { .. }) => Ok(()),
        Err(error) => Err(lost(error)),
    }
}

/// The real world: that of a test, the service's pipe and this machine's
/// clock.
pub(crate) struct Real(Console);

impl Real {
    pub(crate) fn new() -> Self {
        Self(Console::new())
    }
}

impl follow::World for Real {
    fn now_unix_s(&self) -> u64 {
        self.0.now_unix_s()
    }
    fn take_ctrl_c(&mut self) {
        self.0.take_ctrl_c();
    }
    fn interrupted(&self) -> bool {
        self.0.interrupted()
    }
    fn note(&mut self, line: &str) {
        self.0.note(line);
    }
    fn start_load(&mut self, args: &[String]) -> Result<Box<dyn follow::Load>, String> {
        self.0.start_load(args)
    }
}

impl World for Real {
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError> {
        // No test may reach the installed service.
        #[cfg(test)]
        panic!("a test reached the real service's pipe");
        #[cfg(not(test))]
        Ok(Box::new(crate::pipe::Service::connect(crate::pipe::Level::Impersonation)?))
    }

    fn sleep(&mut self, pause: Duration) {
        #[cfg(test)]
        panic!("a test waited on the real clock ({pause:?})");
        #[cfg(not(test))]
        std::thread::sleep(pause);
    }

    fn keep_awake(&mut self) {
        #[cfg(test)]
        panic!("a test kept the machine awake");
        // Windows forgets the request when the program ends.
        // SAFETY: a plain call.
        #[cfg(not(test))]
        unsafe {
            use windows::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
    }
}

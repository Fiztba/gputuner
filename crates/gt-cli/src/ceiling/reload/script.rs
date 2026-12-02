//! A scripted service for the tests of the reload: every call and every
//! new connection takes the next step of one script, in order, and a clock
//! the test controls moves only when the command sleeps. Nothing here
//! reaches a service, the registry or any hardware.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gt_core::OverrideState;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::wait::World;
use crate::ceiling::{run_in, Override};
use crate::source::{CliError, OnSample, Source};
use crate::tune::tests::{example, NVIDIA};

/// One step of the script.
pub(crate) enum Step {
    /// The next call must be of this method; it gets this answer.
    Answer(Method, Result<Value, CliError>),
    /// The next new connection gets this.
    Connect(Result<(), CliError>),
}

/// What the script holds and what it saw.
#[derive(Default)]
pub(crate) struct Log {
    /// The steps still to come.
    steps: VecDeque<Step>,
    /// Every call: the connection it came on (0 is the command's own), the
    /// method and its parameters.
    pub calls: Vec<(usize, Method, Value)>,
    /// New connections made.
    pub connections: usize,
    /// The clock.
    pub now: Duration,
    /// Every pause, in order.
    pub slept: Vec<Duration>,
    /// What was said on standard error.
    pub notes: Vec<String>,
}

/// A script shared by its connections and its world.
#[derive(Clone, Default)]
pub(crate) struct Script(pub Rc<RefCell<Log>>);

impl Script {
    /// A script of a machine with one GPU: `get_system` answers first.
    pub(crate) fn one_gpu() -> Self {
        let script = Self::default();
        let mut system = example("get_system.response.json")["result"].clone();
        system["gpus"].as_array_mut().unwrap().truncate(1);
        script.answer(Method::GetSystem, system);
        script
    }

    /// A script of `override reload --yes` on a machine with one GPU: after
    /// `get_system`, the read of the state before the reload is asked for
    /// gets [`before_reload`].
    pub(crate) fn reloading() -> Self {
        let script = Self::one_gpu();
        script.state(&before_reload());
        script
    }

    /// Adds a step.
    pub(crate) fn push(&self, step: Step) -> &Self {
        self.0.borrow_mut().steps.push_back(step);
        self
    }

    /// The next call is `method`, answered with `result`.
    pub(crate) fn answer(&self, method: Method, result: Value) -> &Self {
        self.push(Step::Answer(method, Ok(result)))
    }

    /// The next call is `method`, refused with `code`.
    pub(crate) fn refuse(&self, method: Method, code: &str, message: &str) -> &Self {
        self.push(Step::Answer(
            method,
            Err(CliError::Service {
                method: method.name().to_owned(),
                code: code.to_owned(),
                message: message.to_owned(),
            }),
        ))
    }

    /// The next call is `method`, and the pipe breaks.
    pub(crate) fn disconnect(&self, method: Method) -> &Self {
        self.push(Step::Answer(method, Err(CliError::Pipe("the pipe has been ended".into()))))
    }

    /// The next call is `method`, and the connection is gone before the
    /// request could be written (os error 233): it did not reach the
    /// service.
    pub(crate) fn unsent(&self, method: Method) -> &Self {
        let why = "I/O error: No process is on the other end of the pipe. (os error 233)";
        self.push(Step::Answer(method, Err(CliError::Unsent(why.into()))))
    }

    /// How many times `method` was called, and on which connections.
    pub(crate) fn sent(&self, method: Method) -> Vec<usize> {
        self.methods().into_iter().filter(|(_, m)| *m == method).map(|(on, _)| on).collect()
    }

    /// The next `get_override` gets `state`.
    pub(crate) fn state(&self, state: &OverrideState) -> &Self {
        self.answer(Method::GetOverride, json!({ "state": state }))
    }

    /// The next `n` new connections find no pipe.
    pub(crate) fn no_pipe(&self, n: usize) -> &Self {
        for _ in 0..n {
            self.push(Step::Connect(Err(CliError::ServiceNotRunning)));
        }
        self
    }

    /// The next new connection succeeds.
    pub(crate) fn connects(&self) -> &Self {
        self.push(Step::Connect(Ok(())))
    }

    /// The command's own connection.
    pub(crate) fn source(&self) -> Connection {
        Connection { script: self.clone(), index: 0 }
    }

    /// The methods called, in order, with the connection of each.
    pub(crate) fn methods(&self) -> Vec<(usize, Method)> {
        self.0.borrow().calls.iter().map(|(on, method, _)| (*on, *method)).collect()
    }

    /// Whether every step was taken.
    pub(crate) fn done(&self) -> bool {
        self.0.borrow().steps.is_empty()
    }

    /// Runs `command` with `--json` or not against this script, as `main`
    /// would through the service, with the script's world.
    pub(crate) fn run(&self, command: &Override, json: bool) -> Result<String, CliError> {
        let mut source = self.source();
        let mut world = self.clone();
        run_in(&mut source, command, json, &mut world)
    }
}

/// One connection to the scripted service.
pub(crate) struct Connection {
    script: Script,
    /// 0 for the command's own, then 1, 2, ... for each new one.
    index: usize,
}

impl Source for Connection {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        let mut log = self.script.0.borrow_mut();
        log.calls.push((self.index, method, params));
        match log.steps.pop_front() {
            Some(Step::Answer(expected, answer)) => {
                assert_eq!(expected, method, "the script expected another call");
                answer
            }
            Some(Step::Connect(_)) => panic!("'{}' was called where a connection was due", method.name()),
            None => panic!("'{}' was called after the end of the script", method.name()),
        }
    }

    fn stream(&mut self, _: Duration, _: OnSample<'_>) -> Result<u64, CliError> {
        panic!("no stream in these tests")
    }
}

impl World for Script {
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError> {
        let mut log = self.0.borrow_mut();
        match log.steps.pop_front() {
            Some(Step::Connect(outcome)) => {
                outcome?;
                log.connections += 1;
                let index = log.connections;
                drop(log);
                Ok(Box::new(Connection { script: self.clone(), index }))
            }
            Some(Step::Answer(method, _)) => {
                panic!("a connection was made where '{}' was due", method.name())
            }
            None => panic!("a connection was made after the end of the script"),
        }
    }

    fn now(&self) -> Duration {
        self.0.borrow().now
    }

    fn sleep(&mut self, pause: Duration) {
        let mut log = self.0.borrow_mut();
        log.now += pause;
        log.slept.push(pause);
    }

    fn note(&mut self, line: &str) {
        self.0.borrow_mut().notes.push(line.to_owned());
    }
}

/// The `reload_driver` result of the wire example: the proof written, a
/// reload under way, Windows restarting the adapter.
pub(crate) fn reload_result() -> Value {
    example("reload_driver.response.json")["result"].clone()
}

/// The state of the wire example's `reload_driver` result.
pub(crate) fn under_way() -> OverrideState {
    serde_json::from_value(reload_result()["state"].clone()).unwrap()
}

/// The state `override reload --yes` reads before it asks: the proof
/// written, no reload under way.
pub(crate) fn before_reload() -> OverrideState {
    let mut written = crate::ceiling::apply::tests::written_state();
    written.reload_begun_at_unix_s = None;
    written
}

/// [`reload_result`] with `state`, and Windows' `answer`.
pub(crate) fn reload_answer(state: &OverrideState, answer: &str) -> Value {
    json!({ "state": state, "answer": answer })
}

/// The GPU of the scripts, as `reload_driver` and `get_override` get it.
pub(crate) fn gpu_params() -> Value {
    json!({ "gpu": NVIDIA })
}

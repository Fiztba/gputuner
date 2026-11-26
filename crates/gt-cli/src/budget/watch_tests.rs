//! Tests of `budget calibrate <step> --yes` and its watch, against a
//! scripted service and a world whose clock and Ctrl+C the test moves: each
//! phase said once, the end with a stored result, the end with a refusal,
//! the bound on the wait, Ctrl+C cancelling, and what is sent. Nothing here
//! reaches a service, a power plan, the console or any hardware; no test
//! waits on the real clock.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gt_core::budget::CalibrationStep;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::watch::{calibrate, World, GRACE_S, POLL};
use crate::failure_code;
use crate::source::{CliError, OnSample, Source};
use crate::tune::tests::example;

/// When the examples' calibration began: 2025-11-10 16:03:20 UTC.
pub(crate) const BEGAN: u64 = 1_762_790_600;

/// What one call answers.
pub(crate) enum Reply {
    /// The `result` with this state.
    State(Value),
    /// The service refused, with this code and sentence.
    Refused(&'static str, &'static str),
    /// The connection was lost.
    Pipe(&'static str),
}

/// What the scripted service and the world share.
#[derive(Default)]
pub(crate) struct Shared {
    /// The world's clock, in seconds since 1970.
    pub now: u64,
    /// Every pause, in order.
    pub slept: Vec<Duration>,
    /// Every line said while waiting.
    pub notes: Vec<String>,
    /// When Ctrl+C is pressed, on the world's clock.
    pub ctrl_c_at: Option<u64>,
    /// Whether the command took Ctrl+C over.
    pub ctrl_c_taken: bool,
    /// Every call, with the moment it was made.
    pub calls: Vec<(Method, Value, u64)>,
    /// What `start_calibration` answers.
    pub start: Option<Reply>,
    /// What `cancel_calibration` answers.
    pub cancel: Option<Reply>,
    /// What each `get_budget` answers, in order; the last one is repeated.
    pub budgets: VecDeque<Reply>,
}

/// The scripted service and the world, over one shared record.
#[derive(Clone)]
pub(crate) struct Script(pub Rc<RefCell<Shared>>);

impl Script {
    /// A script at the examples' start, with nothing answered yet.
    pub fn new() -> Self {
        Self(Rc::new(RefCell::new(Shared { now: BEGAN, ..Shared::default() })))
    }

    /// The methods called, in order.
    pub fn methods(&self) -> Vec<Method> {
        self.0.borrow().calls.iter().map(|(method, _, _)| *method).collect()
    }

    /// Runs `budget calibrate <step> --yes` against this script.
    pub fn run(&self, step: CalibrationStep, json: bool) -> Result<String, CliError> {
        let (mut source, mut world) = (self.clone(), TestWorld(self.clone()));
        calibrate(&mut source, step, json, &mut world)
    }
}

fn answer(reply: &Reply, method: Method) -> Result<Value, CliError> {
    match reply {
        Reply::State(state) => Ok(json!({ "state": state })),
        Reply::Refused(code, message) => Err(CliError::Service {
            method: method.name().to_owned(),
            code: (*code).to_owned(),
            message: (*message).to_owned(),
        }),
        Reply::Pipe(reason) => Err(CliError::Pipe((*reason).to_owned())),
    }
}

impl Source for Script {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        let mut shared = self.0.borrow_mut();
        let now = shared.now;
        shared.calls.push((method, params, now));
        let reply = match method {
            Method::StartCalibration => shared.start.as_ref(),
            Method::CancelCalibration => shared.cancel.as_ref(),
            Method::GetBudget => {
                if shared.budgets.len() > 1 {
                    let first = shared.budgets.pop_front().unwrap();
                    return answer(&first, method);
                }
                shared.budgets.front()
            }
            other => panic!("'{}' was not expected", other.name()),
        };
        answer(reply.unwrap_or_else(|| panic!("no answer for '{}'", method.name())), method)
    }

    fn stream(&mut self, _: Duration, _: OnSample<'_>) -> Result<u64, CliError> {
        panic!("the watch does not stream")
    }
}

/// The world of a [`Script`]: its clock moves only when the command pauses.
pub(crate) struct TestWorld(pub Script);

impl World for TestWorld {
    fn now_unix_s(&self) -> u64 {
        self.0 .0.borrow().now
    }

    fn sleep(&mut self, pause: Duration) {
        let mut shared = self.0 .0.borrow_mut();
        shared.slept.push(pause);
        shared.now += pause.as_secs();
    }

    fn take_ctrl_c(&mut self) {
        self.0 .0.borrow_mut().ctrl_c_taken = true;
    }

    fn interrupted(&self) -> bool {
        let shared = self.0 .0.borrow();
        shared.ctrl_c_taken && shared.ctrl_c_at.is_some_and(|at| shared.now >= at)
    }

    fn note(&mut self, line: &str) {
        self.0 .0.borrow_mut().notes.push(line.to_owned());
    }
}

/// The start example's state (a reserve calibration, idle, ending at
/// `BEGAN + 90`), with `step` and `phase`.
pub(crate) fn under_way(step: &str, phase: &str, ends: u64) -> Value {
    let mut state = example("start_calibration.response.json")["result"]["state"].clone();
    state["calibration"]["step"] = json!(step);
    state["calibration"]["phase"] = json!(phase);
    state["calibration"]["ends_at_unix_s"] = json!(ends);
    state
}

/// The state once the calibration has ended with `stored` and `text`, at
/// `at`.
pub(crate) fn ended(step: &str, stored: bool, text: &str, at: u64) -> Value {
    let mut state = example("budget.event.json")["data"]["state"].clone();
    if !stored {
        state["reserve"] = Value::Null;
        state["cpu_minimum"] = Value::Null;
    }
    state["last_calibration"] =
        json!({ "step": step, "at_unix_s": at, "stored": stored, "text": text });
    state
}

/// The example's stored reserve sentence.
const STORED: &str = "the system reserve is 31.0 W: 24.0 W with the machine idle and 31.0 W \
                      with every core busy, and the higher of the two is stored";

/// A reserve calibration: idle for `idle` looks, loaded for `loaded`, then
/// `end`.
fn reserve_script(idle: usize, loaded: usize, end: Value) -> Script {
    let script = Script::new();
    {
        let mut shared = script.0.borrow_mut();
        shared.start = Some(Reply::State(under_way("reserve", "idle", BEGAN + 90)));
        for _ in 0..idle {
            shared.budgets.push_back(Reply::State(under_way("reserve", "idle", BEGAN + 90)));
        }
        for _ in 0..loaded {
            shared.budgets.push_back(Reply::State(under_way("reserve", "loaded", BEGAN + 90)));
        }
        shared.budgets.push_back(Reply::State(end));
    }
    script
}

fn unfinished(result: Result<String, CliError>) -> (String, String) {
    match result {
        Err(error @ CliError::CalibrationUnfinished { .. }) => {
            assert_eq!(failure_code(&error), 1);
            let why = error.to_string();
            let CliError::CalibrationUnfinished { report, .. } = error else { unreachable!() };
            (report, why)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_phase_is_said_once_and_a_stored_result_ends_the_watch() {
    let end = ended("reserve", true, STORED, BEGAN + 90);
    let script = reserve_script(44, 45, end.clone());
    let text = script.run(CalibrationStep::Reserve, false).unwrap();

    let methods = script.methods();
    assert_eq!(methods[0], Method::StartCalibration);
    assert!(methods[1..].iter().all(|method| *method == Method::GetBudget), "{methods:?}");
    assert_eq!(methods.len(), 1 + 90);
    let shared = script.0.borrow();
    assert_eq!(shared.calls[0].1, example("start_calibration.request.json")["params"]);
    assert!(shared.calls[1..].iter().all(|(_, params, _)| *params == json!({})));
    assert!(shared.ctrl_c_taken);
    // About once a second, and never past the end.
    assert_eq!(shared.slept, vec![POLL; 90]);
    assert_eq!(
        shared.notes,
        [
            "the calibration of the system reserve began; it ends at 2025-11-10 16:04:50 UTC. \
             Ctrl+C cancels it",
            "calibration of the system reserve: with the machine idle, 90 s left",
            "calibration of the system reserve: with every core busy, 45 s left",
        ]
    );
    let shown = super::text::show("service", &serde_json::from_value(end).unwrap(), BEGAN + 90);
    let expected = format!(
        "Calibration of the system reserve (source: service): ended; a number was stored\n  \
         {STORED}\nPlug the power adapter in again.\n\n{shown}"
    );
    assert_eq!(text, expected);
}

#[test]
fn an_end_with_a_refusal_prints_the_services_sentence_and_exits_with_1() {
    let refusal = "the cap did not lower the draw: the CPU package drew 150.0 W with the cap at \
                   its floor and 150.0 W without it";
    let script = Script::new();
    {
        let mut shared = script.0.borrow_mut();
        shared.start = Some(Reply::State(under_way("cpu_minimum", "loaded", BEGAN + 20)));
        for _ in 0..19 {
            shared.budgets.push_back(Reply::State(under_way("cpu_minimum", "loaded", BEGAN + 20)));
        }
        shared.budgets.push_back(Reply::State(ended("cpu_minimum", false, refusal, BEGAN + 20)));
    }
    let (report, why) = unfinished(script.run(CalibrationStep::CpuMinimum, false));
    assert_eq!(script.0.borrow().calls[0].1, json!({ "step": "cpu_minimum" }));
    assert_eq!(why, "the calibration of the CPU's curve ended and stored nothing");
    assert!(
        report.starts_with(&format!(
            "Calibration of the CPU's curve (source: service): ended; nothing was stored\n  \
             {refusal}\n\nGPUTuner adapter power budget (source: service)\n"
        )),
        "{report}"
    );
    assert!(report.contains("  CPU minimum: not measured\n"), "{report}");
    // The CPU minimum is measured on mains: no word of plugging in.
    assert!(!report.contains("Plug the power adapter in again"), "{report}");
    let notes = &script.0.borrow().notes;
    // The state names no point of the curve: the seconds left are said at
    // each point's end, after 8 s and then every 6 s.
    assert_eq!(
        notes[1..],
        [
            "calibration of the CPU's curve: with every core busy, 20 s left",
            "calibration of the CPU's curve: with every core busy, 12 s left",
            "calibration of the CPU's curve: with every core busy, 6 s left",
        ],
        "{notes:?}"
    );
}

#[test]
fn an_outcome_of_an_earlier_calibration_is_not_taken_for_this_ones() {
    let earlier = ended("reserve", true, STORED, BEGAN - 3_600);
    let script = reserve_script(1, 0, earlier);
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    assert!(why.contains("the service said nothing of what came of it"), "{why}");
    assert!(report.starts_with(
        "Calibration of the system reserve (source: service): ended, but the service gave no \
         outcome for it\nPlug the power adapter in again.\n\n"
    ), "{report}");
}

#[test]
fn the_wait_is_bounded_by_the_runs_end_time_plus_fifteen_seconds() {
    // The service never ends it.
    let script = reserve_script(1_000, 0, under_way("reserve", "idle", BEGAN + 90));
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    let shared = script.0.borrow();
    assert_eq!(shared.now, BEGAN + 90 + GRACE_S);
    assert_eq!(shared.slept.len(), 105);
    // Watching only: no cancel is sent at the bound.
    assert!(!script.methods().contains(&Method::CancelCalibration));
    assert!(why.starts_with(
        "the calibration of the system reserve was still under way 15 s after the time it was due \
         to end (2025-11-10 16:04:50 UTC), and the command stopped watching"
    ), "{why}");
    assert!(why.contains("'gputuner budget cancel' cancels it"), "{why}");
    assert!(report.starts_with(
        "Calibration of the system reserve (source: service): still under way past its end time; \
         the command stopped watching\n"
    ), "{report}");
    let still = "calibration under way: the system reserve, with the machine idle, its end time \
                 has passed";
    assert!(report.contains(still), "{report}");
}

#[test]
fn ctrl_c_sends_cancel_before_the_command_ends() {
    let cancelled = example("cancel_calibration.response.json")["result"]["state"].clone();
    let script = reserve_script(1_000, 0, Value::Null);
    {
        let mut shared = script.0.borrow_mut();
        shared.ctrl_c_at = Some(BEGAN + 20);
        shared.cancel = Some(Reply::State(cancelled.clone()));
    }
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    let methods = script.methods();
    assert_eq!(methods.last(), Some(&Method::CancelCalibration));
    assert_eq!(methods.iter().filter(|m| **m == Method::CancelCalibration).count(), 1);
    // Cancelled straight after the pause in which Ctrl+C was pressed: no
    // further read, no further pause.
    let shared = script.0.borrow();
    assert_eq!(shared.calls.last().unwrap(), &(Method::CancelCalibration, json!({}), BEGAN + 20));
    assert_eq!(shared.slept.len(), 20);
    assert_eq!(shared.notes.last().unwrap(), "Ctrl+C: cancelling the calibration...");
    assert_eq!(why, "the calibration of the system reserve was cancelled; nothing was stored");
    assert!(report.starts_with(
        "Calibration of the system reserve (source: service): cancelled with Ctrl+C\n  the \
         calibration of the system reserve was cancelled after 20 s; nothing was stored\nPlug the \
         power adapter in again.\n\n"
    ), "{report}");
}

#[test]
fn ctrl_c_pressed_before_the_first_look_cancels_at_once() {
    let cancelled = example("cancel_calibration.response.json")["result"]["state"].clone();
    let script = reserve_script(1_000, 0, Value::Null);
    {
        let mut shared = script.0.borrow_mut();
        shared.ctrl_c_at = Some(BEGAN);
        shared.cancel = Some(Reply::State(cancelled));
    }
    let _ = unfinished(script.run(CalibrationStep::Reserve, false));
    assert_eq!(script.methods(), [Method::StartCalibration, Method::CancelCalibration]);
    assert!(script.0.borrow().slept.is_empty());
}

#[test]
fn a_cancel_that_fails_says_that_the_calibration_ends_by_itself() {
    let script = reserve_script(1_000, 0, Value::Null);
    {
        let mut shared = script.0.borrow_mut();
        shared.ctrl_c_at = Some(BEGAN + 5);
        shared.cancel = Some(Reply::Pipe("the pipe broke"));
    }
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    assert!(why.starts_with(
        "the calibration of the system reserve could not be cancelled: could not talk to the \
         service: the pipe broke."
    ), "{why}");
    let ends = "It ends by itself at 2025-11-10 16:04:50 UTC; 'gputuner budget cancel' cancels it";
    assert!(why.contains(ends), "{why}");
    assert!(report.contains("calibration under way: the system reserve"), "{report}");
}

#[test]
fn a_start_the_service_refuses_is_said_in_its_sentence_and_nothing_is_watched() {
    let sentence = "the system reserve is measured on battery: unplug the power adapter and try \
                    again";
    for code in ["not_available", "unavailable", "out_of_range", "invalid_params", "internal"] {
        let script = Script::new();
        script.0.borrow_mut().start = Some(Reply::Refused(code, sentence));
        let refused = script.run(CalibrationStep::Reserve, false).unwrap_err();
        assert!(matches!(refused, CliError::Refused(_)), "{refused:?}");
        assert_eq!(refused.to_string(), sentence, "{code}");
        assert_eq!(failure_code(&refused), 1);
        assert_eq!(script.methods(), [Method::StartCalibration], "{code}");
        assert!(script.0.borrow().slept.is_empty());
    }
}

#[test]
fn a_watch_that_loses_the_service_says_what_to_do() {
    let script = reserve_script(3, 0, Value::Null);
    script.0.borrow_mut().budgets.pop_back();
    script.0.borrow_mut().budgets.push_back(Reply::Pipe("the pipe broke"));
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    let lost = "the watch lost the service (could not talk to the service: the pipe broke)";
    assert!(why.starts_with(lost), "{why}");
    assert!(why.contains("'gputuner budget cancel' cancels it"), "{why}");
    assert!(report.starts_with(
        "Calibration of the system reserve (source: service): the command stopped watching\n"
    ), "{report}");
    assert!(!script.methods().contains(&Method::CancelCalibration));
}

#[test]
fn a_start_whose_answer_has_ended_already_is_not_watched() {
    let script = Script::new();
    let done = ended("reserve", true, STORED, BEGAN);
    script.0.borrow_mut().start = Some(Reply::State(done));
    let text = script.run(CalibrationStep::Reserve, false).unwrap();
    assert_eq!(script.methods(), [Method::StartCalibration]);
    let head = "Calibration of the system reserve (source: service): ended; a number was stored\n";
    assert!(text.starts_with(head), "{text}");
}

#[test]
fn json_gives_the_services_state_the_ending_and_the_outcome() {
    let end = ended("reserve", true, STORED, BEGAN + 90);
    let script = reserve_script(2, 2, end.clone());
    let printed = script.run(CalibrationStep::Reserve, true).unwrap();
    let printed: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(
        printed,
        json!({
            "source": "service",
            "action": "calibrate",
            "step": "reserve",
            "ended": "ended",
            "state": end,
            "outcome": end["last_calibration"],
        })
    );
    // The same for a cancel, with its outcome; exit code 1.
    let cancelled = example("cancel_calibration.response.json")["result"]["state"].clone();
    let script = reserve_script(1_000, 0, Value::Null);
    {
        let mut shared = script.0.borrow_mut();
        shared.ctrl_c_at = Some(BEGAN + 3);
        shared.cancel = Some(Reply::State(cancelled.clone()));
    }
    let (report, _) = unfinished(script.run(CalibrationStep::Reserve, true));
    let printed: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(printed["ended"], "cancelled");
    assert_eq!(printed["state"], cancelled);
    assert_eq!(printed["outcome"], cancelled["last_calibration"]);
}

/// The state once the run is gone from it, with `outcome` as its newest
/// calibration (`Value::Null` for none).
fn gone(outcome: Value) -> Value {
    let mut state = ended("reserve", true, STORED, BEGAN + 90);
    state["last_calibration"] = outcome;
    state
}

/// A reserve calibration seen idle twice, then gone with `outcome`, and
/// then, at each later read, `later` (the last of which is repeated).
fn gone_script(outcome: Value, later: Vec<Value>) -> Script {
    let script = reserve_script(2, 0, gone(outcome));
    for state in later {
        script.0.borrow_mut().budgets.push_back(Reply::State(state));
    }
    script
}

/// The `get_budget` reads after the run was seen gone, and the pauses
/// before them: two reads while it was under way, one that saw it gone.
fn reads_after_gone(script: &Script) -> (usize, usize) {
    let reads = script.methods().iter().filter(|m| **m == Method::GetBudget).count();
    (reads - 3, script.0.borrow().slept.len() - 3)
}

#[test]
fn an_outcome_that_appears_one_read_after_the_run_is_gone_is_taken() {
    let end = ended("reserve", true, STORED, BEGAN + 3);
    let script = gone_script(Value::Null, vec![end.clone()]);
    let text = script.run(CalibrationStep::Reserve, false).unwrap();
    assert_eq!(reads_after_gone(&script), (1, 1));
    let head = format!(
        "Calibration of the system reserve (source: service): ended; a number was stored\n  \
         {STORED}\n"
    );
    assert!(text.starts_with(&head), "{text}");
    assert!(!text.contains("gave no outcome"), "{text}");
}

#[test]
fn no_outcome_within_five_seconds_is_said_as_before() {
    let script = gone_script(Value::Null, Vec::new());
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    // One read a second for five seconds, then the conclusion.
    assert_eq!(reads_after_gone(&script), (5, 5));
    assert!(why.contains("the service said nothing of what came of it"), "{why}");
    assert!(report.starts_with(
        "Calibration of the system reserve (source: service): ended, but the service gave no \
         outcome for it\n"
    ), "{report}");
}

#[test]
fn an_old_outcome_of_the_same_step_is_not_taken_for_this_runs() {
    let old = json!({ "step": "reserve", "at_unix_s": BEGAN - 1, "stored": true, "text": STORED });
    let script = gone_script(old, Vec::new());
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    assert_eq!(reads_after_gone(&script), (5, 5));
    assert!(why.contains("the service said nothing of what came of it"), "{why}");
    assert!(!report.contains(&format!("stored\n  {STORED}")), "{report}");
}

#[test]
fn an_outcome_of_the_other_step_is_not_taken_for_this_runs() {
    let other = json!({
        "step": "cpu_minimum", "at_unix_s": BEGAN + 3, "stored": true, "text": "the CPU minimum is 26.0 W"
    });
    let script = gone_script(other, Vec::new());
    let (report, why) = unfinished(script.run(CalibrationStep::Reserve, false));
    assert_eq!(reads_after_gone(&script), (5, 5));
    assert!(why.contains("the service said nothing of what came of it"), "{why}");
    assert!(report.starts_with(
        "Calibration of the system reserve (source: service): ended, but the service gave no \
         outcome for it\n"
    ), "{report}");
    // This run's outcome arriving later is still taken.
    let mine = ended("reserve", true, STORED, BEGAN + 4);
    let other = json!({
        "step": "cpu_minimum", "at_unix_s": BEGAN + 3, "stored": true, "text": "the CPU minimum is 26.0 W"
    });
    let script = gone_script(other.clone(), vec![gone(other), mine]);
    assert!(script.run(CalibrationStep::Reserve, false).is_ok());
    assert_eq!(reads_after_gone(&script), (2, 2));
}

#[test]
fn a_run_that_names_its_points_has_each_said_once_with_the_cap_that_follows() {
    let ends = BEGAN + 182;
    let point = |cap: u64, mw: u64, next: u64| {
        let mut state = under_way("cpu_minimum", "loaded", ends);
        state["calibration"]["cap_mhz"] = json!(next);
        state["calibration"]["last_point"] = json!({ "cap_mhz": cap, "mw": mw });
        state
    };
    let script = Script::new();
    {
        let mut shared = script.0.borrow_mut();
        shared.start = Some(Reply::State(under_way("cpu_minimum", "loaded", ends)));
        for _ in 0..7 {
            shared.budgets.push_back(Reply::State(under_way("cpu_minimum", "loaded", ends)));
        }
        for _ in 0..6 {
            shared.budgets.push_back(Reply::State(point(1_000, 26_000, 1_500)));
        }
        for _ in 0..6 {
            shared.budgets.push_back(Reply::State(point(1_500, 34_000, 2_000)));
        }
        let stored = "the CPU's curve has 9 points";
        shared.budgets.push_back(Reply::State(ended("cpu_minimum", true, stored, BEGAN + 20)));
    }
    script.run(CalibrationStep::CpuMinimum, false).unwrap();
    let notes = &script.0.borrow().notes;
    let points: Vec<&String> = notes.iter().filter(|line| line.contains("MHz")).collect();
    assert_eq!(points.len(), 2, "{notes:?}");
    assert_eq!(
        notes[1..],
        [
            "calibration of the CPU's curve: with every core busy, 182 s left",
            "calibration of the CPU's curve: 1000 MHz 26.0 W with every core busy; now at 1500 MHz, at most 174 s left",
            "calibration of the CPU's curve: 1500 MHz 34.0 W with every core busy; now at 2000 MHz, at most 168 s left",
        ],
        "{notes:?}"
    );
}

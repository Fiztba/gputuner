//! `gputuner test` against a source that answers with the examples in
//! `schemas/` and a load that says what the test has it say. No GPU is
//! loaded and no service is reached.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gt_core::search::LoadWork;

use super::follow::{load_args, Load, Said, World};
use super::*;
use crate::tune::tests::{example, Answer, Fake};

/// A little after the examples' last result.
const NOW: u64 = 1_762_791_252;

/// A load that says its lines and ends; it notes whether it was stopped.
struct Scripted {
    said: VecDeque<Said>,
    stopped: Rc<Cell<u32>>,
    went: Rc<Cell<u32>>,
    finished: Rc<Cell<u32>>,
}

impl Load for Scripted {
    fn next(&mut self, _: Duration) -> Said {
        self.said.pop_front().expect("the load is not asked after its end")
    }
    fn stop(&mut self) {
        self.stopped.set(self.stopped.get() + 1);
    }
    fn go(&mut self) {
        self.went.set(self.went.get() + 1);
    }
    fn finish(&mut self) {
        self.finished.set(self.finished.get() + 1);
    }
}

/// A world with one scripted load; Ctrl+C comes after `patience` looks.
struct TestWorld {
    load: Option<Result<Vec<Said>, String>>,
    stopped: Rc<Cell<u32>>,
    went: Rc<Cell<u32>>,
    finished: Rc<Cell<u32>>,
    asked: Rc<RefCell<Vec<String>>>,
    notes: Vec<String>,
    patience: Cell<u32>,
}

impl TestWorld {
    fn new(said: Vec<Said>) -> Self {
        Self {
            load: Some(Ok(said)),
            stopped: Rc::default(),
            went: Rc::default(),
            finished: Rc::default(),
            asked: Rc::default(),
            notes: Vec::new(),
            patience: Cell::new(u32::MAX),
        }
    }
}

impl World for TestWorld {
    fn now_unix_s(&self) -> u64 {
        NOW
    }
    fn take_ctrl_c(&mut self) {}
    fn interrupted(&self) -> bool {
        self.patience.set(self.patience.get().saturating_sub(1));
        self.patience.get() == 0
    }
    fn note(&mut self, line: &str) {
        self.notes.push(line.to_owned());
    }
    fn start_load(&mut self, args: &[String]) -> Result<Box<dyn Load>, String> {
        self.asked.borrow_mut().extend(args.iter().cloned());
        let said = self.load.take().expect("one load is started")?;
        let (stopped, went) = (Rc::clone(&self.stopped), Rc::clone(&self.went));
        let finished = Rc::clone(&self.finished);
        Ok(Box::new(Scripted { said: said.into(), stopped, went, finished }))
    }
}

fn service() -> Fake {
    let mut fake = Fake::one_gpu();
    for method in [
        Method::GetTest,
        Method::StartTest,
        Method::ReportTest,
        Method::SwitchTest,
        Method::EndTest,
        Method::CancelTest,
        Method::ListProfiles,
    ] {
        let result = example(&format!("{}.response.json", method.name()))["result"].clone();
        fake.answer(method, Answer::Result(result));
    }
    // The example is that of a load that has run long enough.
    fake.answer(Method::ReportTest, Answer::Result(json!({ "stop": false, "enough": false })));
    fake
}

/// A service whose test ends as `outcome`.
fn service_that_says(outcome: &str) -> Fake {
    let mut fake = service();
    let mut ended = example("end_test.response.json")["result"].clone();
    ended["result"]["outcome"] = json!(outcome);
    fake.answer(Method::EndTest, Answer::Result(ended));
    fake
}

fn line(value: Value) -> Said {
    Said::Line(value.to_string())
}

fn progress(at_s: u64, checks: u64) -> Said {
    line(json!({ "type": "progress", "at_ms": at_s * 1000, "phase": "heavy", "counts": { "checks": checks } }))
}

fn end(outcome: &str, detail: Value) -> Said {
    line(json!({
        "type": "end", "outcome": outcome, "detail": detail,
        "every_kind_checked": true, "counts": { "checks": 5000 },
    }))
}

fn stability() -> Test {
    Test { action: Action::Stability { yes: true }, gpu: None }
}

fn told(fake: &Fake, method: Method) -> Vec<Value> {
    fake.calls.iter().filter(|(called, _)| *called == method).map(|(_, params)| params.clone()).collect()
}

/// Runs the stability test over what the load says; what the service was
/// told of its end.
fn end_told(said: Vec<Said>) -> Value {
    let mut fake = service();
    let _ = run_in(&mut fake, &stability(), false, &mut TestWorld::new(said));
    let ends = told(&fake, Method::EndTest);
    assert_eq!(ends.len(), 1, "{ends:?}");
    ends[0].clone()
}

#[test]
fn the_command_has_three_forms() {
    let parsed = |words: &[&str], gpu, yes| parse(words, gpu, yes).map(|test| (test.action, test.gpu));
    assert_eq!(parsed(&[], None, false).unwrap(), (Action::Show, None));
    assert_eq!(parsed(&["cancel"], None, false).unwrap(), (Action::Cancel, None));
    let named = parsed(&["stability"], Some("g0"), true).unwrap();
    assert_eq!(named, (Action::Stability { yes: true }, Some("g0".to_owned())));
    for (words, gpu, yes) in [
        (&["soak"][..], None, false),
        (&["stability", "now"][..], None, false),
        (&["cancel"][..], None, true),
        (&[][..], None, true),
        (&["cancel"][..], Some("g0"), false),
    ] {
        assert!(matches!(parsed(words, gpu, yes), Err(CliError::Usage(_))), "{words:?}");
    }
    assert!(!Action::Show.changes_something() && !Action::Stability { yes: false }.changes_something());
    assert!(Action::Cancel.changes_something() && Action::Stability { yes: true }.changes_something());
}

#[test]
fn without_yes_it_says_what_it_does_and_sends_nothing() {
    let test = Test { action: Action::Stability { yes: false }, gpu: None };
    let said = without_source(&test, false).unwrap();
    assert!(said.contains("10 min") && said.contains("gputuner test stability --yes"), "{said}");
    assert!(without_source(&stability(), false).is_none());
    let printed: Value = serde_json::from_str(&without_source(&test, true).unwrap()).unwrap();
    assert_eq!(printed["started"], false);
}

#[test]
fn a_test_that_passes_is_announced_reported_and_ended() {
    let mut fake = service_that_says("passed");
    let mut world = TestWorld::new(vec![
        line(json!({ "type": "started", "memory_bytes": 12_806_520_832_u64 })),
        progress(1, 100),
        Said::Nothing,
        Said::Line("not a line of the load".to_owned()),
        progress(60, 4000),
        progress(61, 4100),
        end("clean", Value::Null),
        Said::Ended(Some(0)),
    ]);
    let report = run_in(&mut fake, &stability(), false, &mut world).unwrap();
    assert!(report.contains(": passed\n"), "{report}");
    assert!(report.contains("core voltage tested: 740 to 900 mV"), "{report}");
    assert!(report.contains("power: 132 W on average, 150 W at most"), "{report}");
    assert!(report.contains("temperature: 84 C at most, hotspot 97 C"), "{report}");
    let begun = example("start_test.response.json")["result"].clone();
    let started = &told(&fake, Method::StartTest)[0];
    assert_eq!(started["kind"], "stability");
    assert_eq!(started["load_version"], env!("CARGO_PKG_VERSION"));
    let reports = told(&fake, Method::ReportTest);
    assert_eq!(reports.len(), 3);
    assert_eq!(
        reports[1],
        json!({ "id": begun["id"], "phase": "heavy", "checks": 4000, "memory_bytes": 12_806_520_832_u64 })
    );
    let ended = &told(&fake, Method::EndTest)[0];
    let expected = json!({
        "id": begun["id"], "end": "clean", "detail": null, "every_kind_checked": true, "checks": 5000,
    });
    assert_eq!(ended, &expected);
    assert_eq!(world.stopped.get(), 0);
    // The start, and once a minute: not a line a second.
    assert_eq!(world.notes.len(), 2, "{:?}", world.notes);
    assert_eq!(world.notes[1], "1 min of 10 min, no errors");
}

#[test]
fn a_load_that_has_run_long_enough_is_told_once_and_ends_as_clean() {
    let mut fake = service_that_says("passed");
    let enough = example("report_test.response.json")["result"].clone();
    assert_eq!(enough, json!({ "stop": false, "enough": true }));
    fake.answer(Method::ReportTest, Answer::Result(enough));
    let mut world = TestWorld::new(vec![
        progress(600, 4000),
        progress(660, 4100),
        end("clean", Value::Null),
        Said::Ended(Some(0)),
    ]);
    run_in(&mut fake, &stability(), false, &mut world).unwrap();
    assert_eq!((world.finished.get(), world.stopped.get()), (1, 0));
    assert_eq!(world.notes[1..], ["10 min of 10 min, no errors", "11 min, no errors, until the heat has settled"]);
    assert_eq!(told(&fake, Method::EndTest)[0]["end"], "clean");
}

#[test]
fn a_pass_says_how_the_gpu_ran_at_the_end_and_what_it_does_not_show() {
    let state = example("get_test.response.json")["result"]["state"].clone();
    let mut state: TestState = serde_json::from_value(state).unwrap();
    let shown = text::show("service", &state, &[], NOW);
    assert!(shown.contains("full load at the end: 140 W at 84 C, held by the temperature limit"), "{shown}");
    assert!(shown.contains("the raised power limit of 225 W was not reached"), "{shown}");
    assert!(!shown.contains("battery") && !shown.contains("still getting warmer"), "{shown}");
    let ending = state.results[0].result.figures.ending.as_mut().unwrap();
    (ending.battery_helped, ending.settled, ending.raised_power_limit_mw) = (true, Some(false), None);
    let shown = text::show("service", &state, &[], NOW);
    assert!(shown.contains("the battery had to help") && shown.contains("still getting warmer"), "{shown}");
    assert!(!shown.contains("was not reached"), "{shown}");
}

#[test]
fn the_load_is_told_the_gpu_by_its_pci_ids() {
    let pci = &example("start_test.response.json")["result"]["pci"];
    let args = load_args(LoadWork::Cycle, pci, 600).join(" ");
    assert_eq!(args, "--work cycle --until-input-ends --seconds 600 --pci 10de:2860:1043:1bd3");
    let chip = json!({ "vendor_id": 4318, "device_id": 10336, "subsystem_vendor_id": null });
    assert!(load_args(LoadWork::Cycle, &chip, 600).join(" ").ends_with("--pci 10de:2860"));
    assert!(load_args(LoadWork::Cycle, &Value::Null, 600).join(" ").ends_with("--seconds 600"));
    let args = load_args(LoadWork::Compare, &chip, 460).join(" ");
    assert_eq!(args, "--work compare --until-input-ends --pci 10de:2860");
}

#[test]
fn only_a_pass_is_a_success() {
    for (outcome, why) in [("failed", "the test failed"), ("not_finished", "it says nothing")] {
        let mut fake = service_that_says(outcome);
        let mut world = TestWorld::new(vec![end("clean", Value::Null), Said::Ended(Some(0))]);
        match run_in(&mut fake, &stability(), false, &mut world) {
            Err(CliError::TestUnfinished { report, why: said }) => {
                assert!(said.contains(why), "{said}");
                assert!(report.starts_with("Stability test of GPU"), "{report}");
            }
            other => panic!("{outcome}: {other:?}"),
        }
    }
}

#[test]
fn what_the_load_says_of_its_end_is_handed_on_in_words() {
    let detail = |work: &str, count: u64, groups: u64, answered: u64| {
        json!({ "work": work, "count": count, "groups": groups, "answered": answered })
    };
    for (said, end_word, words) in [
        (end("wrong", detail("narrow", 2, 32, 32)), "wrong", json!("2 of 32 float answers were wrong")),
        (
            end("wrong", detail("memory", 9, 1024, 1024)),
            "wrong",
            json!("9 words of memory did not read back as written"),
        ),
        (
            end("wrong", detail("integers", 0, 64, 60)),
            "wrong",
            json!("4 of 64 pieces of integer work gave no answer"),
        ),
        (end("lost", json!("device hung")), "lost", json!("device hung")),
        (end("unusable", json!("no memory")), "unusable", json!("no memory")),
        (end("stopped", Value::Null), "stopped", Value::Null),
        // A word of a later load's.
        (end("melted", Value::Null), "unusable", Value::Null),
    ] {
        let ended = end_told(vec![said, Said::Ended(Some(2))]);
        assert_eq!((&ended["end"], &ended["detail"]), (&json!(end_word), &words));
    }
}

#[test]
fn a_load_that_ends_without_a_word_has_crashed_or_was_closed() {
    let of = |code| {
        let ended = end_told(vec![progress(5, 70), Said::Ended(code)]);
        assert_eq!((&ended["checks"], &ended["every_kind_checked"]), (&json!(70), &json!(false)));
        (ended["end"].as_str().unwrap().to_owned(), ended["detail"].as_str().unwrap().to_owned())
    };
    let crashed = of(Some(0xC000_0005_u32 as i32));
    assert_eq!(crashed, ("crashed".to_owned(), "it ended with 0xC0000005".to_owned()));
    // Closed in the task manager, and by a Ctrl+C that reached it.
    assert_eq!(of(Some(1)).0, "unusable");
    // Closed with Ctrl+C, or by Windows when the user signed out.
    for code in [0xC000_013A_u32, 0x4001_0004] {
        let (end, detail) = of(Some(code as i32));
        assert_eq!((end.as_str(), detail.as_str()), ("unusable", "its program was closed"));
    }
    assert_eq!(of(None).0, "unusable");
}

#[test]
fn a_load_that_cannot_be_started_ends_the_test() {
    let mut fake = service_that_says("not_finished");
    let mut world = TestWorld::new(Vec::new());
    world.load = Some(Err("gputuner-load.exe could not be started".to_owned()));
    assert!(run_in(&mut fake, &stability(), false, &mut world).is_err());
    let ended = &told(&fake, Method::EndTest)[0];
    assert_eq!(ended["end"], "unusable");
    assert!(ended["detail"].as_str().unwrap().contains("could not be started"));
}

#[test]
fn the_service_and_ctrl_c_stop_the_load_once() {
    let said = || {
        vec![progress(1, 1), progress(2, 2), progress(3, 3), end("stopped", Value::Null), Said::Ended(Some(1))]
    };
    let mut fake = service_that_says("not_finished");
    fake.answer(Method::ReportTest, Answer::Result(json!({ "stop": true })));
    let mut world = TestWorld::new(said());
    assert!(run_in(&mut fake, &stability(), false, &mut world).is_err());
    assert_eq!(world.stopped.get(), 1);
    assert_eq!(told(&fake, Method::EndTest)[0]["end"], "stopped");

    let mut fake = service_that_says("not_finished");
    let mut world = TestWorld::new(said());
    world.patience.set(2);
    assert!(run_in(&mut fake, &stability(), false, &mut world).is_err());
    assert_eq!(world.stopped.get(), 1);
    assert!(world.notes.iter().any(|note| note.starts_with("Ctrl+C: ")), "{:?}", world.notes);
}

#[test]
fn a_service_that_is_lost_stops_the_load_and_is_said() {
    let mut fake = service();
    fake.answer(Method::ReportTest, Answer::Pipe("the pipe is gone"));
    let mut world =
        TestWorld::new(vec![progress(1, 1), progress(2, 2), end("stopped", Value::Null), Said::Ended(Some(1))]);
    let error = run_in(&mut fake, &stability(), false, &mut world).unwrap_err().to_string();
    assert!(error.contains("the pipe is gone") && error.contains("The load is stopped"), "{error}");
    assert_eq!(world.stopped.get(), 1);
    assert_eq!(told(&fake, Method::ReportTest).len(), 1, "not asked again");
    assert!(told(&fake, Method::EndTest).is_empty());
}

#[test]
fn a_test_the_service_refuses_starts_no_load() {
    let mut fake = service();
    fake.refuse(Method::StartTest, "not_available", "a test needs the power adapter");
    let mut world = TestWorld::new(Vec::new());
    let error = run_in(&mut fake, &stability(), false, &mut world).unwrap_err();
    assert_eq!(error.to_string(), "a test needs the power adapter");
    assert!(world.load.is_some());
    fake.refuse(Method::StartTest, "access_denied", "tune is needed");
    let error = run_in(&mut fake, &stability(), false, &mut world).unwrap_err();
    assert!(matches!(error, CliError::TestNotPermitted(_)));
    fake.refuse(Method::StartTest, "unknown_method", "?");
    let error = run_in(&mut fake, &stability(), false, &mut world).unwrap_err();
    assert!(matches!(error, CliError::TestServiceTooOld { .. }));
}

#[test]
fn the_state_shows_the_test_under_way_and_the_results() {
    let mut fake = service();
    let show = Test { action: Action::Show, gpu: None };
    let mut world = TestWorld::new(Vec::new());
    let shown = run_in(&mut fake, &show, false, &mut world).unwrap();
    assert!(shown.contains("1 min 15 s of 10 min, no errors"), "{shown}");
    assert!(shown.contains("the GPU's own settings: passed"), "{shown}");
    assert!(shown.contains("every answer was right for 10 min"), "{shown}");
    assert!(shown.contains("graphics driver: 621.47"), "{shown}");
    // A tune's result, with the name of its profile where it is known.
    let ended: TestState =
        serde_json::from_value(example("end_test.response.json")["result"]["state"].clone()).unwrap();
    let names = [("p-7b1d40c9e2f6a385".to_owned(), "Cool".to_owned())];
    let shown = text::show("service", &ended, &names, NOW);
    assert!(shown.contains("the profile `Cool` (V/F curve offset +45 MHz, voltage limit 900 mV): FAILED"), "{shown}");
    let nothing = text::show("service", &TestState::default(), &[], NOW);
    assert!(nothing.contains("Nothing has been tested yet"), "{nothing}");
}

#[test]
fn a_profiles_line_says_what_its_test_came_to() {
    let list = example("list_profiles_tested.response.json");
    let line = text::of_profile(&list["result"]["profiles"][0]["tests"]).unwrap();
    assert!(line.starts_with("passed on ") && line.ends_with("with the graphics driver 621.47"), "{line}");
    assert_eq!(text::of_profile(&Value::Null), None);
}

/// What the load of a comparison says from its first piece on.
fn pieces(measured: &Value) -> Vec<Said> {
    let of = measured["pieces"].as_array().unwrap();
    let mut said = vec![line(json!({ "type": "started", "memory_bytes": 1 })), {
        line(json!({ "type": "progress", "at_ms": 61_000, "phase": "warm-up", "counts": { "checks": 9 } }))
    }];
    for (number, piece) in (1..).zip(of) {
        said.push(line(json!({ "type": "piece", "number": number, "of": of.len(), "side": piece["side"] })));
        said.push(line(json!({ "type": "measured", "number": number, "side": piece["side"] })));
    }
    said.push(line(json!({
        "type": "end", "outcome": "clean", "detail": null, "every_kind_checked": true,
        "counts": { "checks": 5000 }, "compared": measured,
    })));
    said.push(Said::Ended(Some(0)));
    said
}

fn compare() -> Test {
    Test { action: Action::Compare { yes: true }, gpu: None }
}

#[test]
fn a_comparison_has_the_settings_changed_before_each_piece_and_hands_on_what_was_measured() {
    let asked = example("end_test_comparison.request.json")["params"].clone();
    let mut fake = service();
    let answer = example("end_test_comparison.response.json")["result"].clone();
    fake.answer(Method::EndTest, Answer::Result(answer));
    let mut world = TestWorld::new(pieces(&asked["measured"]));
    let report = run_in(&mut fake, &compare(), false, &mut world).unwrap();
    assert_eq!(told(&fake, Method::StartTest)[0]["kind"], "comparison");
    let switched = told(&fake, Method::SwitchTest);
    let sides: Vec<_> = switched.iter().map(|asked| asked["side"].as_str().unwrap()).collect();
    assert_eq!(sides, ["own", "tune", "tune", "own", "tune", "own", "own", "tune"]);
    assert_eq!((&switched[7]["piece"], world.went.get(), world.stopped.get()), (&json!(8), 8, 0));
    assert_eq!(told(&fake, Method::EndTest)[0]["measured"], asked["measured"]);
    assert!(world.notes.contains(&"1 min, still warming up".to_owned()), "{:?}", world.notes);
    assert!(world.notes.contains(&"measuring, 3 of 8".to_owned()), "{:?}", world.notes);
    assert!(report.starts_with("Comparison of GPU"), "{report}");
    assert!(report.contains("full load:     1.8 % faster"), "{report}");
    assert!(report.contains("highest clock: 1.3 % faster"), "{report}");
    assert!(report.contains("memory:        no measurable difference"), "{report}");
    assert!(report.contains("power: 139 W, with its own settings 140 W"), "{report}");
    assert!(!report.contains("less certain"), "{report}");
    assert!(report.contains("the temperature limit held both back"), "{report}");
}

#[test]
fn a_change_that_is_refused_or_lost_stops_the_load_and_nothing_more_is_changed() {
    let asked = example("end_test_comparison.request.json")["params"].clone();
    let mut fake = service_that_says("not_finished");
    fake.answer(Method::SwitchTest, Answer::Result(json!({ "stop": true })));
    let mut world = TestWorld::new(pieces(&asked["measured"]));
    assert!(run_in(&mut fake, &compare(), false, &mut world).is_err());
    assert_eq!((world.went.get(), world.stopped.get()), (0, 1));
    assert_eq!(told(&fake, Method::SwitchTest).len(), 1);

    let mut fake = service();
    fake.answer(Method::SwitchTest, Answer::Pipe("the pipe is gone"));
    let mut world = TestWorld::new(pieces(&asked["measured"]));
    let error = run_in(&mut fake, &compare(), false, &mut world).unwrap_err().to_string();
    assert!(error.contains("the pipe is gone"), "{error}");
    assert_eq!((world.went.get(), world.stopped.get()), (0, 1));
    assert!(told(&fake, Method::EndTest).is_empty());
}

#[test]
fn the_state_says_how_far_a_comparison_is_and_what_the_last_came_to() {
    let answer = example("end_test_comparison.response.json")["result"]["state"].clone();
    let mut state: TestState = serde_json::from_value(answer).unwrap();
    let mut run = serde_json::from_value::<TestState>(example("get_test.response.json")["result"]["state"].clone())
        .unwrap()
        .run
        .unwrap();
    run.kind = TestKind::Comparison;
    state.run = Some(run.clone());
    let warming = text::show("service", &state, &[], NOW);
    assert!(warming.contains("the comparison of") && warming.contains("warming up"), "{warming}");
    assert!(warming.contains("compared with its own settings: done"), "{warming}");
    assert!(warming.contains("full load:     1.8 % faster"), "{warming}");
    state.run = Some(gt_core::validation::TestRun { piece: Some(3), ..run });
    let measuring = text::show("service", &state, &[], NOW);
    assert!(measuring.contains("measuring, 3 of 8"), "{measuring}");
}

#[test]
fn without_yes_the_comparison_only_says_what_it_does() {
    let test = Test { action: Action::Compare { yes: false }, gpu: None };
    let said = without_source(&test, false).unwrap();
    assert!(said.contains("switches what is applied") && said.contains("gputuner test compare --yes"), "{said}");
    assert_eq!(parse(&["compare"], Some("a"), true).unwrap().action, Action::Compare { yes: true });
    assert!(parse(&["compare", "now"], None, false).is_err());
}

/// Looks at a load that says nothing for `seconds`.
fn nothing_for(seconds: usize) -> Vec<Said> {
    vec![Said::Nothing; seconds * 4]
}

#[test]
fn a_load_that_says_nothing_is_reported_on_all_the_same() {
    // As while the graphics driver is reset, which the load then says.
    let mut said = vec![progress(1, 100)];
    said.extend(nothing_for(17));
    said.extend([end("lost", json!("device reset")), Said::Ended(Some(0))]);
    let mut fake = service();
    let _ = run_in(&mut fake, &stability(), false, &mut TestWorld::new(said));
    let reports = told(&fake, Method::ReportTest);
    assert_eq!(reports.len(), 1 + 8, "every two seconds");
    assert!(reports.iter().all(|report| report == &reports[0]), "what the load said last");
    let ended = &told(&fake, Method::EndTest)[0];
    assert_eq!((&ended["end"], &ended["detail"]), (&json!("lost"), &json!("device reset")));
}

#[test]
fn a_load_that_hangs_is_ended_and_the_gpu_has_stopped_answering() {
    let mut said = vec![progress(1, 100)];
    said.extend(nothing_for(32));
    // Ended from outside, or by itself once the driver let go of it.
    for last in [vec![], vec![end("stopped", Value::Null)]] {
        let mut said = said.clone();
        said.extend(last);
        said.push(Said::Ended(Some(1)));
        let mut world = TestWorld::new(said);
        let stopped = Rc::clone(&world.stopped);
        let mut fake = service();
        let _ = run_in(&mut fake, &stability(), false, &mut world);
        assert_eq!(stopped.get(), 1);
        let ended = &told(&fake, Method::EndTest)[0];
        assert_eq!((&ended["end"], &ended["detail"]), (&json!("lost"), &json!("no answer for 30 s")));
    }
}

#[test]
fn the_service_can_stop_a_load_that_says_nothing() {
    let mut said = vec![progress(1, 100)];
    said.extend(nothing_for(3));
    said.extend([end("stopped", Value::Null), Said::Ended(Some(0))]);
    let mut world = TestWorld::new(said);
    let stopped = Rc::clone(&world.stopped);
    let mut fake = service();
    fake.answer(Method::ReportTest, Answer::Result(json!({ "stop": true, "enough": false })));
    let _ = run_in(&mut fake, &stability(), false, &mut world);
    assert_eq!(stopped.get(), 1, "told once");
    assert_eq!(told(&fake, Method::EndTest)[0]["end"], json!("stopped"));
}

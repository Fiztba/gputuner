//! `gputuner tune auto` against a service that says one step after another,
//! with the examples of `schemas/`, and loads that say what the test has
//! them say. No GPU is loaded, no service is reached and no clock waited on.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use super::link::RETRY_LIMIT_S;
use super::run::World;
use super::*;
use crate::source::OnSample;
use crate::tune::tests::{example, Fake};
use crate::validate::follow::{Load, Said};
use crate::Command;

/// A little after the example's end.
const NOW: u64 = 1_762_802_640;

/// The profile that holds the example's result.
const FOUND: &str = "p-7b1d40c9e2f6a385";

/// What the service does with one call for the next step.
enum Next {
    Step(Value),
    /// It refuses with this code.
    Refuses(&'static str),
}

#[derive(Default)]
struct Script {
    next: VecDeque<Next>,
    /// The reports after which the service drops the connection.
    drops_at_report: Option<usize>,
    /// Whether it drops the connection at the next end of a test.
    drops_at_end: bool,
    /// How many connections fail after a drop.
    gone_for: u32,
    /// Whether the connection has been dropped.
    dropped: bool,
    connects: u32,
    /// A search that was cut short, as the service has it.
    left: Option<Value>,
    /// The state of tuning, as the service answers it; it refuses to say
    /// without one.
    tuning: Option<Value>,
    /// The state of the last result's profile, as it is stored.
    profile_state: &'static str,
    calls: Vec<(Method, Value)>,
}

/// A connection to the scripted service.
#[derive(Clone)]
struct Service(Rc<RefCell<Script>>);

impl Service {
    fn new(next: Vec<Next>) -> Self {
        Self(Rc::new(RefCell::new(Script { next: next.into(), ..Script::default() })))
    }

    fn told(&self, method: Method) -> Vec<Value> {
        let script = self.0.borrow();
        script.calls.iter().filter(|(called, _)| *called == method).map(|(_, p)| p.clone()).collect()
    }
}

impl Source for Service {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        let mut script = self.0.borrow_mut();
        if script.dropped {
            return Err(CliError::Unsent("the pipe was closed".to_owned()));
        }
        script.calls.push((method, params));
        let result = |name: &str| example(&format!("{name}.response.json"))["result"].clone();
        let refuse = |code: &str| {
            let (method, code) = (method.name().to_owned(), code.to_owned());
            Err(CliError::Service { method, code, message: "said the service".to_owned() })
        };
        match method {
            Method::GetSystem => {
                let mut system = result("get_system");
                system["gpus"].as_array_mut().unwrap().truncate(1);
                Ok(system)
            }
            Method::NextSearchStep => match script.next.pop_front().expect("no more steps") {
                Next::Step(step) => Ok(step),
                Next::Refuses(code) => refuse(code),
            },
            Method::ReportTest => {
                let reports = script.calls.iter().filter(|(m, _)| *m == method).count();
                if script.drops_at_report == Some(reports) {
                    script.dropped = true;
                    return Err(CliError::Pipe("the pipe was closed".to_owned()));
                }
                Ok(json!({ "stop": false, "enough": false }))
            }
            Method::EndTest if std::mem::take(&mut script.drops_at_end) => {
                script.dropped = true;
                Err(CliError::Pipe("the pipe was closed".to_owned()))
            }
            Method::EndTest | Method::SwitchTest | Method::StartSearch => Ok(result(method.name())),
            Method::GetSearch => Ok(match &script.left {
                Some(left) => json!({ "state": { "run": null, "left": left, "last": null } }),
                None => json!({ "state": result("next_search_step_done")["state"].clone() }),
            }),
            Method::CancelSearch | Method::DiscardSearch => Ok(result(method.name())),
            Method::GetTuningState => match &script.tuning {
                Some(state) => Ok(json!({ "state": state })),
                None => refuse("internal"),
            },
            Method::ListProfiles => {
                Ok(json!({ "profiles": [{ "id": FOUND, "state": script.profile_state }] }))
            }
            other => panic!("{} was called", other.name()),
        }
    }

    fn stream(&mut self, _: Duration, _: OnSample<'_>) -> Result<u64, CliError> {
        panic!("no samples are asked for")
    }
}

/// A load that says its lines and ends; it notes whether it was stopped.
struct Scripted {
    said: VecDeque<Said>,
    stopped: Rc<Cell<u32>>,
}

impl Load for Scripted {
    fn next(&mut self, _: Duration) -> Said {
        self.said.pop_front().expect("the load is not asked after its end")
    }
    fn stop(&mut self) {
        self.stopped.set(self.stopped.get() + 1);
    }
    fn go(&mut self) {}
    fn finish(&mut self) {}
}

struct TestWorld {
    service: Service,
    loads: VecDeque<Vec<Said>>,
    /// Each load's command line, up to the GPU.
    asked: Vec<String>,
    stopped: Rc<Cell<u32>>,
    notes: Vec<String>,
    slept_s: u64,
    awake: bool,
    /// Ctrl+C is pressed once it has slept this long.
    ctrl_c_after_s: u64,
}

impl TestWorld {
    fn new(service: &Service, loads: Vec<Vec<Said>>) -> Self {
        Self {
            service: service.clone(),
            loads: loads.into(),
            asked: Vec::new(),
            stopped: Rc::default(),
            notes: Vec::new(),
            slept_s: 0,
            awake: false,
            ctrl_c_after_s: u64::MAX,
        }
    }
}

impl crate::validate::follow::World for TestWorld {
    fn now_unix_s(&self) -> u64 {
        NOW
    }
    fn take_ctrl_c(&mut self) {}
    fn interrupted(&self) -> bool {
        self.slept_s >= self.ctrl_c_after_s
    }
    fn note(&mut self, line: &str) {
        self.notes.push(line.to_owned());
    }
    fn start_load(&mut self, args: &[String]) -> Result<Box<dyn Load>, String> {
        let gpu = args.iter().position(|arg| arg == "--pci").expect("the GPU is named");
        self.asked.push(args[..gpu].join(" "));
        let said = self.loads.pop_front().expect("no more loads").into();
        Ok(Box::new(Scripted { said, stopped: Rc::clone(&self.stopped) }))
    }
}

impl World for TestWorld {
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError> {
        let mut script = self.service.0.borrow_mut();
        script.connects += 1;
        if script.gone_for > 0 {
            script.gone_for -= 1;
            return Err(CliError::ServiceNotRunning);
        }
        script.dropped = false;
        drop(script);
        Ok(Box::new(self.service.clone()))
    }
    fn sleep(&mut self, pause: Duration) {
        self.slept_s += pause.as_secs();
    }
    fn keep_awake(&mut self) {
        self.awake = true;
    }
}

fn line(value: Value) -> Said {
    Said::Line(value.to_string())
}

fn progress(at_s: u64) -> Said {
    line(json!({ "type": "progress", "at_ms": at_s * 1000, "phase": "heavy", "counts": { "checks": 9 } }))
}

/// A load that reports once and ends as `outcome`.
fn load(outcome: &str) -> Vec<Said> {
    let end = json!({
        "type": "end", "outcome": outcome, "detail": null,
        "every_kind_checked": true, "counts": { "checks": 5000 },
    });
    vec![progress(1), line(end), Said::Ended(Some(0))]
}

/// A step with the state it comes with: the stage, the offset in MHz, and
/// how many values have failed.
fn step(step: Value, stage: &str, offset: i32, failed: usize) -> Next {
    let mut state = example("next_search_step.response.json")["result"]["state"].clone();
    let failure = example("search.event.json")["data"]["state"]["run"]["failures"][0].clone();
    state["run"]["stage"] = json!(stage);
    state["run"]["offset_khz"] = json!(offset * 1000);
    state["run"]["failures"] = json!(vec![failure; failed]);
    Next::Step(json!({ "step": step, "state": state }))
}

fn test(kind: &str, work: &str, seconds: u32) -> Value {
    json!({ "do": "test", "id": 7, "kind": kind, "work": work, "seconds": seconds })
}

fn wait() -> Value {
    json!({ "do": "wait" })
}

fn done() -> Next {
    Next::Step(example("next_search_step_done.response.json")["result"].clone())
}

/// The same with another outcome, which found nothing.
fn done_as(outcome: &str, detail: &str) -> Next {
    let mut done = example("next_search_step_done.response.json")["result"].clone();
    for result in ["/step/result", "/state/last"] {
        let result = done.pointer_mut(result).unwrap();
        result["outcome"] = json!(outcome);
        result["detail"] = json!(detail);
        (result["offset_khz"], result["profile"]) = (Value::Null, Value::Null);
    }
    Next::Step(done)
}

fn start() -> Auto {
    Auto { action: Action::Run(SearchGoal::Faster), gpu: None }
}

fn searched(service: &Service, world: &mut TestWorld) -> Result<String, CliError> {
    run_in(&mut service.clone(), &start(), false, world)
}

#[test]
fn the_command_says_what_it_is_for() {
    let parsed = |words: &[&str], gpu, yes| parse(words, gpu, yes).map(|auto| (auto.action, auto.gpu));
    assert_eq!(parsed(&[], None, false).unwrap(), (Action::Show, None));
    let (faster, quieter) = (Action::Run(SearchGoal::Faster), Action::Run(SearchGoal::Quieter));
    let memory = Action::Run(SearchGoal::Memory);
    assert_eq!((parsed(&["memory"], None, true).unwrap(), memory.command()), ((memory, None), "tune auto memory"));
    assert_eq!(parsed(&[], Some("g0"), true).unwrap(), (faster, Some("g0".to_owned())));
    assert_eq!(parsed(&["faster"], None, true).unwrap(), (faster, None));
    assert_eq!(parsed(&["quieter"], None, true).unwrap(), (quieter, None));
    assert_eq!(parsed(&["continue"], None, true).unwrap(), (Action::Continue, None));
    assert_eq!(parsed(&["stop"], None, false).unwrap(), (Action::Stop, None));
    assert_eq!(parsed(&["discard"], None, false).unwrap(), (Action::Discard, None));
    for (words, gpu, yes) in [
        (&["continue"][..], None, false),
        (&["quieter"][..], None, false),
        (&["memory"][..], None, false),
        (&["louder"][..], None, true),
        (&["quieter", "now"][..], None, true),
        (&["stop", "now"][..], None, false),
        (&["stop"][..], None, true),
        (&[][..], Some("g0"), false),
    ] {
        assert!(matches!(parsed(words, gpu, yes), Err(CliError::Usage(_))), "{words:?}");
    }
    // From the command line; only the form that shows does without the service.
    let command = |line: &[&str]| {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        match crate::parse(&line) {
            Ok(crate::Invocation::Client(args)) => args.command,
            _ => panic!("{line:?}"),
        }
    };
    assert!(matches!(command(&["tune", "auto", "--yes"]), Command::Auto(auto) if auto == start()));
    assert!(command(&["tune", "auto"]).without_service().is_none());
    for line in [&["tune", "auto", "--yes"][..], &["tune", "auto", "stop"], &["tune", "auto", "discard"]] {
        let needs = command(line).without_service().expect("the service");
        assert!(matches!(needs, CliError::AutoTuneNeedsService(_)), "{line:?}");
    }
}

#[test]
fn a_search_runs_the_load_of_every_step_and_goes_through_a_reset() {
    let service = Service::new(vec![
        step(test("check", "hard", 540), "settling", 0, 0),
        step(test("check", "hard", 60), "climbing", 150, 0),
        step(wait(), "recovering", 0, 1),
        step(wait(), "recovering", 0, 1),
        step(test("check", "hard", 120), "settling", 0, 1),
        step(test("stability", "cycle", 1200), "proving", 90, 1),
        step(test("comparison", "compare", 540), "comparing", 90, 1),
        done(),
    ]);
    // The driver's reset ends the second load; the service opens the driver
    // anew before it hears of that, and is away for a while.
    let lost = load("lost");
    let proof = [vec![progress(299), progress(300), progress(600)], load("clean")].concat();
    let piece = line(json!({ "type": "piece", "number": 1, "of": 7, "side": "own" }));
    let compared = [vec![progress(60), piece], load("clean")].concat();
    let loads = vec![load("clean"), lost, load("clean"), proof, compared];
    let mut world = TestWorld::new(&service, loads);
    {
        let mut script = service.0.borrow_mut();
        (script.drops_at_report, script.gone_for) = (Some(2), 5);
    }
    let report = searched(&service, &mut world).unwrap();
    assert!(report.contains(": core clock +90 MHz\n"), "{report}");
    assert!(report.contains("2.0 % faster") && report.contains("gputuner profile keep"), "{report}");
    assert!(report.contains("did not hold: +150 MHz (after 41 s)"), "{report}");
    assert!(
        report.contains(
            "  CAREFUL: +60 MHz failed a test 11 h 55 min ago, after 8 min 31 s, so this may fail as well\n"
        ),
        "{report}"
    );
    assert_eq!(
        world.asked,
        [
            "--work hard --until-input-ends --seconds 540",
            "--work hard --until-input-ends --seconds 60",
            "--work hard --until-input-ends --seconds 120",
            "--work cycle --until-input-ends --seconds 1200",
            "--work compare --until-input-ends",
        ]
    );
    assert_eq!(
        world.notes[1..],
        [
            "warming the GPU up at its own settings, 5 to 9 min",
            "trying +150 MHz",
            "+150 MHz failed: the GPU stopped answering after 41 s",
            "waiting for the graphics driver",
            "warming up again",
            "testing +90 MHz for 20 min",
            "5 min of 20 min, no errors",
            "10 min of 20 min, no errors",
            "comparing +90 MHz with the GPU's own settings, about 3 min",
            "measuring, 1 of 7",
        ]
    );
    assert!(world.awake);
    // Every end was said, that of the load that was lost on a new connection.
    let ends: Vec<Value> = service.told(Method::EndTest).iter().map(|told| told["end"].clone()).collect();
    assert_eq!(ends, ["clean", "lost", "clean", "clean", "clean"]);
    assert_eq!((service.0.borrow().connects, world.slept_s), (6, 5 + 2));
    let started = &service.told(Method::StartSearch)[0];
    assert_eq!((&started["goal"], &started["resume"]), (&json!("faster"), &json!(false)));
}

/// The same step at a power limit of `watts`.
fn at(watts: u32, step: Next) -> Next {
    let Next::Step(mut step) = step else { panic!("a step") };
    step["state"]["run"]["power_limit_mw"] = json!(watts * 1000);
    Next::Step(step)
}

#[test]
fn a_search_for_less_power_says_the_power_it_tries() {
    let compare = || step(test("comparison", "compare", 540), "fitting", 120, 1);
    let prove = || step(test("stability", "cycle", 1200), "proving", 120, 1);
    let last = example("get_search_quieter.response.json")["result"]["state"].clone();
    let done = json!({ "step": { "do": "done", "result": last["last"].clone() }, "state": last });
    let service = Service::new(vec![compare(), at(135, compare()), at(135, prove()), Next::Step(done)]);
    let mut world = TestWorld::new(&service, vec![load("clean"), load("clean"), load("clean")]);
    let quieter = Auto { action: Action::Run(SearchGoal::Quieter), gpu: None };
    let report = run_in(&mut service.clone(), &quieter, false, &mut world).unwrap();
    assert!(report.contains(": core clock +90 MHz, voltage limit 925 mV, power limit 131 W\n"), "{report}");
    assert!(report.contains("did not hold: +180 MHz (after 41 s), +120 MHz (after 11 min 44 s)"), "{report}");
    assert_eq!(
        world.notes[2..],
        [
            "comparing +120 MHz with the GPU's own settings, about 3 min",
            "comparing +120 MHz at 135 W with the GPU's own settings, about 3 min",
            "testing +120 MHz at 135 W for 20 min",
        ]
    );
    assert_eq!(service.told(Method::StartSearch)[0]["goal"], json!("quieter"));
}

#[test]
fn a_search_for_the_memory_clock_hands_on_how_fast_the_memory_was() {
    let as_memory = |step: Next, held: Option<(i32, i32)>| {
        let Next::Step(mut step) = step else { panic!("a step") };
        let run = &mut step["state"]["run"];
        run["goal"] = json!("memory");
        run["held_khz"] = json!(held.map(|(mhz, _)| mhz * 1000));
        if let Some((_, gain)) = held {
            run["memory_gain_hundredths"] = json!(gain);
        }
        Next::Step(step)
    };
    let check = |offset, held| as_memory(step(test("check", "memory", 60), "climbing", offset, 0), held);
    let Next::Step(mut done) = done() else { panic!("a step") };
    for result in ["/step/result", "/state/last"] {
        let result = done.pointer_mut(result).unwrap();
        (result["goal"], result["offset_khz"]) = (json!("memory"), json!(1_000_000));
    }
    let service = Service::new(vec![
        as_memory(step(test("check", "memory", 540), "settling", 0, 0), None),
        check(200, None),
        check(400, Some((200, 111))),
        check(600, Some((400, -40))),
        as_memory(step(test("stability", "memory", 1200), "proving", 200, 0), None),
        Next::Step(done),
    ]);
    let measured = |speed: u64| {
        let end = json!({
            "type": "end", "outcome": "clean", "detail": null, "every_kind_checked": true,
            "counts": { "checks": 5000 }, "memory_bytes_per_s": speed,
        });
        vec![progress(1), line(end), Said::Ended(Some(0))]
    };
    let loads = [534, 540, 545, 543, 540].map(|speed| measured(speed * 1_000_000_000));
    let mut world = TestWorld::new(&service, loads.to_vec());
    let memory = Auto { action: Action::Run(SearchGoal::Memory), gpu: None };
    let report = run_in(&mut service.clone(), &memory, false, &mut world).unwrap();
    assert!(report.contains(": memory clock +1000 MHz\n"), "{report}");
    assert_eq!(world.asked[0], "--work memory-cycle --until-input-ends --seconds 540");
    assert!(world.asked.iter().all(|asked| asked.starts_with("--work memory-cycle ")), "{:?}", world.asked);
    assert_eq!(
        world.notes[1..],
        [
            "warming the GPU up, 5 to 9 min",
            "trying +200 MHz",
            "trying +400 MHz; at +200 MHz the memory is 1.1 % faster",
            "trying +600 MHz; at +400 MHz the memory is 0.4 % slower",
            "testing +200 MHz for 20 min",
        ]
    );
    let speeds: Vec<Value> =
        service.told(Method::EndTest).iter().map(|told| told["memory_bytes_per_s"].clone()).collect();
    assert_eq!(speeds[..2], [json!(534_000_000_000u64), json!(540_000_000_000u64)]);
    // Another search's load may say it too: that is not asked for.
    let service = Service::new(vec![step(test("check", "hard", 60), "climbing", 60, 0), super::tests::done()]);
    let mut world = TestWorld::new(&service, vec![measured(5)]);
    searched(&service, &mut world).unwrap();
    assert!(service.told(Method::EndTest)[0].get("memory_bytes_per_s").is_none());
}

#[test]
fn a_search_is_gone_on_with_as_what_it_was() {
    let mut left = example("get_search_left.response.json")["result"]["state"]["left"].clone();
    left["goal"] = json!("quieter");
    for (left, goal) in [(Some(left), "quieter"), (None, "faster")] {
        let service = Service::new(vec![done()]);
        service.0.borrow_mut().left = left;
        let mut world = TestWorld::new(&service, Vec::new());
        let on = Auto { action: Action::Continue, gpu: None };
        run_in(&mut service.clone(), &on, false, &mut world).unwrap();
        let started = &service.told(Method::StartSearch)[0];
        assert_eq!((&started["goal"], &started["resume"]), (&json!(goal), &json!(true)));
    }
}

#[test]
fn a_connection_that_is_lost_is_not_the_user_stopping() {
    let service = Service::new(vec![step(test("check", "hard", 60), "climbing", 60, 0), done()]);
    let mut world = TestWorld::new(&service, vec![load("stopped")]);
    service.0.borrow_mut().drops_at_report = Some(1);
    searched(&service, &mut world).unwrap();
    assert_eq!(world.stopped.get(), 1);
    let end = &service.told(Method::EndTest)[0];
    assert_eq!((&end["end"], &end["detail"]), (&json!("unusable"), &json!("the service could not be reached")));

    // An end whose answer was lost is said again.
    let service = Service::new(vec![step(test("check", "hard", 60), "climbing", 60, 0), done()]);
    let mut world = TestWorld::new(&service, vec![load("clean")]);
    service.0.borrow_mut().drops_at_end = true;
    searched(&service, &mut world).unwrap();
    let ends = service.told(Method::EndTest);
    assert_eq!((ends.len(), &ends[0]), (2, &ends[1]));
}

#[test]
fn ctrl_c_between_two_steps_stops_the_search_once() {
    let service = Service::new(vec![
        step(wait(), "recovering", 0, 1),
        step(wait(), "recovering", 0, 1),
        step(wait(), "recovering", 0, 1),
        done_as("stopped", "it was stopped"),
    ]);
    let mut world = TestWorld::new(&service, Vec::new());
    world.ctrl_c_after_s = 2;
    let Err(CliError::TestUnfinished { report, why }) = searched(&service, &mut world) else {
        panic!("it did not finish")
    };
    assert!(report.contains(": stopped\n") && why.contains("did not finish"), "{report}{why}");
    assert_eq!(service.told(Method::CancelSearch).len(), 1);
}

#[test]
fn a_service_that_is_gone_or_has_forgotten_the_search_is_said() {
    // Gone for good: it is tried for as long as the service waits itself.
    let service = Service::new(vec![step(test("check", "hard", 60), "climbing", 60, 0)]);
    let mut world = TestWorld::new(&service, vec![load("stopped")]);
    {
        let mut script = service.0.borrow_mut();
        (script.drops_at_report, script.gone_for) = (Some(1), u32::MAX);
    }
    let error = searched(&service, &mut world).unwrap_err().to_string();
    assert!(error.contains("not running any more. The load is stopped"), "{error}");
    assert_eq!(world.slept_s, u64::from(RETRY_LIMIT_S));

    // Started anew: it says how the search ended.
    let service = Service::new(vec![
        step(test("check", "hard", 60), "climbing", 60, 0),
        Next::Refuses("not_found"),
    ]);
    let mut world = TestWorld::new(&service, vec![load("clean")]);
    assert!(searched(&service, &mut world).unwrap().contains("+90 MHz"));
    assert_eq!(service.told(Method::GetSearch).len(), 1);
}

#[test]
fn what_found_nothing_is_no_success_and_a_refusal_is_the_services_sentence() {
    let service = Service::new(vec![done_as("nothing", "no higher core clock held on this GPU")]);
    let mut world = TestWorld::new(&service, Vec::new());
    let Err(CliError::TestUnfinished { report, why }) = searched(&service, &mut world) else {
        panic!("nothing was found")
    };
    assert!(report.contains(": nothing faster found\n  no higher core clock held"), "{report}");
    assert_eq!(why, "nothing faster was found");

    let refused = |code: &str| {
        let mut fake = Fake::one_gpu();
        fake.refuse(Method::StartSearch, code, "something else keeps this GPU busy");
        let service = Service::new(Vec::new());
        run_in(&mut fake, &start(), false, &mut TestWorld::new(&service, Vec::new())).unwrap_err()
    };
    assert!(matches!(refused("not_available"), CliError::Refused(why) if why.contains("busy")));
    assert!(matches!(refused("unknown_method"), CliError::AutoTuneServiceTooOld { .. }));
    assert!(matches!(refused("access_denied"), CliError::TestNotPermitted(_)));
}

#[test]
fn it_shows_how_it_stands_and_what_it_does() {
    let state = |name: &str, at: &str| state_of(example(name).pointer(at).unwrap()).unwrap();
    let shown = |state: &SearchState| text::show(state, Standing::Unknown, NOW);
    let running = shown(&state("get_search.response.json", "/result"));
    assert!(running.contains("trying +60 MHz\n  about 29 min left\n  highest that held: +30 MHz"), "{running}");
    assert!(running.contains("tune auto stop") && !running.contains("--yes"), "{running}");
    let recovering = shown(&state("search.event.json", "/data"));
    assert!(recovering.contains("waiting for the graphics driver"), "{recovering}");
    assert!(recovering.contains("+150 MHz failed: the GPU stopped answering after 41 s"), "{recovering}");
    let left = shown(&state("get_search_left.response.json", "/result"));
    assert!(left.contains("tried +120 MHz") && left.contains("tune auto continue --yes"), "{left}");
    let stopped = shown(&state("get_search_stopped.response.json", "/result"));
    assert!(stopped.starts_with("The auto-tuner was stopped at +600 MHz on GPU pci-"), "{stopped}");
    assert!(stopped.contains("To go on below that: gputuner tune auto continue --yes\n"), "{stopped}");
    let last = shown(&state("next_search_step_done.response.json", "/result"));
    assert!(last.contains("2 min ago: core clock +90 MHz\n"), "{last}");
    let fresh = shown(&SearchState::default());
    assert!(fresh.contains("40 to 50 min") && fresh.ends_with("gputuner tune auto memory --yes\n"), "{fresh}");
    assert!(fresh.lines().all(|line| line.len() <= 100), "{fresh}");

    let service = Service::new(Vec::new());
    let mut world = TestWorld::new(&service, Vec::new());
    let mut ask = |action, json| {
        let auto = Auto { action, gpu: None };
        run_in(&mut service.clone(), &auto, json, &mut world).unwrap()
    };
    assert_eq!(ask(Action::Stop, false), "The auto-tuner is told to stop.\n");
    assert_eq!(ask(Action::Discard, false), "Forgotten.\n");
    let printed: Value = serde_json::from_str(&ask(Action::Show, true)).unwrap();
    assert_eq!(printed["state"]["last"]["offset_khz"], 90_000);
}

#[test]
fn what_to_do_with_a_result_goes_by_where_its_profile_stands_now() {
    let shown = |tuning: Option<Value>, profile_state: &'static str| {
        let service = Service::new(Vec::new());
        (service.0.borrow_mut().tuning, service.0.borrow_mut().profile_state) = (tuning, profile_state);
        let mut world = TestWorld::new(&service, Vec::new());
        let auto = Auto { action: Action::Show, gpu: None };
        run_in(&mut service.clone(), &auto, false, &mut world).unwrap()
    };
    let applied = |id: &str| Some(json!({ "status": "applied", "profile": id }));
    let trial = shown(applied(FOUND), "on_trial");
    assert!(trial.contains("  It is applied, on trial. To keep it: gputuner profile keep."), "{trial}");
    let kept = shown(applied(FOUND), "kept");
    assert!(kept.contains("  It is applied and kept. To put it back: gputuner tune revert\n"), "{kept}");
    // Another profile is applied, and none.
    for tuning in [applied("p-other"), Some(json!({ "status": "none", "applied": null }))] {
        let text = shown(tuning, "kept");
        assert!(text.contains("  It is not applied now.\n") && !text.contains("tune revert"), "{text}");
    }
    // Nothing is said when the service cannot say.
    for tuning in [None, Some(json!({ "status": "unknown" }))] {
        let text = shown(tuning, "kept");
        assert!(text.contains("+90 MHz held") && !text.contains("  It is "), "{text}");
    }
}

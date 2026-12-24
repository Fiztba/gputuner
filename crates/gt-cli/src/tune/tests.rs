//! Tests of `tune` against a fake source that answers with the examples in
//! `schemas/`: what is shown as text and as JSON, what is sent, and which
//! GPU a command is about. Nothing here reaches a service or any hardware.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use super::*;
use crate::source::OnSample;

/// The GPU of the tuning examples, and the first of the two `get_system`
/// lists.
pub(crate) const NVIDIA: &str = "pci-10de-2860-0100";
pub(crate) const NVIDIA_LABEL: &str = "pci-10de-2860-0100 (NVIDIA GeForce RTX 4070 Laptop GPU)";
/// The second GPU `get_system` lists.
pub(crate) const INTEL: &str = "pci-8086-a788-0002";

/// The moment the tests run at: 12 min 34 s after the examples' apply and
/// 19 min 15 s after their incident.
pub(crate) const NOW: u64 = 1_762_791_155;

/// One example from `schemas/`.
pub(crate) fn example(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// What the fake answers to one method.
pub(crate) enum Answer {
    /// The `result` of a successful response.
    Result(Value),
    /// The service refused, with this code and this sentence.
    Refused(String, String),
    /// The pipe failed.
    Pipe(&'static str),
    /// Direct mode could not read what is applied.
    StateUnknown(&'static str),
}

/// Answers from a fixed table and remembers what it was asked.
pub(crate) struct Fake {
    pub name: &'static str,
    answers: HashMap<Method, Answer>,
    /// Answers for one GPU only; they go before `answers`.
    pub for_gpu: HashMap<(Method, String), Value>,
    pub calls: Vec<(Method, Value)>,
}

impl Fake {
    /// A service that answers every method with its example: a machine with
    /// two GPUs.
    pub fn service() -> Self {
        let mut fake = Self {
            name: "service",
            answers: HashMap::new(),
            for_gpu: HashMap::new(),
            calls: Vec::new(),
        };
        for method in [
            Method::GetSystem,
            Method::GetControls,
            Method::GetTuningState,
            Method::Apply,
            Method::Revert,
            Method::GetSettings,
        ] {
            let result = example(&format!("{}.response.json", method.name()))["result"].clone();
            fake.answer(method, Answer::Result(result));
        }
        fake
    }

    /// The same with a second GPU that can be tuned as well, not one that
    /// only Windows' counters are read of.
    pub fn two_to_tune() -> Self {
        let mut fake = Self::service();
        fake.answer(Method::GetSystem, Answer::Result(two_to_tune()));
        fake
    }

    /// The same on a machine with one GPU, the first of the example's two.
    pub fn one_gpu() -> Self {
        let mut fake = Self::service();
        let mut system = example("get_system.response.json")["result"].clone();
        system["gpus"].as_array_mut().unwrap().truncate(1);
        fake.answer(Method::GetSystem, Answer::Result(system));
        fake
    }

    pub fn answer(&mut self, method: Method, answer: Answer) {
        self.answers.insert(method, answer);
    }

    /// Makes `method` fail as the service does, with `code` and `message`.
    pub fn refuse(&mut self, method: Method, code: &str, message: &str) {
        self.answer(method, Answer::Refused(code.to_owned(), message.to_owned()));
    }

    /// The methods that were called, in order.
    pub fn methods(&self) -> Vec<Method> {
        self.calls.iter().map(|(method, _)| *method).collect()
    }
}

impl Source for Fake {
    fn name(&self) -> &'static str {
        self.name
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        let gpu = params["gpu"].as_str().unwrap_or_default().to_owned();
        self.calls.push((method, params));
        if let Some(result) = self.for_gpu.get(&(method, gpu)) {
            return Ok(result.clone());
        }
        match self.answers.get(&method) {
            Some(Answer::Result(result)) => Ok(result.clone()),
            Some(Answer::Refused(code, message)) => Err(CliError::Service {
                method: method.name().to_owned(),
                code: code.clone(),
                message: message.clone(),
            }),
            Some(Answer::Pipe(reason)) => Err(CliError::Pipe((*reason).to_owned())),
            Some(Answer::StateUnknown(reason)) => Err(CliError::StateUnknown((*reason).to_owned())),
            None => panic!("'{}' was not expected", method.name()),
        }
    }

    fn stream(&mut self, _: Duration, _: OnSample<'_>) -> Result<u64, CliError> {
        Ok(0)
    }
}

pub(crate) fn tune(action: Action, gpu: Option<&str>) -> Tune {
    Tune { action, gpu: gpu.map(str::to_owned), vf_curve: None }
}

/// `tune set temp-limit <degrees>`.
pub(crate) fn limit(degrees: i32) -> Action {
    Action::Set(TuningValues { gpu_temp_limit_mc: Some(degrees * 1000), ..TuningValues::default() })
}

fn text(fake: &mut Fake, action: Action, gpu: Option<&str>) -> String {
    run_at(fake, &tune(action, gpu), false, NOW).unwrap()
}

fn json_of(fake: &mut Fake, action: Action, gpu: Option<&str>) -> Value {
    serde_json::from_str(&run_at(fake, &tune(action, gpu), true, NOW).unwrap()).unwrap()
}

pub(crate) fn error(fake: &mut Fake, action: Action, gpu: Option<&str>) -> CliError {
    run_at(fake, &tune(action, gpu), false, NOW).unwrap_err()
}

/// The lines of the examples' temperature limit, power limit and platform
/// power budget.
pub(crate) const EXAMPLE_CONTROLS: &str = "  controls:
    GPU temperature limit:
      state: unverified (not yet confirmed on this GPU model and driver: the first change is \
a test that is read back and can be put back)
      now: 87.0 C
      applied by GPUTuner: nothing
      range: 75.0 C to 87.0 C
      step: 1.0 C
      reduce-only: it can be lowered from the machine's own value, never raised above it
    power limit:
      state: unverified (not yet confirmed on this GPU model and driver: the first change is \
a test that is read back and can be put back)
      now: 115.0 W
      applied by GPUTuner: nothing
      range: 35.0 W to 140.0 W
      ceiling: 150.0 W (a raised power ceiling is in force: it may be set up to 150.0 W from an \
elevated administrator terminal; up to 140.0 W an ordinary terminal is enough)
      step: 1.0 W
    core rail current limit:
      state: available
      now: 120.0 A
      applied by GPUTuner: nothing
      range: 0.001 A to 120.0 A
      step: 0.1 A
    platform power budget:
      state: unavailable (this machine has no platform power controller)
    memory clock offset:
      state: unverified (not yet confirmed on this GPU model and driver: the first change is \
a test that is read back and can be put back)
      now: 0 MHz
      applied by GPUTuner: nothing
      range: -1000 MHz to +3000 MHz
      step: 1 MHz
";

#[test]
fn the_examples_controls_and_state_are_shown_in_degrees_with_reason_note_and_incident() {
    let mut fake = Fake::service();
    let shown = text(&mut fake, Action::Show, Some(NVIDIA));
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n{EXAMPLE_CONTROLS}  \
         applied: nothing\n  \
         last incident: dropped, 2025-11-10 15:53:20 UTC (19 min ago)\n    \
         the GPU temperature limit reads 87.0 C where 80.0 C was applied: the driver was reset \
         or another program changed it\n"
    );
    assert_eq!(shown, expected);
    // Both reads name the GPU as the examples' requests do, and nothing else
    // was asked: showing never calls a method that changes anything.
    let asked = json!({ "gpu": NVIDIA });
    assert_eq!(asked, example("get_controls.request.json")["params"]);
    assert_eq!(asked, example("get_tuning_state.request.json")["params"]);
    assert_eq!(
        fake.calls,
        [
            (Method::GetSystem, json!({})),
            (Method::GetControls, asked.clone()),
            (Method::GetTuningState, asked),
        ]
    );
}

#[test]
fn the_json_carries_the_examples_unchanged_in_the_units_of_the_wire() {
    let mut fake = Fake::service();
    let shown = json_of(&mut fake, Action::Show, Some(NVIDIA));
    let expected = json!({
        "source": "service",
        "gpus": [{
            "gpu": NVIDIA,
            "name": "NVIDIA GeForce RTX 4070 Laptop GPU",
            "controls": example("get_controls.response.json")["result"]["controls"],
            "state": example("get_tuning_state.response.json")["result"]["state"],
            "state_error": null,
        }],
    });
    assert_eq!(shown, expected);
    assert_eq!(shown["gpus"][0]["controls"][0]["max"], json!(87_000));
    assert_eq!(shown["gpus"][0]["controls"][1]["current"], json!(115_000));
    assert_eq!(shown["gpus"][0]["controls"][1]["max"], json!(140_000));
    assert_eq!(shown["gpus"][0]["controls"][2]["unit"], json!("milliamperes"));
    assert_eq!(shown["gpus"][0]["controls"][2]["current"], json!(120_000));
    assert_eq!(shown["gpus"][0]["controls"][3]["current"], Value::Null);
}

#[test]
fn what_is_applied_is_shown_with_what_was_there_before_since_when_and_who_asked() {
    let mut fake = Fake::one_gpu();
    // As the service answers after the examples' apply.
    let mut controls = example("get_controls.response.json")["result"].clone();
    let limit = &mut controls["controls"][0];
    limit["state"] = json!("available");
    limit["note"] = Value::Null;
    limit["current"] = json!(80_000);
    limit["applied"] = json!(80_000);
    fake.answer(Method::GetControls, Answer::Result(controls));
    let applied = example("apply.response.json")["result"]["state"].clone();
    fake.answer(Method::GetTuningState, Answer::Result(json!({ "state": applied })));

    let shown = text(&mut fake, Action::Show, None);
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         GPU temperature limit:\n      state: available\n      now: 80.0 C\n      \
         applied by GPUTuner: 80.0 C\n      range: 75.0 C to 87.0 C\n      step: 1.0 C\n      \
         reduce-only: it can be lowered from the machine's own value, never raised above it\n    \
         power limit:\n      state: unverified (not yet confirmed on this GPU model and driver: \
         the first change is a test that is read back and can be put back)\n      \
         now: 115.0 W\n      applied by GPUTuner: nothing\n      range: 35.0 W to 140.0 W\n      \
         ceiling: 150.0 W (a raised power ceiling is in force: it may be set up to 150.0 W from \
         an elevated administrator terminal; up to 140.0 W an ordinary terminal is enough)\n      \
         step: 1.0 W\n    \
         core rail current limit:\n      state: available\n      now: 120.0 A\n      \
         applied by GPUTuner: nothing\n      range: 0.001 A to 120.0 A\n      \
         step: 0.1 A\n    \
         platform power budget:\n      \
         state: unavailable (this machine has no platform power controller)\n    \
         memory clock offset:\n      state: unverified (not yet confirmed on this GPU model \
         and driver: the first change is a test that is read back and can be put back)\n      \
         now: 0 MHz\n      applied by GPUTuner: nothing\n      \
         range: -1000 MHz to +3000 MHz\n      step: 1 MHz\n  \
         applied: GPU temperature limit 80.0 C\n    \
         before GPUTuner's first change: GPU temperature limit 87.0 C\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    requested: by hand (manual)\n  \
         last incident: none\n"
    );
    assert_eq!(shown, expected);
    let shown = json_of(&mut fake, Action::Show, None);
    assert_eq!(shown["gpus"][0]["state"]["applied"], json!({ "gpu_temp_limit_mc": 80_000 }));
    assert_eq!(shown["gpus"][0]["state"]["applied_at_unix_s"], json!(1_762_790_401_u64));
}

#[test]
fn without_gpu_every_gpu_is_shown_and_with_it_only_the_one_named() {
    let mut fake = Fake::service();
    let unreadable = json!({ "gpu": INTEL, "controls": [{
        "id": "gpu_temp_limit", "state": "unavailable",
        "reason": "the backend that reads this GPU has no way to read or set it",
        "unit": "millidegrees_c", "min": null, "max": null, "step": null, "current": null,
        "applied": null, "reduce_only": true, "note": null,
    }] });
    fake.for_gpu.insert((Method::GetControls, INTEL.to_owned()), unreadable);
    let nothing = json!({ "state": {
        "gpu": INTEL, "status": "none", "applied": null, "before": null,
        "applied_at_unix_s": null, "source": null, "last_incident": null,
    } });
    fake.for_gpu.insert((Method::GetTuningState, INTEL.to_owned()), nothing);

    let shown = text(&mut fake, Action::Show, None);
    assert!(shown.contains(&format!("\nGPU {NVIDIA_LABEL}\n{EXAMPLE_CONTROLS}")), "{shown}");
    let second = format!(
        "\nGPU {INTEL} (Intel(R) UHD Graphics)\n  controls:\n    GPU temperature limit:\n      \
         state: unavailable (the backend that reads this GPU has no way to read or set it)\n  \
         applied: nothing\n  last incident: none\n"
    );
    assert!(shown.ends_with(&second), "{shown}");
    let asked: Vec<(Method, &str)> =
        fake.calls[1..].iter().map(|(m, params)| (*m, params["gpu"].as_str().unwrap())).collect();
    assert_eq!(
        asked,
        [
            (Method::GetControls, NVIDIA),
            (Method::GetTuningState, NVIDIA),
            (Method::GetControls, INTEL),
            (Method::GetTuningState, INTEL),
        ]
    );
    assert_eq!(json_of(&mut fake, Action::Show, None)["gpus"].as_array().unwrap().len(), 2);

    // Only the one named.
    let shown = text(&mut fake, Action::Show, Some(INTEL));
    assert!(shown.ends_with(&second) && !shown.contains(NVIDIA), "{shown}");
}

#[test]
fn a_gpu_that_is_not_there_is_refused_with_the_ids_before_anything_else_is_asked() {
    for action in [Action::Show, limit(80), Action::Revert] {
        let mut fake = Fake::service();
        let refused = error(&mut fake, action, Some("pci-10de-9999-0100"));
        assert!(matches!(refused, CliError::WhichGpu(_)), "{refused:?}");
        assert_eq!(
            refused.to_string(),
            format!(
                "there is no GPU with the id 'pci-10de-9999-0100' on this machine. Its GPUs \
                 are: {NVIDIA_LABEL}, {INTEL} (Intel(R) UHD Graphics)"
            )
        );
        assert_eq!(fake.methods(), [Method::GetSystem], "{action:?}");
    }
}

#[test]
fn a_machine_without_gpus_shows_none_and_has_nothing_to_tune() {
    let mut fake = Fake::service();
    fake.answer(Method::GetSystem, Answer::Result(json!({ "gpus": [] })));
    assert_eq!(
        text(&mut fake, Action::Show, None),
        "GPUTuner tuning (source: service)\nNo GPUs found.\n"
    );
    assert_eq!(json_of(&mut fake, Action::Show, None), json!({ "source": "service", "gpus": [] }));
    for action in [limit(80), Action::Revert] {
        let refused = error(&mut fake, action, None);
        assert!(matches!(refused, CliError::NoGpu), "{refused:?}");
        assert!(refused.to_string().contains("nothing to tune"), "{refused}");
    }
    let refused = error(&mut fake, limit(80), Some(NVIDIA));
    assert_eq!(
        refused.to_string(),
        format!("there is no GPU with the id '{NVIDIA}': no GPU was found on this machine")
    );
    assert!(fake.methods().iter().all(|method| *method == Method::GetSystem));
}

#[test]
fn the_in_process_engine_says_that_applying_needs_the_service_and_what_it_cannot_know() {
    let mut fake = Fake::one_gpu();
    fake.name = crate::source::DIRECT;
    let why = "what the service has applied can be read only with administrator rights or \
               through the service";
    fake.answer(Method::GetTuningState, Answer::StateUnknown(why));
    let shown = text(&mut fake, Action::Show, None);
    let start = "GPUTuner tuning (source: direct)\nThe in-process engine only reads: applying a \
                 value or putting one back needs the installed GPUTuner service (to install \
                 it: gputuner service install, from an administrator terminal).\n\nGPU ";
    assert!(shown.starts_with(start), "{shown}");
    // Not known is never shown as "nothing", for the GPU or for a control,
    // and no incident is made up.
    assert!(shown.ends_with(&format!("  applied: n/a ({why})\n")), "{shown}");
    assert!(shown.contains("      now: 87.0 C\n      applied by GPUTuner: n/a\n"), "{shown}");
    assert!(!shown.contains(": nothing") && !shown.contains("last incident"), "{shown}");
    let shown = json_of(&mut fake, Action::Show, None);
    assert_eq!(shown["source"], "direct");
    assert_eq!(shown["gpus"][0]["state"], Value::Null);
    assert_eq!(shown["gpus"][0]["state_error"], json!(why));
    // A service is never said to "only read".
    let shown = text(&mut Fake::one_gpu(), Action::Show, None);
    assert!(!shown.contains("in-process"), "{shown}");
}

#[test]
fn set_sends_the_examples_request_and_prints_what_the_service_answered() {
    let mut fake = Fake::one_gpu();
    let shown = text(&mut fake, limit(80), None);
    let expected = format!(
        "applied to GPU {NVIDIA_LABEL}, source: service\n  \
         applied now: GPU temperature limit 80.0 C\n  \
         before GPUTuner's first change: GPU temperature limit 87.0 C\n\
         This was the first confirmed write of the GPU temperature limit on this GPU model and \
         driver: it read back as written, and the control is no longer unverified.\n\
         To put back what was there before: gputuner tune revert\n"
    );
    assert_eq!(shown, expected);
    let request = example("apply.request.json");
    assert_eq!(
        fake.calls,
        [(Method::GetSystem, json!({})), (Method::Apply, request["params"].clone())]
    );

    let shown = json_of(&mut fake, limit(80), None);
    let answer = &example("apply.response.json")["result"];
    let expected = json!({
        "source": "service", "action": "set", "gpu": NVIDIA,
        "state": answer["state"], "first_confirmed": ["gpu_temp_limit"],
    });
    assert_eq!(shown, expected);
}

#[test]
fn the_reply_is_what_is_printed_and_a_later_write_is_not_called_the_first() {
    let mut fake = Fake::one_gpu();
    // The service holds something else than was asked for, and the control
    // was confirmed long ago.
    let mut answer = example("apply.response.json")["result"].clone();
    answer["state"]["applied"]["gpu_temp_limit_mc"] = json!(79_000);
    answer["first_confirmed"] = json!([]);
    fake.answer(Method::Apply, Answer::Result(answer));
    let shown = text(&mut fake, limit(80), None);
    assert!(shown.contains("  applied now: GPU temperature limit 79.0 C\n"), "{shown}");
    assert!(!shown.contains("80.0 C") && !shown.contains("first confirmed"), "{shown}");
    assert_eq!(shown.lines().count(), 4, "{shown}");
    // A reply that does not say what is applied is not dressed up as one.
    fake.answer(Method::Apply, Answer::Result(json!({ "state": { "status": "applied" } })));
    let refused = error(&mut fake, limit(80), None);
    assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
    assert!(refused.to_string().contains("'gputuner tune' shows it"), "{refused}");
}

/// The example's `get_system` with a second GPU that can be tuned.
pub(crate) fn two_to_tune() -> Value {
    let mut system = example("get_system.response.json")["result"].clone();
    system["gpus"][1]["backend"] = json!("nvidia");
    system
}

#[test]
fn a_change_goes_to_the_only_gpu_that_can_be_tuned() {
    // The laptop's processor graphics, of which nothing can be set, whichever
    // backend reads them.
    let mut system = example("get_system.response.json")["result"].clone();
    assert_eq!(system["gpus"][1]["backend"], "generic");
    for backend in ["generic", "intel", "amd"] {
        system["gpus"][1]["backend"] = json!(backend);
        let settable: Vec<bool> = gpus_of(&system).iter().map(|gpu| gpu.settable).collect();
        assert_eq!(settable, [true, false], "{backend}");
    }
    let mut fake = Fake::service();
    text(&mut fake, limit(80), None);
    assert_eq!(fake.calls[1], (Method::Apply, example("apply.request.json")["params"].clone()));
    text(&mut fake, Action::Revert, None);
    assert_eq!(fake.calls[3], (Method::Revert, example("revert.request.json")["params"].clone()));
}

#[test]
fn with_two_gpus_a_change_needs_gpu_and_the_message_lists_the_ids() {
    for (action, command) in [(limit(80), "tune set"), (Action::Revert, "tune revert")] {
        let mut fake = Fake::two_to_tune();
        let refused = error(&mut fake, action, None);
        assert!(matches!(refused, CliError::WhichGpu(_)), "{refused:?}");
        assert_eq!(
            refused.to_string(),
            format!(
                "this machine has 2 GPUs, so '{command}' has to be told which one: add --gpu \
                 <id> with one of {NVIDIA_LABEL}, {INTEL} (Intel(R) UHD Graphics)"
            )
        );
        // Nothing was asked to change: no GPU is ever picked for the user.
        assert_eq!(fake.methods(), [Method::GetSystem]);
    }
    // Named, it goes to that GPU, and the hint for putting it back names it.
    let mut fake = Fake::service();
    let shown = text(&mut fake, limit(80), Some(NVIDIA));
    let hint = format!("To put back what was there before: gputuner tune revert --gpu {NVIDIA}\n");
    assert!(shown.ends_with(&hint), "{shown}");
    assert_eq!(fake.calls[1], (Method::Apply, example("apply.request.json")["params"].clone()));
    text(&mut fake, Action::Revert, Some(NVIDIA));
    assert_eq!(fake.calls[3], (Method::Revert, example("revert.request.json")["params"].clone()));
}

#[test]
fn revert_prints_what_was_put_back_or_that_nothing_was_applied() {
    let mut fake = Fake::one_gpu();
    let shown = text(&mut fake, Action::Revert, None);
    let expected = format!(
        "put back on GPU {NVIDIA_LABEL}, source: service\n  \
         put back: GPU temperature limit 87.0 C\n  applied now: nothing\n"
    );
    assert_eq!(shown, expected);
    let request = example("revert.request.json");
    assert_eq!(
        fake.calls,
        [(Method::GetSystem, json!({})), (Method::Revert, request["params"].clone())]
    );
    let answer = example("revert.response.json")["result"].clone();
    let expected = json!({
        "source": "service", "action": "revert", "gpu": NVIDIA,
        "state": answer["state"], "restored": { "gpu_temp_limit_mc": 87_000 },
    });
    assert_eq!(json_of(&mut fake, Action::Revert, None), expected);

    // Nothing was applied: the service restored nothing.
    let mut nothing = answer;
    nothing["restored"] = json!({});
    fake.answer(Method::Revert, Answer::Result(nothing));
    assert_eq!(
        text(&mut fake, Action::Revert, None),
        format!(
            "nothing was applied to GPU {NVIDIA_LABEL}, source: service\n  nothing was changed\n"
        )
    );
    assert_eq!(json_of(&mut fake, Action::Revert, None)["restored"], json!({}));
    // A reply without `restored` says neither.
    fake.answer(Method::Revert, Answer::Result(json!({ "state": {} })));
    let refused = error(&mut fake, Action::Revert, None);
    assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
}

#[test]
fn what_a_newer_service_says_is_shown_by_its_wire_name_and_never_dropped() {
    let mut fake = Fake::one_gpu();
    let controls = json!({ "gpu": NVIDIA, "controls": [
        { "id": "mem_clock_offset", "state": "read_only", "unit": "kilohertz", "min": -500_000,
          "max": 1_500_000, "step": 1_000, "current": 0, "applied": null, "reduce_only": false,
          "note": "this build does not set it yet" },
        { "id": "rgb_lights", "state": "available", "unit": "lumens", "min": null, "max": null,
          "step": null, "current": 7, "applied": 7, "reduce_only": false, "note": null },
    ] });
    fake.answer(Method::GetControls, Answer::Result(controls));
    let state = json!({ "state": {
        "gpu": NVIDIA, "status": "on_trial",
        "applied": { "gpu_temp_limit_mc": 80_500, "memory_clock_offset_khz": 150_000 },
        "before": { "gpu_temp_limit_mc": 87_000 }, "applied_at_unix_s": NOW + 60,
        "source": "start_up", "last_incident": { "at_unix_s": null, "kind": "put_back_failed" },
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let shown = text(&mut fake, Action::Show, None);
    let expected = format!(
        "GPUTuner tuning (source: service)\n\nGPU {NVIDIA_LABEL}\n  controls:\n    \
         memory clock offset:\n      state: read_only (this build does not set it yet)\n      \
         now: 0 MHz\n      applied by GPUTuner: nothing\n      \
         range: -500 MHz to +1500 MHz\n      step: 1 MHz\n    \
         rgb lights:\n      state: available\n      now: 7 lumens\n      \
         applied by GPUTuner: 7 lumens\n      range: n/a\n      step: n/a\n  \
         applied: GPU temperature limit 80.5 C, memory clock offset +150 MHz\n    \
         status: on_trial\n    before GPUTuner's first change: GPU temperature limit 87.0 C\n    \
         since: 2025-11-10 16:13:35 UTC\n    requested: by the service when it started, from \
         the profile marked to apply at start (start_up)\n  \
         last incident: put back failed, n/a\n    n/a\n"
    );
    assert_eq!(shown, expected);
}

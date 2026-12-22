//! Tests of `override plan`: how the command line is read, what is asked,
//! `--json`, refusals and which GPU it is about. A fake source answers with
//! the examples in `schemas/`; nothing here reaches a service or any
//! hardware.

use std::cell::Cell;

use gt_core::{OverridePlan, OverrideRequest, OverrideWarningId};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::text::{DIRECT_NO_IMAGE, DIRECT_NO_MAP};
use crate::ceiling::tests::{clean_state, example_state};
use crate::ceiling::{run as run_override, Action, Override};
use crate::source::CliError;
use crate::tune::tests::{example, Answer, Fake, INTEL, NVIDIA, NVIDIA_LABEL};
use crate::{failure_code, open_with, parse as parse_line, pipe, Command, Invocation, USAGE};

/// The plan of the `plan_override` example.
pub(crate) fn example_plan() -> OverridePlan {
    let reply = example("plan_override.response.json")["result"].clone();
    serde_json::from_value(reply["plan"].clone()).unwrap()
}

/// The request of the `plan_override` example.
pub(crate) fn example_request() -> OverrideRequest {
    let params = example("plan_override.request.json")["params"].clone();
    serde_json::from_value(params["request"].clone()).unwrap()
}

/// The result of `plan_override` that carries `plan`.
pub(crate) fn reply(plan: &OverridePlan) -> Value {
    json!({ "plan": plan })
}

/// A source with one GPU, the examples' NVIDIA GPU, that answers
/// `plan_override` with `plan`.
pub(crate) fn planning(plan: &OverridePlan) -> Fake {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::PlanOverride, Answer::Result(reply(plan)));
    fake
}

fn plan_command(request: OverrideRequest, gpu: Option<&str>) -> Override {
    Override { action: Action::Plan(request), gpu: gpu.map(str::to_owned) }
}

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    parse_line(&args)
}

fn command(words: &[&str]) -> Command {
    match parsed(words) {
        Ok(Invocation::Client(args)) => args.command,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn usage_error(words: &[&str]) -> String {
    match parsed(words) {
        Err(error @ CliError::Usage(_)) => {
            assert_eq!(failure_code(&error), 2);
            error.to_string()
        }
        other => panic!("{words:?}: {other:?}"),
    }
}

#[test]
fn each_form_is_read() {
    let proof = plan_command(OverrideRequest::proof(), None);
    assert_eq!(command(&["override", "plan", "--proof"]), Command::Override(proof.clone()));
    // An option may stand anywhere on the line.
    assert_eq!(command(&["--proof", "override", "plan"]), Command::Override(proof));

    let power = OverrideRequest { power_ceiling_mw: Some(200_000), ..Default::default() };
    let expected = Command::Override(plan_command(power, None));
    assert_eq!(command(&["override", "plan", "--power", "200"]), expected);
    assert_eq!(command(&["override", "plan", "--power=200"]), expected);

    let core = OverrideRequest { core_rail_ceiling_ma: Some(216_000), ..Default::default() };
    let expected = Command::Override(plan_command(core, Some("g1")));
    assert_eq!(command(&["override", "plan", "--core-amps", "216", "--gpu", "g1"]), expected);

    let input = OverrideRequest { input_current_ceiling_ma: Some(14_300), ..Default::default() };
    let expected = Command::Override(plan_command(input, None));
    assert_eq!(command(&["override", "plan", "--input-amps=14.3"]), expected);

    // Everything at once; a warning named twice is acknowledged once, in
    // the order it was first named.
    let all = OverrideRequest {
        proof: false,
        power_ceiling_mw: Some(280_500),
        core_rail_ceiling_ma: Some(300_000),
        input_current_ceiling_ma: Some(20_125),
        acknowledged: vec![
            OverrideWarningId::CurrentBeyondProportion,
            OverrideWarningId::FarAboveFactory,
        ],
    };
    let line = [
        "--gpu=g1",
        "override",
        "--acknowledge",
        "current_beyond_proportion",
        "plan",
        "--power",
        "280.5",
        "--core-amps",
        "300",
        "--input-amps",
        "20.125",
        "--acknowledge=far_above_factory",
        "--acknowledge",
        "current_beyond_proportion",
        "--json",
    ];
    assert_eq!(command(&line), Command::Override(plan_command(all, Some("g1"))));
    let Ok(Invocation::Client(args)) = parsed(&line) else { panic!() };
    assert!(args.json && !args.direct);
    // The adapter's warning is acknowledged by its name, as the others are.
    let adapter = OverrideRequest {
        power_ceiling_mw: Some(200_000),
        acknowledged: vec![OverrideWarningId::AdapterRating],
        ..Default::default()
    };
    assert_eq!(
        command(&["override", "plan", "--power", "200", "--acknowledge", "adapter_rating"]),
        Command::Override(plan_command(adapter.clone(), None))
    );
    assert_eq!(
        command(&["override", "plan", "--power=200", "--acknowledge=adapter_rating"]),
        Command::Override(plan_command(adapter, None))
    );
    // The example's request is one of these forms.
    let example_line = [
        "override",
        "plan",
        "--power",
        "230",
        "--core-amps",
        "250",
        "--acknowledge",
        "far_above_factory",
    ];
    assert_eq!(command(&example_line), Command::Override(plan_command(example_request(), None)));
}

#[test]
fn each_usage_error_is_refused_with_exit_code_2() {
    let needs = "override plan needs --proof, or at least one of --power <watts>, --core-amps \
                 <amperes> and --input-amps <amperes> (for example: gputuner override plan \
                 --power 200)";
    assert_eq!(usage_error(&["override", "plan"]), needs);
    // An acknowledgement alone names no value.
    assert_eq!(usage_error(&["override", "plan", "--acknowledge", "far_above_factory"]), needs);

    let with_value = "--proof cannot be given together with --power or --input-amps: the proof \
                      raises nothing, so it names no ceiling";
    assert_eq!(
        usage_error(&["override", "plan", "--proof", "--power", "200", "--input-amps", "14"]),
        with_value
    );
    let with_ack = usage_error(&["override", "plan", "--proof", "--acknowledge", "far_above_factory"]);
    assert!(with_ack.starts_with("--acknowledge goes with a ceiling"), "{with_ack}");
    assert_eq!(usage_error(&["override", "plan", "--proof=yes"]), "--proof takes no value");

    let unknown = "'too_hot' is not a warning --acknowledge knows (use: far_above_factory, \
                   current_beyond_proportion, adapter_rating)";
    assert_eq!(usage_error(&["override", "plan", "--power", "200", "--acknowledge", "too_hot"]), unknown);
    let no_name = "--acknowledge needs the name of a warning (use: far_above_factory, \
                   current_beyond_proportion, adapter_rating)";
    assert_eq!(usage_error(&["override", "plan", "--power", "200", "--acknowledge"]), no_name);
    assert_eq!(usage_error(&["override", "plan", "--acknowledge", "--power", "200"]), no_name);

    let power_needs =
        "--power needs the power ceiling in watts (for example: gputuner override plan --power 200)";
    assert_eq!(usage_error(&["override", "plan", "--power"]), power_needs);
    assert_eq!(usage_error(&["override", "plan", "--power", "--proof"]), power_needs);
    assert_eq!(usage_error(&["override", "plan", "--power="]), power_needs);
    let core_needs = "--core-amps needs the core rail ceiling in amperes (for example: gputuner \
                      override plan --power 200)";
    assert_eq!(usage_error(&["override", "plan", "--core-amps", "-5"]), core_needs);
    assert_eq!(
        usage_error(&["override", "plan", "--power", "200", "--power", "210"]),
        "--power was given more than once"
    );
    assert_eq!(
        usage_error(&["override", "plan", "--input-amps", "1", "--input-amps=2"]),
        "--input-amps was given more than once"
    );

    for (option, typed) in [("--power", "abc"), ("--power", "0"), ("--power", "200.1234")] {
        let told = usage_error(&["override", "plan", option, typed]);
        let start = format!("'{typed}' is not the power ceiling in watts for --power: give a number");
        assert!(told.starts_with(&start), "{told}");
    }
    let told = usage_error(&["override", "plan", "--input-amps", "12,4"]);
    let start = "'12,4' is not the board input current ceiling in amperes for --input-amps";
    assert!(told.starts_with(start), "{told}");

    assert_eq!(
        usage_error(&["override", "plan", "--proof", "extra"]),
        "too many arguments for 'override plan'"
    );
    // The options belong to `override plan` alone.
    let only = "--power applies only to 'override plan' and 'override apply'";
    assert_eq!(usage_error(&["override", "--power", "200"]), only);
    assert_eq!(usage_error(&["override", "image", "a.rom", "--power", "200"]), only);
    assert_eq!(usage_error(&["tune", "--power", "200"]), only);
    assert_eq!(
        usage_error(&["status", "--proof"]),
        "--proof applies only to 'override plan' and 'override apply'"
    );
    assert_eq!(
        usage_error(&["profile", "save", "Quiet", "--acknowledge", "far_above_factory"]),
        "--acknowledge applies only to 'override plan' and 'override apply'"
    );
    // And the options of `profile save` are not taken for them.
    assert_eq!(
        usage_error(&["override", "plan", "--power-limit", "200"]),
        "--power-limit applies only to 'profile save'"
    );
    assert_eq!(
        usage_error(&["override", "keep", "--power", "200"]),
        "--power applies only to 'override plan' and 'override apply'"
    );
    // `--yes` belongs to `override apply` alone.
    assert_eq!(
        usage_error(&["override", "plan", "--proof", "--yes"]),
        "--yes applies only to 'override apply', 'override reload', 'override remove --now', \
         'override remove --offline' and 'override remove-foreign'"
    );
}

#[test]
fn the_usage_text_lists_the_forms_within_100_columns() {
    for part in [
        "\n  override plan --proof\n",
        "\n  override plan [--power <watts>] [--core-amps <amperes>] [--input-amps <amperes>]\n",
        "\n                [--acknowledge <warning>]...\n",
        "(far_above_factory, current_beyond_proportion,\n                     adapter_rating), once \
         for each.",
        "It only reads and writes nothing",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

#[test]
fn a_plan_only_reads_needs_no_rights_and_falls_back_like_the_other_reads() {
    let plan = command(&["override", "plan", "--proof"]);
    assert!(plan.without_service().is_none());
    assert!(!plan.needs_override() && !plan.direct_answers() && !plan.needs_configure());
    let level = Cell::new(None);
    let started = Cell::new(false);
    let opened = crate::open_checked(
        false,
        &plan,
        || panic!("a plan needs no rights"),
        |asked| {
            level.set(Some(asked));
            Err(CliError::ServiceNotRunning)
        },
        || {
            started.set(true);
            Ok(Box::new(Fake::one_gpu()))
        },
    );
    assert!(opened.is_ok());
    assert_eq!(level.get(), Some(pipe::Level::Identification));
    assert!(started.get());
    // With --direct the engine is started and the service never asked.
    let opened = open_with(
        true,
        &plan,
        |_| panic!("the service must not be asked"),
        || Ok(Box::new(Fake::one_gpu())),
    );
    assert!(opened.is_ok());
}

#[test]
fn the_request_goes_to_plan_override_as_the_wire_example_has_it() {
    let mut fake = planning(&example_plan());
    let text = run_override(&mut fake, &plan_command(example_request(), None), false).unwrap();
    assert!(text.starts_with("GPUTuner power-ceiling override plan (source: service)\n"), "{text}");
    assert_eq!(fake.methods(), [Method::GetSystem, Method::PlanOverride]);
    assert_eq!(fake.calls[1].1, example("plan_override.request.json")["params"]);
    let proof = plan_command(OverrideRequest::proof(), Some(NVIDIA));
    fake.calls.clear();
    run_override(&mut fake, &proof, false).unwrap();
    assert_eq!(fake.calls[1].1, json!({ "gpu": NVIDIA, "request": { "proof": true } }));
}

#[test]
fn json_is_the_plan_as_the_service_gave_it() {
    let mut fake = planning(&example_plan());
    let printed = run_override(&mut fake, &plan_command(example_request(), None), true).unwrap();
    let out: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(out, example("plan_override.response.json")["result"]["plan"]);
    assert!(printed.ends_with("}\n"), "{printed}");
}

#[test]
fn a_refused_request_prints_the_services_sentence_and_exits_with_code_1() {
    let sentence = "a ceiling of 140.0 W is not above the factory maximum of 140.0 W; there is \
                    nothing to raise";
    for code in ["invalid_params", "out_of_range", "not_found"] {
        let mut fake = Fake::one_gpu();
        fake.refuse(Method::PlanOverride, code, sentence);
        let power = OverrideRequest { power_ceiling_mw: Some(140_000), ..Default::default() };
        let error = run_override(&mut fake, &plan_command(power, None), false).unwrap_err();
        assert!(matches!(&error, CliError::Refused(told) if told == sentence), "{code}: {error:?}");
        assert_eq!(error.to_string(), sentence);
        assert_eq!(failure_code(&error), 1);
    }
    // An older service is named, with how to upgrade it.
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::PlanOverride, "unknown_method", "unknown method 'plan_override'");
    let error = run_override(&mut fake, &plan_command(OverrideRequest::proof(), None), false)
        .unwrap_err();
    assert!(matches!(error, CliError::PlanServiceTooOld { .. }), "{error:?}");
    let text = error.to_string();
    for part in [
        "an older version than this program",
        "does not know 'plan_override'",
        "run 'gputuner service install' again from an administrator terminal",
        "gputuner --direct override plan",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    assert_eq!(failure_code(&error), 1);
    // Anything else is passed on as it was.
    fake.refuse(Method::PlanOverride, "internal", "broke");
    let error = run_override(&mut fake, &plan_command(OverrideRequest::proof(), None), false)
        .unwrap_err();
    assert!(matches!(error, CliError::Service { .. }), "{error:?}");
    // An answer that carries no plan is said to be one.
    let mut fake = Fake::one_gpu();
    fake.answer(Method::PlanOverride, Answer::Result(json!({ "plan": { "gpu": NVIDIA } })));
    let error = run_override(&mut fake, &plan_command(OverrideRequest::proof(), None), false)
        .unwrap_err();
    assert!(matches!(error, CliError::Data(_)), "{error:?}");
}

#[test]
fn an_unknown_gpu_is_refused_with_the_ids_before_anything_is_asked() {
    let mut fake = planning(&example_plan());
    let error = run_override(&mut fake, &plan_command(OverrideRequest::proof(), Some("nope")), false)
        .unwrap_err();
    assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
    assert!(error.to_string().contains(NVIDIA_LABEL), "{error}");
    assert_eq!(failure_code(&error), 2);
    assert_eq!(fake.methods(), [Method::GetSystem]);
    // With several GPUs a plan has to be told which one.
    let mut fake = Fake::two_to_tune();
    fake.answer(Method::PlanOverride, Answer::Result(reply(&example_plan())));
    let error =
        run_override(&mut fake, &plan_command(OverrideRequest::proof(), None), false).unwrap_err();
    assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("'override plan' has to be told which one") && text.contains(INTEL));
    assert_eq!(fake.methods(), [Method::GetSystem]);
    let chosen = plan_command(OverrideRequest::proof(), Some(INTEL));
    run_override(&mut fake, &chosen, false).unwrap();
    assert_eq!(fake.calls[2].1["gpu"], INTEL);
}

/// The example's plan as the in-process engine makes it without a map.
fn no_map_plan() -> OverridePlan {
    let mut plan = example_plan();
    plan.values.clear();
    plan.warnings.clear();
    plan.blockers.retain(|blocker| blocker.id != gt_core::PlanBlockerId::UnconfirmedField);
    plan.blockers.insert(
        0,
        gt_core::PlanBlocker {
            id: gt_core::PlanBlockerId::NoMap,
            text: "there is no map: no firmware image has been given for this GPU".into(),
        },
    );
    plan
}

#[test]
fn direct_mode_says_plainly_what_it_is_missing() {
    let request = plan_command(example_request(), None);
    // No image at all.
    let mut fake = planning(&no_map_plan());
    fake.name = crate::source::DIRECT;
    let mut state = example_state();
    state.image = None;
    state.map = None;
    state.no_map_reason = Some("no firmware image has been given".into());
    fake.answer(Method::GetOverride, Answer::Result(json!({ "state": state })));
    let text = run_override(&mut fake, &request, false).unwrap();
    assert!(text.contains(&format!("\n  direct mode: {DIRECT_NO_IMAGE}\n")), "{text}");
    assert_eq!(fake.methods(), [Method::GetSystem, Method::PlanOverride, Method::GetOverride]);
    // An image that gives no map.
    let mut state = example_state();
    state.map = None;
    state.no_map_reason = Some("the image does not reconcile".into());
    fake.answer(Method::GetOverride, Answer::Result(json!({ "state": state })));
    let text = run_override(&mut fake, &request, false).unwrap();
    let said = format!("\n  direct mode: {DIRECT_NO_MAP} (the image does not reconcile)\n");
    assert!(text.contains(&said), "{text}");
    // With a map nothing is added, and the service is never asked this.
    fake.answer(Method::GetOverride, Answer::Result(json!({ "state": clean_state() })));
    let text = run_override(&mut fake, &request, false).unwrap();
    assert!(!text.contains("direct mode:"), "{text}");
    let mut service = planning(&no_map_plan());
    let text = run_override(&mut service, &request, false).unwrap();
    assert!(!text.contains("direct mode:"), "{text}");
    assert_eq!(service.methods(), [Method::GetSystem, Method::PlanOverride]);
    // --json prints the plan alone, also in direct mode.
    fake.calls.clear();
    let printed = run_override(&mut fake, &request, true).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), json!(no_map_plan()));
    assert_eq!(fake.methods(), [Method::GetSystem, Method::PlanOverride]);
}

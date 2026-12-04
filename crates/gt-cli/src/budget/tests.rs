//! Tests of `budget` against a fake source that answers with the examples in
//! `schemas/`: what is sent for each form, what is printed as text and as
//! JSON, and each refusal in its words. Nothing here reaches a service, a
//! power plan or any hardware.

use super::text_tests::state_of as typed_state;
use super::watch_tests::{Script, TestWorld, BEGAN};
use super::*;
use crate::tune::tests::{example, Answer, Fake};

/// A service that answers the budget's methods with their examples.
fn service() -> Fake {
    let mut fake = Fake::service();
    for method in [
        Method::GetBudget,
        Method::StartCalibration,
        Method::CancelCalibration,
        Method::SetSystemReserve,
        Method::SetBudgetEnabled,
        Method::SetTotalDrawLimit,
    ] {
        let result = example(&format!("{}.response.json", method.name()))["result"].clone();
        fake.answer(method, Answer::Result(result));
    }
    fake
}

/// The example's state as the wire has it.
fn raw_state(name: &str) -> Value {
    example(name)["result"]["state"].clone()
}

/// Runs `action` at the examples' start, in a world that must not wait.
fn run(fake: &mut Fake, action: Action, json: bool) -> Result<String, CliError> {
    run_in(fake, action, json, &mut TestWorld(Script::new()))
}

fn text(fake: &mut Fake, action: Action) -> String {
    run(fake, action, false).unwrap()
}

fn json_of(fake: &mut Fake, action: Action) -> Value {
    serde_json::from_str(&run(fake, action, true).unwrap()).unwrap()
}

fn error(fake: &mut Fake, action: Action) -> CliError {
    run(fake, action, false).unwrap_err()
}

const RESERVE_35: Action = Action::Reserve(Some(35_000));
const LIMIT_300: Action = Action::Limit(Some(300_000));

#[test]
fn showing_asks_get_budget_once_with_no_parameters() {
    let mut fake = service();
    let shown = text(&mut fake, Action::Show);
    let request = example("get_budget.request.json")["params"].clone();
    assert_eq!(fake.calls, vec![(Method::GetBudget, request)]);
    assert_eq!(shown, text::show("service", &typed_state("get_budget.response.json"), BEGAN));
}

#[test]
fn a_calibration_without_yes_sends_nothing() {
    let step = CalibrationStep::Reserve;
    let mut fake = service();
    let shown = text(&mut fake, Action::Calibrate { step, yes: false });
    assert!(fake.calls.is_empty(), "{:?}", fake.calls);
    assert_eq!(shown, text::before_start(step, None));
    let printed = json_of(&mut fake, Action::Calibrate { step, yes: false });
    assert!(fake.calls.is_empty());
    assert_eq!(
        printed,
        json!({
            "action": "calibrate",
            "step": "reserve",
            "started": false,
            "text": text::before_start(step, None),
        })
    );
}

#[test]
fn a_calibration_with_yes_sends_the_step_as_the_wire_example_has_it() {
    let script = Script::new();
    let ended = super::watch_tests::ended("reserve", true, "stored", BEGAN);
    script.0.borrow_mut().start = Some(super::watch_tests::Reply::State(ended));
    let mut source = script.clone();
    let action = Action::Calibrate { step: CalibrationStep::Reserve, yes: true };
    run_in(&mut source, action, false, &mut TestWorld(script.clone())).unwrap();
    let calls = &script.0.borrow().calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, Method::StartCalibration);
    assert_eq!(calls[0].1, example("start_calibration.request.json")["params"]);
}

#[test]
fn cancel_reads_what_was_under_way_then_sends_cancel_and_says_what_was_cancelled() {
    let mut fake = service();
    let under_way = raw_state("start_calibration.response.json");
    fake.answer(Method::GetBudget, Answer::Result(json!({ "state": under_way })));
    let shown = text(&mut fake, Action::Cancel);
    let request = example("cancel_calibration.request.json")["params"].clone();
    let sent = vec![(Method::GetBudget, json!({})), (Method::CancelCalibration, request)];
    assert_eq!(fake.calls, sent);
    let after = text::show("service", &typed_state("cancel_calibration.response.json"), BEGAN);
    assert_eq!(shown, format!("Calibration cancelled.\n\n{after}"));
}

#[test]
fn cancel_with_nothing_under_way_says_so_and_still_sends_cancel() {
    let mut fake = service();
    let shown = text(&mut fake, Action::Cancel);
    assert_eq!(fake.methods(), vec![Method::GetBudget, Method::CancelCalibration]);
    assert!(shown.starts_with("No calibration was under way.\n\n"), "{shown}");
    // A read that fails does not hold the cancel back.
    let mut fake = service();
    fake.answer(Method::GetBudget, Answer::Pipe("the pipe broke"));
    let shown = text(&mut fake, Action::Cancel);
    assert_eq!(fake.methods(), vec![Method::GetBudget, Method::CancelCalibration]);
    assert!(shown.starts_with("Cancel sent. No calibration is under way.\n\n"), "{shown}");
}

#[test]
fn a_reserve_is_sent_in_milliwatts_and_clear_sends_null() {
    let mut fake = service();
    let shown = text(&mut fake, RESERVE_35);
    let request = example("set_system_reserve.request.json")["params"].clone();
    assert_eq!(fake.calls, vec![(Method::SetSystemReserve, request)]);
    let after = text::show("service", &typed_state("set_system_reserve.response.json"), BEGAN);
    assert_eq!(shown, format!("Reserve stored: 35.0 W.\n\n{after}"));
    // One decimal, sent exactly.
    let mut fake = service();
    let _ = text(&mut fake, Action::Reserve(Some(35_500)));
    assert_eq!(fake.calls, vec![(Method::SetSystemReserve, json!({ "mw": 35_500 }))]);
    // Clear: `null`, and the reply without a reserve.
    let mut fake = service();
    let nothing = json!({ "state": raw_state("get_budget.response.json") });
    fake.answer(Method::SetSystemReserve, Answer::Result(nothing));
    let shown = text(&mut fake, Action::Reserve(None));
    assert_eq!(fake.calls, vec![(Method::SetSystemReserve, json!({ "mw": null }))]);
    assert!(shown.starts_with("Reserve cleared.\n\n"), "{shown}");
}

#[test]
fn on_off_and_the_limit_each_send_their_method_once_as_the_wire_examples_have_it() {
    let mut fake = service();
    let shown = text(&mut fake, Action::Enable(true));
    let request = example("set_budget_enabled.request.json")["params"].clone();
    assert_eq!(fake.calls, vec![(Method::SetBudgetEnabled, request)]);
    let after = text::show("service", &typed_state("set_budget_enabled.response.json"), BEGAN);
    assert_eq!(shown, format!("Budget switched on.\n\n{after}"));

    let mut fake = service();
    let shown = text(&mut fake, LIMIT_300);
    let request = example("set_total_draw_limit.request.json")["params"].clone();
    assert_eq!(fake.calls, vec![(Method::SetTotalDrawLimit, request)]);
    assert!(shown.starts_with("Limit stored: 300.0 W.\n\nAdapter budget (source: service)\n"), "{shown}");

    // Off, and the limit cleared, as the service answers them.
    let mut fake = service();
    let off = json!({ "state": raw_state("get_budget.response.json") });
    fake.answer(Method::SetBudgetEnabled, Answer::Result(off.clone()));
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(off));
    assert!(text(&mut fake, Action::Enable(false)).starts_with("Budget switched off.\n\n"));
    assert!(text(&mut fake, Action::Limit(None)).starts_with("Limit cleared. The rating is used.\n\n"));
    assert_eq!(
        fake.calls,
        vec![
            (Method::SetBudgetEnabled, json!({ "enabled": false })),
            (Method::SetTotalDrawLimit, json!({ "mw": null })),
        ]
    );
}

#[test]
fn the_reply_is_the_truth_even_when_it_does_not_hold_what_was_sent() {
    let mut fake = service();
    let nothing = json!({ "state": raw_state("get_budget.response.json") });
    fake.answer(Method::SetSystemReserve, Answer::Result(nothing.clone()));
    fake.answer(Method::SetBudgetEnabled, Answer::Result(nothing.clone()));
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(nothing));
    assert!(text(&mut fake, RESERVE_35).starts_with("The service answered, but stored no entered reserve.\n"));
    assert!(text(&mut fake, Action::Enable(true)).starts_with("The service answered, but the budget is off.\n"));
    assert!(text(&mut fake, LIMIT_300).starts_with("The service answered, but stored no limit.\n"));
    let mut fake = service();
    assert!(text(&mut fake, Action::Reserve(None)).starts_with("The service answered, but a reserve is still stored.\n"));
    assert!(text(&mut fake, Action::Enable(false)).starts_with("The service answered, but the budget is still on.\n"));
    assert!(text(&mut fake, Action::Limit(None)).starts_with("The service answered, but a limit is still stored.\n"));
}

#[test]
fn json_gives_the_services_state_for_each_form() {
    for (action, name, example_name, sent) in [
        (Action::Show, "show", "get_budget.response.json", vec![Method::GetBudget]),
        (Action::Cancel, "cancel", "cancel_calibration.response.json", vec![Method::CancelCalibration]),
        (RESERVE_35, "reserve", "set_system_reserve.response.json", vec![Method::SetSystemReserve]),
        (Action::Enable(true), "on", "set_budget_enabled.response.json", vec![Method::SetBudgetEnabled]),
        (Action::Enable(false), "off", "set_budget_enabled.response.json", vec![Method::SetBudgetEnabled]),
        (LIMIT_300, "limit", "set_total_draw_limit.response.json", vec![Method::SetTotalDrawLimit]),
    ] {
        let mut fake = service();
        let printed = json_of(&mut fake, action);
        assert_eq!(
            printed,
            json!({ "source": "service", "action": name, "state": raw_state(example_name) }),
            "{name}"
        );
        assert_eq!(fake.methods(), sent, "{name}");
        // The state is the wire's, and reads back as the shared type.
        let state: BudgetState = serde_json::from_value(printed["state"].clone()).unwrap();
        assert_eq!(state, typed_state(example_name));
    }
}

/// The changes, with the method each sends and what it is called in a
/// sentence.
fn changes() -> [(Action, Method, &'static str); 7] {
    [
        (Action::Cancel, Method::CancelCalibration, "cancelling a calibration"),
        (RESERVE_35, Method::SetSystemReserve, "changing the system reserve"),
        (Action::Reserve(None), Method::SetSystemReserve, "changing the system reserve"),
        (Action::Enable(true), Method::SetBudgetEnabled, "switching the budget on"),
        (Action::Enable(false), Method::SetBudgetEnabled, "switching the budget off"),
        (LIMIT_300, Method::SetTotalDrawLimit, "changing the total draw limit"),
        (Action::Limit(None), Method::SetTotalDrawLimit, "changing the total draw limit"),
    ]
}

#[test]
fn each_refusal_of_a_change_is_said_in_its_own_sentence() {
    let sentence = "No adapter rating. No system reserve.";
    for (action, method, _) in changes() {
        for code in [
            "out_of_range",
            "not_available",
            "unavailable",
            "invalid_params",
            "not_supported",
            "timeout",
            "internal",
        ] {
            let mut fake = service();
            fake.refuse(method, code, sentence);
            let refused = error(&mut fake, action);
            assert!(matches!(refused, CliError::Refused(_)), "{code}: {refused:?}");
            assert_eq!(refused.to_string(), sentence, "{code}");
            assert_eq!(crate::failure_code(&refused), 1);
        }
    }
}

#[test]
fn a_refusal_for_lack_of_rights_is_said_as_adapter_set_says_it() {
    for (action, method, what) in changes() {
        let mut fake = service();
        fake.refuse(method, "access_denied", "this method needs the 'configure' access level");
        let refused = error(&mut fake, action);
        assert!(matches!(refused, CliError::BudgetNotPermitted { .. }), "{refused:?}");
        let text = refused.to_string();
        let first = format!("{what} was not permitted for this Windows account.\n");
        assert!(text.starts_with(&first), "{text}");
        for part in [
            "It may be done by a member of this computer's Administrators group (no elevated \
             prompt is needed), by SYSTEM, or by the account the service runs as.\n",
            "Any local user may read the budget's numbers: gputuner budget\n",
            "(the service said: this method needs the 'configure' access level)",
        ] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        assert_eq!(crate::failure_code(&refused), 1);
    }
    // The same for the start of a calibration.
    let script = Script::new();
    script.0.borrow_mut().start =
        Some(super::watch_tests::Reply::Refused("access_denied", "needs 'configure'"));
    let refused = script.run(CalibrationStep::Reserve, false).unwrap_err().to_string();
    assert!(refused.starts_with("starting a calibration was not permitted"), "{refused}");
    // As `adapter set` says it: the same three lines and the service's words.
    let adapter = CliError::NotPermitted("x".into()).to_string();
    assert_eq!(adapter.lines().count(), refused.lines().count());
}

#[test]
fn an_older_service_a_service_without_rights_and_a_lost_connection_are_explained() {
    let mut fake = service();
    fake.refuse(Method::GetBudget, "unknown_method", "unknown method 'get_budget'");
    let refused = error(&mut fake, Action::Show);
    assert!(matches!(refused, CliError::BudgetServiceTooOld { .. }), "{refused:?}");
    assert!(refused.to_string().contains("does not know 'get_budget'"), "{refused}");
    assert!(refused.to_string().contains("gputuner service install"), "{refused}");

    for (action, method, _) in changes() {
        let mut fake = service();
        fake.refuse(method, "unknown_method", "unknown method");
        let refused = error(&mut fake, action).to_string();
        assert!(refused.contains(&format!("does not know '{}'", method.name())), "{refused}");

        let mut fake = service();
        fake.refuse(method, "service_not_elevated", "no data folder");
        let refused = error(&mut fake, action);
        assert!(matches!(refused, CliError::BudgetServiceNotElevated), "{refused:?}");

        // A connection lost after the change was sent does not settle it.
        let mut fake = service();
        fake.answer(method, Answer::Pipe("the pipe broke"));
        let refused = error(&mut fake, action).to_string();
        assert!(
            refused.contains("the pipe broke. Whether the service did it is not known. 'gputuner budget' shows it"),
            "{refused}"
        );
    }

    // Reading passes every other refusal on as it is.
    let mut fake = service();
    fake.refuse(Method::GetBudget, "internal", "the numbers could not be read");
    let refused = error(&mut fake, Action::Show);
    assert!(matches!(refused, CliError::Service { .. }), "{refused:?}");
}

#[test]
fn a_reply_without_a_state_is_unexpected_data() {
    let forms = [
        (Action::Show, Method::GetBudget),
        (Action::Cancel, Method::CancelCalibration),
        (RESERVE_35, Method::SetSystemReserve),
        (Action::Enable(true), Method::SetBudgetEnabled),
        (LIMIT_300, Method::SetTotalDrawLimit),
    ];
    for (action, method) in forms {
        for result in [json!({}), json!({ "state": { "reserve": "much" } })] {
            let mut fake = service();
            fake.answer(method, Answer::Result(result));
            let refused = error(&mut fake, action);
            assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
        }
    }
}

#[test]
fn a_state_from_an_older_service_is_said_as_that_and_not_as_a_missing_field() {
    // The state as the service before the switch gave it: no `enabled`, no
    // `guard`.
    let older = serde_json::json!({ "state": {
        "adapter_rating_mw": null, "reserve": null, "cpu_minimum": null,
        "calibration": null, "last_calibration": null
    }});
    let text = super::state_of(&older).unwrap_err().to_string();
    for part in ["older version than this program", "gputuner service install", "Nothing was changed"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // Anything else that cannot be read keeps its own words.
    let other = super::unreadable_state("invalid type: string, expected u32").to_string();
    assert!(other.contains("could not be read") && !other.contains("older version"), "{other}");
}

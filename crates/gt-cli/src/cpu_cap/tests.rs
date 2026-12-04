//! Tests of `cpu-cap` against a fake source that answers with the examples
//! in `schemas/`: what is sent for each form, what is printed as text and as
//! JSON, and each refusal in its words. Nothing here reaches a service, a
//! power plan or any hardware.

use super::text_tests::state_of;
use super::*;
use crate::tune::tests::{example, Answer, Fake, NOW};

/// A service that answers the three methods with their examples.
fn service() -> Fake {
    let mut fake = Fake::service();
    for method in [Method::GetCpuCap, Method::SetCpuCap, Method::ClearCpuCap] {
        let result = example(&format!("{}.response.json", method.name()))["result"].clone();
        fake.answer(method, Answer::Result(result));
    }
    fake
}

fn text(fake: &mut Fake, action: Action) -> String {
    run_at(fake, action, false, NOW).unwrap()
}

fn json_of(fake: &mut Fake, action: Action) -> Value {
    serde_json::from_str(&run_at(fake, action, true, NOW).unwrap()).unwrap()
}

fn error(fake: &mut Fake, action: Action) -> CliError {
    run_at(fake, action, false, NOW).unwrap_err()
}

#[test]
fn showing_asks_get_cpu_cap_once_with_no_parameters() {
    let mut fake = service();
    let shown = text(&mut fake, Action::Show);
    assert_eq!(fake.calls, vec![(Method::GetCpuCap, json!({}))]);
    let state = state_of("get_cpu_cap.response.json");
    assert_eq!(shown, text::show("service", &state, NOW));
}

#[test]
fn set_sends_the_megahertz_as_typed_and_prints_what_the_service_answered() {
    let mut fake = service();
    let shown = text(&mut fake, Action::Set(3000));
    // The request is the wire example's, and nothing else is sent.
    let request = example("set_cpu_cap.request.json");
    assert_eq!(fake.calls, vec![(Method::SetCpuCap, request["params"].clone())]);
    let state = state_of("set_cpu_cap.response.json");
    let expected = format!(
        "cap set, source: service\n  applied now: 3000 MHz on mains\n  before GPUTuner's first \
         change: no cap on any efficiency class\nTo put back what was there before: gputuner \
         cpu-cap clear\n\n{}",
        text::show("service", &state, NOW)
    );
    assert_eq!(shown, expected);
    // A number the service will judge is sent as it is, never corrected.
    let mut fake = service();
    let _ = text(&mut fake, Action::Set(3050));
    assert_eq!(fake.calls, vec![(Method::SetCpuCap, json!({ "mhz": 3050 }))]);
}

#[test]
fn the_reply_is_the_truth_even_when_it_applies_nothing() {
    let mut fake = service();
    let none = example("get_cpu_cap.response.json")["result"].clone();
    fake.answer(Method::SetCpuCap, Answer::Result(none));
    let shown = text(&mut fake, Action::Set(3000));
    assert!(
        shown.starts_with("the service answered, but no cap is applied now (source: service)\n\n"),
        "{shown}"
    );
    assert!(!shown.contains("3000 MHz"), "{shown}");
}

#[test]
fn clear_reads_what_was_applied_then_sends_clear_and_says_what_was_put_back() {
    let mut fake = service();
    let applied = example("set_cpu_cap.response.json")["result"].clone();
    fake.answer(Method::GetCpuCap, Answer::Result(applied));
    let shown = text(&mut fake, Action::Clear);
    assert_eq!(fake.calls, vec![(Method::GetCpuCap, json!({})), (Method::ClearCpuCap, json!({}))]);
    let after = state_of("clear_cpu_cap.response.json");
    let expected = format!(
        "cap cleared, source: service\n  put back: no cap on any efficiency class\n  the plan holds \
         on mains now: no cap on any efficiency class\n\n{}",
        text::show("service", &after, NOW)
    );
    assert_eq!(shown, expected);
}

#[test]
fn clear_with_nothing_applied_says_so_and_still_sends_clear() {
    let mut fake = service();
    let shown = text(&mut fake, Action::Clear);
    assert_eq!(fake.methods(), vec![Method::GetCpuCap, Method::ClearCpuCap]);
    assert!(
        shown.starts_with(
            "no cap was applied by GPUTuner, source: service\n  nothing was changed\n\n"
        ),
        "{shown}"
    );
}

#[test]
fn clear_is_sent_also_when_what_was_applied_cannot_be_read() {
    let mut fake = service();
    fake.answer(Method::GetCpuCap, Answer::Pipe("the pipe broke"));
    let shown = text(&mut fake, Action::Clear);
    assert_eq!(fake.methods(), vec![Method::GetCpuCap, Method::ClearCpuCap]);
    assert!(
        shown.starts_with(
            "clear sent, source: service\n  the plan holds on mains now: no cap on any efficiency \
             class\n\n"
        ),
        "{shown}"
    );
}

#[test]
fn json_gives_the_services_state_for_each_form() {
    for (action, name, example_name, sent) in [
        (Action::Show, "show", "get_cpu_cap.response.json", vec![Method::GetCpuCap]),
        (Action::Set(3000), "set", "set_cpu_cap.response.json", vec![Method::SetCpuCap]),
        (Action::Clear, "clear", "clear_cpu_cap.response.json", vec![Method::ClearCpuCap]),
    ] {
        let mut fake = service();
        let printed = json_of(&mut fake, action);
        assert_eq!(
            printed,
            json!({ "source": "service", "action": name, "state": state_of(example_name) }),
            "{name}"
        );
        assert_eq!(fake.methods(), sent, "{name}");
        // The state is the wire's, and reads back as the shared type.
        let state: gt_core::cpu_cap::CpuCapState =
            serde_json::from_value(printed["state"].clone()).unwrap();
        assert_eq!(state.floor_mhz, gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ);
    }
}

#[test]
fn each_refusal_of_a_change_is_said_in_its_words() {
    // `check_cpu_cap`'s sentences, as the service sends them with `out_of_range`.
    let refusals = [
        gt_core::cpu_cap::check_cpu_cap(900, &[0, 0, 0]),
        gt_core::cpu_cap::check_cpu_cap(3050, &[0, 0, 0]),
        gt_core::cpu_cap::check_cpu_cap(20_100, &[0, 0, 0]),
        gt_core::cpu_cap::check_cpu_cap(3000, &[0, 2600, 0]),
    ];
    for refusal in refusals {
        let sentence = refusal.unwrap_err().to_string();
        let mut fake = service();
        fake.refuse(Method::SetCpuCap, "out_of_range", &sentence);
        let refused = error(&mut fake, Action::Set(3000));
        assert!(matches!(refused, CliError::Refused(_)), "{refused:?}");
        assert_eq!(refused.to_string(), sentence);
    }
    // The others whose sentence says it all, for both changes.
    for (action, method) in [(Action::Set(3000), Method::SetCpuCap), (Action::Clear, Method::ClearCpuCap)]
    {
        for code in ["out_of_range", "not_available", "readback_mismatch"] {
            let mut fake = service();
            fake.refuse(method, code, "the cap is not set in Safe Mode");
            let refused = error(&mut fake, action.clone());
            assert_eq!(refused.to_string(), "the cap is not set in Safe Mode", "{code}");
        }
    }
}

#[test]
fn a_refusal_for_lack_of_rights_is_said_as_the_tune_commands_say_it() {
    for (action, method) in [(Action::Set(3000), Method::SetCpuCap), (Action::Clear, Method::ClearCpuCap)]
    {
        let mut fake = service();
        fake.refuse(method, "access_denied", "this method needs the 'tune' access level");
        let refused = error(&mut fake, action);
        assert!(matches!(refused, CliError::CpuCapNotPermitted(_)), "{refused:?}");
        let text = refused.to_string();
        for part in [
            "was not permitted for this Windows account.\n",
            "Administrators group (no elevated prompt is needed), to SYSTEM, and to the account the \
             service runs as.\n",
            "Any local user may look at the cap: gputuner cpu-cap\n",
            "(the service said: this method needs the 'tune' access level)",
        ] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        // Exit code 1, as for `tune set`: no elevation is needed.
        assert_eq!(crate::failure_code(&refused), 1);
    }
}

#[test]
fn an_older_service_a_service_without_rights_and_other_failures_are_explained() {
    let mut fake = service();
    fake.refuse(Method::GetCpuCap, "unknown_method", "unknown method 'get_cpu_cap'");
    let refused = error(&mut fake, Action::Show);
    assert!(matches!(refused, CliError::CpuCapServiceTooOld { .. }), "{refused:?}");
    assert!(refused.to_string().contains("does not know 'get_cpu_cap'"), "{refused}");
    assert!(refused.to_string().contains("gputuner service install"), "{refused}");

    let mut fake = service();
    fake.refuse(Method::SetCpuCap, "unknown_method", "unknown method 'set_cpu_cap'");
    let refused = error(&mut fake, Action::Set(3000));
    assert!(refused.to_string().contains("does not know 'set_cpu_cap'"), "{refused}");

    let mut fake = service();
    fake.refuse(Method::SetCpuCap, "service_not_elevated", "no data folder");
    let refused = error(&mut fake, Action::Set(3000));
    assert!(matches!(refused, CliError::CpuCapServiceNotElevated), "{refused:?}");

    let mut fake = service();
    fake.refuse(Method::ClearCpuCap, "internal", "the write was refused");
    let refused = error(&mut fake, Action::Clear);
    assert_eq!(
        refused.to_string(),
        "the service could not complete the change: the write was refused (internal). 'gputuner \
         cpu-cap' shows the cap now and the newest incident"
    );

    // A connection lost after the change was sent does not settle it.
    let mut fake = service();
    fake.answer(Method::SetCpuCap, Answer::Pipe("the pipe broke"));
    let refused = error(&mut fake, Action::Set(3000)).to_string();
    assert!(refused.contains("the pipe broke. Whether the change was made is not known"), "{refused}");

    // Reading passes every other refusal on as it is.
    let mut fake = service();
    fake.refuse(Method::GetCpuCap, "internal", "the plan could not be read");
    let refused = error(&mut fake, Action::Show);
    assert!(matches!(refused, CliError::Service { .. }), "{refused:?}");
}

#[test]
fn a_reply_without_a_state_is_unexpected_data() {
    for (action, method) in [
        (Action::Show, Method::GetCpuCap),
        (Action::Set(3000), Method::SetCpuCap),
        (Action::Clear, Method::ClearCpuCap),
    ] {
        let mut fake = service();
        fake.answer(method, Answer::Result(json!({})));
        let refused = error(&mut fake, action);
        assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
    }
}

/// The groups form: the kinds are mapped to the classes `get_cpu_cap`
/// names, and the request is the `limits` example's.
#[test]
fn a_limit_for_each_group_is_sent_by_class_after_the_groups_are_read() {
    use gt_core::cpu_cap::CoreGroupKind::{Efficiency, Middle, Performance};
    let mut fake = service();
    let limited = example("set_cpu_limits.response.json")["result"].clone();
    fake.answer(Method::SetCpuCap, Answer::Result(limited));
    let asked = Action::SetGroups(vec![(Performance, Some(4500)), (Middle, None), (Efficiency, Some(3000))]);
    let shown = text(&mut fake, asked.clone());
    let request = example("set_cpu_limits.request.json");
    assert_eq!(
        fake.calls,
        vec![(Method::GetCpuCap, json!({})), (Method::SetCpuCap, request["params"].clone())]
    );
    assert!(shown.contains("\n  Performance cores (2): limit 4500 MHz; the plan held no limit before\n"), "{shown}");
    assert!(shown.contains("\n  Middle cores (2): no limit; the plan held no limit before\n"), "{shown}");
    assert!(shown.contains("\n  Efficiency cores (4): limit 3000 MHz; the plan held no limit before\n"), "{shown}");
    let json = json_of(&mut service(), asked);
    assert_eq!(json["action"], "set");
}

#[test]
fn a_group_the_machine_lacks_is_refused_with_the_groups_it_has() {
    let mut fake = service();
    let mut two = example("get_cpu_cap.response.json")["result"].clone();
    two["state"]["groups"].as_array_mut().unwrap().remove(1);
    fake.answer(Method::GetCpuCap, Answer::Result(two));
    let refused = error(&mut fake, Action::SetGroups(vec![(gt_core::cpu_cap::CoreGroupKind::Middle, Some(3000))]));
    assert_eq!(refused.to_string(), "this machine has no group 'middle'; it has: performance, efficiency");
    assert_eq!(fake.calls, vec![(Method::GetCpuCap, json!({}))], "nothing is set");
    // A service that names no groups.
    let mut older = example("get_cpu_cap.response.json")["result"].clone();
    older["state"].as_object_mut().unwrap().remove("groups");
    let mut fake = service();
    fake.answer(Method::GetCpuCap, Answer::Result(older));
    let refused = error(&mut fake, Action::SetGroups(vec![(gt_core::cpu_cap::CoreGroupKind::All, None)]));
    assert!(refused.to_string().contains("names no groups of cores"), "{refused}");
}

#[test]
fn a_hold_in_force_is_shown_beside_the_limit() {
    let mut state = state_of("set_cpu_limits.response.json");
    state["groups"][0]["guard_mhz"] = json!(2800);
    state["groups"][0]["written_mhz"] = json!(2800);
    let shown = text::show("service", &state, NOW);
    assert!(
        shown.contains("\n  Performance cores (2): limit 4500 MHz; held to 2800 MHz for now; the plan held no limit before\n"),
        "{shown}"
    );
}

#[test]
fn a_refusal_because_the_budget_owns_the_cap_is_printed_as_the_service_said_it() {
    // While the adapter power budget is on it owns the cap, and the service
    // refuses a cap set or cleared by hand in its own sentence.
    let sentence = "the adapter power budget is on and owns the cap on the processor's frequency; \
                    switch it off first (gputuner budget off)";
    for (action, method) in [(Action::Set(3000), Method::SetCpuCap), (Action::Clear, Method::ClearCpuCap)]
    {
        for code in ["not_available", "out_of_range"] {
            let mut fake = service();
            fake.refuse(method, code, sentence);
            let refused = error(&mut fake, action.clone());
            assert!(matches!(refused, CliError::Refused(_)), "{code}: {refused:?}");
            assert_eq!(refused.to_string(), sentence, "{code}");
            assert_eq!(crate::failure_code(&refused), 1);
        }
    }
}

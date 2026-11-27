//! What each refusal of a tuning method becomes for the user. The codes and
//! sentences are those of the examples in `schemas/` wherever one exists.

use gt_core::GpuError;
use gt_engine::TuningError;
use gt_ipc::ErrorCode;

use super::tests::{error, example, limit, Answer, Fake};
use super::*;

/// The wire name of an error code, as the pipe client hands it on.
fn wire(code: ErrorCode) -> String {
    json!(code).as_str().unwrap().to_owned()
}

/// `tune set` and `tune revert`, each with the method it calls.
fn changes() -> [(Action, Method); 2] {
    [(limit(80), Method::Apply), (Action::Revert, Method::Revert)]
}

/// What `action` ends with when the service refuses `method` with `code`.
fn refused(action: Action, method: Method, code: &str, message: &str) -> CliError {
    let mut fake = Fake::one_gpu();
    fake.refuse(method, code, message);
    error(&mut fake, action, None)
}

#[test]
fn a_refusal_that_says_it_all_is_printed_as_the_services_sentence_and_nothing_more() {
    for name in ["out_of_range", "not_available", "readback_mismatch", "gpu_mismatch"] {
        let refusal = example(&format!("error.{name}.response.json"))["error"].clone();
        assert_eq!(refusal["code"], name);
        // A code the protocol really has.
        assert!(serde_json::from_value::<ErrorCode>(json!(name)).is_ok(), "{name}");
        let sentence = refusal["message"].as_str().unwrap();
        for (action, method) in changes() {
            let told = refused(action, method, name, sentence);
            assert!(matches!(told, CliError::Refused(_)), "{name}: {told:?}");
            assert_eq!(told.to_string(), sentence, "{name}");
        }
    }
    let told = refused(limit(90), Method::Apply, "out_of_range", "x").to_string();
    assert_eq!(told, "x");
}

#[test]
fn access_denied_says_who_may_tune_and_that_no_elevated_prompt_is_needed() {
    let sentence = "not permitted: this method needs the `tune` access level and this client \
                    holds `read`";
    for (action, method) in changes() {
        let told = refused(action, method, &wire(ErrorCode::AccessDenied), sentence);
        assert!(matches!(told, CliError::TuneNotPermitted(_)), "{told:?}");
        let text = told.to_string();
        for part in [
            "was not permitted for this Windows account",
            "a member of this computer's Administrators group",
            "no elevated prompt is needed",
            "SYSTEM",
            "the account the service runs as",
            "Any local user may look at the controls: gputuner tune",
            sentence,
        ] {
            assert!(text.contains(part), "{part:?} missing from:\n{text}");
        }
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(!text.contains("  "), "{text}");
    }
}

#[test]
fn a_driver_that_denied_the_service_access_is_not_taken_for_an_account_that_may_not_tune() {
    // What the engine says when the driver refused a write. The service
    // sends a driver's own denial as `internal`: `access_denied` is kept
    // for a caller who lacks the level.
    let denied = GpuError::AccessDenied { what: "a vendor call".into() };
    let sentence = TuningError::Backend(denied).to_string();
    for (action, method) in changes() {
        let told = refused(action, method, &wire(ErrorCode::Internal), &sentence);
        assert!(matches!(told, CliError::ChangeFailed { .. }), "{told:?}");
        let text = told.to_string();
        assert!(text.contains(&sentence) && !text.contains("Windows account"), "{text}");
    }
}

#[test]
fn an_older_service_is_named_as_such_with_the_command_that_replaces_it() {
    // The example of `unknown_method`, as an older service answers a
    // method it has never heard of.
    let refusal = example("error.response.json")["error"].clone();
    assert_eq!(refusal["code"], wire(ErrorCode::UnknownMethod));
    let sentence = refusal["message"].as_str().unwrap();
    let cases = [
        (Action::Show, Method::GetControls),
        (Action::Show, Method::GetTuningState),
        (limit(80), Method::Apply),
        (Action::Revert, Method::Revert),
    ];
    for (action, method) in cases {
        let told = refused(action, method, "unknown_method", sentence);
        assert!(matches!(&told, CliError::ServiceTooOld { method: m } if m == method.name()));
        let text = told.to_string();
        for part in [
            "is an older version than this program",
            method.name(),
            "run 'gputuner service install' again from an administrator terminal",
            "gputuner --direct tune",
        ] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        // One line, in the CLI's own words: the service's are of no use here.
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(!text.contains(sentence) && !text.contains("  "), "{text}");
    }
}

#[test]
fn a_service_without_administrator_rights_is_told_apart_from_a_refused_value() {
    let refusal = example("error.service_not_elevated.response.json")["error"].clone();
    assert_eq!(refusal["code"], wire(ErrorCode::ServiceNotElevated));
    let sentence = refusal["message"].as_str().unwrap();
    for (action, method) in changes() {
        let told = refused(action, method, "service_not_elevated", sentence);
        assert!(matches!(told, CliError::TuningServiceNotElevated), "{told:?}");
        let text = told.to_string();
        for part in [
            "runs without administrator rights",
            "nothing was changed",
            "run 'gputuner service install' from an administrator terminal",
        ] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        // The service's sentence is about machine settings; not passed on.
        assert!(!text.contains(sentence) && !text.contains("  "), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");
    }
}

#[test]
fn any_other_failed_change_points_to_what_is_applied_now() {
    let vendor = TuningError::Backend(GpuError::vendor_call("vendor_set_limit", -9));
    let cases = [
        (ErrorCode::Internal, vendor.to_string()),
        (ErrorCode::NotFound, TuningError::Backend(GpuError::DeviceNotFound).to_string()),
        (ErrorCode::InvalidParams, TuningError::NothingToApply.to_string()),
        (ErrorCode::Unavailable, "the service is stopping, so nothing was changed".to_owned()),
        (ErrorCode::Timeout, "the driver took too long".to_owned()),
    ];
    for (code, sentence) in cases {
        for (action, method) in changes() {
            let told = refused(action, method, &wire(code), &sentence);
            assert!(matches!(told, CliError::ChangeFailed { .. }), "{told:?}");
            assert_eq!(
                told.to_string(),
                format!(
                    "the service could not complete the change: {sentence} ({}). 'gputuner \
                     tune' shows what is applied now and the newest incident",
                    wire(code)
                )
            );
        }
    }
    // A connection lost before the answer came: made or not, it is not known.
    for (action, method) in changes() {
        let mut fake = Fake::one_gpu();
        fake.answer(method, Answer::Pipe("the pipe was closed"));
        let told = error(&mut fake, action, None);
        assert!(matches!(told, CliError::Pipe(_)), "{told:?}");
        assert_eq!(
            told.to_string(),
            "could not talk to the service: the pipe was closed. Whether the change was made \
             is not known: 'gputuner tune' shows what is applied"
        );
    }
    // Errors that say the service did nothing are passed on as they are.
    let busy = CliError::ServiceBusy("every slot is taken".to_owned());
    assert!(matches!(explain_change(busy), CliError::ServiceBusy(why) if why == "every slot is taken"));
    assert!(matches!(explain_change(CliError::ServiceStarting), CliError::ServiceStarting));
}

#[test]
fn a_failed_read_is_passed_on_as_it_is() {
    for method in [Method::GetControls, Method::GetTuningState] {
        let told = refused(Action::Show, method, &wire(ErrorCode::Internal), "something broke");
        assert!(matches!(told, CliError::Service { .. }), "{told:?}");
        assert_eq!(
            told.to_string(),
            format!("the service refused '{}': something broke (internal)", method.name())
        );
        // A read changes nothing, so nothing is said about who may change.
        let told = refused(Action::Show, method, &wire(ErrorCode::AccessDenied), "not you");
        assert!(matches!(told, CliError::Service { .. }), "{told:?}");
        let mut fake = Fake::one_gpu();
        fake.answer(method, Answer::Pipe("the pipe was closed"));
        let told = error(&mut fake, Action::Show, None);
        assert_eq!(told.to_string(), "could not talk to the service: the pipe was closed");
    }
    // A reply that is not what the method answers is said to be that.
    for method in [Method::GetControls, Method::GetTuningState] {
        let mut fake = Fake::one_gpu();
        fake.answer(method, Answer::Result(json!({})));
        let told = error(&mut fake, Action::Show, None);
        assert!(matches!(told, CliError::Data(_)), "{told:?}");
    }
    // The GPUs could not be listed: nothing else is asked.
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetSystem, Answer::Pipe("the pipe was closed"));
    for action in [Action::Show, limit(80), Action::Revert] {
        assert!(matches!(error(&mut fake, action, None), CliError::Pipe(_)));
    }
    assert!(fake.methods().iter().all(|method| *method == Method::GetSystem));
}

#[test]
fn wrong_usage_exits_with_2_and_every_other_failure_with_1() {
    use crate::failure_code;
    assert_eq!(failure_code(&CliError::Usage("x".into())), 2);
    // Not told which GPU, or told one that is not there: wrong usage too.
    assert_eq!(failure_code(&CliError::WhichGpu("x".into())), 2);
    let failures = [
        CliError::NoGpu,
        CliError::Refused("x".into()),
        CliError::TuneNotPermitted("x".into()),
        CliError::ServiceTooOld { method: "apply".into() },
        CliError::TuningServiceNotElevated,
        CliError::TuningNeedsService("tune set"),
        CliError::ChangeFailed { code: "internal".into(), message: "x".into() },
        CliError::StateUnknown("x".into()),
        CliError::ServiceNotRunning,
    ];
    for failure in failures {
        assert_eq!(failure_code(&failure), 1, "{failure:?}");
    }
}

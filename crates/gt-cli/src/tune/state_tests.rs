//! Tests of how `tune` shows a tuning state whose status is `unknown`, and
//! one whose values came from a profile or from start-up apply.

use super::tests::{example, tune, Answer, Fake, NOW};
use super::*;

fn shown(fake: &mut Fake, json: bool) -> String {
    run_at(fake, &tune(Action::Show, None), json, NOW).unwrap()
}

const UNKNOWN_WHY: &str = "the GPU could not be looked at when the service started, so what the \
                           journal names may still be applied";

#[test]
fn an_unknown_status_is_shown_as_not_known_with_the_services_reason_and_never_as_nothing() {
    let mut fake = Fake::one_gpu();
    let state = json!({ "state": {
        "gpu": super::tests::NVIDIA, "status": "unknown", "applied": null, "before": null,
        "applied_at_unix_s": null, "source": null,
        "last_incident": { "at_unix_s": NOW - 60, "kind": "unknown_at_start", "detail": UNKNOWN_WHY },
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let text = shown(&mut fake, false);
    let expected = format!(
        "  applied: not known\n    status: unknown ({UNKNOWN_WHY})\n  \
         last incident: unknown at start, 2025-11-10 16:11:35 UTC (1 min ago)\n"
    );
    assert!(text.ends_with(&expected), "{text}");
    // The reason is said once, and no control is said to have nothing
    // applied by this app.
    assert_eq!(text.matches(UNKNOWN_WHY).count(), 1, "{text}");
    assert!(text.contains("      applied by GPUTuner: n/a\n"), "{text}");
    assert!(!text.contains(": nothing"), "{text}");
    // No profile is named, so the profiles were not asked for.
    assert!(!fake.methods().contains(&Method::ListProfiles));
    let json: Value = serde_json::from_str(&shown(&mut fake, true)).unwrap();
    assert_eq!(json["gpus"][0]["state"]["status"], "unknown");
    assert_eq!(json["gpus"][0]["state"]["last_incident"]["detail"], UNKNOWN_WHY);
}

#[test]
fn values_from_a_profile_name_the_profile_and_the_source() {
    let mut fake = Fake::one_gpu();
    let state = example("apply_profile.response.json")["result"]["state"].clone();
    fake.answer(Method::GetTuningState, Answer::Result(json!({ "state": state })));
    let profiles = example("list_profiles.response.json")["result"].clone();
    fake.answer(Method::ListProfiles, Answer::Result(profiles));
    let text = shown(&mut fake, false);
    let lines = "    requested: by applying a profile (profile)\n    \
                 profile: 'Quiet' (p-3f9a1c0e5b7d2a41)\n  last incident: none\n";
    assert!(text.ends_with(lines), "{text}");
    assert_eq!(fake.methods().last(), Some(&Method::ListProfiles));

    // A service that cannot list profiles costs the name only.
    fake.refuse(Method::ListProfiles, "unknown_method", "unknown method 'list_profiles'");
    let text = shown(&mut fake, false);
    assert!(text.contains("    profile: p-3f9a1c0e5b7d2a41\n"), "{text}");

    // The JSON carries the state as the service sent it, and asks nothing
    // more.
    let calls = fake.calls.len();
    let json: Value = serde_json::from_str(&shown(&mut fake, true)).unwrap();
    assert_eq!(json["gpus"][0]["state"], state);
    assert!(!fake.calls[calls..].iter().any(|(method, _)| *method == Method::ListProfiles));

    // Start-up apply says who applied it.
    let mut started = state.clone();
    started["source"] = json!("start_up");
    fake.answer(Method::GetTuningState, Answer::Result(json!({ "state": started })));
    let text = shown(&mut fake, false);
    assert!(
        text.contains(
            "    requested: by the service when it started, from the profile marked to apply at \
             start (start_up)\n    profile: p-3f9a1c0e5b7d2a41\n"
        ),
        "{text}"
    );
}

const SET_ASIDE_WHY: &str = "the GPU reported a hardware power brake in five samples in a row \
                             while the power limit of 150.0 W was applied; it was put back to \
                             140.0 W, and the profile 'Raised' is suspect";

#[test]
fn an_incident_set_aside_says_what_the_safeguard_did_the_detail_and_what_brings_it_back() {
    let mut fake = Fake::one_gpu();
    let state = json!({ "state": {
        "gpu": super::tests::NVIDIA, "status": "none", "applied": {}, "before": {},
        "applied_at_unix_s": null, "source": null,
        "last_incident": { "at_unix_s": NOW - 60, "kind": "set_aside", "detail": SET_ASIDE_WHY },
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let text = shown(&mut fake, false);
    let expected = format!(
        "  applied: nothing\n  \
         last incident: set aside, 2025-11-10 16:11:35 UTC (1 min ago)\n    \
         The safeguard set a limit above the factory maximum aside, because it may have been \
         causing trouble.\n    {SET_ASIDE_WHY}\n    \
         To bring it back, apply it and keep it again from an elevated administrator terminal.\n"
    );
    assert!(text.ends_with(&expected), "{text}");
    assert_eq!(text.matches(SET_ASIDE_WHY).count(), 1, "{text}");
    // The JSON carries the incident as the service sent it.
    let json: Value = serde_json::from_str(&shown(&mut fake, true)).unwrap();
    assert_eq!(json["gpus"][0]["state"]["last_incident"]["kind"], "set_aside");
    assert_eq!(json["gpus"][0]["state"]["last_incident"]["detail"], SET_ASIDE_WHY);

    // Without a detail: the words and the way back, and no empty line.
    let state = json!({ "state": {
        "gpu": super::tests::NVIDIA, "status": "none", "applied": {}, "before": {},
        "applied_at_unix_s": null, "source": null,
        "last_incident": { "at_unix_s": NOW - 60, "kind": "set_aside", "detail": null },
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let text = shown(&mut fake, false);
    let expected = "(1 min ago)\n    The safeguard set a limit above the factory maximum aside, \
                    because it may have been causing trouble.\n    To bring it back, apply it \
                    and keep it again from an elevated administrator terminal.\n";
    assert!(text.ends_with(expected), "{text}");
    assert!(!text.contains("n/a\n"), "{text}");

    // An unknown status gives the detail as its reason, and it is said once.
    let state = json!({ "state": {
        "gpu": super::tests::NVIDIA, "status": "unknown", "applied": null, "before": null,
        "applied_at_unix_s": null, "source": null,
        "last_incident": { "at_unix_s": NOW - 60, "kind": "set_aside", "detail": SET_ASIDE_WHY },
    } });
    fake.answer(Method::GetTuningState, Answer::Result(state));
    let text = shown(&mut fake, false);
    assert!(text.contains(&format!("    status: unknown ({SET_ASIDE_WHY})\n")), "{text}");
    assert_eq!(text.matches(SET_ASIDE_WHY).count(), 1, "{text}");
    assert!(text.ends_with("from an elevated administrator terminal.\n"), "{text}");
}

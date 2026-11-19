//! A profile that holds a limit above its control's factory maximum: what
//! the listing says of one the safeguard made `suspect`, and what marking
//! one to be applied at start says when the service refuses. Against the
//! fake source with the examples of `schemas/` (the power limit's factory
//! maximum there is 140 W); nothing here reaches a service or any hardware.

use super::tests::{command, profiles, sent, text, with_profiles};
use super::*;
use crate::failure_code;
use crate::tune::tests::{Answer, Fake};

/// What the listing says under a `suspect` profile that holds a raised limit.
const WAY_BACK: &str = "  state: suspect (the safeguard set it aside); apply it and keep it again \
                        by hand\n    It holds a limit above the factory maximum. To bring it \
                        back, apply it and keep it again from an elevated administrator \
                        terminal.\n  applies when Windows starts: no\n";

/// The examples' profiles and a profile `Raised` for the same model with
/// `values`, in the state `state`.
fn with_raised(values: Value, state: &str) -> Fake {
    let mut list = profiles();
    let mut raised = list[0].clone();
    raised["id"] = json!("p-00000000000000c3");
    raised["name"] = json!("Raised");
    raised["values"] = values;
    raised["state"] = json!(state);
    raised["state_detail"] = json!("the safeguard set it aside");
    raised["apply_at_start"] = json!(false);
    list.push(raised);
    with_profiles(Fake::one_gpu(), list)
}

fn power(watts: u32) -> Value {
    json!({ "power_limit_mw": watts * 1000 })
}

#[test]
fn a_suspect_profile_above_the_factory_maximum_is_told_how_it_comes_back() {
    let mut fake = with_raised(power(150), "suspect");
    let shown = text(&mut fake, Action::List, None);
    assert!(shown.contains("\nRaised\n  id: p-00000000000000c3\n"), "{shown}");
    assert!(shown.contains("  sets: power limit 150.0 W\n"), "{shown}");
    assert!(shown.contains(WAY_BACK), "{shown}");
    assert_eq!(shown.matches("It holds a limit above").count(), 1, "{shown}");
    // The controls were read once, for the GPU of its model.
    let reads: Vec<&Value> =
        fake.calls.iter().filter(|(m, _)| *m == Method::GetControls).map(|(_, p)| p).collect();
    assert_eq!(reads, [&json!({ "gpu": crate::tune::tests::NVIDIA })]);

    // The JSON is the listing as it was: nothing more is read or added.
    let calls = fake.calls.len();
    let json: Value =
        serde_json::from_str(&run(&mut fake, &command(Action::List, None), true).unwrap())
            .unwrap();
    assert!(!fake.calls[calls..].iter().any(|(method, _)| *method == Method::GetControls));
    assert_eq!(json["profiles"][2]["state"], "suspect");
    assert!(!json.to_string().contains("bring it back"));
}

#[test]
fn nothing_more_is_said_when_the_listing_cannot_tell_or_the_limit_is_within_the_factory_range() {
    let without = "  state: suspect (the safeguard set it aside); apply it and keep it again by \
                   hand\n  applies when Windows starts: no\n";
    // The controls cannot be read.
    let mut fake = with_raised(power(150), "suspect");
    fake.answer(Method::GetControls, Answer::Pipe("the pipe was closed"));
    let shown = text(&mut fake, Action::List, None);
    assert!(shown.contains(without), "{shown}");
    assert!(!shown.contains("bring it back"), "{shown}");
    // At the factory maximum.
    let mut fake = with_raised(power(140), "suspect");
    let shown = text(&mut fake, Action::List, None);
    assert!(shown.contains(without) && !shown.contains("bring it back"), "{shown}");
    // Values this build does not read: nothing is read for them.
    let mut fake = with_raised(json!({ "fan_curve": 3 }), "suspect");
    let shown = text(&mut fake, Action::List, None);
    assert!(!shown.contains("bring it back"), "{shown}");
    assert!(!fake.methods().contains(&Method::GetControls));
    // A raised profile that is not suspect: nothing more, and nothing read.
    let mut fake = with_raised(power(150), "kept");
    let shown = text(&mut fake, Action::List, None);
    assert!(!shown.contains("bring it back"), "{shown}");
    assert!(!fake.methods().contains(&Method::GetControls));
}

/// What the engine says to a `tune` client that marks a raised profile.
const DENIED: &str = "this profile holds the power limit of 150.0 W, above its factory maximum \
                      of 140.0 W, so it may be marked to be applied at start only by an \
                      administrator whose terminal runs elevated";

/// What the engine says to marking a raised profile that is not kept.
const NOT_KEPT: &str = "this profile holds the power limit of 150.0 W, above its factory maximum \
                        of 140.0 W, so it may be marked to be applied at start only once it has \
                        been applied and kept";

fn mark(fake: &mut Fake, on: bool) -> Result<String, CliError> {
    let action = Action::AtStart { name: "Raised".into(), on };
    run(fake, &command(action, None), false)
}

#[test]
fn a_denied_mark_of_a_raised_profile_prints_the_services_sentence_and_exits_with_3() {
    let mut fake = with_raised(power(150), "kept");
    fake.refuse(Method::PutProfile, "access_denied", DENIED);
    let told = mark(&mut fake, true).unwrap_err();
    assert!(
        matches!(&told, CliError::LimitNeedsElevation { command: "profile at-start", said } if said == DENIED),
        "{told:?}"
    );
    assert_eq!(failure_code(&told), 3);
    assert_eq!(
        told.to_string(),
        format!(
            "{DENIED}. Nothing was changed: run 'gputuner profile at-start' again from an \
             elevated administrator terminal"
        )
    );
    // The mark was asked for, and the controls were read after the refusal.
    assert_eq!(sent(&fake, Method::PutProfile)["profile"]["apply_at_start"], true);
    assert_eq!(fake.methods().last(), Some(&Method::GetControls));

    // Within the factory range: who may change profiles, as before, exit 1.
    let mut fake = with_raised(power(140), "kept");
    fake.refuse(Method::PutProfile, "access_denied", "not you");
    let told = mark(&mut fake, true).unwrap_err();
    assert!(matches!(told, CliError::ProfilesNotPermitted(_)), "{told:?}");
    assert_eq!(failure_code(&told), 1);
    // The controls cannot be read: the refusal as before.
    let mut fake = with_raised(power(150), "kept");
    fake.refuse(Method::PutProfile, "access_denied", DENIED);
    fake.answer(Method::GetControls, Answer::Pipe("the pipe was closed"));
    let told = mark(&mut fake, true).unwrap_err();
    assert!(matches!(told, CliError::ProfilesNotPermitted(_)), "{told:?}");
    // Clearing the mark reads nothing more.
    let mut fake = with_raised(power(150), "kept");
    fake.refuse(Method::PutProfile, "access_denied", "not you");
    let told = mark(&mut fake, false).unwrap_err();
    assert!(matches!(told, CliError::ProfilesNotPermitted(_)), "{told:?}");
    assert!(!fake.methods().contains(&Method::GetControls));
}

#[test]
fn a_mark_of_a_profile_that_is_not_kept_prints_the_services_sentence() {
    for code in ["not_available", "invalid_params"] {
        let mut fake = with_raised(power(150), "on_trial");
        fake.refuse(Method::PutProfile, code, NOT_KEPT);
        let told = mark(&mut fake, true).unwrap_err();
        assert!(matches!(&told, CliError::Refused(said) if said == NOT_KEPT), "{code}: {told:?}");
        assert_eq!(told.to_string(), NOT_KEPT);
        assert_eq!(failure_code(&told), 1);
        assert!(!fake.methods().contains(&Method::GetControls));
    }
}

#[test]
fn the_usage_text_says_in_one_line_when_a_raised_profile_is_applied_at_start() {
    let at_start = "\n  profile at-start <name> on|off\n                     apply the profile when \
                    Windows starts (only once it is kept), or not\n";
    let line = "                     Above factory maximum: only once kept, and marked from an \
                elevated terminal\n";
    assert!(crate::USAGE.contains(&format!("{at_start}{line}")), "{}", crate::USAGE);
    assert!(line.trim_end().len() <= 100, "{} columns", line.trim_end().len());
    let widest = crate::USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

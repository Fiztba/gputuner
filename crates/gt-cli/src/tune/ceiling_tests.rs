//! A control's ceiling: how `tune` lists it, and what `tune set` and
//! `profile apply` say when the service denies a value above the factory
//! maximum. Against the fake source with the examples of `schemas/`; nothing
//! here reaches a service or any hardware.

use super::tests::{error, example, Answer, Fake, NOW, NVIDIA};
use super::*;
use crate::failure_code;
use crate::profile::{self, ProfileCommand};

/// The ceiling line of the examples' power limit: 150 W on a factory
/// maximum of 140 W.
const POWER_CEILING: &str = "      ceiling: 150.0 W (a raised power ceiling is in force: it may be \
                             set up to 150.0 W from an elevated administrator terminal; up to \
                             140.0 W an ordinary terminal is enough)\n";

/// What the engine's refusal of a value above the factory maximum says, in
/// the words of its brief. The CLI passes on whatever the service says.
const ABOVE_FACTORY: &str = "a power limit above the factory maximum of 140.0 W needs an \
                             administrator whose terminal runs elevated";

/// `tune` as text, at the tests' moment.
fn shown(fake: &mut Fake) -> String {
    let tune = Tune { action: Action::Show, gpu: None, vf_curve: None };
    run_at(fake, &tune, false, NOW).unwrap()
}

/// `tune set power-limit <watts>`.
fn power(watts: u32) -> Action {
    Action::Set(TuningValues { power_limit_mw: Some(watts * 1000), ..TuningValues::default() })
}

/// The examples' controls with `edit` done to them, as `get_controls`
/// answers.
fn controls_with(edit: impl FnOnce(&mut Vec<Value>)) -> Value {
    let mut reply = example("get_controls.response.json")["result"].clone();
    edit(reply["controls"].as_array_mut().unwrap());
    reply
}

#[test]
fn the_examples_power_limit_shows_its_ceiling_on_its_own_line_under_the_range() {
    let mut fake = Fake::one_gpu();
    let text = shown(&mut fake);
    let range = "      range: 35.0 W to 140.0 W\n";
    let step = "      step: 1.0 W\n";
    assert!(text.contains(&format!("{range}{POWER_CEILING}{step}")), "{text}");
    // Only the power limit has one in the example.
    assert_eq!(text.matches("ceiling:").count(), 1, "{text}");
    // The JSON keeps the wire's numbers: the ceiling in milliwatts, and `max`
    // still the factory maximum.
    let tune = Tune { action: Action::Show, gpu: None, vf_curve: None };
    let json: Value = serde_json::from_str(&run_at(&mut fake, &tune, true, NOW).unwrap()).unwrap();
    assert_eq!(json["gpus"][0]["controls"][1]["ceiling"], json!(150_000));
    assert_eq!(json["gpus"][0]["controls"][1]["max"], json!(140_000));
}

#[test]
fn a_control_without_a_ceiling_shows_no_ceiling_line() {
    // `null`, as the service sends it when no raised ceiling is in force.
    let mut fake = Fake::one_gpu();
    let none = controls_with(|controls| controls[1]["ceiling"] = Value::Null);
    fake.answer(Method::GetControls, Answer::Result(none));
    let without = shown(&mut fake);
    assert!(!without.contains("ceiling"), "{without}");
    // The listing is the example's with the one line taken out.
    let with = shown(&mut Fake::one_gpu());
    assert_eq!(without, with.replace(POWER_CEILING, ""));
    // Absent, as an older service sends it: the same.
    let mut fake = Fake::one_gpu();
    let absent = controls_with(|controls| {
        for control in controls.iter_mut() {
            control.as_object_mut().unwrap().remove("ceiling");
        }
    });
    fake.answer(Method::GetControls, Answer::Result(absent));
    assert_eq!(shown(&mut fake), without);
}

#[test]
fn a_current_ceiling_is_said_in_amperes_and_one_without_a_maximum_still_says_who_may_set_it() {
    let mut fake = Fake::one_gpu();
    let raised = controls_with(|controls| {
        controls[2]["ceiling"] = json!(150_000);
        controls[1]["max"] = Value::Null;
    });
    fake.answer(Method::GetControls, Answer::Result(raised));
    let text = shown(&mut fake);
    let current = "      range: 0.001 A to 120.0 A\n      ceiling: 150.0 A (a raised current ceiling \
                   is in force: it may be set up to 150.0 A from an elevated administrator \
                   terminal; up to 120.0 A an ordinary terminal is enough)\n";
    assert!(text.contains(current), "{text}");
    let no_max = "      range: 35.0 W to n/a\n      ceiling: 150.0 W (a raised power ceiling is in \
                  force: it may be set up to 150.0 W from an elevated administrator terminal; \
                  within the range an ordinary terminal is enough)\n";
    assert!(text.contains(no_max), "{text}");
}

#[test]
fn a_denied_value_above_the_factory_maximum_prints_the_services_sentence_and_exits_with_3() {
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::Apply, "access_denied", ABOVE_FACTORY);
    let told = error(&mut fake, power(150), None);
    assert!(
        matches!(&told, CliError::LimitNeedsElevation { command: "tune set", said } if said == ABOVE_FACTORY),
        "{told:?}"
    );
    assert_eq!(failure_code(&told), 3);
    let text = told.to_string();
    assert_eq!(
        text,
        format!(
            "{ABOVE_FACTORY}. Nothing was changed: run 'gputuner tune set' again from an \
             elevated administrator terminal"
        )
    );
    // Not the words for an account that may not tune, and no install.
    assert!(!text.contains("service install") && !text.contains("no elevated prompt"), "{text}");
    // The value was sent as typed; the controls were read again afterwards,
    // which only reads.
    let asked = json!({ "gpu": NVIDIA });
    assert_eq!(
        fake.calls,
        [
            (Method::GetSystem, json!({})),
            (Method::Apply, json!({ "gpu": NVIDIA, "values": { "power_limit_mw": 150_000 } })),
            (Method::GetControls, asked),
        ]
    );
    // A sentence that ends in a full stop gets no second one.
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::Apply, "access_denied", &format!("{ABOVE_FACTORY}."));
    let text = error(&mut fake, power(150), None).to_string();
    assert!(text.starts_with(&format!("{ABOVE_FACTORY}. Nothing")), "{text}");
}

#[test]
fn a_denied_value_within_the_factory_range_is_still_an_account_that_may_not_tune() {
    let sentence = "not permitted: this method needs the `tune` access level and this client \
                    holds `read`";
    // At the factory maximum, and below it.
    for watts in [140, 100] {
        let mut fake = Fake::one_gpu();
        fake.refuse(Method::Apply, "access_denied", sentence);
        let told = error(&mut fake, power(watts), None);
        assert!(matches!(told, CliError::TuneNotPermitted(_)), "{watts}: {told:?}");
        assert_eq!(failure_code(&told), 1);
    }
    // The controls cannot be read again: the refusal stays as it was.
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::Apply, "access_denied", sentence);
    fake.answer(Method::GetControls, Answer::Pipe("the pipe was closed"));
    let told = error(&mut fake, power(150), None);
    assert!(matches!(told, CliError::TuneNotPermitted(_)), "{told:?}");
    // A refusal that is not `access_denied` reads nothing more.
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::Apply, "out_of_range", "200.0 W is outside the range");
    let told = error(&mut fake, power(200), None);
    assert!(matches!(told, CliError::Refused(_)), "{told:?}");
    assert_eq!(fake.methods(), [Method::GetSystem, Method::Apply]);
}

#[test]
fn the_usage_text_says_in_one_line_what_a_value_above_the_factory_maximum_needs() {
    let line = crate::USAGE
        .lines()
        .find(|line| line.contains("factory maximum"))
        .expect("a line about the factory maximum");
    for part in ["Above factory maximum", "a raised ceiling (gputuner override)", "elevated terminal"]
    {
        assert!(line.contains(part), "{part:?} missing from: {line}");
    }
    assert!(line.len() <= 100, "{} columns: {line}", line.len());
    // It follows the example of `tune set`.
    assert!(crate::USAGE.contains(&format!("input-current 12\n{line}\n")));
}

/// `profile apply Raised` on the examples' GPU, whose profile `Raised` holds
/// `values`, refused by the service with `access_denied` and `sentence`.
fn profile_refused(values: Value, sentence: &str) -> (CliError, Fake) {
    let mut fake = Fake::one_gpu();
    let mut raised = example("list_profiles.response.json")["result"]["profiles"][0].clone();
    raised["name"] = json!("Raised");
    raised["values"] = values;
    fake.answer(Method::ListProfiles, Answer::Result(json!({ "profiles": [raised] })));
    fake.refuse(Method::Apply, "access_denied", sentence);
    let command = ProfileCommand { action: profile::Action::Apply("Raised".into()), gpu: None };
    let told = profile::run(&mut fake, &command, false).unwrap_err();
    (told, fake)
}

#[test]
fn profile_apply_of_a_value_above_the_factory_maximum_is_told_the_same_and_exits_with_3() {
    let (told, fake) = profile_refused(json!({ "power_limit_mw": 150_000 }), ABOVE_FACTORY);
    assert!(
        matches!(&told, CliError::LimitNeedsElevation { command: "profile apply", said } if said == ABOVE_FACTORY),
        "{told:?}"
    );
    assert_eq!(failure_code(&told), 3);
    let text = told.to_string();
    assert_eq!(
        text,
        format!(
            "{ABOVE_FACTORY}. Nothing was changed: run 'gputuner profile apply' again from an \
             elevated administrator terminal"
        )
    );
    assert!(!text.contains("service install"), "{text}");
    assert_eq!(fake.methods().last(), Some(&Method::GetControls));
    // Within the factory range: who may tune, as before, exit code 1.
    let (told, _) = profile_refused(json!({ "gpu_temp_limit_mc": 80_000 }), "not you");
    assert!(matches!(told, CliError::TuneNotPermitted(_)), "{told:?}");
    assert_eq!(failure_code(&told), 1);
    // Values this build cannot read: the refusal as it was, nothing read.
    let (told, fake) = profile_refused(json!({ "fan_curve": 3 }), "not you");
    assert!(matches!(told, CliError::TuneNotPermitted(_)), "{told:?}");
    assert_ne!(fake.methods().last(), Some(&Method::GetControls));
}

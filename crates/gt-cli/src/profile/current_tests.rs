//! Tests of the current limits in profiles: how `profile save` reads
//! `--core-current`, `--input-current` and `--memory-current`, what it sends
//! for them, and how the list and the reply name them in amperes. Nothing
//! here reaches a service or any hardware.

use super::tests::{command, one_gpu, profiles, result, sent, text, with_profiles};
use super::*;
use crate::tune::tests::{Answer, Fake, NVIDIA, NVIDIA_LABEL};
use crate::{parse as parse_line, Command, Invocation};

/// What `words` parse to as a `profile save`.
fn saving(words: &[&str]) -> TuningValues {
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    match parse_line(&args) {
        Ok(Invocation::Client(args)) => match args.command {
            Command::Profile(ProfileCommand { action: Action::Save { values, .. }, .. }) => values,
            other => panic!("{words:?}: {other:?}"),
        },
        other => panic!("{words:?}: {other:?}"),
    }
}

/// The message of the usage error `words` end in.
fn usage_error(words: &[&str]) -> String {
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    match parse_line(&args) {
        Err(CliError::Usage(message)) => message,
        other => panic!("{words:?}: {other:?}"),
    }
}

/// `profile save Quiet` with these options.
fn line(options: &[&'static str]) -> Vec<&'static str> {
    ["profile", "save", "Quiet"].iter().chain(options).copied().collect()
}

fn currents(core_ma: Option<u32>, input_ma: Option<u32>, memory_ma: Option<u32>) -> TuningValues {
    TuningValues {
        core_rail_current_limit_ma: core_ma,
        input_current_limit_ma: input_ma,
        memory_rail_current_limit_ma: memory_ma,
        ..TuningValues::default()
    }
}

#[test]
fn save_takes_each_current_option_alone() {
    let core = currents(Some(180_000), None, None);
    assert_eq!(saving(&line(&["--core-current", "180"])), core);
    assert_eq!(saving(&line(&["--core-current=180"])), core);
    let input = currents(None, Some(12_434), None);
    assert_eq!(saving(&line(&["--input-current", "12.434"])), input);
    assert_eq!(saving(&line(&["--input-current=12.434"])), input);
    let memory = currents(None, None, Some(40_500));
    assert_eq!(saving(&line(&["--memory-current", "40.5"])), memory);
    assert_eq!(saving(&line(&["--memory-current=40.5"])), memory);
}

#[test]
fn save_takes_several_current_options_with_the_others_in_any_order() {
    let three = currents(Some(180_000), Some(12_000), Some(40_000));
    let options = ["--memory-current", "40", "--core-current=180", "--input-current", "12"];
    assert_eq!(saving(&line(&options)), three);
    let all = TuningValues {
        gpu_temp_limit_mc: Some(80_000),
        power_limit_mw: Some(150_000),
        platform_envelope_mw: Some(250_000),
        ..three
    };
    let options = [
        "--input-current", "12", "--platform-budget", "250", "--core-current", "180",
        "--temp-limit=80", "--memory-current", "40", "--power-limit", "150",
    ];
    assert_eq!(saving(&line(&options)), all);
    // Options may stand before the command, and around the name.
    let words = ["--core-current", "180", "profile", "save", "--input-current", "12", "Quiet"];
    assert_eq!(saving(&words), currents(Some(180_000), Some(12_000), None));
}

#[test]
fn bad_current_options_are_usage_errors() {
    let said = |words: &[&str], part: &str| {
        let message = usage_error(words);
        assert!(message.contains(part), "{words:?}: {message}");
    };
    let options = [
        ("--core-current", "the core rail current limit in amperes", "a core rail current limit"),
        ("--input-current", "the input current limit in amperes", "an input current limit"),
        (
            "--memory-current",
            "the memory rail current limit in amperes",
            "a memory rail current limit",
        ),
    ];
    for (option, what, kind) in options {
        let needs = format!("{option} needs {what}");
        said(&line(&[option]), &needs);
        said(&line(&[option, "-5"]), &needs);
        let empty = format!("{option}=");
        said(&["profile", "save", "Quiet", &empty], &needs);
        for amperes in ["0", "12.4345", "amps", "12A"] {
            let part = format!("'{amperes}' is not {kind} in amperes");
            said(&line(&[option, amperes]), &part);
        }
        said(&line(&[option, "1", option, "2"]), &format!("{option} was given more than once"));
        // They belong to `profile save` alone.
        said(&["tune", option, "12"], &format!("{option} applies only to 'profile save'"));
        said(&["profile", "apply", "Quiet", option, "12"], "applies only to 'profile save'");
    }
    said(&line(&["--core-currents", "180"]), "unknown option '--core-currents'");
}

#[test]
fn save_sends_the_currents_in_milliamperes() {
    let mut fake = one_gpu();
    let values = TuningValues {
        power_limit_mw: Some(150_000),
        ..currents(Some(180_000), Some(12_434), None)
    };
    text(&mut fake, Action::Save { name: "Evening".to_owned(), values, vf_curve: None }, None);
    assert_eq!(
        sent(&fake, Method::PutProfile),
        json!({ "profile": {
            "id": null, "name": "Evening", "gpu": NVIDIA,
            "values": {
                "power_limit_mw": 150_000, "core_rail_current_limit_ma": 180_000,
                "input_current_limit_ma": 12_434,
            },
            "automatic": { "mains": false, "battery": false },
        } })
    );
}

#[test]
fn what_a_profile_sets_names_every_current_in_amperes() {
    let four = json!({
        "power_limit_mw": 150_000, "core_rail_current_limit_ma": 180_000,
        "input_current_limit_ma": 12_434, "memory_rail_current_limit_ma": 40_000,
    });
    let mut list = profiles();
    list[0]["values"] = four.clone();
    let mut fake = with_profiles(Fake::one_gpu(), list);
    let shown = text(&mut fake, Action::List, None);
    let sets = "\n  sets: power limit 150.0 W, core rail current limit 180.0 A, input current limit \
                12.434 A, memory rail current limit 40.0 A\n";
    assert!(shown.contains(sets), "{shown}");

    // The reply to a save names every value the profile now holds.
    let mut fake = one_gpu();
    let mut stored = result("put_profile.response.json");
    stored["profile"]["values"] = four;
    fake.answer(Method::PutProfile, Answer::Result(stored));
    let values = currents(Some(180_000), None, None);
    let saved = Action::Save { name: "Evening".to_owned(), values, vf_curve: None };
    let shown = run(&mut fake, &command(saved, None), false).unwrap();
    let start =
        format!("saved new profile 'Evening' for GPU {NVIDIA_LABEL}, source: service{sets}");
    assert!(shown.starts_with(&start), "{shown}");
}

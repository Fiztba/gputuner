//! Tests of the power limit and the platform power budget in profiles: what
//! `profile save` sends for them, and how the list and the reply name every
//! value. Nothing here reaches a service or any hardware.

use super::tests::{command, one_gpu, profiles, result, sent, text, with_profiles};
use super::*;
use crate::tune::tests::{Answer, Fake, NVIDIA, NVIDIA_LABEL};

const QUIET: &str = "p-3f9a1c0e5b7d2a41";

fn save(name: &str, values: TuningValues) -> Action {
    Action::Save { name: name.to_owned(), values, vf_curve: None }
}

fn power(power_mw: Option<u32>, budget_mw: Option<u32>) -> TuningValues {
    let none = TuningValues::default();
    TuningValues { power_limit_mw: power_mw, platform_envelope_mw: budget_mw, ..none }
}

#[test]
fn save_sends_the_power_values_in_milliwatts_beside_the_values_kept() {
    // A new profile carries what was typed, and only that.
    let mut fake = one_gpu();
    text(&mut fake, save("Evening", power(Some(120_500), Some(250_000))), None);
    assert_eq!(
        sent(&fake, Method::PutProfile),
        json!({ "profile": {
            "id": null, "name": "Evening", "gpu": NVIDIA,
            "values": { "power_limit_mw": 120_500, "platform_envelope_mw": 250_000 },
            "automatic": { "mains": false, "battery": false },
        } })
    );
    // The profile with that name keeps the values it holds and that were
    // not typed: here its temperature limit.
    let mut fake = one_gpu();
    text(&mut fake, save("quiet", power(Some(95_000), None)), None);
    assert_eq!(
        sent(&fake, Method::PutProfile),
        json!({ "profile": {
            "id": QUIET, "name": "Quiet", "gpu": NVIDIA,
            "values": { "gpu_temp_limit_mc": 80_000, "power_limit_mw": 95_000 },
            "automatic": { "mains": true, "battery": true },
        } })
    );
}

#[test]
fn what_a_profile_sets_is_said_with_every_value_in_its_unit() {
    let three = json!({
        "gpu_temp_limit_mc": 80_000, "power_limit_mw": 150_500, "platform_envelope_mw": 250_000,
    });
    let mut list = profiles();
    list[0]["values"] = three.clone();
    let mut fake = with_profiles(Fake::one_gpu(), list);
    let shown = text(&mut fake, Action::List, None);
    let sets = "\n  sets: GPU temperature limit 80.0 C, power limit 150.5 W, platform power budget \
                250.0 W\n";
    assert!(shown.contains(sets), "{shown}");

    // The reply to a save names every value the profile now holds.
    let mut fake = one_gpu();
    let mut stored = result("put_profile.response.json");
    stored["profile"]["values"] = three;
    fake.answer(Method::PutProfile, Answer::Result(stored));
    let saved = save("Evening", power(Some(150_500), Some(250_000)));
    let shown = run(&mut fake, &command(saved, None), false).unwrap();
    let start =
        format!("saved new profile 'Evening' for GPU {NVIDIA_LABEL}, source: service{sets}");
    assert!(shown.starts_with(&start), "{shown}");
}

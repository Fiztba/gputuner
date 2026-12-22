use super::*;
use ProfileEvent as E;
use ProfileState::{Failed, Kept, OnTrial, Suspect, Untested};

fn model() -> PciIds {
    PciIds {
        vendor_id: 0x10de,
        device_id: 0x2860,
        subsystem_vendor_id: Some(0x1043),
        subsystem_device_id: Some(0x1bd3),
        revision_id: Some(0xa1),
    }
}

fn profile(state: ProfileState) -> Profile {
    Profile {
        id: profile_id_from(0x3f9a_1c0e_5b7d_2a41),
        name: "Quiet".into(),
        gpu_model: model(),
        values: TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() },
        automatic: crate::Automatic::BOTH,
        can_apply_automatically: true,
        state,
        state_detail: None,
        created_at_unix_s: 1_762_790_000,
        updated_at_unix_s: 1_762_790_401,
        last_applied_at_unix_s: Some(1_762_790_401),
        tests: crate::validation::ProfileTests::default(),
    }
}

#[test]
fn states_are_snake_case_strings() {
    let names: Vec<&str> = ProfileState::ALL.iter().map(|state| state.as_str()).collect();
    assert_eq!(names, ["untested", "on_trial", "kept", "failed", "suspect"]);
    for state in ProfileState::ALL {
        assert_eq!(serde_json::to_value(state).unwrap(), state.as_str());
        assert_eq!(state.to_string(), state.as_str());
    }
    assert!(serde_json::from_str::<ProfileState>(r#""trusted""#).is_err());
}

#[test]
fn every_transition_of_the_contract() {
    // Applying: an unkept profile goes on trial, a kept one stays kept.
    for unkept in [Untested, OnTrial, Failed, Suspect] {
        assert_eq!(unkept.after(E::Applied), OnTrial, "{unkept}");
    }
    assert_eq!(Kept.after(E::Applied), Kept);
    // Keeping, and changing the values, do the same whatever it was.
    for state in ProfileState::ALL {
        assert_eq!(state.after(E::Kept), Kept, "{state}");
        assert_eq!(state.after(E::ValuesChanged), Untested, "{state}");
        // Left applied with nobody watching, or a tripped boot guard: the
        // user has to apply and keep it again, kept or not.
        assert_eq!(state.after(E::StillThereAtStart), Suspect, "{state}");
        assert_eq!(state.after(E::BootGuardTripped), Suspect, "{state}");
        // A test found it wanting: failed, kept or not.
        assert_eq!(state.after(E::TestFailed), Failed, "{state}");
    }
    // Taken away on purpose while on trial: untested again.
    assert_eq!(OnTrial.after(E::PutBack), Untested);
    // Lost while on trial: failed.
    for lost in [E::Dropped, E::LostAtStart, E::ReplacedAtStart] {
        assert_eq!(OnTrial.after(lost), Failed, "{lost:?}");
        // Kept, it stays kept; the incident is recorded elsewhere.
        assert_eq!(Kept.after(lost), Kept, "{lost:?}");
    }
    // What is not on trial is not moved by losing or putting back values.
    for state in [Untested, Kept, Failed, Suspect] {
        for event in [E::PutBack, E::Dropped, E::LostAtStart, E::ReplacedAtStart] {
            assert_eq!(state.after(event), state, "{state} after {event:?}");
        }
    }
    // The table is total: every pair has an answer among the five states.
    for state in ProfileState::ALL {
        for event in ProfileEvent::ALL {
            assert!(ProfileState::ALL.contains(&state.after(event)));
        }
    }
}

#[test]
fn recording_an_event_moves_the_state_and_keeps_the_reason() {
    let mut on_trial = profile(OnTrial);
    assert!(on_trial.record(E::Dropped, Some("it was dropped".into()), 9));
    assert_eq!(on_trial.state, Failed);
    assert_eq!(on_trial.state_detail.as_deref(), Some("it was dropped"));
    assert_eq!(on_trial.updated_at_unix_s, 9);
    // Applying it again clears the reason with the state.
    assert!(on_trial.record(E::Applied, None, 10));
    assert_eq!((on_trial.state, on_trial.state_detail.clone()), (OnTrial, None));
    // An event that does not move the state changes nothing at all.
    let mut kept = profile(Kept);
    let before = kept.clone();
    assert!(!kept.record(E::Dropped, Some("it was dropped".into()), 99));
    assert!(!kept.record(E::Applied, None, 99));
    assert_eq!(kept, before);
}

#[test]
fn a_name_is_1_to_64_characters_after_trimming_without_control_characters() {
    assert_eq!(validate_profile_name("Quiet"), Ok("Quiet"));
    assert_eq!(validate_profile_name("  Quiet evening \t"), Ok("Quiet evening"));
    assert_eq!(validate_profile_name("x"), Ok("x"));
    for empty in ["", " ", "\t\r\n", "   \u{a0} "] {
        assert_eq!(validate_profile_name(empty), Err(ProfileNameError::Empty), "{empty:?}");
    }
    // Characters, not bytes: 64 of any kind fit, 65 do not.
    let longest = "ä".repeat(PROFILE_NAME_MAX_CHARS);
    assert_eq!(validate_profile_name(&longest), Ok(longest.as_str()));
    let padded = format!("  {longest}  ");
    assert_eq!(validate_profile_name(&padded), Ok(longest.as_str()));
    let too_long = "ä".repeat(PROFILE_NAME_MAX_CHARS + 1);
    assert_eq!(validate_profile_name(&too_long), Err(ProfileNameError::TooLong { chars: 65 }));
    for control in ["a\tb", "a\nb", "a\u{0}b", "a\u{7f}b", "a\u{85}b"] {
        let refused = validate_profile_name(control);
        assert_eq!(refused, Err(ProfileNameError::ControlCharacter), "{control:?}");
    }
    // The refusals are plain sentences.
    assert_eq!(ProfileNameError::Empty.to_string(), "a profile needs a name");
    assert_eq!(
        ProfileNameError::TooLong { chars: 65 }.to_string(),
        "the name is 65 characters long; a profile's name may have at most 64"
    );
    assert!(ProfileNameError::ControlCharacter.to_string().contains("control characters"));
    // What cannot be seen, or turns the text round, is refused as well: a
    // zero-width space, a right-to-left override, a soft hyphen.
    for hidden in ["Qu\u{200b}iet", "Quiet\u{202e}", "Qui\u{ad}et", "\u{feff}Quiet"] {
        let refused = validate_profile_name(hidden);
        assert_eq!(refused, Err(ProfileNameError::InvisibleCharacter), "{hidden:?}");
    }
    assert!(ProfileNameError::InvisibleCharacter.to_string().contains("cannot be seen"));
    // And a name that holds one from before is the same name as the one
    // without it, so that no look-alike can be stored beside it.
    assert!(same_profile_name("Qu\u{200b}iet", "quiet"));
    assert!(same_profile_name("\u{202e}Quiet ", "QUIET"));
    assert!(!same_profile_name("Quiet", "Quieter"));
}

#[test]
fn names_are_the_same_without_regard_to_case_and_outer_space() {
    assert!(same_profile_name("Quiet", "quiet"));
    assert!(same_profile_name(" Quiet ", "QUIET"));
    assert!(same_profile_name("Ärger", "ärger"));
    assert!(!same_profile_name("Quiet", "Quiet 2"));
    assert!(!same_profile_name("Quiet", "Qu iet"));
}

#[test]
fn an_id_is_p_and_16_hex_digits() {
    assert_eq!(profile_id_from(0x3f9a_1c0e_5b7d_2a41), "p-3f9a1c0e5b7d2a41");
    assert_eq!(profile_id_from(0), "p-0000000000000000");
    assert_eq!(profile_id_from(u64::MAX), "p-ffffffffffffffff");
    for number in [0, 1, 0xabc, u64::MAX] {
        assert!(is_profile_id(&profile_id_from(number)));
    }
    for not_an_id in [
        "",
        "p-",
        "p-3f9a1c0e5b7d2a4",
        "p-3f9a1c0e5b7d2a411",
        "p-3F9A1C0E5B7D2A41",
        "q-3f9a1c0e5b7d2a41",
        "p-3f9a1c0e5b7d2a4g",
        "3f9a1c0e5b7d2a41",
    ] {
        assert!(!is_profile_id(not_an_id), "{not_an_id}");
    }
}

#[test]
fn a_profile_has_the_wire_shape_and_keeps_its_nulls() {
    let mut quiet = profile(Kept);
    let json = serde_json::to_value(&quiet).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "p-3f9a1c0e5b7d2a41", "name": "Quiet",
            "gpu_model": {
                "vendor_id": 4318, "device_id": 10336, "subsystem_vendor_id": 4163,
                "subsystem_device_id": 7123, "revision_id": 161
            },
            "values": {"gpu_temp_limit_mc": 80000},
            "automatic": { "mains": true, "battery": true }, "can_apply_automatically": true,
            "state": "kept", "state_detail": null,
            "created_at_unix_s": 1762790000u64, "updated_at_unix_s": 1762790401u64,
            "last_applied_at_unix_s": 1762790401u64
        })
    );
    assert_eq!(serde_json::from_value::<Profile>(json).unwrap(), quiet);
    quiet.last_applied_at_unix_s = None;
    assert!(serde_json::to_value(&quiet).unwrap()["last_applied_at_unix_s"].is_null());

    // What can be applied at start is worked out from the values, and a
    // mark the values do not allow is cleared.
    quiet.can_apply_automatically = false;
    quiet.refresh_computed();
    assert!(quiet.can_apply_automatically && quiet.automatic.any());
    quiet.values = TuningValues::default();
    quiet.can_apply_automatically = true;
    quiet.refresh_computed();
    assert!(!quiet.can_apply_automatically && !quiet.automatic.any());
}

#[test]
fn a_profile_stored_with_one_mark_has_it_for_both_supplies() {
    // As every version up to 2026-12-21 wrote it.
    for (written, marks) in [(true, Automatic::BOTH), (false, Automatic::NONE)] {
        let mut older = serde_json::to_value(profile(Kept)).unwrap();
        let fields = older.as_object_mut().unwrap();
        fields.remove("automatic").unwrap();
        fields.remove("can_apply_automatically").unwrap();
        fields.insert("apply_at_start".into(), written.into());
        fields.insert("can_apply_at_start".into(), true.into());
        let read: Profile = serde_json::from_value(older).unwrap();
        assert_eq!(read, Profile { automatic: marks, ..profile(Kept) });
    }
}

#[test]
fn marks_are_compared_one_by_one() {
    let (mains, battery) = (Automatic { mains: true, battery: false }, Automatic { mains: false, battery: true });
    assert!(mains.on(Supply::Mains) && !mains.on(Supply::Battery) && battery.on(Supply::Mains.other()));
    assert_eq!((Automatic::BOTH.without(mains), mains.without(battery)), (battery, mains));
    assert!(mains.within(Automatic::BOTH) && !Automatic::BOTH.within(mains) && Automatic::NONE.within(mains));
}

#[test]
fn a_draft_has_the_wire_shape() {
    let draft = ProfileDraft {
        id: None,
        name: "Evening".into(),
        gpu: Some(GpuId::new("pci-10de-2860-0100")),
        values: TuningValues { gpu_temp_limit_mc: Some(82_000), ..TuningValues::default() },
        automatic: crate::Automatic::NONE,
    };
    let json = serde_json::to_value(&draft).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": null, "name": "Evening", "gpu": "pci-10de-2860-0100",
            "values": {"gpu_temp_limit_mc": 82000}, "automatic": { "mains": false, "battery": false }
        })
    );
    assert_eq!(serde_json::from_value::<ProfileDraft>(json).unwrap(), draft);
    // A change names the profile and may leave the GPU out.
    let change: ProfileDraft = serde_json::from_str(
        r#"{"id":"p-3f9a1c0e5b7d2a41","name":"Quiet","values":{},"apply_at_start":true}"#,
    )
    .unwrap();
    assert_eq!(change.id.as_deref(), Some("p-3f9a1c0e5b7d2a41"));
    assert_eq!(change.gpu, None);
    // The name, the values and the mark may not be left out, and a control
    // this build does not know is refused.
    for bad in [
        r#"{"values":{},"apply_at_start":false}"#,
        r#"{"name":"x","apply_at_start":false}"#,
        r#"{"name":"x","values":{}}"#,
        r#"{"name":"x","values":{"core_voltage_uv":1},"apply_at_start":false}"#,
    ] {
        assert!(serde_json::from_str::<ProfileDraft>(bad).is_err(), "{bad}");
    }
}

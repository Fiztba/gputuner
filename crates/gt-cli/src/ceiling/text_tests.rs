//! Tests of what `override` prints, from fixed states. No hardware.

use gt_core::{GpuId, KeyEffect, KeyValue, OverrideState, OverrideStatus};
use gt_engine::ceiling::NO_IMAGE;

use super::tests::{clean_state, example_state};
use super::text::{self, HOW_TO_GIVE, JSON_NOTE, OWN_MARK, UNCONFIRMED_NOTE};
use super::Shown;
use crate::tune::tests::NVIDIA_LABEL;

pub(crate) fn shown(state: OverrideState) -> String {
    text::show("service", None, &[Shown { label: NVIDIA_LABEL.into(), state }])
}

pub(crate) fn has(text: &str, part: &str) {
    assert!(text.contains(part), "{part:?} missing from:\n{text}");
}

/// A state with no image, no map and nothing in the key.
pub(crate) fn bare() -> OverrideState {
    OverrideState {
        gpu: GpuId::new("g0"),
        status: OverrideStatus::None,
        image: None,
        map: None,
        no_map_reason: Some(NO_IMAGE.into()),
        key_values: Vec::new(),
        key_error: None,
        own: None,
        check: None,
        proof: None,
        reload_begun_at_unix_s: None,
        keep_possible_in_s: None,
        foreign_removed: None,
        image_read: gt_core::ImageRead::default(),
    }
}

#[test]
fn another_tools_values_in_effect_with_an_unconfirmed_field() {
    let text = shown(example_state());
    assert_eq!(
        text,
        format!(
            "GPUTuner power-ceiling override (source: service)\n\
             \n\
             GPU {NVIDIA_LABEL}\n  \
             what this app has done: it has written no power-ceiling override\n  \
             firmware image: 262148 bytes, SHA-256 \
             5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, taken 2025-11-10 \
             16:00:00 UTC, kept in the data folder\n  \
             factory values (firmware version 95.06.25.00.4A):\n    \
             total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W (not confirmed \
             by the driver)\n    \
             board input current: minimum 1.0 A, default 9.8 A, maximum 9.8 A\n    \
             core rail: minimum 0.001 A, default 150.0 A, maximum 150.0 A\n    \
             {UNCONFIRMED_NOTE}\n  \
             values in the GPU's driver key:\n    \
             romOverride00: sets the maximum of the total board power policy to 175.0 W; the \
             factory value is 140.0 W (for any firmware version)\n    \
             romOverride01: puts 175000 at offset 0x8A441, a place the map does not describe \
             (for any firmware version)\n    \
             they are in effect: the driver reports what the firmware image holds with every \
             value applied\n\
             \n\
             {JSON_NOTE}\n"
        )
    );
    has(UNCONFIRMED_NOTE, "a value in the GPU's driver key covers the field");
}

#[test]
fn no_image_says_how_to_give_one() {
    let text = shown(bare());
    has(&text, &format!("  firmware image: none has been given; {HOW_TO_GIVE}\n"));
    has(HOW_TO_GIVE, "'gputuner override image <file>' from an administrator terminal");
    has(&text, &format!("  factory values: no map ({NO_IMAGE})\n"));
    has(&text, "  values in the GPU's driver key: none\n");
    assert!(!text.contains("in effect"), "{text}");
}

#[test]
fn a_clean_map_shows_confirmed_values_only() {
    let mut state = clean_state();
    state.image.as_mut().unwrap().stored = false;
    let mut extra = state.map.as_ref().unwrap().policies[0];
    extra.role = gt_core::PowerPolicyRole::Other;
    let map = state.map.as_mut().unwrap();
    map.policies.extend([extra, extra]);
    let text = shown(state);
    has(&text, ", held in memory only, not stored\n");
    has(&text, "    total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W\n");
    has(&text, "    2 more policies, without a role\n");
    has(&text, "  values in the GPU's driver key: none\n");
    assert!(!text.contains("not confirmed"), "{text}");
    // The roles come in their order whatever the table's order.
    let board = text.find("total board power:").unwrap();
    let core = text.find("core rail:").unwrap();
    let input = text.find("board input current:").unwrap();
    assert!(board < input && input < core, "{text}");
}

#[test]
fn each_key_effect_is_said() {
    for (effect, said) in [
        (KeyEffect::InEffect, "they are in effect: the driver reports"),
        (KeyEffect::NotInEffect, "they are not in effect: the driver reports the factory values"),
        (KeyEffect::UnversionedOnly, "only the values that name no firmware version are in effect"),
        (KeyEffect::Undecided, "whether they are in effect cannot be told: they change nothing"),
    ] {
        let mut state = example_state();
        state.map.as_mut().unwrap().key_effect = effect;
        let text = shown(state);
        has(&text, &format!("\n    {said}"));
        assert_eq!(text.matches("in effect").count(), 1, "{effect:?}:\n{text}");
    }
    // A map that says the key holds nothing adds no line to values that are
    // there all the same.
    let mut state = example_state();
    state.map.as_mut().unwrap().key_effect = KeyEffect::NoValues;
    assert!(!shown(state).contains("in effect"));
}

#[test]
fn a_value_that_is_not_decoded_shows_its_bytes_and_one_naming_a_version_says_so() {
    let mut state = example_state();
    state.key_values.push(KeyValue {
        name: "romOverride02".into(),
        data_hex: "00ff".into(),
        record: None,
        own: false,
        touches: None,
    });
    let record = state.key_values[0].record.as_mut().unwrap();
    record.version_hex = Some("9506250004".into());
    let text = shown(state);
    has(&text, "    romOverride02: not in a form this build decodes; its bytes are 00ff\n");
    has(
        &text,
        "the factory value is 140.0 W (only for the firmware version whose bytes are 9506250004)\n",
    );
}

#[test]
fn values_without_a_map_and_a_key_that_could_not_be_read() {
    let mut state = example_state();
    state.map = None;
    state.no_map_reason = Some("the image does not reconcile with what the driver reports".into());
    for value in &mut state.key_values {
        value.touches = None;
    }
    let text = shown(state);
    has(
        &text,
        "  factory values: no map (the image does not reconcile with what the driver reports)\n",
    );
    has(
        &text,
        "    romOverride00: puts 175000 at offset 0x8A3F4; with no map, what is there is not known",
    );
    has(&text, "    whether they are in effect cannot be told without a map\n");
    // The image is still shown: it is kept, a map or not.
    has(&text, "  firmware image: 262148 bytes");

    let mut state = bare();
    state.key_error = Some("the GPU's driver key could not be opened: access is denied".into());
    let text = shown(state);
    has(
        &text,
        "  values in the GPU's driver key: could not be read (the GPU's driver key could not be \
         opened: access is denied)\n",
    );
}

#[test]
fn no_gpus_and_what_an_image_handed_over_came_to() {
    assert_eq!(
        text::show("direct", Some(&Ok(true)), &[]),
        "GPUTuner power-ceiling override (source: direct)\nNo GPUs found.\n"
    );
    let taken = text::taken(false, NVIDIA_LABEL, &example_state());
    assert!(
        taken.starts_with(
            "The firmware image was taken and kept in the data folder.\n\
             It gives a map: the factory values are below.\n\nGPU "
        ),
        "{taken}"
    );
    assert!(taken.ends_with(&format!("\n\n{JSON_NOTE}\n")), "{taken}");
    let mut state = clean_state();
    state.map = None;
    state.no_map_reason = Some("it does not reconcile".into());
    state.image.as_mut().unwrap().stored = false;
    let taken = text::taken(true, NVIDIA_LABEL, &state);
    assert!(
        taken.starts_with(
            "Nothing was stored and the service was not asked: the in-process engine built what \
             this firmware image gives, in memory, for this command only.\n\
             The firmware image was taken and is held in memory only.\n\
             It gives no map: it does not reconcile\n"
        ),
        "{taken}"
    );
}

#[test]
fn a_written_override_says_what_was_written_when_and_that_windows_must_restart() {
    let text = shown(crate::ceiling::apply::tests::written_state());
    let expected = format!(
        "GPUTuner power-ceiling override (source: service)

GPU {NVIDIA_LABEL}
  what this app has done: written: its override values are in the GPU's driver key, byte for \
byte as it wrote them (written)
  what was written: the proof, which raises nothing, at 2025-11-18 12:00:00 UTC
    romOverride00: total board power maximum: factory value 140.0 W, new value 139.0 W
      bytes 950625004af4a3080004f81e0200
  load of the driver: still needed: nothing has changed for the GPU yet, because the driver \
reads these values only when it loads; it loads again with gputuner override reload, which reloads \
the graphics driver now (the screen may go black for a moment), or the next restart of Windows
  firmware image: 262148 bytes, SHA-256 \
5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, taken 2025-11-10 16:00:00 UTC, \
kept in the data folder
  factory values (firmware version 95.06.25.00.4A):
    total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W
    board input current: minimum 1.0 A, default 9.8 A, maximum 9.8 A
    core rail: minimum 0.001 A, default 150.0 A, maximum 150.0 A
  values in the GPU's driver key:
    romOverride00{OWN_MARK}: sets the maximum of the total board power policy to 139.0 W; the \
factory value is 140.0 W (only for the firmware version whose bytes are 950625004a)
    they are not in effect: the driver reports the factory values, because it has not loaded \
them since they were written, or it passes them over

{JSON_NOTE}
"
    );
    assert_eq!(text, expected);
    // Once the driver has loaded again, that is said instead.
    let mut state = crate::ceiling::apply::tests::written_state();
    state.own.as_mut().unwrap().restart_needed = false;
    has(
        &shown(state),
        "\n  load of the driver: done: the driver has loaded again since the values were written\n",
    );
}

#[test]
fn each_status_is_said_in_words_with_its_wire_name() {
    for (status, said) in [
        (OverrideStatus::None, "it has written no power-ceiling override\n"),
        (OverrideStatus::Written, "written: its override values are in the GPU's driver key"),
        (
            OverrideStatus::RemovalPending,
            "removal pending: it has deleted its override values, but the driver holds the values \
             it loaded until it loads again: gputuner override reload, which reloads the graphics \
             driver now (the screen may go black for a moment), or the next restart of Windows \
             (removal_pending)\n",
        ),
        (
            OverrideStatus::RemovedExternally,
            "removed externally: the values it wrote are gone from the GPU's driver key, or \
             somebody else changed them; it does not write them again by itself \
             (removed_externally)\n",
        ),
        (
            OverrideStatus::Unknown,
            "not known: the override journal cannot be read, and nothing is written until that is \
             sorted out (unknown)\n",
        ),
    ] {
        let mut state = bare();
        state.status = status;
        let text = shown(state);
        has(&text, &format!("\n  what this app has done: {said}"));
        // Without what was written, nothing is said of it.
        assert!(!text.contains("what was written") && !text.contains("load of the driver"), "{text}");
    }
}

#[test]
fn only_the_values_that_are_gputuners_own_are_marked() {
    let mut state = example_state();
    state.key_values[1].own = true;
    let text = shown(state);
    has(&text, "\n    romOverride00: sets the maximum");
    has(&text, &format!("\n    romOverride01{OWN_MARK}: puts 175000 at offset 0x8A441"));
    assert_eq!(text.matches(OWN_MARK).count(), 1, "{text}");
    assert_eq!(OWN_MARK, " (GPUTuner's own)");
}

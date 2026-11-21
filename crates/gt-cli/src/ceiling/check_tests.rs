//! Tests of what `override` and `override remove` print in the runs of
//! Windows after a write: each new status, the check that passed and the one
//! that failed, with and without the platform controller's values, the
//! proof's record passed and failed, the proof in force, and a removal of an
//! override that was on trial. From fixed states; no hardware.

use gt_core::{
    KeyEffect, OverrideCheck, OverrideState, OverrideStatus, PlatformPowerReading, ProofRecord,
};

use super::apply::tests::written_state;
use super::check::{HOW_TO_KEEP, PROOF_DONE, TAKE_BACK_IN_FORCE};
use super::remove::{removed, PENDING};
use super::text::{JSON_NOTE, OWN_MARK};
use super::text_tests::{bare, has, shown};
use crate::tune::tests::NVIDIA_LABEL;

/// The platform controller's values when the proof was written: made up for
/// the test.
fn before() -> PlatformPowerReading {
    PlatformPowerReading {
        envelope_mw: Some(150_000),
        target_mw: Some(140_000),
        target_low_mw: Some(115_000),
        target_high_mw: Some(140_000),
    }
}

/// The same at the check: the controller followed the lowered maximum.
fn after() -> PlatformPowerReading {
    PlatformPowerReading { target_mw: Some(139_000), target_high_mw: Some(139_000), ..before() }
}

/// A check that passed, on a machine with a platform controller.
fn passed_check() -> OverrideCheck {
    OverrideCheck {
        at_unix_s: 1_763_553_720,
        passed: true,
        text: "The driver reports the total board power maximum at 139.0 W, as planned. Every \
               other minimum, default and maximum is as before."
            .into(),
        platform_before: Some(before()),
        platform_after: Some(after()),
        enforced_limit_mw: Some(139_000),
    }
}

/// A proof's record that passed, decided by `passed_check`.
fn passed_proof() -> ProofRecord {
    ProofRecord {
        passed: true,
        at_unix_s: 1_763_553_720,
        text: "The proof passed: the total board power maximum moved from 140.0 W to 139.0 W and \
               nothing else moved."
            .into(),
    }
}

/// The proof, loaded by the driver and found as planned: on trial.
fn proof_on_trial() -> OverrideState {
    let mut state = written_state();
    state.status = OverrideStatus::OnTrial;
    state.own.as_mut().unwrap().restart_needed = false;
    state.map.as_mut().unwrap().key_effect = KeyEffect::InEffect;
    state.check = Some(passed_check());
    state.proof = Some(passed_proof());
    state
}

#[test]
fn the_proof_in_force_shows_the_check_the_controller_the_record_and_how_to_take_it_back() {
    let text = shown(proof_on_trial());
    let expected = format!(
        "GPUTuner power-ceiling override (source: service)

GPU {NVIDIA_LABEL}
  what this app has done: on trial: the proof passed: the driver loaded the value and reported \
exactly the planned change (on_trial)
  what was written: the proof, which raises nothing, at 2025-11-18 12:00:00 UTC
    romOverride00: total board power maximum: factory value 140.0 W, new value 139.0 W
      bytes 950625004af4a3080004f81e0200
  load of the driver: done: the driver has loaded again since the values were written
  check after the driver loaded the values: passed, at 2025-11-19 12:02:00 UTC
    The driver reports the total board power maximum at 139.0 W, as planned. Every other \
minimum, default and maximum is as before.
    platform controller when the values were written: budget 150.0 W, GPU target 140.0 W, beside \
the target 115.0 W (the lower) and 140.0 W (the higher)
    platform controller at the check: budget 150.0 W, GPU target 139.0 W, beside the target \
115.0 W (the lower) and 139.0 W (the higher)
    limit enforced at the check: 139.0 W
  proof on this GPU model, firmware version and driver: passed, at 2025-11-19 12:02:00 UTC
    The proof passed: the total board power maximum moved from 140.0 W to 139.0 W and nothing \
else moved.
  in force: the proof, which holds the total board power maximum 1.0 W below the factory value \
and raises nothing
    {PROOF_DONE}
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
    they are in effect: the driver reports what the firmware image holds with every value applied

{JSON_NOTE}
"
    );
    assert_eq!(text, expected);
    for part in [
        "the proof has done its work",
        "run 'gputuner override remove --now --yes' from an elevated administrator terminal",
        "reloads the graphics driver",
        "at the next restart of Windows",
    ] {
        has(PROOF_DONE, part);
    }
}

#[test]
fn an_override_on_trial_is_not_taken_for_the_proof_when_the_state_does_not_say_what_was_written() {
    // Ceilings can be written now, so a proof that passed here does not
    // make the override on trial the proof.
    let mut state = proof_on_trial();
    state.own = None;
    let text = shown(state);
    has(
        &text,
        "on trial: the driver loaded its override values and reported exactly what was planned, \
         and no other change (on_trial)\n",
    );
    has(
        &text,
        &format!(
            "\n  in force: GPUTuner's override (the state does not say what was written), on \
             trial\n    {HOW_TO_KEEP} {TAKE_BACK_IN_FORCE}\n"
        ),
    );
    assert!(!text.contains(PROOF_DONE), "{text}");
}

/// Ceilings, loaded by the driver and found as planned: on trial.
fn ceilings_on_trial() -> OverrideState {
    let mut state = proof_on_trial();
    state.own.as_mut().unwrap().proof = false;
    state
}

#[test]
fn ceilings_on_trial_say_how_to_keep_them_and_how_to_take_them_back() {
    let text = shown(ceilings_on_trial());
    has(&text, "what this app has done: on trial: the driver loaded its override values");
    has(&text, "  what was written: raised ceilings, at ");
    // The record of the proof is still shown: it is the GPU's.
    has(&text, "  proof on this GPU model, firmware version and driver: passed, at ");
    has(
        &text,
        "\n    The proof passed: the total board power maximum moved from 140.0 W to 139.0 W and \
         nothing else moved.\n  in force: raised ceilings, on trial\n    To keep it, run \
         'gputuner override keep' from an elevated administrator terminal. To take it back, run \
         'gputuner override remove --now --yes' from an elevated administrator terminal: it \
         removes the values and reloads the graphics driver. Without --now the driver lets go of \
         them at the next restart of Windows.\n  firmware image: ",
    );
    assert!(!text.contains(PROOF_DONE), "{text}");
}

#[test]
fn a_kept_override_is_said_in_words_and_says_how_to_take_it_back() {
    let mut state = ceilings_on_trial();
    state.status = OverrideStatus::Kept;
    let text = shown(state.clone());
    has(
        &text,
        "\n  what this app has done: kept: the driver loaded its override values and reported \
         exactly what was planned, and the override was kept after its trial (kept)\n",
    );
    has(&text, &format!("\n  in force: raised ceilings, kept\n    {TAKE_BACK_IN_FORCE}\n"));
    assert!(!text.contains(HOW_TO_KEEP) && !text.contains(PROOF_DONE), "{text}");
    // The kept override of the wire example.
    let example = crate::tune::tests::example("keep_override.response.json");
    let kept: OverrideState = serde_json::from_value(example["result"]["state"].clone()).unwrap();
    assert_eq!(kept.status, OverrideStatus::Kept);
    let text = shown(kept);
    has(&text, "what this app has done: kept: ");
    has(&text, "\n  in force: raised ceilings, kept\n");
    // A removal of a kept override that deleted nothing says it is in force.
    let text = removed("service", NVIDIA_LABEL, &state, &[]);
    assert_eq!(
        text.lines().nth(1).unwrap(),
        "GPUTuner's override is still in force: the service deleted none of its values."
    );
}

#[test]
fn each_closed_status_is_said_in_words_with_its_wire_name() {
    for (status, said) in [
        (
            OverrideStatus::Ineffective,
            "ineffective: the driver loaded its override values, but the maximum they set did not \
             move, so the override does not work on this machine; it deleted its values \
             (ineffective)\n",
        ),
        (
            OverrideStatus::Unexpected,
            "unexpected: the driver loaded its override values and reported a change that was not \
             planned; it deleted its values, and a restart of Windows after that brings the \
             factory values back (unexpected)\n",
        ),
        (
            OverrideStatus::RemovedAtStart,
            "removed at start: the first run of Windows under its override values did not end in \
             an orderly way, or the GPU was missing or reported a problem; it deleted its values \
             when the service started, and a restart of Windows after that brings the factory \
             values back (removed_at_start)\n",
        ),
        (
            OverrideStatus::IdentityChanged,
            "identity changed: the GPU or its firmware version is no longer the one its override \
             values were written for; it deleted its values, and a restart of Windows after that \
             brings the factory values back (identity_changed)\n",
        ),
        (
            OverrideStatus::RemovedInSafeMode,
            "removed in Safe Mode: Windows was started in Safe Mode, where the NVIDIA driver is \
             not loaded, and the service deleted its values there without being asked; the next \
             normal start of Windows brings the factory values back (removed_in_safe_mode)\n",
        ),
    ] {
        let mut state = bare();
        state.status = status;
        let text = shown(state);
        has(&text, &format!("\n  what this app has done: {said}"));
        // No check and no record: neither is mentioned.
        for absent in ["check after", "proof on this GPU", "in force:", PROOF_DONE] {
            assert!(!text.contains(absent), "{status:?}: {absent:?} in:\n{text}");
        }
    }
}

#[test]
fn a_check_that_failed_without_the_platform_controller_and_a_failed_proof() {
    let mut state = bare();
    state.status = OverrideStatus::Unexpected;
    state.check = Some(OverrideCheck {
        at_unix_s: 1_763_553_720,
        passed: false,
        text: "The driver reports the total board power maximum at 139.0 W, as planned.\nThe \
               total board power default moved from 115.0 W to 114.0 W, which was not planned."
            .into(),
        platform_before: None,
        platform_after: None,
        enforced_limit_mw: None,
    });
    state.proof = Some(ProofRecord {
        passed: false,
        at_unix_s: 1_763_553_720,
        text: "The proof failed: something moved that was not planned.".into(),
    });
    let text = shown(state.clone());
    has(
        &text,
        "\n  check after the driver loaded the values: failed, at 2025-11-19 12:02:00 UTC\n    \
         The driver reports the total board power maximum at 139.0 W, as planned.\n    The total \
         board power default moved from 115.0 W to 114.0 W, which was not planned.\n  proof on \
         this GPU model, firmware version and driver: failed: the override is unavailable on \
         this machine, and nothing was ever raised here, at 2025-11-19 12:02:00 UTC\n    The \
         proof failed: something moved that was not planned.\n  firmware image: ",
    );
    assert!(!text.contains("platform controller") && !text.contains("limit enforced"), "{text}");
    // A limit read on a machine without the controller is still shown.
    state.check.as_mut().unwrap().enforced_limit_mw = Some(115_000);
    let text = shown(state);
    has(&text, "\n    limit enforced at the check: 115.0 W\n  proof on this GPU");
    assert!(!text.contains("platform controller"), "{text}");
}

#[test]
fn a_controller_value_that_was_not_read_is_said_to_be_so() {
    let mut state = proof_on_trial();
    let check = state.check.as_mut().unwrap();
    check.platform_before = None;
    check.platform_after.as_mut().unwrap().envelope_mw = None;
    check.enforced_limit_mw = None;
    let text = shown(state);
    has(&text, "\n    platform controller when the values were written: not read\n");
    has(
        &text,
        "\n    platform controller at the check: budget not read, GPU target 139.0 W, beside the \
         target 115.0 W (the lower) and 139.0 W (the higher)\n    limit enforced at the check: \
         not read\n",
    );
}

#[test]
fn removing_the_proof_that_was_on_trial_is_pending_until_windows_restarts() {
    // What the service answers after deleting the proof's value in a later
    // run of Windows than the write: pending, with the check and the record
    // kept.
    let mut state = proof_on_trial();
    state.status = OverrideStatus::RemovalPending;
    state.own = None;
    state.key_values.clear();
    state.map.as_mut().unwrap().key_effect = KeyEffect::NoValues;
    let text = removed("service", NVIDIA_LABEL, &state, &[]);
    assert!(
        text.starts_with(&format!(
            "GPUTuner power-ceiling override remove (source: service)\nDone: every value that was \
             still as GPUTuner wrote it was deleted from the GPU's driver key.\n{PENDING}\n\nGPU \
             {NVIDIA_LABEL}\n  what this app has done: removal pending: "
        )),
        "{text}"
    );
    has(&text, "\n  check after the driver loaded the values: passed, at ");
    has(&text, "\n  proof on this GPU model, firmware version and driver: passed, at ");
    // It is no longer in force, so how to take it back is not said again.
    assert!(!text.contains(PROOF_DONE) && !text.contains("in force:"), "{text}");
    has(&text, "  values in the GPU's driver key: none\n");
}

#[test]
fn a_removal_that_deleted_nothing_or_found_the_override_closed_says_so() {
    let mut state = proof_on_trial();
    let text = removed("service", NVIDIA_LABEL, &state, &[]);
    let second = text.lines().nth(1).unwrap();
    assert_eq!(
        second,
        "GPUTuner's override is still in force: the service deleted none of its values."
    );
    assert!(!text.contains(PENDING), "{text}");
    for status in [
        OverrideStatus::Ineffective,
        OverrideStatus::Unexpected,
        OverrideStatus::RemovedAtStart,
        OverrideStatus::IdentityChanged,
        OverrideStatus::RemovedInSafeMode,
    ] {
        state.status = status;
        state.own = None;
        let text = removed("service", NVIDIA_LABEL, &state, &[]);
        let second = text.lines().nth(1).unwrap();
        assert!(second.starts_with("Nothing was left to delete: the service had already"), "{text}");
        assert!(!text.contains(PENDING), "{status:?}: {text}");
    }
}

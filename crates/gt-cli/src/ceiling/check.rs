//! What `gputuner override` prints about the runs of Windows after a write:
//! the check made after the driver loaded this app's values (when it was
//! made, whether it passed, its sentences, and on a machine with a platform
//! controller that controller's values before and after, with the limit
//! enforced at the check), the record of the proof on this GPU, and, while
//! an override is in force, what it is and what can be done with it: the
//! proof has done its work and is taken back; ceilings on trial are kept
//! (`gputuner override keep`) or taken back; a kept override is taken back.

use std::fmt::Write as _;

use gt_core::{
    OverrideCheck, OverrideState, OverrideStatus, PlatformPowerReading, PowerPolicyUnit,
    ProofRecord, PROOF_STEP_MW,
};

use crate::policies::text::in_unit;
use crate::tune::when;

/// What is said while the proof is in force: that it has done its work, and
/// how to take it back.
pub(crate) const PROOF_DONE: &str = "the proof has done its work: the driver took the value and \
                                     reported exactly the planned change. The value stays in the \
                                     GPU's driver key until it is removed. To take it back, run \
                                     'gputuner override remove --now --yes' from an elevated \
                                     administrator terminal: it removes the value and reloads the \
                                     graphics driver. Without --now the driver lets go of it at \
                                     the next restart of Windows.";

/// A value of the platform controller in watts; `not read` when there is
/// none.
fn watts(mw: Option<u32>) -> String {
    match mw {
        Some(mw) => in_unit(PowerPolicyUnit::Milliwatt, Some(mw)),
        None => "not read".to_owned(),
    }
}

/// The platform controller's values in words: the budget, the GPU target
/// and the two values beside the target.
pub(crate) fn platform_words(platform: Option<&PlatformPowerReading>) -> String {
    let Some(platform) = platform else { return "not read".to_owned() };
    format!(
        "budget {}, GPU target {}, beside the target {} (the lower) and {} (the higher)",
        watts(platform.envelope_mw),
        watts(platform.target_mw),
        watts(platform.target_low_mw),
        watts(platform.target_high_mw),
    )
}

/// `text` under `indent`, one line for each of its lines.
fn indented(out: &mut String, text: &str, indent: &str) {
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let _ = writeln!(out, "{indent}{}", line.trim_end());
    }
}

/// Whether it passed, in words.
fn passed_words(passed: bool) -> &'static str {
    if passed {
        "passed"
    } else {
        "failed"
    }
}

/// The check made after the driver loaded this app's values.
pub(crate) fn check_lines(out: &mut String, check: &OverrideCheck) {
    let _ = writeln!(
        out,
        "  check after the driver loaded the values: {}, at {}",
        passed_words(check.passed),
        when::utc(check.at_unix_s)
    );
    indented(out, &check.text, "    ");
    let controller = check.platform_before.is_some() || check.platform_after.is_some();
    if controller {
        let before = platform_words(check.platform_before.as_ref());
        let after = platform_words(check.platform_after.as_ref());
        let _ = writeln!(out, "    platform controller when the values were written: {before}");
        let _ = writeln!(out, "    platform controller at the check: {after}");
    }
    if controller || check.enforced_limit_mw.is_some() {
        let _ = writeln!(out, "    limit enforced at the check: {}", watts(check.enforced_limit_mw));
    }
}

/// The record of the proof on this GPU model, firmware version and driver.
pub(crate) fn proof_lines(out: &mut String, proof: &ProofRecord) {
    let outcome = if proof.passed {
        "passed".to_owned()
    } else {
        "failed: the override is unavailable on this machine, and nothing was ever raised here"
            .to_owned()
    };
    let _ = writeln!(
        out,
        "  proof on this GPU model, firmware version and driver: {outcome}, at {}",
        when::utc(proof.at_unix_s)
    );
    indented(out, &proof.text, "    ");
}

/// How to take an override in force back.
pub(crate) const TAKE_BACK_IN_FORCE: &str = "To take it back, run 'gputuner override remove --now \
                                             --yes' from an elevated administrator terminal: it \
                                             removes the values and reloads the graphics driver. \
                                             Without --now the driver lets go of them at the next \
                                             restart of Windows.";

/// How to keep a ceiling that is on trial.
pub(crate) const HOW_TO_KEEP: &str = "To keep it, run 'gputuner override keep' from an elevated \
                                      administrator terminal.";

/// When Keep becomes possible, inside the two minutes after a reload of the
/// graphics driver whose check passed at once: the service refuses it
/// until they are over (`keep_possible_in_s`, as the state was read).
pub(crate) fn keep_later(seconds: u64) -> String {
    format!(
        "It can be kept in {seconds} s, once the two minutes after the reload of the graphics \
         driver are over: then run 'gputuner override keep' from an elevated administrator \
         terminal."
    )
}

/// True while the override on trial is the proof, as what was written says.
/// Where the state does not say what was written, it is not taken for the
/// proof: ceilings can be written too.
pub(crate) fn proof_on_trial(state: &OverrideState) -> bool {
    state.status == OverrideStatus::OnTrial && state.own.as_ref().is_some_and(|own| own.proof)
}

/// What is in force, in words, for an override that is not the proof on
/// trial: raised ceilings, or this app's override where the state does not
/// say what was written.
fn in_force_kind(state: &OverrideState) -> &'static str {
    match &state.own {
        Some(own) if own.proof => "the proof, which raises nothing",
        Some(_) => "raised ceilings",
        None => "GPUTuner's override (the state does not say what was written)",
    }
}

/// The check, the proof's record and, while an override is in force, what
/// it is: the proof, which has done its work and how to take it back; or
/// ceilings on trial, with how to keep them and how to take them back; or a
/// kept override, with how to take it back. Each when there is one.
pub(crate) fn after_write_lines(out: &mut String, state: &OverrideState) {
    if let Some(check) = &state.check {
        check_lines(out, check);
    }
    if let Some(proof) = &state.proof {
        proof_lines(out, proof);
    }
    if proof_on_trial(state) {
        let step = in_unit(PowerPolicyUnit::Milliwatt, Some(PROOF_STEP_MW));
        let _ = writeln!(
            out,
            "  in force: the proof, which holds the total board power maximum {step} below the \
             factory value and raises nothing"
        );
        let _ = writeln!(out, "    {PROOF_DONE}");
        return;
    }
    match state.status {
        OverrideStatus::OnTrial => {
            let _ = writeln!(out, "  in force: {}, on trial", in_force_kind(state));
            match state.keep_possible_in_s {
                Some(seconds) => {
                    let _ = writeln!(out, "    {} {TAKE_BACK_IN_FORCE}", keep_later(seconds));
                }
                None => {
                    let _ = writeln!(out, "    {HOW_TO_KEEP} {TAKE_BACK_IN_FORCE}");
                }
            }
        }
        OverrideStatus::Kept => {
            let _ = writeln!(out, "  in force: {}, kept", in_force_kind(state));
            let _ = writeln!(out, "    {TAKE_BACK_IN_FORCE}");
        }
        _ => {}
    }
}

//! What `gputuner override` prints about the runs of Windows after a write:
//! the check made after the driver loaded this app's values (when it was
//! made, whether it passed, its sentences, and on a machine with a platform
//! controller that controller's values before and after, with the limit
//! enforced at the check), the record of the proof on this GPU, and, while
//! the proof is in force, that it has done its work and how to take it back.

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
                                     'gputuner override remove' from an elevated administrator \
                                     terminal, then restart Windows.";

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

/// True while the override on trial is the proof: what was written was the
/// proof, or, where the state does not say what was written, a proof has
/// passed here (in this build only the proof can be written).
pub(crate) fn proof_on_trial(state: &OverrideState) -> bool {
    if state.status != OverrideStatus::OnTrial {
        return false;
    }
    match &state.own {
        Some(own) => own.proof,
        None => state.proof.as_ref().is_some_and(|proof| proof.passed),
    }
}

/// The check, the proof's record and, while the proof is in force, that it
/// has done its work, each when there is one.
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
    }
}

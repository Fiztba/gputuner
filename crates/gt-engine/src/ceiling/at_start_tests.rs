//! The decisions at start, from journals made up in memory. Nothing is
//! read or written.

use gt_core::OverrideCheck;

use super::*;
use crate::ceiling::journal::tests::proof_journal;
use crate::ceiling::journal::{FirstRun, Owed};

/// The proof's journal, written in the run of Windows 7.
fn journal() -> OverrideJournal {
    proof_journal("g0")
}

/// The GPU as it was when the values were written, whole.
fn well() -> GpuNow {
    GpuNow { degraded: None, pci: None, firmware_version: Some("1.0".into()) }
}

fn passed() -> OverrideCheck {
    OverrideCheck {
        at_unix_s: 1,
        passed: true,
        text: "passed".into(),
        platform_before: None,
        platform_after: None,
        enforced_limit_mw: None,
    }
}

fn how(decision: &Decision) -> Option<Closing> {
    match decision {
        Decision::Delete { how, .. } => Some(*how),
        _ => None,
    }
}

#[test]
fn the_run_of_the_write_waits_for_a_restart() {
    let decision = decide(&journal(), Some(7), Some(&well()), false);
    assert!(matches!(&decision, Decision::Nothing(why) if why.contains("still waits for a restart")), "{decision:?}");
    // Even with the GPU missing.
    assert!(matches!(decide(&journal(), Some(7), None, true), Decision::Nothing(_)));
}

#[test]
fn a_later_run_begins_the_first_run_and_the_same_run_owes_its_check() {
    assert_eq!(decide(&journal(), Some(8), Some(&well()), false), Decision::BeginFirstRun(8));
    let mut begun = journal();
    begun.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    assert_eq!(decide(&begun, Some(8), Some(&well()), false), Decision::CheckOwed);
}

#[test]
fn a_first_run_still_in_progress_from_an_earlier_run_is_removed_at_start() {
    let mut begun = journal();
    begun.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    let decision = decide(&begun, Some(9), Some(&well()), false);
    assert_eq!(how(&decision), Some(Closing::RemovedAtStart));
    let Decision::Delete { reason, .. } = decision else { unreachable!() };
    assert!(reason.contains("did not end in an orderly way"), "{reason}");
}

#[test]
fn a_missing_or_degraded_gpu_waits_a_minute_and_is_then_removed_before_a_check_passed() {
    let degraded = GpuNow { degraded: Some("nvml.dll could not be loaded".into()), ..well() };
    for gpu in [None, Some(&degraded)] {
        let waits = decide(&journal(), Some(8), gpu, false);
        assert!(matches!(&waits, Decision::Wait(why) if why.ends_with("the decision waits until discovery has had a minute")), "{waits:?}");
        let decided = decide(&journal(), Some(8), gpu, true);
        assert_eq!(how(&decided), Some(Closing::RemovedAtStart), "{decided:?}");
    }
    let Decision::Delete { reason, .. } = decide(&journal(), Some(8), Some(&degraded), true) else { panic!() };
    assert_eq!(reason, "its backend was degraded (nvml.dll could not be loaded) once discovery had had a minute, and no check after the driver loaded had passed yet");
    // On trial and not kept, the same: the rule holds until it is kept.
    let mut on_trial = journal();
    on_trial.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    on_trial.check = Some(passed());
    assert!(matches!(decide(&on_trial, Some(9), None, false), Decision::Wait(_)));
    let Decision::Delete { how: closed, reason } = decide(&on_trial, Some(9), None, true) else { panic!() };
    assert_eq!(closed, Closing::RemovedAtStart);
    assert_eq!(reason, "the GPU was not found once discovery had had a minute, and the override on trial had not been kept");
    assert_eq!(how(&decide(&on_trial, Some(9), Some(&degraded), true)), Some(Closing::RemovedAtStart));
    // Kept, the values stay.
    let mut kept = on_trial;
    kept.kept = Some(crate::ceiling::KeptBy { at_unix_s: 2, by: "MACHINE\\owner".into() });
    assert_eq!(decide(&kept, Some(9), None, true), Decision::Nothing("the GPU was not found; the override is kept, so its values stay".into()));
    assert!(matches!(decide(&kept, Some(9), Some(&degraded), true), Decision::Nothing(_)));
    assert_eq!(decide(&kept, Some(9), Some(&well()), false), Decision::Nothing("the override is kept".into()));
}

#[test]
fn another_firmware_version_or_gpu_model_is_identity_changed() {
    let other = GpuNow { firmware_version: Some("2.0".into()), ..well() };
    let decision = decide(&journal(), Some(8), Some(&other), false);
    assert_eq!(how(&decision), Some(Closing::IdentityChanged));
    let Decision::Delete { reason, .. } = decision else { unreachable!() };
    assert_eq!(reason, "the GPU runs the firmware version 2.0, and the values were written for 1.0");
    // Another model.
    let pci = |device_id| gt_core::PciIds {
        vendor_id: 0x10de,
        device_id,
        subsystem_vendor_id: Some(0x1043),
        subsystem_device_id: None,
        revision_id: None,
    };
    let mut written = journal();
    written.identity.pci = Some(pci(0x2860));
    let model = GpuNow { pci: Some(pci(0x2820)), ..well() };
    let decision = decide(&written, Some(8), Some(&model), false);
    let Decision::Delete { how: closed, reason } = decision else { panic!("{decision:?}") };
    assert_eq!(closed, Closing::IdentityChanged);
    assert!(reason.contains("PCI ids 10de:2820 1043:? now, 10de:2860 1043:? then"), "{reason}");
    // Also on trial.
    let mut on_trial = journal();
    on_trial.check = Some(passed());
    assert_eq!(how(&decide(&on_trial, Some(9), Some(&other), false)), Some(Closing::IdentityChanged));
    assert!(matches!(decide(&on_trial, Some(9), Some(&well()), false), Decision::Nothing(_)));
}

#[test]
fn a_run_that_cannot_be_told_and_a_deletion_owed_delete() {
    let decision = decide(&journal(), None, Some(&well()), false);
    assert_eq!(how(&decision), Some(Closing::RemovedAtStart));
    let mut owed = journal();
    owed.owed = Some(Owed { how: Closing::Unexpected, reason: "r".into() });
    assert_eq!(decide(&owed, Some(8), Some(&well()), false), Decision::Delete { how: Closing::Unexpected, reason: "r".into() });
}

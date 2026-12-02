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
    GpuNow { degraded: None, pci: None, firmware_version: Some("1.0".into()), device_problem: None }
}

/// The GPU whole to its backend, while Windows records a problem on its
/// display adapter's device (Code 43: Windows stopped it after it reported
/// a failure).
fn problem() -> GpuNow {
    GpuNow { device_problem: Some(43), ..well() }
}

#[test]
fn a_device_problem_is_decided_as_a_missing_or_degraded_gpu() {
    // Not kept, before the minute: the decision waits; after it, removed at
    // start, with the code in the reason.
    let waits = decide(&journal(), Some(8), Some(&problem()), false, &DriverHolds::Planned);
    assert_eq!(waits, Decision::Wait("its display adapter's device reports a problem to Windows (code 43 (CM_PROB_FAILED_POST_START)); the decision waits until discovery has had a minute".into()));
    let Decision::Delete { how: closed, reason } = decide(&journal(), Some(8), Some(&problem()), true, &DriverHolds::Planned) else { panic!() };
    assert_eq!(closed, Closing::RemovedAtStart);
    assert_eq!(reason, "its display adapter's device reports a problem to Windows (code 43 (CM_PROB_FAILED_POST_START)) once discovery had had a minute, and no check after the driver loaded had passed yet");
    // A code this build does not name is still a problem.
    let unnamed = GpuNow { device_problem: Some(99), ..well() };
    let Decision::Delete { reason, .. } = decide(&journal(), Some(8), Some(&unnamed), true, &DriverHolds::Planned) else { panic!() };
    assert!(reason.starts_with("its display adapter's device reports a problem to Windows (code 99) once"), "{reason}");
    // On trial and not kept: the same.
    let mut on_trial = journal();
    on_trial.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    on_trial.check = Some(passed());
    let decided = decide(&on_trial, Some(9), Some(&problem()), true, &DriverHolds::Planned);
    assert_eq!(how(&decided), Some(Closing::RemovedAtStart), "{decided:?}");
    // Kept: the values stay.
    let mut kept = on_trial;
    kept.kept = Some(crate::ceiling::KeptBy { at_unix_s: 2, by: "MACHINE\\owner".into() });
    assert_eq!(decide(&kept, Some(9), Some(&problem()), true, &DriverHolds::Planned), Decision::Nothing("the override is kept".into()));
    // In the run of the write, untouched: nothing, as for a missing GPU.
    let same = decide(&journal(), Some(7), Some(&problem()), true, &DriverHolds::Factory);
    assert!(matches!(&same, Decision::Nothing(why) if why.contains("this is the run of Windows the values were written in and its display adapter's device reports a problem")), "{same:?}");
    // A reload this process began: the wait after Windows' answer decides.
    let mut reloaded = journal();
    reloaded.reload = Some(reload_record(1));
    let decision = decide(&reloaded, Some(7), Some(&problem()), true, &DriverHolds::Planned);
    assert!(matches!(&decision, Decision::Nothing(why) if why.contains("the wait after Windows' answer decides")), "{decision:?}");
}

#[test]
fn no_known_problem_decides_as_before() {
    // `None` is both "no problem" and "not known": a device switched off to
    // save power, one whose status could not be read and an engine given no
    // seam all decide exactly as a whole GPU does.
    for minute in [false, true] {
        let at = |driver: &DriverHolds| decide(&journal(), Some(8), Some(&well()), minute, driver);
        assert_eq!(at(&DriverHolds::Planned), Decision::BeginFirstRun(8));
        assert!(matches!(at(&DriverHolds::Factory), Decision::Nothing(_)));
        assert_eq!(at(&DriverHolds::Other("moved".into())), Decision::CheckNow);
    }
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
fn a_driver_that_reports_the_factory_values_still_waits_for_a_load() {
    // Replaces "the run of the write waits for a restart": the service
    // decides from what the driver reports, whatever the run of Windows.
    for run in [Some(7), Some(8)] {
        let decision = decide(&journal(), run, Some(&well()), false, &DriverHolds::Factory);
        assert!(matches!(&decision, Decision::Nothing(why) if why.contains("still waits for a restart of Windows or a reload of the driver")), "{decision:?}");
    }
    // In the run of the write with the GPU missing, nothing, as built: the
    // driver cannot be asked, and nothing of this app's loaded it.
    let unread = DriverHolds::Unread("the GPU was not found".into());
    assert!(matches!(decide(&journal(), Some(7), None, true, &unread), Decision::Nothing(_)));
    // The planned values in the run of the write: a driver load this app
    // did not make; the first run begins, and its check waits two minutes.
    assert_eq!(decide(&journal(), Some(7), Some(&well()), false, &DriverHolds::Planned), Decision::BeginFirstRun(7));
}

#[test]
fn a_later_run_begins_the_first_run_and_the_same_run_owes_its_check() {
    assert_eq!(decide(&journal(), Some(8), Some(&well()), false, &DriverHolds::Planned), Decision::BeginFirstRun(8));
    let mut begun = journal();
    begun.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    assert_eq!(decide(&begun, Some(8), Some(&well()), false, &DriverHolds::Planned), Decision::CheckOwed);
}

#[test]
fn a_first_run_still_in_progress_from_an_earlier_run_is_removed_at_start() {
    let mut begun = journal();
    begun.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    let decision = decide(&begun, Some(9), Some(&well()), false, &DriverHolds::Planned);
    assert_eq!(how(&decision), Some(Closing::RemovedAtStart));
    let Decision::Delete { reason, .. } = decision else { unreachable!() };
    assert!(reason.contains("did not end in an orderly way"), "{reason}");
}

#[test]
fn a_missing_or_degraded_gpu_waits_a_minute_and_is_then_removed_before_a_check_passed() {
    let degraded = GpuNow { degraded: Some("nvml.dll could not be loaded".into()), ..well() };
    for gpu in [None, Some(&degraded)] {
        let waits = decide(&journal(), Some(8), gpu, false, &DriverHolds::Planned);
        assert!(matches!(&waits, Decision::Wait(why) if why.ends_with("the decision waits until discovery has had a minute")), "{waits:?}");
        let decided = decide(&journal(), Some(8), gpu, true, &DriverHolds::Planned);
        assert_eq!(how(&decided), Some(Closing::RemovedAtStart), "{decided:?}");
    }
    let Decision::Delete { reason, .. } = decide(&journal(), Some(8), Some(&degraded), true, &DriverHolds::Planned) else { panic!() };
    assert_eq!(reason, "its backend was degraded (nvml.dll could not be loaded) once discovery had had a minute, and no check after the driver loaded had passed yet");
    // On trial and not kept, the same: the rule holds until it is kept.
    let mut on_trial = journal();
    on_trial.first_run = Some(FirstRun { boot_session: 8, began_at_unix_s: 1 });
    on_trial.check = Some(passed());
    assert!(matches!(decide(&on_trial, Some(9), None, false, &DriverHolds::Planned), Decision::Wait(_)));
    let Decision::Delete { how: closed, reason } = decide(&on_trial, Some(9), None, true, &DriverHolds::Planned) else { panic!() };
    assert_eq!(closed, Closing::RemovedAtStart);
    assert_eq!(reason, "the GPU was not found once discovery had had a minute, and the override on trial had not been kept");
    assert_eq!(how(&decide(&on_trial, Some(9), Some(&degraded), true, &DriverHolds::Planned)), Some(Closing::RemovedAtStart));
    // Kept, the values stay.
    let mut kept = on_trial;
    kept.kept = Some(crate::ceiling::KeptBy { at_unix_s: 2, by: "MACHINE\\owner".into() });
    assert_eq!(decide(&kept, Some(9), None, true, &DriverHolds::Planned), Decision::Nothing("the GPU was not found; the override is kept, so its values stay".into()));
    assert!(matches!(decide(&kept, Some(9), Some(&degraded), true, &DriverHolds::Planned), Decision::Nothing(_)));
    assert_eq!(decide(&kept, Some(9), Some(&well()), false, &DriverHolds::Planned), Decision::Nothing("the override is kept".into()));
}

#[test]
fn another_firmware_version_or_gpu_model_is_identity_changed() {
    let other = GpuNow { firmware_version: Some("2.0".into()), ..well() };
    let decision = decide(&journal(), Some(8), Some(&other), false, &DriverHolds::Planned);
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
    let decision = decide(&written, Some(8), Some(&model), false, &DriverHolds::Planned);
    let Decision::Delete { how: closed, reason } = decision else { panic!("{decision:?}") };
    assert_eq!(closed, Closing::IdentityChanged);
    assert!(reason.contains("PCI ids 10de:2820 1043:? now, 10de:2860 1043:? then"), "{reason}");
    // Also on trial.
    let mut on_trial = journal();
    on_trial.check = Some(passed());
    assert_eq!(how(&decide(&on_trial, Some(9), Some(&other), false, &DriverHolds::Planned)), Some(Closing::IdentityChanged));
    assert!(matches!(decide(&on_trial, Some(9), Some(&well()), false, &DriverHolds::Planned), Decision::Nothing(_)));
}

#[test]
fn a_run_that_cannot_be_told_and_a_deletion_owed_delete() {
    let decision = decide(&journal(), None, Some(&well()), false, &DriverHolds::Planned);
    assert_eq!(how(&decision), Some(Closing::RemovedAtStart));
    let mut owed = journal();
    owed.owed = Some(Owed { how: Closing::Unexpected, reason: "r".into() });
    assert_eq!(decide(&owed, Some(8), Some(&well()), false, &DriverHolds::Planned), Decision::Delete { how: Closing::Unexpected, reason: "r".into() });
}

/// A record of a reload begun by this process, to load the values.
fn reload_record(attempt: u32) -> crate::ceiling::journal::ReloadRecord {
    crate::ceiling::journal::ReloadRecord {
        begun_at_unix_s: 1,
        boot_session: Some(7),
        attempt,
        purpose: crate::ceiling::journal::ReloadPurpose::Load,
        who: r"MACHINE\owner".into(),
        process: crate::ceiling::journal::process_token(),
        checked_at_unix_s: None,
        restarted: None,
    }
}

#[test]
fn what_the_driver_holds_is_told_from_the_policies_it_reports() {
    let journal = journal();
    let mut policies = crate::testing::fake_policies().policies;
    assert_eq!(driver_holds(&journal, Ok(&policies)), DriverHolds::Factory);
    policies[0].max_raw = Some(174_000);
    assert_eq!(driver_holds(&journal, Ok(&policies)), DriverHolds::Planned);
    policies[0].max_raw = Some(170_000);
    assert!(matches!(driver_holds(&journal, Ok(&policies)), DriverHolds::Other(what) if what.contains("reads 170.0 W")));
    // The planned maximum with another field moved is no plan either.
    policies[0].max_raw = Some(174_000);
    policies[0].default_raw = Some(140_000);
    assert!(matches!(driver_holds(&journal, Ok(&policies)), DriverHolds::Other(_)));
    // No report, or one without the policy the values touch, tells nothing.
    assert!(matches!(driver_holds(&journal, Ok(&[])), DriverHolds::Unread(_)));
    assert!(matches!(driver_holds(&journal, Err("x".into())), DriverHolds::Unread(why) if why == "x"));
    let other: Vec<_> = policies.into_iter().filter(|policy| policy.index != 0).collect();
    assert!(matches!(driver_holds(&journal, Ok(&other)), DriverHolds::Unread(why) if why.contains("does not report policy 0")));
}

#[test]
fn an_empty_list_of_values_is_never_at_factory() {
    // Brief P38, O2: `all` over nothing is true; nothing is settled on it.
    let mut empty = journal();
    empty.written.clear();
    let policies = crate::testing::fake_policies().policies;
    assert_eq!(driver_holds(&empty, Ok(&policies)), DriverHolds::Unread("the override journal names no value to compare what the driver reports with".into()));
    // So a pending removal is not settled on it.
    assert!(matches!(decide_removed(&empty, true, &driver_holds(&empty, Ok(&policies))), Removed::Nothing(Some(_))));
}

#[test]
fn a_reload_under_way_has_the_check_made_at_once_whatever_the_driver_reports() {
    let mut reloaded = journal();
    reloaded.reload = Some(reload_record(1));
    let other = DriverHolds::Other("moved".into());
    for driver in [DriverHolds::Planned, DriverHolds::Factory, other.clone()] {
        assert_eq!(decide(&reloaded, Some(7), Some(&well()), false, &driver), Decision::CheckNow, "{driver:?}");
    }
    // Without one, a driver that loaded something unplanned is checked at
    // once too, and finds it unplanned.
    assert_eq!(decide(&journal(), Some(8), Some(&well()), false, &other), Decision::CheckNow);
    // A GPU that is unwell after a reload this process began (its report
    // cannot be read, its backend is degraded, or it is missing): nothing
    // is decided here, whatever the minute; the wait counted from Windows'
    // answer decides (`reload_failed`).
    let unread = DriverHolds::Unread("the driver did not answer".into());
    let degraded = GpuNow { degraded: Some("nvml.dll could not be loaded".into()), ..well() };
    for minute in [false, true] {
        for (gpu, driver) in [(Some(&well()), &unread), (Some(&degraded), &DriverHolds::Planned), (None, &unread)] {
            let decision = decide(&reloaded, Some(7), gpu, minute, driver);
            assert!(matches!(&decision, Decision::Nothing(why) if why.contains("the wait after Windows' answer decides")), "{decision:?}");
        }
    }
    // A record of another process: the row as built, a minute, then the
    // values go.
    let mut orphan = reloaded.clone();
    orphan.reload.as_mut().unwrap().process ^= 0xFFFF;
    assert!(matches!(decide(&orphan, Some(7), Some(&degraded), false, &DriverHolds::Planned), Decision::Wait(_)));
    assert_eq!(how(&decide(&orphan, Some(7), Some(&degraded), true, &DriverHolds::Planned)), Some(Closing::RemovedAtStart));
    // Without one it waits for the next look.
    assert!(matches!(decide(&journal(), Some(8), Some(&well()), true, &unread), Decision::Nothing(_)));
}

#[test]
fn a_reload_of_another_process_is_removed_at_start_and_a_passed_one_goes_on_in_this_one() {
    let mut orphan = journal();
    let mut record = reload_record(1);
    record.process ^= 0xFFFF;
    orphan.reload = Some(record.clone());
    let decision = decide(&orphan, Some(7), Some(&well()), false, &DriverHolds::Planned);
    assert_eq!(how(&decision), Some(Closing::RemovedAtStart), "{decision:?}");
    // Also once its check had passed: the guard's record was in progress.
    orphan.check = Some(passed());
    record.checked_at_unix_s = Some(2);
    orphan.reload = Some(record);
    assert_eq!(how(&decide(&orphan, Some(7), Some(&well()), false, &DriverHolds::Planned)), Some(Closing::RemovedAtStart));
    // In this process the two minutes go on.
    let mut ours = orphan.clone();
    ours.reload.as_mut().unwrap().process = crate::ceiling::journal::process_token();
    assert_eq!(decide(&ours, Some(7), Some(&well()), false, &DriverHolds::Planned), Decision::GuardGoesOn);
}

#[test]
fn a_removal_is_settled_by_a_driver_at_factory_and_an_unload_not_followed_says_so() {
    let mut removed = journal();
    removed.status = crate::ceiling::journal::JournalStatus::RemovalPending { removed_at_unix_s: 1, removed_in_session: Some(7), removed_by: "w".into() };
    assert_eq!(decide_removed(&removed, true, &DriverHolds::Factory), Removed::Settled);
    assert_eq!(decide_removed(&removed, true, &DriverHolds::Planned), Removed::Nothing(None), "no reload of this app's: it waits");
    assert!(matches!(decide_removed(&removed, true, &DriverHolds::Unread("x".into())), Removed::Nothing(Some(_))));
    removed.reload = Some(reload_record(1));
    assert!(matches!(decide_removed(&removed, true, &DriverHolds::Planned), Removed::StillHeld(why) if why.contains("restart 1 of the request")));
    // A journal no longer pending, with no record, is left alone.
    removed.reload = None;
    assert_eq!(decide_removed(&removed, false, &DriverHolds::Factory), Removed::Nothing(None));
}

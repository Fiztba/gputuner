//! What the service decides about the override in the runs of Windows
//! after the write: the decisions at start, the check two minutes into the
//! first run, the record of proofs, and apply and removal from the new
//! states. On the fake backend, whose driver key is a list held in memory,
//! and fresh folders under the system temp directory. No registry value is
//! created, changed or deleted anywhere, and no hardware is touched. A
//! "restart of Windows" here is a new run marker and a new engine.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gt_core::identity::DriverInfo;
use gt_core::{BackendHealth, OverrideRequest, OverrideState, OverrideStatus, PlanBlockerId, PowerReading};

use super::tests::{gpu, temp_dir};
use super::tests_ceiling::{id, image};
use super::tests_ceiling_store::in_dir;
use super::tests_override::{proof_value, MONDAY, TUESDAY, WEDNESDAY, WHO};
use super::tests_store::start;
use super::*;
use crate::ceiling::journal::{self, Closing, JournalStatus, OverrideJournal};
use crate::ceiling::{proofs, OverrideError, ProofKey};
use crate::testing::{fake_map, fake_policies, Fake, FakeCeiling};

pub(super) const THURSDAY: u64 = 1_004;

/// The GPU `g0` on the fake backend with `ceiling`, its backend's health,
/// and the firmware version and driver it reports.
pub(super) fn g0(ceiling: &FakeCeiling, health: BackendHealth, vbios: &str, driver: &str) -> DiscoveredGpu {
    let fake = Fake { name: "fake", ceiling: Some(ceiling.clone()), health, ..Fake::default() };
    let mut found = gpu("g0", fake);
    found.identity.pci.as_mut().unwrap().device_id = 0x2860;
    found.identity.vbios_version = Some(vbios.into());
    found.identity.driver =
        DriverInfo { version: Some(driver.into()), branch: Some(format!("r{driver}")), date: None };
    found
}

/// The board power policies as the driver reports them after a load with
/// its maximum at `max_mw`, everything else as the factory has it.
pub(super) fn driver_with_max(max_mw: u32) -> PowerReading {
    let mut reading = fake_policies();
    reading.policies[0].max_raw = Some(max_mw);
    reading
}

/// The proof written in the run of Windows MONDAY by a service engine over
/// a data folder; then each restart drops the engine and starts another.
pub(super) struct After {
    pub dir: PathBuf,
    pub ceiling: FakeCeiling,
    session: Arc<AtomicU64>,
    engine: Option<Engine>,
}

impl After {
    pub(super) fn new(tag: &str) -> Self {
        let (dir, ceiling) = (temp_dir(tag), FakeCeiling::new());
        let bytes = image(3, 4096);
        ceiling.set_map(&bytes, Ok(fake_map()));
        ceiling.set_power(Some(fake_policies()));
        let session = Arc::new(AtomicU64::new(MONDAY));
        let mut rig = Self { dir, ceiling, session, engine: None };
        let gpus = vec![rig.whole()];
        rig.restart_with(MONDAY, gpus);
        rig.engine().put_firmware_image(&id(), &bytes).unwrap();
        rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap();
        rig
    }

    /// `g0`, whole, as it was when the proof was written.
    pub(super) fn whole(&self) -> DiscoveredGpu {
        g0(&self.ceiling, BackendHealth::Ready, "1.0", "1.0")
    }

    pub(super) fn engine(&self) -> &Engine {
        self.engine.as_ref().expect("an engine")
    }

    /// A start of the service in the run of Windows `marker`, which found
    /// `gpus`, after the engine before it is gone.
    pub(super) fn restart_with(&mut self, marker: u64, gpus: Vec<DiscoveredGpu>) {
        self.engine = None;
        self.session.store(marker, Ordering::SeqCst);
        let mut engine = start(gpus, in_dir(&self.dir), JournalFinding::default());
        let session = Arc::clone(&self.session);
        engine.set_boot_session_source(Arc::new(move || {
            Some(session.load(Ordering::SeqCst)).filter(|&marker| marker != 0)
        }));
        self.engine = Some(engine);
    }

    /// A restart of Windows into `marker` with `g0` whole, and the service's
    /// start: its decisions.
    pub(super) fn restart(&mut self, marker: u64) -> Vec<String> {
        self.restart_with(marker, vec![self.whole()]);
        self.engine().override_at_start(false)
    }

    pub(super) fn tick(&self, seconds: u64) -> Vec<String> {
        self.engine().override_tick(OverrideTick {
            waited: Duration::from_secs(seconds),
            check_after: OVERRIDE_CHECK_AFTER,
            discovery_had_a_minute: true,
        })
    }

    pub(super) fn journal(&self) -> OverrideJournal {
        journal::load(&self.dir, &super::tests::test_trust(), &id()).unwrap().expect("a journal")
    }

    pub(super) fn state(&self) -> OverrideState {
        self.engine().override_state(&id()).unwrap()
    }

    pub(super) fn closed_how(&self) -> Option<Closing> {
        match self.journal().status {
            JournalStatus::Closed { how, .. } => Some(how),
            _ => None,
        }
    }

    /// The start in TUESDAY with the driver reporting the planned value
    /// (it loaded the values), and the check two minutes later with the
    /// driver reporting `max_mw`. The service decides from what the driver
    /// reports: a driver that reports the factory value at the start has
    /// not loaded the values, and nothing is checked (brief P18-S).
    pub(super) fn checked_with(&mut self, max_mw: u32) -> Vec<String> {
        self.ceiling.set_power(Some(driver_with_max(174_000)));
        let mut lines = self.restart(TUESDAY);
        self.ceiling.set_power(Some(driver_with_max(max_mw)));
        lines.extend(self.tick(120));
        lines
    }
}

impl Drop for After {
    fn drop(&mut self) {
        self.engine = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

#[test]
fn in_the_run_of_the_write_nothing_is_done() {
    let mut rig = After::new("after-same-run");
    let lines = rig.restart(MONDAY);
    assert_eq!(lines.len(), 1, "{lines:?}");
    // The rule this pinned ("the run of the write waits") is replaced by
    // what the driver reports (brief P18-S): it reports the factory value.
    assert!(lines[0].starts_with("override on GPU g0: nothing is done: the driver reports every maximum the values touch at its factory value, so it has not loaded them"), "{}", lines[0]);
    assert_eq!(rig.journal().first_run, None);
    assert!(rig.tick(600).is_empty(), "no check is watched");
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
}

#[test]
fn the_first_run_is_recorded_and_checked_two_minutes_later_and_not_before() {
    let mut rig = After::new("after-passed");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    let lines = rig.restart(TUESDAY);
    assert!(has(&lines, "this is the first run of Windows under the values GPUTuner wrote (romOverride00), with the GPU answering; it is recorded as in progress"), "{lines:?}");
    let first = rig.journal().first_run.expect("recorded");
    assert_eq!(first.boot_session, TUESDAY);
    assert!(rig.journal().first_run_in_progress());
    assert_eq!(rig.state().status, OverrideStatus::Written);
    assert_eq!(rig.engine().override_checks_pending(), 1);
    // Not before the two minutes.
    for _ in 0..23 {
        assert!(rig.tick(5).is_empty());
    }
    assert!(rig.journal().check.is_none());
    let lines = rig.tick(5);
    assert!(has(&lines, "The check after the driver loaded passed: the maximum of policy 0 (total board power) reads 174.0 W, as written (175.0 W in the firmware)"), "{lines:?}");
    assert!(has(&lines, "No platform power controller was read, then or now."), "{lines:?}");
    assert!(has(&lines, "the check passed, and the override is on trial"), "{lines:?}");
    assert!(has(&lines, "the proof passed, and that is recorded for this GPU model, firmware version 1.0, driver branch r1.0"), "{lines:?}");
    let check = rig.journal().check.expect("recorded");
    assert!(check.passed);
    let state = rig.state();
    assert_eq!(state.status, OverrideStatus::OnTrial);
    assert_eq!(state.check, Some(check));
    assert!(state.own.is_some() && state.key_values[0].own);
    assert!(state.proof.as_ref().is_some_and(|proof| proof.passed));
    assert_eq!(rig.ceiling.key_now(), [proof_value()], "nothing deleted");
    assert_eq!(rig.engine().override_checks_pending(), 0);
    assert!(rig.tick(600).is_empty(), "checked once");
    // A later start leaves an override on trial alone.
    let lines = rig.restart(WEDNESDAY);
    assert!(has(&lines, "nothing is done: the override is on trial"), "{lines:?}");
    assert_eq!(rig.state().status, OverrideStatus::OnTrial);
}

#[test]
fn a_service_started_again_within_the_first_run_owes_its_check() {
    let mut rig = After::new("after-service-again");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart(TUESDAY);
    rig.tick(60);
    let lines = rig.restart(TUESDAY);
    assert!(has(&lines, "the first run of Windows under the values GPUTuner wrote is this one, and its check has not been made yet"), "{lines:?}");
    assert!(rig.tick(60).is_empty(), "the two minutes start again with the service");
    assert!(has(&rig.tick(60), "the check passed"));
}

#[test]
fn a_first_run_that_did_not_end_is_removed_at_start_and_a_restart_is_needed() {
    let mut rig = After::new("after-unfinished");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart(TUESDAY);
    let lines = rig.restart(WEDNESDAY);
    assert!(has(&lines, "the first run of Windows under the values did not end in an orderly way"), "{lines:?}");
    assert!(has(&lines, "override on GPU g0: deleted romOverride00 = 01000000000a10000004b0a70200"), "{lines:?}");
    assert!(has(&lines, "the override journal is closed as removed at start; the driver may still hold them until it next loads, so a restart of Windows or a reload of the driver is needed"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::RemovedAtStart));
    assert_eq!(rig.journal().deleted_after_load.unwrap().in_session, Some(WEDNESDAY));
    assert_eq!(rig.journal().owed, None);
    // The restart is said through `removal_pending` in this run.
    let state = rig.state();
    assert_eq!((state.status, state.own), (OverrideStatus::RemovalPending, None));
    assert_eq!(state.check, None);
    assert_eq!(rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err(), OverrideError::RestartNeeded);
    rig.restart(THURSDAY);
    let state = rig.state();
    assert_eq!((state.status, state.own), (OverrideStatus::RemovedAtStart, None));
    // From the closed state an apply is allowed again.
    let state = rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::Written);
}

#[test]
fn a_missing_gpu_waits_a_minute_and_its_deletion_is_owed_until_it_is_found() {
    let mut rig = After::new("after-missing");
    // The driver loaded the values in this run of Windows.
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart_with(TUESDAY, Vec::new());
    let lines = rig.engine().override_at_start(false);
    assert_eq!(lines, ["override on GPU g0: the GPU was not found; the decision waits until discovery has had a minute"]);
    // A tick before the minute decides nothing.
    let early = rig.engine().override_tick(OverrideTick { waited: Duration::from_secs(5), check_after: OVERRIDE_CHECK_AFTER, discovery_had_a_minute: false });
    assert!(early.is_empty(), "{early:?}");
    let lines = rig.tick(5);
    assert!(has(&lines, "the GPU was not found once discovery had had a minute, and no check after the driver loaded had passed yet, so the values GPUTuner wrote (romOverride00) are deleted and the override journal is closed as removed at start"), "{lines:?}");
    assert!(has(&lines, "nothing was deleted, because the GPU was not found; the deletion is owed, and is made at a later start of the service"), "{lines:?}");
    assert_eq!(rig.ceiling.key_now(), [proof_value()], "nothing could be deleted");
    assert_eq!(rig.journal().owed.as_ref().map(|owed| owed.how), Some(Closing::RemovedAtStart));
    assert!(rig.tick(5).is_empty(), "decided once");
    // Found again in the same run of Windows: the deletion is made.
    let lines = rig.restart(TUESDAY);
    assert!(has(&lines, "deleted romOverride00 = 01000000000a10000004b0a70200"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::RemovedAtStart));
    assert_eq!(rig.state().status, OverrideStatus::RemovalPending);
}

#[test]
fn a_degraded_backend_waits_a_minute_and_is_then_removed_at_start() {
    let mut rig = After::new("after-degraded");
    let degraded = g0(&rig.ceiling, BackendHealth::Degraded("nvml.dll could not be loaded".into()), "1.0", "1.0");
    rig.restart_with(TUESDAY, vec![degraded]);
    let lines = rig.engine().override_at_start(false);
    assert_eq!(lines, ["override on GPU g0: its backend was degraded (nvml.dll could not be loaded); the decision waits until discovery has had a minute"]);
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    let lines = rig.tick(5);
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::RemovedAtStart));
}

#[test]
fn another_firmware_version_is_identity_changed() {
    let mut rig = After::new("after-identity");
    let other = g0(&rig.ceiling, BackendHealth::Ready, "2.0", "1.0");
    rig.restart_with(TUESDAY, vec![other]);
    let lines = rig.engine().override_at_start(false);
    assert!(has(&lines, "the GPU runs the firmware version 2.0, and the values were written for 1.0, so the values GPUTuner wrote (romOverride00) are deleted and the override journal is closed as identity changed"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::IdentityChanged));
    rig.restart_with(WEDNESDAY, vec![g0(&rig.ceiling, BackendHealth::Ready, "2.0", "1.0")]);
    assert_eq!(rig.state().status, OverrideStatus::IdentityChanged);
    // Allowed again from there: the status stands in no apply's way.
    assert_eq!(rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap().status, OverrideStatus::Written);
}

#[test]
fn values_gone_are_removed_externally_and_an_unreadable_journal_is_unknown() {
    let mut rig = After::new("after-gone");
    rig.ceiling.set_key_values(Vec::new());
    let lines = rig.restart(TUESDAY);
    assert!(has(&lines, "the override journal is closed as removed externally"), "{lines:?}");
    assert_eq!(rig.closed_how(), Some(Closing::RemovedExternally));
    std::fs::write(rig.dir.join("override-g0.json"), b"{ not json").unwrap();
    let lines = rig.restart(WEDNESDAY);
    assert!(has(&lines, "nothing is decided at start, because what GPUTuner has written is not known: the override journal cannot be used"), "{lines:?}");
    assert!(rig.ceiling.deletes().is_empty(), "nothing was deleted");
}

#[test]
fn a_maximum_that_did_not_move_is_ineffective_and_fails_the_proof() {
    let mut rig = After::new("after-ineffective");
    let lines = rig.checked_with(175_000);
    assert!(has(&lines, "found that the override did not take: the maximum of policy 0 (total board power) still reads 175.0 W, where 174.0 W was written"), "{lines:?}");
    let sha = rig.state().image.map(|image| image.sha256).unwrap();
    assert!(has(&lines, &format!("the proof failed, and that is recorded for this GPU model, firmware version 1.0, driver branch r1.0, firmware image {sha}: GPUTuner writes no override there from now on")), "{lines:?}");
    assert!(has(&lines, "deleted romOverride00 = 01000000000a10000004b0a70200"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::Ineffective));
    assert!(!rig.journal().check.unwrap().passed);
    // The driver reports the factory value: it holds nothing of the values,
    // so no restart is needed (brief P18-S: from what the driver reports).
    assert_eq!(rig.state().status, OverrideStatus::Ineffective, "the driver holds nothing");
    rig.restart(WEDNESDAY);
    let state = rig.state();
    assert_eq!((state.status, state.own.clone()), (OverrideStatus::Ineffective, None));
    assert!(state.check.as_ref().is_some_and(|check| !check.passed));
    assert!(state.proof.as_ref().is_some_and(|proof| !proof.passed));
    // Every plan is blocked by the failed proof, the proof's own included.
    let plan = rig.engine().plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert_eq!(plan.blockers[0].id, PlanBlockerId::ProofFailed);
    assert!(plan.blockers[0].text.contains("still reads 175.0 W"), "{}", plan.blockers[0].text);
    let error = rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err();
    assert!(matches!(error, OverrideError::Blocked { first: PlanBlockerId::ProofFailed, .. }), "{error:?}");
    // Removal has nothing to do.
    let (state, left) = rig.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!((state.status, left), (OverrideStatus::Ineffective, Vec::new()));
}

#[test]
fn anything_else_is_unexpected() {
    let mut rig = After::new("after-unexpected");
    let lines = rig.checked_with(170_000);
    assert!(has(&lines, "found something that was not planned: the maximum of policy 0 (total board power) reads 170.0 W, where 174.0 W was written and 175.0 W was there before"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::Unexpected));
    rig.restart(WEDNESDAY);
    assert_eq!(rig.state().status, OverrideStatus::Unexpected);
    let error = rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err();
    assert!(matches!(error, OverrideError::Blocked { first: PlanBlockerId::ProofFailed, .. }), "{error:?}");
}

#[test]
fn a_check_that_cannot_read_is_tried_again_and_told_once() {
    let mut rig = After::new("after-unread");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart(TUESDAY);
    rig.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer")));
    let lines = rig.tick(120);
    assert_eq!(lines, ["override on GPU g0: the check after the driver loaded could not read the power policies (power_policies: the driver did not answer); it is no verdict, and it is tried again at the next tick"]);
    assert!(rig.tick(5).is_empty(), "told once");
    assert!(rig.journal().check.is_none() && rig.journal().first_run_in_progress());
    assert_eq!(rig.engine().override_checks_pending(), 1);
    rig.ceiling.fail_power(None);
    assert!(has(&rig.tick(5), "the check passed"));
}

#[test]
fn the_record_of_proofs_answers_for_its_gpu_model_firmware_and_driver_and_survives_a_restart() {
    let mut rig = After::new("after-proofs");
    rig.checked_with(174_000);
    let ceiling = super::tests_ceiling_path::ceiling_request();
    let blockers = |rig: &After| -> Vec<PlanBlockerId> {
        let plan = rig.engine().plan_override(&id(), &ceiling).unwrap();
        plan.blockers.iter().map(|blocker| blocker.id).collect()
    };
    // The proof passed: no longer `proof_needed`, and still not allowed.
    assert_eq!(blockers(&rig), [PlanBlockerId::UnvalidatedNotAllowed]);
    // A new engine reads it from the data folder.
    rig.restart(WEDNESDAY);
    assert_eq!(blockers(&rig), [PlanBlockerId::UnvalidatedNotAllowed]);
    let stored = proofs::load(&rig.dir, &super::tests::test_trust()).unwrap();
    let pci = rig.whole().identity.pci;
    let key = ProofKey::of(pci.as_ref(), Some("1.0"), Some("r1.0")).unwrap();
    let held = rig.engine().override_state(&id()).unwrap().image.map(|image| image.sha256);
    assert!(held.is_some());
    let held_now = held.as_deref().map(|sha256| proofs::HeldImage { sha256, taken_at_unix_s: 0 });
    assert!(stored.get(&key, held_now).unwrap().passed);
    assert_eq!(stored.proofs[0].image_sha256, held, "bound to the image it proved");
    // Another firmware version, another driver: no proof there.
    for (vbios, driver) in [("2.0", "1.0"), ("1.0", "2.0")] {
        rig.restart_with(THURSDAY, vec![g0(&rig.ceiling, BackendHealth::Ready, vbios, driver)]);
        assert_eq!(rig.state().proof, None, "{vbios} {driver}");
        assert_eq!(blockers(&rig)[0], PlanBlockerId::ProofNeeded, "{vbios} {driver}");
    }
}

#[test]
fn a_passed_proof_counts_only_for_the_firmware_image_it_proved() {
    // Brief P38, O5.
    let mut rig = After::new("after-proof-image");
    rig.checked_with(174_000);
    let ceiling = super::tests_ceiling_path::ceiling_request();
    let first_blocker = |rig: &After| rig.engine().plan_override(&id(), &ceiling).unwrap().blockers[0].id;
    assert!(rig.state().proof.is_some_and(|proof| proof.passed));
    assert_eq!(first_blocker(&rig), PlanBlockerId::UnvalidatedNotAllowed);
    // Another image of the same firmware version, whose table may lie
    // elsewhere: the proof did not prove it.
    let other = image(5, 4096);
    rig.ceiling.set_map(&other, Ok(fake_map()));
    rig.engine().put_firmware_image(&id(), &other).unwrap();
    assert_eq!(rig.state().proof, None);
    assert_eq!(first_blocker(&rig), PlanBlockerId::ProofNeeded);
    // The image it proved, given again: passed again.
    rig.engine().put_firmware_image(&id(), &image(3, 4096)).unwrap();
    assert!(rig.state().proof.is_some_and(|proof| proof.passed));
    assert_eq!(first_blocker(&rig), PlanBlockerId::UnvalidatedNotAllowed);
    // A record of an earlier build names no image. The image held now was
    // taken after that proof passed (it was just given again): the pass
    // is not known to be for it, and counts for nothing.
    let trust = super::tests::test_trust();
    let mut all = proofs::load(&rig.dir, &trust).unwrap();
    all.proofs[0].image_sha256 = None;
    all.proofs[0].record.at_unix_s -= 10;
    proofs::save(&rig.dir, &trust, &all).unwrap();
    assert_eq!(rig.state().proof, None);
    assert_eq!(first_blocker(&rig), PlanBlockerId::ProofNeeded);
    // The same record, passed after the image held now was taken: the app
    // holds one image for a model, so that is the image it proved.
    all.proofs[0].record.at_unix_s += 3_600;
    proofs::save(&rig.dir, &trust, &all).unwrap();
    assert!(rig.state().proof.is_some_and(|proof| proof.passed));
    assert_eq!(first_blocker(&rig), PlanBlockerId::UnvalidatedNotAllowed);
}

#[test]
fn an_override_on_trial_refuses_an_apply_and_its_removal_is_pending() {
    let mut rig = After::new("after-on-trial");
    rig.checked_with(174_000);
    assert_eq!(rig.state().status, OverrideStatus::OnTrial);
    assert_eq!(rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err(), OverrideError::AlreadyWritten);
    let (state, left) = rig.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::RemovalPending);
    assert!(left.is_empty() && rig.ceiling.key_now().is_empty());
    assert!(state.check.as_ref().is_some_and(|check| check.passed), "the check stays with the journal");
    rig.restart(WEDNESDAY);
    assert_eq!(rig.state().status, OverrideStatus::None);
}

/// What Windows says of the devices, as a test sets it: the problem number
/// of every GPU's device, or none; and how often it was asked.
#[derive(Default)]
struct Devices {
    problem: std::sync::Mutex<Option<u32>>,
    asked: AtomicU64,
}

impl crate::ceiling::at_start::DeviceProblems for Devices {
    fn problem_of(&self, _gpu: &gt_core::GpuIdentity) -> Option<u32> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        *self.problem.lock().unwrap()
    }
}

impl After {
    /// A start in `marker` with `g0` whole to its backend and `devices` as
    /// what Windows says of its device: the decisions.
    fn restart_seen(&mut self, marker: u64, devices: &Arc<Devices>) -> Vec<String> {
        self.restart_with(marker, vec![self.whole()]);
        self.engine().use_device_status(devices.clone());
        self.engine().override_at_start(false)
    }
}

#[test]
fn a_device_that_reports_a_problem_waits_a_minute_and_is_then_removed_at_start() {
    let mut rig = After::new("after-device-problem");
    // The vendor library half answers: the driver reports the values loaded.
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    let devices = Arc::new(Devices::default());
    *devices.problem.lock().unwrap() = Some(43);
    let lines = rig.restart_seen(TUESDAY, &devices);
    assert_eq!(lines, ["override on GPU g0: its display adapter's device reports a problem to Windows (code 43 (CM_PROB_FAILED_POST_START)); the decision waits until discovery has had a minute"]);
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    assert!(rig.journal().first_run.is_none(), "no first run begins on a device with a problem");
    let lines = rig.tick(5);
    assert!(has(&lines, "its display adapter's device reports a problem to Windows (code 43 (CM_PROB_FAILED_POST_START)) once discovery had had a minute, and no check after the driver loaded had passed yet, so the values GPUTuner wrote (romOverride00) are deleted and the override journal is closed as removed at start"), "{lines:?}");
    assert!(has(&lines, "deleted romOverride00"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::RemovedAtStart));
    // The journal's closing names the code.
    let JournalStatus::Closed { detail, .. } = rig.journal().status else { panic!() };
    assert!(detail.contains("code 43 (CM_PROB_FAILED_POST_START)"), "{detail}");
}

#[test]
fn a_device_with_no_problem_or_none_known_decides_as_before() {
    // No problem known (a device switched off to save power has none, and
    // a status that cannot be read is none): the first run begins.
    let mut rig = After::new("after-device-none");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    let devices = Arc::new(Devices::default());
    let lines = rig.restart_seen(TUESDAY, &devices);
    assert!(has(&lines, "this is the first run of Windows under the values GPUTuner wrote"), "{lines:?}");
    assert!(devices.asked.load(Ordering::SeqCst) >= 1, "the seam was asked");
    assert!(has(&rig.tick(120), "the check passed, and the override is on trial"));
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    // (A kept override stays whatever its device reports: the proof cannot
    // be kept, so that row is pinned by the decision's own tests.)
}

#[test]
fn an_orderly_stop_inside_the_first_run_settles_it_and_the_next_start_begins_it_again() {
    let mut rig = After::new("after-stop-settles");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart(TUESDAY);
    rig.tick(60);
    assert!(rig.journal().first_run_in_progress());
    // A shutdown of Windows (the service calls this at no other stop) inside the two
    // minutes: the record is settled, and only the journal is written.
    let lines = rig.engine().settle_override_first_runs_at_stop();
    assert_eq!(lines, ["override on GPU g0: Windows is shutting down inside the first run under the values GPUTuner wrote, before its check; the record of that first run is settled, so the next start begins the first run again instead of deleting the values"]);
    assert_eq!(rig.journal().first_run, None);
    assert!(rig.journal().is_written());
    assert_eq!(rig.engine().override_checks_pending(), 0);
    assert!(rig.ceiling.deletes().is_empty() && rig.ceiling.key_now() == [proof_value()]);
    assert!(rig.engine().settle_override_first_runs_at_stop().is_empty(), "once");
    // The next run of Windows begins the first run again, and checks it.
    let lines = rig.restart(WEDNESDAY);
    assert!(has(&lines, "this is the first run of Windows under the values GPUTuner wrote"), "{lines:?}");
    assert_eq!(rig.journal().first_run.map(|first| first.boot_session), Some(WEDNESDAY));
    assert!(has(&rig.tick(120), "the check passed, and the override is on trial"));
    // Nothing to settle once the check has been made.
    assert!(rig.engine().settle_override_first_runs_at_stop().is_empty());
}

#[test]
fn a_first_run_left_without_an_orderly_stop_is_still_removed_at_start() {
    // A crash, a kill or a power loss: the settling is never called.
    let mut rig = After::new("after-stop-crash");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart(TUESDAY);
    let lines = rig.restart(WEDNESDAY);
    assert!(has(&lines, "did not end in an orderly way"), "{lines:?}");
    assert_eq!(rig.closed_how(), Some(Closing::RemovedAtStart));
    // A record of an earlier run of Windows is not settled by a stop in a
    // later one: that run did not end in an orderly way.
    let mut rig = After::new("after-stop-earlier");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    rig.restart(TUESDAY);
    let gpus = vec![rig.whole()];
    rig.restart_with(WEDNESDAY, gpus);
    assert!(rig.engine().settle_override_first_runs_at_stop().is_empty());
    assert_eq!(rig.journal().first_run.map(|first| first.boot_session), Some(TUESDAY));
}

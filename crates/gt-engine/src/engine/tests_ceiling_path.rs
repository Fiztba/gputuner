//! A power ceiling's whole path through the engine: the machine switch,
//! the proof and its removal, the ceiling written in its place, the first
//! run, the check, keep and removal; and every refusal by state. On the
//! fake backend, whose driver key is a list held in memory and whose power
//! limit lives in memory and follows the board power maximum the fake
//! driver reports; the data folder is a fresh folder under the system temp
//! directory. No registry value is created, changed or deleted anywhere,
//! and no hardware is touched. A "restart of Windows" here is a new run
//! marker, a new engine and a driver that reports what the key says.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gt_core::identity::DriverInfo;
use gt_core::{BackendHealth, OverrideRequest, OverrideState, OverrideStatus, PlanBlockerId};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_ceiling::{id, image};
use super::tests_ceiling_store::in_dir;
use super::tests_override::{MONDAY, TUESDAY, WEDNESDAY, WHO};
use super::tests_override_after::{driver_with_max, THURSDAY};
use super::tests_store::start;
use super::*;
use crate::ceiling::journal::{self, Closing, JournalStatus, OverrideJournal};
use crate::ceiling::OverrideError;
use crate::testing::{
    fake_map, fake_policies, Fake, FakeCeiling, FakeClose, FakeControls, FakeLimit, FakePlatform,
};

pub(super) const FRIDAY: u64 = 1_005;
pub(super) const SATURDAY: u64 = 1_006;

/// The ceiling the tests write: 200 W on a factory maximum of 175 W, with
/// the soft limit a power ceiling passes while it is not shown to fit the
/// power adapter (`adapter_rating`) acknowledged.
pub(super) fn ceiling_request() -> OverrideRequest {
    OverrideRequest {
        power_ceiling_mw: Some(200_000),
        acknowledged: vec![gt_core::OverrideWarningId::AdapterRating],
        ..OverrideRequest::default()
    }
}

/// One machine with the GPU `g0` on the fake backend: its driver key, its
/// map, its power policies, and a power limit that is the board power
/// policy's own limit and follows its maximum. The data folder holds the
/// journals and the machine settings across restarts.
pub(super) struct Machine {
    pub dir: PathBuf,
    pub ceiling: FakeCeiling,
    pub limit: FakeLimit,
    /// The platform controller, on a machine that has one
    /// ([`Machine::with_controller`]); its target writes clear `limit`.
    pub platform: Option<FakePlatform>,
    /// The backend's closing, shared by every backend of `g0` this machine
    /// hands out: it closes when asked, unless a test says otherwise.
    pub close: FakeClose,
    session: Arc<AtomicU64>,
    engine: Option<Engine>,
}

impl Machine {
    /// The machine in the run of Windows MONDAY, with the firmware image
    /// taken and nothing written.
    pub(super) fn new(tag: &str) -> Self {
        Self::build(tag, None)
    }

    /// [`Machine::new`] on a laptop with a platform power controller whose
    /// GPU target reads `target_mw`, whose envelope is 305 W, and whose
    /// target writes clear the power limit's own limit, as the real one's
    /// do.
    pub(super) fn with_controller(tag: &str, target_mw: u32) -> Self {
        Self::build(tag, Some(target_mw))
    }

    fn build(tag: &str, target_mw: Option<u32>) -> Self {
        let (dir, ceiling) = (temp_dir(tag), FakeCeiling::new());
        let bytes = image(5, 4096);
        ceiling.set_map(&bytes, Ok(fake_map()));
        ceiling.set_power(Some(fake_policies()));
        let limit = FakeLimit::following(&ceiling, 5_000, 150_000);
        let platform = target_mw.map(|mw| FakePlatform::clearing(&limit, mw));
        let session = Arc::new(AtomicU64::new(MONDAY));
        let close = FakeClose::closing();
        let mut machine = Self { dir, ceiling, limit, platform, close, session, engine: None };
        let gpus = vec![machine.whole()];
        machine.restart_with(MONDAY, gpus);
        machine.engine().put_firmware_image(&id(), &bytes).unwrap();
        machine
    }

    /// `g0` with the backend's health `health`.
    pub(super) fn gpu_with(&self, health: BackendHealth) -> DiscoveredGpu {
        let controls = FakeControls::new().with(self.limit.clone());
        let fake = Fake {
            name: "fake",
            ceiling: Some(self.ceiling.clone()),
            controls: Some(controls),
            platform: self.platform.clone(),
            health,
            close: Some(self.close.clone()),
            ..Fake::default()
        };
        let mut found = gpu("g0", fake);
        found.identity.pci.as_mut().unwrap().device_id = 0x2860;
        found.identity.vbios_version = Some("1.0".into());
        found.identity.driver =
            DriverInfo { version: Some("1.0".into()), branch: Some("r1.0".into()), date: None };
        found
    }

    /// `g0`, whole.
    pub(super) fn whole(&self) -> DiscoveredGpu {
        self.gpu_with(BackendHealth::Ready)
    }

    pub(super) fn engine(&self) -> &Engine {
        self.engine.as_ref().expect("an engine")
    }

    pub(super) fn engine_mut(&mut self) -> &mut Engine {
        self.engine.as_mut().expect("an engine")
    }

    /// A start of the service in the run of Windows `marker` that found
    /// `gpus`, after the engine before it is gone. The settings are kept in
    /// the data folder.
    pub(super) fn restart_with(&mut self, marker: u64, gpus: Vec<DiscoveredGpu>) {
        self.engine = None;
        self.session.store(marker, Ordering::SeqCst);
        let mut engine = start(gpus, in_dir(&self.dir), JournalFinding::default());
        engine.use_settings_dir(self.dir.clone(), test_trust());
        let session = Arc::clone(&self.session);
        engine.set_boot_session_source(Arc::new(move || {
            Some(session.load(Ordering::SeqCst)).filter(|&marker| marker != 0)
        }));
        self.engine = Some(engine);
    }

    /// The engine a discovery brings while the one in use is still there
    /// (after the adapter came back, in the same run of Windows): built
    /// beside it over the same data folder, so that the two share what is
    /// applied, then put in its place. Returns the engine it replaced.
    pub(super) fn replace_beside(&mut self, gpus: Vec<DiscoveredGpu>) -> Option<Engine> {
        let mut engine = start(gpus, in_dir(&self.dir), JournalFinding::default());
        engine.use_settings_dir(self.dir.clone(), test_trust());
        let session = Arc::clone(&self.session);
        engine.set_boot_session_source(Arc::new(move || {
            Some(session.load(Ordering::SeqCst)).filter(|&marker| marker != 0)
        }));
        self.engine.replace(engine)
    }

    /// A restart of Windows into `marker`, after which the driver reports
    /// the board power maximum at `max_mw` and the power limit holds no
    /// limit of its own; then the service's start with `g0` whole: its
    /// decisions and the hold, in that order, as the service makes them.
    pub(super) fn boot(&mut self, marker: u64, max_mw: u32) -> Vec<String> {
        self.ceiling.set_power(Some(driver_with_max(max_mw)));
        self.limit.drop_own_limit();
        self.restart_with(marker, vec![self.whole()]);
        let mut lines = self.engine().override_at_start(false);
        lines.extend(self.engine().hold_ceilings());
        lines
    }

    pub(super) fn tick(&self, seconds: u64) -> Vec<String> {
        self.engine().override_tick(OverrideTick {
            waited: Duration::from_secs(seconds),
            check_after: OVERRIDE_CHECK_AFTER,
            discovery_had_a_minute: true,
        })
    }

    pub(super) fn hold(&self) -> Vec<String> {
        self.engine().hold_ceilings()
    }

    pub(super) fn state(&self) -> OverrideState {
        self.engine().override_state(&id()).unwrap()
    }

    pub(super) fn journal(&self) -> OverrideJournal {
        journal::load(&self.dir, &test_trust(), &id()).unwrap().expect("a journal")
    }

    pub(super) fn apply(&self, request: &OverrideRequest) -> Result<OverrideState, OverrideError> {
        self.engine().apply_override(&id(), request, WHO)
    }

    pub(super) fn keep(&self) -> Result<OverrideState, OverrideError> {
        self.engine().keep_override(&id(), WHO)
    }

    pub(super) fn switch(&self, allow: bool) {
        self.engine().set_allow_unvalidated_overrides(allow).unwrap();
    }

    pub(super) fn blockers(&self, request: &OverrideRequest) -> Vec<PlanBlockerId> {
        let plan = self.engine().plan_override(&id(), request).unwrap();
        plan.blockers.iter().map(|blocker| blocker.id).collect()
    }

    /// The proof written in MONDAY, checked and passed in TUESDAY (the
    /// driver reports 174 W), and left on trial.
    pub(super) fn proof_on_trial(&mut self) {
        self.apply(&OverrideRequest::proof()).unwrap();
        self.boot(TUESDAY, 174_000);
        assert!(has(&self.tick(120), "the proof passed"));
        assert_eq!(self.state().status, OverrideStatus::OnTrial);
    }

    /// [`Machine::proof_on_trial`], the proof removed in TUESDAY, Windows
    /// restarted into WEDNESDAY at factory, the switch on and the ceiling
    /// written: the state is `written`, waiting for a restart.
    pub(super) fn ceiling_written(&mut self) -> OverrideState {
        self.proof_on_trial();
        self.engine().remove_override(&id(), WHO).unwrap();
        self.boot(WEDNESDAY, 175_000);
        assert_eq!(self.state().status, OverrideStatus::None);
        self.switch(true);
        self.apply(&ceiling_request()).unwrap()
    }

    /// [`Machine::ceiling_written`], then THURSDAY under the ceiling (the
    /// driver reports 200 W) with its check passed: on trial.
    pub(super) fn ceiling_on_trial(&mut self) -> Vec<String> {
        self.ceiling_written();
        let mut lines = self.boot(THURSDAY, 200_000);
        lines.extend(self.tick(120));
        assert_eq!(self.state().status, OverrideStatus::OnTrial, "{lines:?}");
        lines
    }

    pub(super) fn closed_how(&self) -> Option<Closing> {
        match self.journal().status {
            JournalStatus::Closed { how, .. } => Some(how),
            _ => None,
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.engine = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

fn not_kept(error: OverrideError) -> String {
    match error {
        OverrideError::NotKept(why) => why,
        other => panic!("not kept: {other:?}"),
    }
}

#[test]
fn the_switch_is_stored_read_back_by_a_new_engine_and_refused_without_a_folder() {
    let mut machine = Machine::new("path-switch");
    assert!(!machine.engine().settings().allow_unvalidated_overrides, "off by default");
    let settings = machine.engine().set_allow_unvalidated_overrides(true).unwrap();
    assert!(settings.allow_unvalidated_overrides);
    assert_eq!(machine.engine().settings(), settings);
    // A new engine reads it from the data folder.
    machine.restart_with(TUESDAY, vec![machine.whole()]);
    assert!(machine.engine().settings().allow_unvalidated_overrides);
    let stored = crate::settings_store::read(&machine.dir, &test_trust()).unwrap().unwrap();
    assert!(stored.allow_unvalidated_overrides);
    // The adapter rating is stored beside it, and each leaves the other.
    machine.engine().set_adapter_rating(Some(330_000)).unwrap();
    let settings = machine.engine().set_allow_unvalidated_overrides(false).unwrap();
    assert_eq!((settings.adapter_rating_mw, settings.allow_unvalidated_overrides), (Some(330_000), false));
    // An engine that only reads refuses, and changes nothing.
    let reader = super::tests_ceiling_store::reader(in_dir(&machine.dir), &machine.ceiling);
    let error = reader.set_allow_unvalidated_overrides(true).unwrap_err();
    assert!(matches!(error, SetAdapterRatingError::NotSaved(crate::settings_store::SettingsStoreError::NoDirectory { .. })), "{error:?}");
    assert!(!reader.settings().allow_unvalidated_overrides);
    drop(reader);
    let stored = crate::settings_store::read(&machine.dir, &test_trust()).unwrap().unwrap();
    assert!(!stored.allow_unvalidated_overrides, "nothing was written");
}

#[test]
fn the_blockers_of_a_ceiling_come_and_go_with_the_proof_and_the_switch() {
    let mut machine = Machine::new("path-blockers");
    let ceiling = ceiling_request();
    use PlanBlockerId::{ProofNeeded, UnvalidatedNotAllowed};
    assert_eq!(machine.blockers(&ceiling), [ProofNeeded, UnvalidatedNotAllowed]);
    machine.switch(true);
    assert_eq!(machine.blockers(&ceiling), [ProofNeeded]);
    machine.switch(false);
    machine.proof_on_trial();
    assert_eq!(machine.blockers(&ceiling), [UnvalidatedNotAllowed]);
    machine.switch(true);
    assert!(machine.blockers(&ceiling).is_empty());
    // The proof needs no switch either way.
    assert!(machine.blockers(&OverrideRequest::proof()).is_empty());
    machine.switch(false);
    assert_eq!(machine.blockers(&ceiling), [UnvalidatedNotAllowed]);
    // Without the record of proofs the proof is needed again.
    std::fs::remove_file(machine.dir.join(crate::ceiling::PROOFS_FILE)).unwrap();
    assert_eq!(machine.blockers(&ceiling), [ProofNeeded, UnvalidatedNotAllowed]);
}

#[test]
fn a_ceiling_is_written_held_checked_kept_and_removed() {
    let mut machine = Machine::new("path-whole");
    // Written, in WEDNESDAY: nothing changes for the GPU yet.
    let state = machine.ceiling_written();
    assert_eq!(state.status, OverrideStatus::Written);
    let own = state.own.expect("what was written");
    assert!(!own.proof && own.restart_needed);
    assert_eq!((own.values[0].value, own.values[0].touches.factory), (200_000, 175_000));
    let written = machine.ceiling.writes().last().cloned().unwrap();
    assert_eq!(machine.ceiling.key_now(), written);
    assert!(machine.hold().is_empty(), "nothing to hold in the run of the write");
    assert_eq!(machine.limit.writes(), Vec::<i64>::new());
    // THURSDAY: the first run under the ceiling. The power limit follows
    // the raised maximum and is held at the factory maximum at once, before
    // the check.
    let lines = machine.boot(THURSDAY, 200_000);
    assert!(has(&lines, "this is the first run of Windows under the values GPUTuner wrote (romOverride00)"), "{lines:?}");
    assert!(has(&lines, "override on GPU g0: the power limit read 200.0 W, above the factory maximum of 175.0 W, while a power ceiling of GPUTuner's is in force and no power limit is applied; it was written at 175.0 W and reads back so"), "{lines:?}");
    assert_eq!(machine.limit.own_limit(), Some(175_000));
    assert!(machine.journal().check.is_none(), "before the check");
    // The check two minutes later: the maximum moved as written.
    let lines = machine.tick(120);
    assert!(has(&lines, "The check after the driver loaded passed: the maximum of policy 0 (total board power) reads 200.0 W, as written (175.0 W in the firmware)"), "{lines:?}");
    assert!(!has(&lines, "proof"), "a ceiling's check records no proof: {lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    // Kept.
    let state = machine.keep().unwrap();
    assert_eq!(state.status, OverrideStatus::Kept);
    assert!(state.own.is_some() && state.key_values.iter().all(|value| value.own));
    let kept = machine.journal().kept.expect("recorded");
    assert_eq!(kept.by, WHO);
    assert_eq!(machine.journal().status, JournalStatus::Written);
    // A later start leaves it alone, and holds it again.
    let lines = machine.boot(FRIDAY, 200_000);
    assert!(has(&lines, "nothing is done: the override is kept"), "{lines:?}");
    assert!(has(&lines, "it was written at 175.0 W"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::Kept);
    // Removal: pending until the driver loads again. The driver still
    // holds the raise, so the hold goes on (brief P18-S, part D, which
    // replaces "no hold meanwhile").
    let (state, left) = machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!((state.status, left), (OverrideStatus::RemovalPending, Vec::new()));
    assert!(machine.ceiling.key_now().is_empty());
    machine.limit.drop_own_limit();
    assert!(has(&machine.hold(), "it was written at 175.0 W and reads back so"), "the hold goes on");
    let lines = machine.boot(SATURDAY, 175_000);
    assert!(lines.iter().all(|line| !line.contains("power limit")), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::None);
}

#[test]
fn an_apply_is_refused_by_state_until_the_proof_is_removed_and_windows_restarted() {
    let mut machine = Machine::new("path-refusals");
    machine.switch(true);
    // The proof written: neither another proof nor a ceiling.
    machine.apply(&OverrideRequest::proof()).unwrap();
    for request in [OverrideRequest::proof(), ceiling_request()] {
        let error = machine.apply(&request).unwrap_err();
        assert_eq!(error, OverrideError::AlreadyWritten, "{request:?}");
        assert!(error.to_string().ends_with("remove it first"), "{error}");
    }
    // On trial, the proof passed: a ceiling is still refused, before
    // anything the plan finds.
    machine.boot(TUESDAY, 174_000);
    machine.tick(120);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert!(machine.blockers(&ceiling_request()).is_empty(), "the plan finds nothing in the way");
    assert_eq!(machine.apply(&ceiling_request()).unwrap_err(), OverrideError::AlreadyWritten);
    // Removed in a later run: a restart is needed first.
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(machine.apply(&ceiling_request()).unwrap_err(), OverrideError::RestartNeeded);
    // After the restart, from `none`: written.
    machine.boot(WEDNESDAY, 175_000);
    assert_eq!(machine.apply(&ceiling_request()).unwrap().status, OverrideStatus::Written);
    // Kept: refused as well.
    machine.boot(THURSDAY, 200_000);
    machine.tick(120);
    machine.keep().unwrap();
    assert_eq!(machine.apply(&OverrideRequest::proof()).unwrap_err(), OverrideError::AlreadyWritten);
    let writes = machine.ceiling.writes().len();
    assert_eq!(writes, 2, "the proof and the ceiling, nothing else");
}

#[test]
fn keep_says_why_in_every_state_but_on_trial_and_never_keeps_the_proof() {
    let mut machine = Machine::new("path-keep");
    assert_eq!(not_kept(machine.keep().unwrap_err()), "there is no override of GPUTuner on this GPU to keep");
    machine.apply(&OverrideRequest::proof()).unwrap();
    assert_eq!(not_kept(machine.keep().unwrap_err()), crate::PROOF_NOT_KEPT);
    machine.boot(TUESDAY, 174_000);
    machine.tick(120);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    let refused = not_kept(machine.keep().unwrap_err());
    assert_eq!(refused, "the proof is not kept: it has done its work; remove it");
    assert!(machine.journal().kept.is_none());
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(not_kept(machine.keep().unwrap_err()), "GPUTuner removed its override from this GPU's driver key, so there is nothing to keep");
    // A ceiling: before its restart, before its check, then kept, then
    // kept already.
    machine.boot(WEDNESDAY, 175_000);
    machine.switch(true);
    machine.apply(&ceiling_request()).unwrap();
    assert_eq!(not_kept(machine.keep().unwrap_err()), "the override is not on trial yet: it takes effect when the driver loads again (a reload of the driver on request, or the next restart of Windows), and can be kept once the check after the driver loaded it has passed");
    machine.boot(THURSDAY, 200_000);
    assert_eq!(not_kept(machine.keep().unwrap_err()), "the override is not on trial yet: the check after the driver loaded it has not passed; it can be kept once it has");
    machine.tick(120);
    assert_eq!(machine.keep().unwrap().status, OverrideStatus::Kept);
    assert_eq!(not_kept(machine.keep().unwrap_err()), "the override is kept already");
    // Values somebody else removed.
    let held = machine.ceiling.key_now();
    machine.ceiling.set_key_values(Vec::new());
    assert_eq!(not_kept(machine.keep().unwrap_err()), "the values GPUTuner wrote are no longer in the GPU's driver key as it wrote them, so there is nothing to keep");
    machine.ceiling.set_key_values(held);
    // A journal that cannot be read.
    let file = machine.dir.join(journal::journal_file_name(&id()));
    let saved = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"{ not json").unwrap();
    assert!(matches!(machine.keep().unwrap_err(), OverrideError::StateUnknown(_)));
    std::fs::write(&file, saved).unwrap();
    assert_eq!(machine.state().status, OverrideStatus::Kept);
}

#[test]
fn a_closed_override_is_not_kept() {
    let mut machine = Machine::new("path-keep-closed");
    machine.ceiling_written();
    // The driver loaded the values, and by the check the maximum reads its
    // factory value: ineffective. (A driver that reports the factory value
    // at the start has not loaded them, and nothing is checked.)
    machine.boot(THURSDAY, 200_000);
    machine.ceiling.set_power(Some(driver_with_max(175_000)));
    machine.tick(120);
    assert_eq!(machine.closed_how(), Some(Closing::Ineffective));
    machine.boot(FRIDAY, 175_000);
    assert_eq!(machine.state().status, OverrideStatus::Ineffective);
    assert_eq!(not_kept(machine.keep().unwrap_err()), "the override was closed as ineffective and its values were deleted, so there is nothing to keep");
}

#[test]
fn a_ceiling_on_trial_goes_with_a_missing_gpu_and_a_kept_one_stays() {
    let mut machine = Machine::new("path-missing");
    machine.ceiling_on_trial();
    // On trial, not kept: the GPU missing once discovery had a minute.
    machine.restart_with(FRIDAY, Vec::new());
    let lines = machine.engine().override_at_start(true);
    assert!(has(&lines, "the GPU was not found once discovery had had a minute, and the override on trial had not been kept"), "{lines:?}");
    assert_eq!(machine.journal().owed.as_ref().map(|owed| owed.how), Some(Closing::RemovedAtStart));
    // Found again: the deletion owed is made.
    machine.boot(FRIDAY, 200_000);
    assert!(machine.ceiling.key_now().is_empty());

    let mut machine = Machine::new("path-missing-kept");
    machine.ceiling_on_trial();
    machine.keep().unwrap();
    machine.restart_with(FRIDAY, Vec::new());
    let lines = machine.engine().override_at_start(true);
    assert!(has(&lines, "the GPU was not found; the override is kept, so its values stay"), "{lines:?}");
    let degraded = machine.gpu_with(BackendHealth::Degraded("nvml.dll could not be loaded".into()));
    machine.restart_with(SATURDAY, vec![degraded]);
    let lines = machine.engine().override_at_start(true);
    assert!(has(&lines, "nothing is done: the override is kept"), "{lines:?}");
    assert_eq!(machine.ceiling.key_now().len(), 1, "the kept values stay");
    assert_eq!(machine.state().status, OverrideStatus::Kept);
}

#[test]
fn switching_off_leaves_a_written_ceiling_as_it_is() {
    let mut machine = Machine::new("path-switch-off");
    machine.ceiling_on_trial();
    let key = machine.ceiling.key_now();
    machine.switch(false);
    assert_eq!(machine.ceiling.key_now(), key);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    assert_eq!(machine.keep().unwrap().status, OverrideStatus::Kept, "keeping needs no switch");
}

//! Writing the power-ceiling override through the engine, on the fake
//! backend: its driver key is a list held in memory, and the data folder a
//! fresh folder under the system temp directory. No registry value is
//! created, changed or deleted anywhere, and no hardware is touched.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::{
    GpuError, OverrideRequest, OverrideState, OverrideStatus, OverrideValue, PlanBlockerId,
};

use super::tests::temp_dir;
use super::tests_ceiling::{ceiling_gpu, id, image};
use super::tests_ceiling_store::{in_dir, reader};
use super::tests_store::start;
use super::*;
use crate::ceiling::journal::{self, Closing, JournalStatus, OverrideJournal};
use crate::ceiling::OverrideError;
use crate::testing::{fake_key_value, fake_map, fake_policies, FakeCeiling, WriteFault};

/// Runs of Windows, as the engine's marker names them. Zero is a run that
/// cannot be told.
pub(super) const MONDAY: u64 = 1_001;
pub(super) const TUESDAY: u64 = 1_002;
pub(super) const WEDNESDAY: u64 = 1_003;

/// The account the tests ask as.
pub(super) const WHO: &str = r"MACHINE\owner";

/// The proof's one value on [`fake_map`]: the board power maximum, at
/// 0x100A, from 175 W down to 174 W, for firmware version 1.0.
pub(super) fn proof_value() -> OverrideValue {
    let mut value = crate::testing::fake_key_value("romOverride00", 0x100A, 174_000);
    value.data_hex = "01000000000a10000004b0a70200".into();
    value.record.as_mut().unwrap().version_hex = Some("0100000000".into());
    value
}

/// The service's engine over `g0` in a data folder, with an image whose
/// map is [`fake_map`] and the power policies of [`fake_policies`].
pub(super) struct Rig {
    pub engine: Engine,
    pub ceiling: FakeCeiling,
    pub dir: PathBuf,
    pub session: Arc<AtomicU64>,
}

impl Rig {
    pub(super) fn new(tag: &str) -> Self {
        let (dir, ceiling) = (temp_dir(tag), FakeCeiling::new());
        let bytes = image(3, 4096);
        ceiling.set_map(&bytes, Ok(fake_map()));
        ceiling.set_power(Some(fake_policies()));
        let session = Arc::new(AtomicU64::new(MONDAY));
        let engine = Self::service(&dir, &ceiling, &session);
        engine.put_firmware_image(&id(), &bytes).unwrap();
        Self { engine, ceiling, dir, session }
    }

    /// Another service engine over the same folder and key, as after a
    /// restart of the service.
    pub(super) fn service(dir: &Path, ceiling: &FakeCeiling, session: &Arc<AtomicU64>) -> Engine {
        let gpus = vec![ceiling_gpu("g0", 0x2860, ceiling)];
        let mut engine = start(gpus, in_dir(dir), JournalFinding::default());
        let session = Arc::clone(session);
        engine.set_boot_session_source(Arc::new(move || {
            Some(session.load(Ordering::SeqCst)).filter(|&marker| marker != 0)
        }));
        engine
    }

    /// Makes this run of Windows `marker` (zero: one that cannot be told).
    pub(super) fn run_of_windows(&self, marker: u64) {
        self.session.store(marker, Ordering::SeqCst);
    }

    pub(super) fn state(&self) -> OverrideState {
        self.engine.override_state(&id()).unwrap()
    }

    pub(super) fn journal(&self) -> Option<OverrideJournal> {
        journal::load(&self.dir, &test_trust(), &id()).unwrap()
    }

    pub(super) fn proof(&self) -> Result<OverrideState, OverrideError> {
        self.engine.apply_override(&id(), &OverrideRequest::proof(), WHO)
    }

    /// Makes the fake check, before every change of its key, that the
    /// journal on disk says `written`.
    pub(super) fn check_journal_first(&self) {
        let dir = self.dir.clone();
        self.ceiling.check_before_change(Arc::new(move || {
            let found = journal::load(&dir, &test_trust(), &id());
            found.ok().flatten().is_some_and(|journal| journal.is_written())
        }));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn test_trust() -> Trust {
    super::tests::test_trust()
}

fn closed_how(journal: &OverrideJournal) -> Option<Closing> {
    match &journal.status {
        JournalStatus::Closed { how, .. } => Some(*how),
        _ => None,
    }
}

#[test]
fn the_proof_is_journaled_first_written_and_read_back() {
    let rig = Rig::new("override-proof");
    rig.check_journal_first();
    assert_eq!(rig.state().status, OverrideStatus::None);
    let before = super::tests_ceiling::unix_now();
    let state = rig.proof().unwrap();
    assert_eq!(rig.ceiling.checks(), [true], "the journal was on disk before the key changed");
    assert_eq!(rig.ceiling.writes(), [vec![proof_value()]]);
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    assert_eq!(state.status, OverrideStatus::Written);
    let own = state.own.clone().expect("what was written is said");
    assert!(own.proof && own.restart_needed);
    assert_eq!(own.values.len(), 1);
    assert_eq!((own.values[0].name.as_str(), own.values[0].value), ("romOverride00", 174_000));
    assert_eq!(own.values[0].touches.factory, 175_000);
    assert!(state.key_values.iter().all(|value| value.own), "{state:?}");
    assert_eq!(state, rig.state(), "the answer is the state");
    // The journal holds everything the contract names.
    let journal = rig.journal().expect("a journal");
    assert!(journal.is_written() && journal.proof);
    assert_eq!(journal.request, OverrideRequest::proof());
    assert_eq!(journal.written, own.values);
    assert_eq!(journal.factory, vec![own.values[0].touches]);
    assert!(journal.key_before.is_empty());
    assert_eq!(journal.policies, fake_policies().policies);
    assert_eq!(journal.platform, None);
    assert_eq!(journal.boot_session, Some(MONDAY));
    assert_eq!(journal.who, WHO);
    assert_eq!(journal.identity.firmware_version, "1.0");
    assert_eq!(journal.identity.driver_version.as_deref(), Some("1.0"));
    assert!(journal.identity.pci.is_some());
    assert!((before..=super::tests_ceiling::unix_now()).contains(&journal.written_at_unix_s));
    // A plan made now sees nothing in the way: the value is the app's own.
    let plan = rig.engine.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert!(plan.blockers.is_empty(), "{plan:?}");
}

/// Applies the proof with `fault` and checks what every failed write must
/// leave behind: the key empty, the journal closed, the state `none`.
fn failed_write(tag: &str, fault: Option<WriteFault>) -> String {
    let rig = Rig::new(tag);
    rig.check_journal_first();
    rig.ceiling.set_write_fault(fault);
    let error = rig.proof().unwrap_err();
    let OverrideError::ReadbackMismatch(text) = &error else { panic!("{error:?}") };
    assert!(rig.ceiling.key_now().is_empty(), "{tag}: {:?}", rig.ceiling.key_now());
    assert_eq!(rig.ceiling.deletes(), [vec!["romOverride00".to_owned()]], "{tag}");
    assert!(rig.ceiling.checks().iter().all(|held| *held), "{tag}");
    let journal = rig.journal().unwrap();
    assert_eq!(closed_how(&journal), Some(Closing::NotWritten), "{tag}");
    let state = rig.state();
    assert_eq!((state.status, state.own), (OverrideStatus::None, None), "{tag}");
    assert!(text.contains("What was to be written: romOverride00 = 01000000000a10000004b0a70200"));
    assert!(text.contains("The values that were to be written were deleted again; the key now holds no override value"), "{text}");
    text.clone()
}

#[test]
fn every_failed_write_is_deleted_again_and_closes_the_journal() {
    let refused = GpuError::other("the registry refused the value");
    let text = failed_write("override-fails", Some(WriteFault::Fails(refused.clone())));
    assert!(text.starts_with("the override was not written as planned: the driver key could not be written (the registry refused the value). "), "{text}");
    assert!(text.contains("What the key held afterwards: no override value"), "{text}");
    // Written, and then the call failed.
    let text = failed_write("override-half", Some(WriteFault::FailsAfter(1, refused)));
    assert!(text.contains("What the key held afterwards: romOverride00 = 01000000000a10000004b0a70200"), "{text}");
    // Written, and the bytes read back differently.
    let text = failed_write("override-garbled", Some(WriteFault::ReadsBackDifferently));
    assert!(text.contains("the driver key did not read back as it was written"), "{text}");
    assert!(text.contains("romOverride00 = 01000000000a10000004b0a70201"), "{text}");
    // Written, and somebody else's value turned up beside it.
    let theirs = fake_key_value("romOverride01", 0x7000, 1);
    let text = failed_write_beside("override-beside", theirs);
    assert!(text.contains("the driver key did not read back as it was written"), "{text}");
}

/// As [`failed_write`], with somebody else's value put into the key right
/// after the write: only the names that were to be written are deleted,
/// so that value stays.
fn failed_write_beside(tag: &str, theirs: OverrideValue) -> String {
    let rig = Rig::new(tag);
    rig.ceiling.interfere_after_next_change(vec![theirs.clone()]);
    let OverrideError::ReadbackMismatch(text) = rig.proof().unwrap_err() else { panic!() };
    assert_eq!(rig.ceiling.key_now(), [theirs], "theirs is left alone");
    assert_eq!(closed_how(&rig.journal().unwrap()), Some(Closing::NotWritten));
    text
}

#[test]
fn a_key_that_cannot_be_read_back_is_a_failed_write() {
    let rig = Rig::new("override-unread");
    // The read before the write succeeds; the one after it fails.
    let ceiling = rig.ceiling.clone();
    rig.ceiling.check_before_change(Arc::new(move || {
        if ceiling.deletes().is_empty() {
            ceiling.fail_key(GpuError::other("the key cannot be opened"));
        }
        true
    }));
    let OverrideError::ReadbackMismatch(text) = rig.proof().unwrap_err() else { panic!() };
    assert!(text.contains("the driver key could not be read back (the key cannot be opened)"), "{text}");
    // Nothing could be read after the deletion either: the journal stays
    // open, so that the value counts as the app's own.
    assert!(text.ends_with("The override journal still names the values, so that they can be removed"), "{text}");
    assert!(rig.journal().unwrap().is_written());
    assert!(rig.ceiling.key_now().is_empty(), "the deletion itself went through");
    assert_eq!(rig.state().status, OverrideStatus::Unknown, "the key cannot be read beside it");
}

#[test]
fn a_value_that_cannot_be_deleted_again_keeps_the_journal_open() {
    let rig = Rig::new("override-stuck");
    let refused = GpuError::other("the registry refused the value");
    rig.ceiling.set_write_fault(Some(WriteFault::FailsAfter(1, refused)));
    let denied = GpuError::AccessDenied { what: "the driver key".into() };
    rig.ceiling.set_delete_fault(Some(crate::testing::DeleteFault::Fails(denied)));
    let OverrideError::ReadbackMismatch(text) = rig.proof().unwrap_err() else { panic!() };
    assert!(text.contains("Deleting the values again failed"), "{text}");
    assert!(text.contains("the key now holds romOverride00 = 01000000000a10000004b0a70200"), "{text}");
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    // The value is in the key as the app wrote it: it is the app's own,
    // and the state says so, so that it can be removed.
    assert!(rig.journal().unwrap().is_written());
    let state = rig.state();
    assert_eq!(state.status, OverrideStatus::Written);
    assert!(state.key_values[0].own);
}

#[test]
fn nothing_is_written_while_the_journal_cannot_be_saved() {
    let rig = Rig::new("override-unsaved");
    // A file the journal cannot replace: the folder's own name is taken
    // by a folder.
    std::fs::create_dir_all(rig.dir.join("override-g0.json.tmp").join("x")).unwrap();
    let error = rig.proof().unwrap_err();
    assert!(matches!(&error, OverrideError::NotSaved(text) if text.starts_with("nothing was written, because the override journal could not be saved: ")), "{error:?}");
    assert!(rig.ceiling.writes().is_empty() && rig.ceiling.key_now().is_empty());
}

#[test]
fn the_status_refuses_a_second_override_a_pending_removal_and_an_unknown_journal() {
    let rig = Rig::new("override-status");
    rig.proof().unwrap();
    let error = rig.proof().unwrap_err();
    assert_eq!(error, OverrideError::AlreadyWritten);
    assert_eq!(error.to_string(), "an override of GPUTuner is already written to this GPU's driver key; remove it first");
    // Removed in a later run of Windows: pending until the next one.
    rig.run_of_windows(TUESDAY);
    // The driver loaded the values in that run (brief P18-S: the driver's
    // report, not the run of Windows, says whether it holds them).
    rig.ceiling.set_power(Some(super::tests_override_after::driver_with_max(174_000)));
    rig.engine.remove_override(&id(), WHO).unwrap();
    assert_eq!(rig.state().status, OverrideStatus::RemovalPending);
    let error = rig.proof().unwrap_err();
    assert_eq!(error, OverrideError::RestartNeeded);
    assert!(error.to_string().ends_with("a restart of Windows is needed first"), "{error}");
    rig.run_of_windows(WEDNESDAY);
    rig.ceiling.set_power(Some(crate::testing::fake_policies()));
    assert_eq!(rig.state().status, OverrideStatus::None);
    assert_eq!(rig.proof().unwrap().status, OverrideStatus::Written);
    // A journal that cannot be read.
    std::fs::write(rig.dir.join("override-g0.json"), b"{ not json").unwrap();
    assert_eq!(rig.state().status, OverrideStatus::Unknown);
    let error = rig.proof().unwrap_err();
    assert!(matches!(&error, OverrideError::StateUnknown(why) if why.starts_with("the override journal cannot be used: ")), "{error:?}");
    assert!(rig.engine.remove_override(&id(), WHO).is_err(), "removal is refused as well");
    assert_eq!(rig.ceiling.writes().len(), 2, "nothing more was written");
}

#[test]
fn an_override_somebody_else_removed_is_closed_before_another_is_written() {
    let rig = Rig::new("override-gone");
    rig.proof().unwrap();
    rig.ceiling.set_key_values(Vec::new());
    assert_eq!(rig.state().status, OverrideStatus::RemovedExternally);
    let state = rig.proof().unwrap();
    assert_eq!(state.status, OverrideStatus::Written);
    // Changed by somebody else instead: the changed value is theirs now.
    let rig = Rig::new("override-changed");
    rig.proof().unwrap();
    let theirs = fake_key_value("romOverride00", 0x100A, 250_000);
    rig.ceiling.set_key_values(vec![theirs]);
    let state = rig.state();
    assert_eq!(state.status, OverrideStatus::RemovedExternally);
    assert!(!state.key_values[0].own);
    let error = rig.proof().unwrap_err();
    assert!(matches!(&error, OverrideError::Blocked { first: PlanBlockerId::ForeignValues, .. }), "{error:?}");
    assert_eq!(closed_how(&rig.journal().unwrap()), Some(Closing::RemovedExternally));
    assert_eq!(rig.ceiling.writes().len(), 1);
}

#[test]
fn what_stands_in_the_way_refuses_the_apply_by_its_first_blocker() {
    let rig = Rig::new("override-blocked");
    // Every ceiling stays refused in this build: no proof has passed.
    let ceiling = OverrideRequest { power_ceiling_mw: Some(200_000), ..OverrideRequest::default() };
    let error = rig.engine.apply_override(&id(), &ceiling, WHO).unwrap_err();
    let OverrideError::Blocked { first, text } = &error else { panic!("{error:?}") };
    assert_eq!(*first, PlanBlockerId::ProofNeeded);
    assert!(text.contains(crate::ceiling::plan::PROOF_NEEDED), "{text}");
    assert!(text.contains(crate::ceiling::plan::UNVALIDATED_NOT_ALLOWED), "every blocker is named: {text}");
    assert!(error.to_string().starts_with("the override was not written: "));
    // Somebody else's value in the key.
    rig.ceiling.set_key_values(vec![fake_key_value("romOverride00", 0x7000, 1)]);
    let error = rig.proof().unwrap_err();
    assert!(matches!(error, OverrideError::Blocked { first: PlanBlockerId::ForeignValues, .. }));
    assert!(rig.ceiling.writes().is_empty() && rig.journal().is_none());
    // A request of no meaning, a ceiling that is no raise, a GPU that is
    // not there.
    let nothing = rig.engine.apply_override(&id(), &OverrideRequest::default(), WHO).unwrap_err();
    assert_eq!(nothing, OverrideError::Invalid("the request names neither the proof nor a ceiling".into()));
    rig.ceiling.set_key_values(Vec::new());
    let low = OverrideRequest { power_ceiling_mw: Some(170_000), ..OverrideRequest::default() };
    assert!(matches!(rig.engine.apply_override(&id(), &low, WHO).unwrap_err(), OverrideError::OutOfRange(_)));
    let nobody = GpuId::new("nope");
    let error = rig.engine.apply_override(&nobody, &OverrideRequest::proof(), WHO).unwrap_err();
    assert_eq!(error.to_string(), "there is no GPU with the id `nope`");
    assert!(rig.ceiling.writes().is_empty());
}

#[test]
fn without_a_map_or_a_snapshot_nothing_is_written() {
    let dir = temp_dir("override-no-map");
    let ceiling = FakeCeiling::new();
    ceiling.set_power(Some(fake_policies()));
    let engine = Rig::service(&dir, &ceiling, &Arc::new(AtomicU64::new(MONDAY)));
    let error = engine.apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err();
    assert!(matches!(error, OverrideError::Blocked { first: PlanBlockerId::NoMap, .. }), "{error:?}");
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
    let rig = Rig::new("override-no-snapshot");
    rig.ceiling.set_power(None);
    let error = rig.proof().unwrap_err();
    assert_eq!(error, OverrideError::NoSnapshot("the driver reported none".into()));
    assert!(rig.ceiling.writes().is_empty() && rig.journal().is_none());
}

#[test]
fn an_engine_without_a_folder_it_may_write_refuses() {
    let ceiling = FakeCeiling::new();
    let bytes = image(4, 512);
    ceiling.set_map(&bytes, Ok(fake_map()));
    ceiling.set_power(Some(fake_policies()));
    let dir = temp_dir("override-direct");
    let engine = reader(in_dir(&dir), &ceiling);
    engine.put_firmware_image(&id(), &bytes).unwrap();
    let error = engine.apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err();
    assert!(matches!(&error, OverrideError::NoJournal(_)), "{error:?}");
    assert!(error.to_string().ends_with("It needs the installed service, or a foreground run of it with administrator rights"), "{error}");
    // Removing nothing is no change: the state is the answer.
    let (state, left) = engine.remove_override(&id(), WHO).unwrap();
    assert_eq!((state.status, left), (OverrideStatus::None, Vec::new()));
    assert!(ceiling.writes().is_empty() && ceiling.deletes().is_empty());
    assert!(!dir.exists(), "nothing was created");
}

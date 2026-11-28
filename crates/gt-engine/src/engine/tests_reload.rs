//! A reload of the graphics driver that this app begins
//! ([`Engine::begin_reload`]): the checks with each refusal by name, the
//! put-back first and its failure, the record written journal first, the
//! record taken back on a closed engine, the state's field and the event.
//! On the fake backend, whose driver key and power policies are held in
//! memory, and fresh folders under the system temp directory. Nothing
//! restarts any device here: the engine restarts nothing itself, and no
//! registry value or hardware is touched.

use std::time::Duration;

use gt_core::{GpuError, GpuIdentity, OverrideRequest, OverrideStatus, TuningStatus, TuningValues};

use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine};
use super::tests_override::WHO;
use super::*;
use crate::ceiling::journal::{process_token, ReloadPurpose};
use crate::ceiling::OverrideError;
use crate::EngineEvent;

/// The device instance id the tests' adapter has.
pub(super) const ADAPTER: &str = r"PCI\VEN_10DE&DEV_2860\4&1&0&0008";

/// The adapter of every GPU, as the service's watch would find it.
pub(super) fn found(_: &GpuIdentity) -> Result<String, String> {
    Ok(ADAPTER.to_owned())
}

/// An adapter that is not among the present ones.
fn not_found(_: &GpuIdentity) -> Result<String, String> {
    Err("no present display adapter has its PCI bus location".to_owned())
}

impl Machine {
    /// The request of `WHO` to reload the driver of `g0`.
    pub(super) fn begin(&self) -> (Result<ReloadBegun, OverrideError>, Vec<String>) {
        self.engine().begin_reload(&id(), WHO, &found)
    }

    /// The proof written in MONDAY: `written`, waiting for a driver load.
    pub(super) fn proof_written(&self) {
        let state = self.apply(&OverrideRequest::proof()).unwrap();
        assert_eq!(state.status, OverrideStatus::Written);
    }
}

fn power_limit(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

#[test]
fn a_reload_of_written_values_is_recorded_journal_first_and_the_state_says_when() {
    let machine = Machine::new("reload-begin");
    machine.proof_written();
    // The override's events, taken from the queue as they come: a listener
    // that does not read misses events once 64 samples wait in its queue,
    // which on a loaded machine happened before this test looked (it
    // failed one run in three with six runs at once, 2026-11-27).
    let events = machine.engine().subscribe_events();
    let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let collector = {
        let sent = std::sync::Arc::clone(&sent);
        std::thread::spawn(move || {
            for event in events {
                if let EngineEvent::Override { state } = event {
                    sent.lock().unwrap().push(state);
                }
            }
        })
    };
    let (begun, lines) = machine.begin();
    let begun = begun.unwrap();
    assert_eq!((begun.instance_id.as_str(), begun.purpose, begun.attempt), (ADAPTER, ReloadPurpose::Load, 1));
    let record = machine.journal().reload.expect("recorded");
    assert_eq!((record.attempt, record.purpose, record.who.as_str()), (1, ReloadPurpose::Load, WHO));
    assert_eq!(record.process, process_token());
    assert_eq!(record.boot_session, Some(super::tests_override::MONDAY));
    assert!(record.under_way() && !record.from_another_process());
    // The state names when it began, and is still `written`.
    assert_eq!(begun.state.status, OverrideStatus::Written);
    assert_eq!(begun.state.reload_begun_at_unix_s, Some(record.begun_at_unix_s));
    assert_eq!(machine.state().reload_begun_at_unix_s, Some(record.begun_at_unix_s));
    assert!(begun.state.own.as_ref().is_some_and(|own| own.restart_needed), "the driver has not loaded them yet");
    // Logged with the client's account.
    assert!(has(&lines, &format!("override on GPU g0: {WHO} asked for a reload of the graphics driver to load the values GPUTuner wrote; the override journal records that the reload begins")), "{lines:?}");
    // The event goes out with the state, before `begin_reload` returns;
    // the collector only has to have taken it from the queue.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while sent.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let first = sent.lock().unwrap().first().cloned();
    assert_eq!(first.and_then(|state| state.reload_begun_at_unix_s), Some(record.begun_at_unix_s));
    // Nothing of the registry was touched, and nothing closed.
    assert_eq!(machine.ceiling.writes().len(), 1, "the write of the proof only");
    assert!(machine.ceiling.deletes().is_empty());
    assert!(!machine.engine().is_closed());
    // The engine goes, its listeners' queues close, and the collector ends.
    drop(machine);
    collector.join().unwrap();
}

#[test]
fn each_refusal_says_why_and_nothing_is_changed() {
    // Nothing written: nothing to reload.
    let machine = Machine::new("reload-refused-none");
    let error = machine.begin().0.unwrap_err();
    assert!(matches!(&error, OverrideError::NothingToReload(why) if why.starts_with("the override on this GPU is none, and a reload of the graphics driver only loads values")), "{error:?}");
    assert!(error.to_string().ends_with("nothing was restarted"), "{error}");
    // A reload under way.
    let machine = Machine::new("reload-refused-twice");
    machine.proof_written();
    machine.begin().0.unwrap();
    let before = machine.journal();
    let error = machine.begin().0.unwrap_err();
    assert!(matches!(&error, OverrideError::ReloadUnderWay(why) if why.contains("is still under way")), "{error:?}");
    assert_eq!(machine.journal(), before, "the record is the first one's");
    // The adapter is not found.
    let machine = Machine::new("reload-refused-adapter");
    machine.proof_written();
    let error = machine.engine().begin_reload(&id(), WHO, &not_found).0.unwrap_err();
    assert!(matches!(&error, OverrideError::AdapterNotFound(why) if why.contains("no present display adapter has its PCI bus location")), "{error:?}");
    assert!(machine.journal().reload.is_none());
    // A GPU that is not the journal's: another firmware version.
    let mut machine = Machine::new("reload-refused-identity");
    machine.proof_written();
    let mut other = machine.whole();
    other.identity.vbios_version = Some("2.0".into());
    machine.restart_with(super::tests_override::MONDAY, vec![other]);
    let error = machine.begin().0.unwrap_err();
    assert!(matches!(&error, OverrideError::NotTheJournalsGpu(why) if why.contains("the GPU runs the firmware version 2.0, and the values were written for 1.0")), "{error:?}");
    assert!(machine.journal().reload.is_none());
    // Two NVIDIA GPUs: the platform controller's calls name no GPU.
    let mut machine = Machine::new("reload-refused-two");
    machine.proof_written();
    let second = super::tests::gpu("g1", crate::testing::Fake::default());
    machine.restart_with(super::tests_override::MONDAY, vec![machine.whole(), second]);
    let error = machine.begin().0.unwrap_err();
    assert!(matches!(&error, OverrideError::NotOneNvidiaGpu(why) if why.starts_with("2 NVIDIA GPU(s) answer")), "{error:?}");
    assert!(machine.journal().reload.is_none());
    // The one NVIDIA GPU does not answer as it should.
    let mut machine = Machine::new("reload-refused-degraded");
    machine.proof_written();
    let degraded = machine.gpu_with(gt_core::BackendHealth::Degraded("nvml.dll could not be loaded".into()));
    machine.restart_with(super::tests_override::MONDAY, vec![degraded]);
    let error = machine.begin().0.unwrap_err();
    assert!(matches!(&error, OverrideError::NotOneNvidiaGpu(why) if why.contains("nvml.dll could not be loaded")), "{error:?}");
    // On trial: already loaded, nothing to reload.
    let mut machine = Machine::new("reload-refused-trial");
    machine.proof_on_trial();
    let error = machine.begin().0.unwrap_err();
    assert!(matches!(&error, OverrideError::NothingToReload(why) if why.starts_with("the override on this GPU is on trial")), "{error:?}");
    // A closed engine: the adapter is restarting.
    let machine = Machine::new("reload-refused-closed");
    machine.proof_written();
    machine.engine().close_hardware(Duration::from_secs(1));
    assert_eq!(machine.begin().0.unwrap_err(), OverrideError::AdapterRestarting);
    assert!(machine.journal().reload.is_none());
    // A journal that cannot be read.
    let machine = Machine::new("reload-refused-unknown");
    machine.proof_written();
    let file = machine.dir.join(crate::ceiling::journal::journal_file_name(&id()));
    std::fs::write(&file, b"{ not json").unwrap();
    assert!(matches!(machine.begin().0.unwrap_err(), OverrideError::StateUnknown(_)));
    assert_eq!(std::fs::read(&file).unwrap(), b"{ not json", "a journal that cannot be read is never rewritten");
}

#[test]
fn what_is_applied_is_put_back_first_and_a_put_back_that_fails_refuses_the_reload() {
    let machine = Machine::new("reload-put-back");
    machine.proof_written();
    machine.engine().apply(&id(), &power_limit(160_000), crate::ApplyLevel::Tune).unwrap();
    assert_eq!(machine.limit.current(), Some(160_000));
    let (begun, lines) = machine.begin();
    begun.unwrap();
    assert!(has(&lines, &format!("override on GPU g0: {WHO} asked for a reload of the graphics driver while values were applied, so they were put back first: ")), "{lines:?}");
    let put_back = lines.iter().position(|line| line.contains("put back first")).unwrap();
    let recorded = lines.iter().position(|line| line.contains("records that the reload begins")).unwrap();
    assert!(put_back < recorded, "the put-back before the record: {lines:?}");
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::None);
    // A put-back that fails: the reload is refused, and nothing else.
    let machine = Machine::new("reload-put-back-fails");
    machine.proof_written();
    machine.engine().apply(&id(), &power_limit(160_000), crate::ApplyLevel::Tune).unwrap();
    machine.limit.fail_next_writes(5, GpuError::other("the driver refused the limit"));
    let (begun, lines) = machine.begin();
    let error = begun.unwrap_err();
    assert!(matches!(&error, OverrideError::NotPutBack(why) if why.starts_with("the reload was not begun, and nothing was restarted: what GPUTuner has applied to this GPU is put back first, and that could not be done")), "{error:?}");
    assert!(has(&lines, "could not be done"), "{lines:?}");
    assert!(machine.journal().reload.is_none(), "no record");
    assert_eq!(machine.state().reload_begun_at_unix_s, None);
}

#[test]
fn the_record_is_taken_back_by_a_closed_engine_and_the_state_no_longer_names_it() {
    let machine = Machine::new("reload-take-back");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(1));
    let lines = machine.engine().take_back_reload(&id(), "Windows asked for a restart of the computer instead");
    assert_eq!(lines, ["override on GPU g0: the record that a reload of the graphics driver began is taken back: Windows asked for a restart of the computer instead"]);
    let journal = machine.journal();
    assert!(journal.reload.is_none() && journal.is_written(), "the state stays written");
    // Nothing more to take back.
    assert!(machine.engine().take_back_reload(&id(), "again").is_empty());
}

#[test]
fn a_removal_pending_is_reloaded_to_let_go_of_the_values() {
    let mut machine = Machine::new("reload-unload-begin");
    machine.proof_on_trial();
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending, "the driver holds 174 W");
    let (begun, lines) = machine.begin();
    let begun = begun.unwrap();
    assert_eq!(begun.purpose, ReloadPurpose::Unload);
    assert_eq!(begun.state.status, OverrideStatus::RemovalPending);
    assert!(begun.state.reload_begun_at_unix_s.is_some());
    assert!(has(&lines, "asked for a reload of the graphics driver to let go of the values GPUTuner deleted"), "{lines:?}");
}

//! Tuning through the engine, on a fake temperature limit: the controls,
//! apply, revert and the watch on what is applied. No hardware is touched.

use std::fs;
use std::sync::mpsc::Receiver;

use gt_core::{
    ControlId, ControlInfo, IncidentKind, TuningSource, TuningState, TuningStatus, TuningValues,
};

use super::tests::{discovery_of, gpu, temp_dir, test_trust};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::events::EngineEvent;
use crate::testing::{identity, Fake, FakeLimit, FakeSystem};
use crate::tuning::store::{self, Confirmed, Journal, Phase, CONFIRMED_FILE, JOURNAL_FILE};
use crate::tuning::{TuningError, UNVERIFIED_NOTE};

/// An engine over one GPU, `g0`, whose temperature limit is `limit`, with
/// its data folder in `dir`.
pub(super) struct Rig {
    pub dir: PathBuf,
    pub limit: FakeLimit,
    pub engine: Engine,
}

pub(super) fn id() -> GpuId {
    GpuId::new("g0")
}

pub(super) fn limit_mc(mc: i32) -> TuningValues {
    TuningValues { gpu_temp_limit_mc: Some(mc), ..TuningValues::default() }
}

/// `g0` on a fake backend that controls `limit`.
pub(super) fn limit_gpu(limit: &FakeLimit) -> DiscoveredGpu {
    gpu("g0", Fake { name: "fake", limit: Some(limit.clone()), ..Fake::default() })
}

/// An engine as the service starts it, over `gpus`, storing in `store`.
/// The sampler runs slowly, so that the few events a test looks at are not
/// pushed out of its queue by samples.
pub(super) fn start_in(gpus: Vec<DiscoveredGpu>, store: BaselineStore) -> Engine {
    let system = Arc::new(FakeSystem::default());
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    Engine::start_with(discovery_of(gpus), store, journal, config, system).unwrap()
}

/// A new engine over the same data folder and the same hardware: what a
/// restart of the service comes to.
pub(super) fn engine_in(dir: &Path, limit: &FakeLimit) -> Engine {
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    start_in(vec![limit_gpu(limit)], store)
}

pub(super) fn rig(name: &str) -> Rig {
    let dir = temp_dir(name);
    let limit = FakeLimit::laptop();
    let engine = engine_in(&dir, &limit);
    Rig { dir, limit, engine }
}

impl Rig {
    pub(super) fn apply(&self, mc: i32) -> Result<gt_core::Applied, TuningError> {
        self.engine.apply(&id(), &limit_mc(mc), crate::ApplyLevel::Tune)
    }

    pub(super) fn state(&self) -> TuningState {
        self.engine.tuning_state(&id())
    }

    /// The one control, as clients see it now.
    pub(super) fn control(&self) -> ControlInfo {
        let mut controls = self.engine.controls(&id()).unwrap();
        assert_eq!(controls.len(), 1);
        controls.remove(0)
    }

    pub(super) fn journal(&self) -> Journal {
        store::load_journal(&self.dir, &test_trust()).unwrap()
    }

    pub(super) fn confirmed(&self) -> Confirmed {
        store::load_confirmed(&self.dir, &test_trust()).unwrap()
    }

    pub(super) fn finish(self) {
        drop(self.engine);
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

/// The tuning states published since the last look.
pub(super) fn tuning_events(events: &Receiver<EngineEvent>) -> Vec<TuningState> {
    let tuning = |event| match event {
        EngineEvent::Tuning { state } => Some(state),
        EngineEvent::Sample(_)
        | EngineEvent::Profiles { .. }
        | EngineEvent::Override { .. }
        | EngineEvent::CpuCap { .. }
        | EngineEvent::Budget { .. }
        | EngineEvent::Test { .. } | EngineEvent::Search { .. } => None,
    };
    events.try_iter().filter_map(tuning).collect()
}

/// What an engine published since the last look, samples left out: the
/// tuning states and the profile lists, in the order they were published.
pub(super) fn changes(events: &Receiver<EngineEvent>) -> Vec<EngineEvent> {
    events.try_iter().filter(|event| !matches!(event, EngineEvent::Sample(_))).collect()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[test]
fn the_control_is_shown_with_its_range_and_starts_unverified() {
    let rig = rig("tune-controls");
    let control = rig.control();
    assert_eq!(control.id, ControlId::GpuTempLimit);
    assert_eq!(control.state, CapabilityState::Unverified);
    assert_eq!(control.note.as_deref(), Some(UNVERIFIED_NOTE));
    assert_eq!((control.min, control.max, control.step), (Some(75_000), Some(87_000), Some(1_000)));
    assert_eq!((control.current, control.applied), (Some(87_000), None));
    assert!(control.reduce_only);
    assert_eq!(rig.state(), TuningState::none(id()));
    // Looking wrote nothing, anywhere.
    assert!(rig.limit.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists() && !rig.dir.join(CONFIRMED_FILE).exists());
    // A GPU this engine does not know.
    let nobody = GpuId::new("nope");
    assert!(matches!(rig.engine.controls(&nobody), Err(TuningError::UnknownGpu(gpu)) if gpu == nobody));
    assert_eq!(rig.engine.tuning_state(&nobody), TuningState::none(nobody));
    rig.finish();
}

#[test]
fn a_refused_value_writes_nothing_and_leaves_no_journal() {
    let rig = rig("tune-refusals");
    let events = rig.engine.subscribe_events();
    let out_of_range = |mc: i32, text: &str| {
        let error = rig.apply(mc).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    // Below the minimum, above the factory value, not a whole degree.
    out_of_range(74_000, "74.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit");
    out_of_range(88_000, "88.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit");
    out_of_range(80_500, "80.5 C is not a whole multiple of 1.0 C, the step of the GPU temperature limit");
    // Above the reduce-only bound although the driver would now take it:
    // another tool raised default and maximum after the baseline was taken.
    rig.limit.set_range(Some(75_000), Some(95_000), Some(95_000));
    out_of_range(90_000, "90.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit");
    rig.limit.set_range(Some(75_000), Some(87_000), Some(87_000));

    let not_available = |text: &str| {
        let error = rig.apply(80_000).unwrap_err();
        assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    // A control that cannot be read.
    rig.limit.fail_reads(Some(GpuError::DeviceNotFound));
    not_available(
        "the GPU temperature limit cannot be changed here: its current value could not be read: \
         GPU not found",
    );
    rig.limit.fail_reads(None);
    // A range the driver does not report.
    rig.limit.set_range(None, None, None);
    not_available("the GPU temperature limit cannot be changed here: the driver does not report its range");
    rig.limit.set_range(Some(75_000), Some(87_000), Some(87_000));
    // A backend with no write path.
    rig.limit.set_writable(false);
    not_available("the GPU temperature limit cannot be changed here: this driver offers no way to set it");
    rig.limit.set_writable(true);
    // Requests that are not requests.
    let nobody = GpuId::new("nope");
    assert!(matches!(rig.engine.apply(&nobody, &limit_mc(80_000), crate::ApplyLevel::Tune), Err(TuningError::UnknownGpu(_))));
    let nothing = rig.engine.apply(&id(), &TuningValues::default(), crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(nothing, TuningError::NothingToApply), "{nothing:?}");

    // Nothing was written to the hardware, no journal was started, nothing
    // is applied and nobody was told anything.
    assert!(rig.limit.writes().is_empty());
    assert_eq!(rig.limit.current(), Some(87_000));
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert_eq!(rig.state(), TuningState::none(id()));
    assert!(tuning_events(&events).is_empty());
    // The control is as it was: a refusal is not a failed write.
    assert_eq!(rig.control().state, CapabilityState::Unverified);
    rig.finish();
}

#[test]
fn the_journal_entry_is_on_disk_before_the_backend_is_called() {
    let rig = rig("tune-journal-first");
    let seen: Arc<Mutex<Vec<Journal>>> = Arc::default();
    let (dir, record) = (rig.dir.clone(), Arc::clone(&seen));
    // What the journal file holds at the moment the write is called.
    rig.limit.on_write(move |_| {
        record.lock().unwrap().push(store::load_journal(&dir, &test_trust()).unwrap());
    });
    rig.apply(80_000).unwrap();

    let seen = seen.lock().unwrap();
    let [at_write] = &seen[..] else { panic!("one write: {seen:?}") };
    let entry = at_write.entry(&id()).expect("the entry was on disk when the write was called");
    assert_eq!(entry.phase, Phase::Pending);
    assert_eq!(entry.applied, limit_mc(80_000));
    assert_eq!(entry.before, limit_mc(87_000));
    assert_eq!(entry.source, TuningSource::Manual);
    assert_eq!(entry.pci, identity("g0", 0x10de, "1.0").pci);
    assert!(entry.boot_session.is_some(), "the boot session is recorded");
    // Once it has read back, the entry says so.
    assert_eq!(rig.journal().entry(&id()).unwrap().phase, Phase::Applied);
    rig.finish();
}

#[test]
fn a_successful_apply_is_journaled_confirmed_and_announced() {
    let rig = rig("tune-apply");
    let events = rig.engine.subscribe_events();
    let started = unix_now();
    let applied = rig.apply(80_000).unwrap();

    // The first write that reads back is the control's test.
    assert_eq!(applied.first_confirmed, [ControlId::GpuTempLimit]);
    let state = &applied.state;
    assert_eq!((state.gpu.clone(), state.status), (id(), TuningStatus::Applied));
    assert_eq!(state.applied, Some(limit_mc(80_000)));
    assert_eq!(state.before, Some(limit_mc(87_000)));
    assert_eq!(state.source, Some(TuningSource::Manual));
    assert!(state.applied_at_unix_s.is_some_and(|at| at >= started && at <= unix_now()));
    assert_eq!(state.last_incident, None);
    assert_eq!(rig.state(), applied.state);
    // The hardware was written once, with the value asked for.
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(80_000));
    // The journal and the confirmed store say the same on disk.
    let journal = rig.journal();
    let entry = journal.entry(&id()).expect("an entry");
    assert_eq!((entry.phase, entry.applied, entry.before), (Phase::Applied, limit_mc(80_000), limit_mc(87_000)));
    let model = identity("g0", 0x10de, "1.0");
    let (pci, branch) = (model.pci.as_ref(), model.driver.branch.as_deref());
    assert!(rig.confirmed().holds(pci, branch, ControlId::GpuTempLimit));
    // Exactly one event, carrying the state the apply returned.
    assert_eq!(tuning_events(&events), [applied.state.clone()]);
    // The control is available from now on and shows what is applied.
    let control = rig.control();
    assert_eq!((control.state, control.note), (CapabilityState::Available, None));
    assert_eq!((control.current, control.applied), (Some(80_000), Some(80_000)));

    // Confirmed only the first time.
    let again = rig.apply(79_000).unwrap();
    assert!(again.first_confirmed.is_empty());
    assert_eq!(rig.confirmed().writes.len(), 1);
    rig.finish();
}

#[test]
fn an_apply_on_top_of_an_apply_keeps_the_first_before() {
    let rig = rig("tune-on-top");
    rig.apply(80_000).unwrap();
    let second = rig.apply(78_000).unwrap();
    assert_eq!(second.state.applied, Some(limit_mc(78_000)));
    assert_eq!(second.state.before, Some(limit_mc(87_000)), "not the 80 C this app put there");
    assert_eq!(rig.journal().entry(&id()).unwrap().before, limit_mc(87_000));
    // Going up again is fine as long as it stays at or below the factory value.
    let third = rig.apply(87_000).unwrap();
    assert_eq!((third.state.applied, third.state.before), (Some(limit_mc(87_000)), Some(limit_mc(87_000))));
    assert_eq!(rig.limit.writes(), [80_000, 78_000, 87_000]);
    assert_eq!(rig.journal().entries.len(), 1);
    rig.finish();
}

#[test]
fn a_revert_puts_back_what_was_there_before_the_first_change() {
    let rig = rig("tune-revert");
    // With nothing applied it succeeds, says so and touches nothing.
    let reads = rig.limit.reads();
    let nothing = rig.engine.revert(&id()).unwrap();
    assert!(nothing.restored.is_empty());
    assert_eq!(nothing.state, TuningState::none(id()));
    assert_eq!(rig.limit.reads(), reads);
    assert!(matches!(rig.engine.revert(&GpuId::new("nope")), Err(TuningError::UnknownGpu(_))));

    rig.apply(80_000).unwrap();
    rig.apply(78_000).unwrap();
    let events = rig.engine.subscribe_events();
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, limit_mc(87_000));
    assert_eq!(reverted.state, TuningState::none(id()));
    assert_eq!(rig.state(), reverted.state);
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(rig.limit.writes(), [80_000, 78_000, 87_000]);
    // The journal is cleared, and the listeners are told.
    assert!(rig.journal().entries.is_empty());
    assert_eq!(tuning_events(&events), [reverted.state.clone()]);
    let control = rig.control();
    assert_eq!((control.current, control.applied), (Some(87_000), None));
    assert_eq!(control.state, CapabilityState::Available, "it stays confirmed");

    // A second revert has nothing to do.
    assert!(rig.engine.revert(&id()).unwrap().restored.is_empty());
    assert_eq!(rig.limit.writes().len(), 3);
    assert!(tuning_events(&events).is_empty());
    rig.finish();
}

#[test]
fn a_revert_needs_no_write_when_the_value_is_already_back() {
    let rig = rig("tune-revert-back");
    rig.apply(80_000).unwrap();
    // The driver was reset before anyone noticed.
    rig.limit.set_current(87_000);
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, limit_mc(87_000));
    assert_eq!(rig.limit.writes(), [80_000], "nothing had to be written");
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn check_applied_marks_a_changed_value_as_dropped_and_writes_nothing() {
    let rig = rig("tune-dropped");
    // With nothing applied the hardware is not even read.
    let reads = rig.limit.reads();
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.limit.reads(), reads);

    rig.apply(80_000).unwrap();
    let events = rig.engine.subscribe_events();
    // Still there: one read, nothing to report.
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.limit.reads(), reads + 3, "validate, read back, and this look");
    assert_eq!(rig.state().status, TuningStatus::Applied);
    // A value that cannot be read is not judged.
    rig.limit.fail_reads(Some(GpuError::DeviceNotFound));
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.state().status, TuningStatus::Applied);
    rig.limit.fail_reads(None);
    assert!(tuning_events(&events).is_empty());

    // The driver is reset behind the engine's back.
    rig.limit.set_current(87_000);
    let dropped = rig.engine.check_applied();
    let [state] = &dropped[..] else { panic!("one GPU dropped: {dropped:?}") };
    assert_eq!((state.gpu.clone(), state.status), (id(), TuningStatus::None));
    assert!(state.applied.is_none() && state.before.is_none() && state.source.is_none());
    let incident = state.last_incident.as_ref().expect("an incident");
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "the GPU temperature limit reads 87.0 C where 80.0 C was applied: the driver was reset \
         or another program changed it"
    );
    assert_eq!(rig.state(), *state);
    // Nothing was written to the hardware, and nothing is applied again.
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    // The entry is closed on disk and the incident is kept there.
    let journal = rig.journal();
    assert!(journal.entries.is_empty());
    assert_eq!(journal.incident(&id()), Some(incident));
    assert_eq!(tuning_events(&events), dropped);
    // Reported exactly once.
    let reads = rig.limit.reads();
    assert!(rig.engine.check_applied().is_empty());
    assert_eq!(rig.limit.reads(), reads);
    assert_eq!(rig.control().applied, None);
    // The incident stays until the next one; applying again is the user's call.
    let again = rig.apply(79_000).unwrap();
    assert_eq!(again.state.last_incident.as_ref(), Some(incident));
    rig.finish();
}

#[test]
fn a_look_during_a_revert_neither_waits_nor_calls_the_value_dropped() {
    let rig = Arc::new(rig("tune-busy"));
    rig.apply(80_000).unwrap();
    // Another thread looks at the moment the revert has written the
    // hardware and not yet cleared the journal: the limit reads 87 C where
    // the journal still says 80 C is applied. The look must not wait for
    // the revert, and must not take its write for a dropped value.
    let (looker, looked) = (Arc::clone(&rig), Arc::new(Mutex::new(None)));
    let result = Arc::clone(&looked);
    rig.limit.after_write(move |_| {
        let (looker, done) = (Arc::clone(&looker), std::sync::mpsc::channel());
        std::thread::spawn(move || done.0.send(looker.engine.check_applied()));
        // `None` when the look is still waiting after five seconds.
        *result.lock().unwrap() = done.1.recv_timeout(Duration::from_secs(5)).ok();
    });
    let reads = rig.limit.reads();
    let reverted = rig.engine.revert(&id()).unwrap();
    let found = looked.lock().unwrap().take();
    assert_eq!(found, Some(Vec::new()), "the look came back at once, with nothing to report");
    assert_eq!(rig.limit.reads(), reads + 3, "the revert read twice, and the look once");
    assert_eq!(reverted.state, TuningState::none(id()));
    assert_eq!(rig.state().last_incident, None);
    // Let go of the engine the hook holds, so that the rig can be taken apart.
    rig.limit.after_write(|_| {});
    let rig = Arc::try_unwrap(rig).ok().expect("the hook let go of the rig");
    rig.finish();
}

#[test]
fn what_is_applied_and_confirmed_survives_a_new_engine() {
    let first = rig("tune-restart");
    first.apply(80_000).unwrap();
    let Rig { dir, limit, engine } = first;
    drop(engine);

    // A better discovery replaces the engine: the new one reads the journal.
    let second = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert_eq!(second.state().status, TuningStatus::Applied);
    assert_eq!(second.state().before, Some(limit_mc(87_000)));
    let control = second.control();
    assert_eq!((control.state, control.applied), (CapabilityState::Available, Some(80_000)));
    // It watches what the first one applied, and builds on its "before".
    assert!(second.engine.check_applied().is_empty());
    let on_top = second.apply(79_000).unwrap();
    assert!(on_top.first_confirmed.is_empty());
    assert_eq!(on_top.state.before, Some(limit_mc(87_000)));
    assert_eq!(second.engine.revert(&id()).unwrap().restored, limit_mc(87_000));
    let Rig { dir, limit, engine } = second;
    drop(engine);

    // Another driver branch: the write has not been confirmed on it.
    let mut newer = limit_gpu(&limit);
    newer.identity = identity("g0", 0x10de, "2.0");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let third = Rig { engine: start_in(vec![newer], store), dir, limit };
    assert_eq!(third.control().state, CapabilityState::Unverified);
    assert_eq!(third.apply(80_000).unwrap().first_confirmed, [ControlId::GpuTempLimit]);
    assert_eq!(third.confirmed().writes.len(), 2);
    third.engine.revert(&id()).unwrap();
    third.finish();
}

#[test]
fn the_upper_bound_follows_an_untrusted_baseline_and_a_revert_still_goes_back() {
    let dir = temp_dir("tune-untrusted");
    let limit = FakeLimit::laptop();
    // The baseline is taken on a modified machine while the limit stands at
    // 83 C: the reported default is not a factory value.
    limit.set_current(83_000);
    let finding = ExternalModification {
        kind: gt_core::ModificationKind::RomOverridePresent,
        description: "an override is present".into(),
        evidence: "romOverride".into(),
    };
    let fake = Fake {
        name: "fake",
        limit: Some(limit.clone()),
        modifications: vec![finding],
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let rig = Rig { engine: start_in(vec![gpu("g0", fake)], store), dir, limit };
    assert!(!rig.engine.baseline(&id()).unwrap().is_trusted());
    // Later another program raises the limit to the reported default.
    rig.limit.set_current(87_000);

    // The lowest of the reported default, the reported maximum and what was
    // observed when the baseline was taken.
    let control = rig.control();
    assert_eq!((control.min, control.max, control.current), (Some(75_000), Some(83_000), Some(87_000)));
    let refused = rig.apply(85_000).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "85.0 C is outside the 75.0 to 83.0 C this GPU allows for its temperature limit"
    );
    assert!(rig.limit.writes().is_empty());
    // Within the bound it applies, and "before" is what was really there.
    let applied = rig.apply(82_000).unwrap();
    assert_eq!(applied.state.before, Some(limit_mc(87_000)));
    // Putting back what was there is always offered, bound or no bound.
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, limit_mc(87_000));
    assert_eq!(rig.limit.current(), Some(87_000));
    rig.finish();
}

/// Not part of the normal run: shows the controls of this machine's GPUs as
/// the command line's direct mode sees them. Read-only: an engine that only
/// reads is started, the controls are read, and nothing is applied.
#[test]
#[ignore = "reads this machine's GPUs and data folder (read-only)"]
fn live_read_only_start_prints_the_controls() {
    let engine = Engine::start_read_only(SamplerConfig::default()).unwrap();
    for gpu in &engine.system().gpus {
        println!("{}: {:?}", gpu.id, gpu.name);
        for control in engine.controls(&gpu.id).unwrap() {
            println!("  {}", serde_json::to_string(&control).unwrap());
            assert!(!control.state.is_writable(), "an engine that only reads offers no change");
        }
        println!("  state: {}", serde_json::to_string(&engine.tuning_state(&gpu.id)).unwrap());
    }
    assert!(engine.shutdown_within(Duration::from_secs(10)));
}

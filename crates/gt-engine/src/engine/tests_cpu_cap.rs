//! The cap on the processor's frequency through the engine, on a power plan
//! in memory: the state, set, the refusals, a second set, clear, the
//! read-back, the journal first, and the engines that cannot set it. No
//! real power plan is read or written.

use std::fs;
use std::sync::mpsc::Receiver;

use gt_core::cpu_cap::{
    CpuCapIncidentKind, CpuCapRefusal, CpuCapState, CpuCapStatus, CPU_CAP_FLOOR_MHZ,
    CPU_CAP_STEP_MHZ,
};

use super::tests::{discovery_of, temp_dir, test_trust};
use super::tests_tuning::start_in;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::cpu_cap::journal::{self, CapFile};
use crate::cpu_cap::{CpuCapError, CPU_CAP_FILE};
use crate::events::EngineEvent;
use crate::testing::{FakePlanWrite, FakePowerPlan, FakeSystem, BALANCED};
use crate::tuning::store::Phase;

/// The account the tests ask for.
pub(super) const WHO: &str = "S-1-5-21-10-20-30-1001";

/// An engine with no GPU over the data folder `dir`, given `plan`.
pub(super) fn cap_engine(dir: &Path, plan: &FakePowerPlan) -> Engine {
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    let mut engine = start_in(Vec::new(), store);
    engine.use_power_plan(Arc::new(plan.clone()));
    engine
}

/// An engine over a new folder and a power plan, and its events.
pub(super) struct CapRig {
    pub dir: PathBuf,
    pub plan: FakePowerPlan,
    pub engine: Engine,
    pub events: Receiver<EngineEvent>,
}

impl CapRig {
    pub(super) fn new(name: &str, plan: FakePowerPlan) -> Self {
        let dir = temp_dir(name);
        let engine = cap_engine(&dir, &plan);
        let events = engine.subscribe_events();
        Self { dir, plan, engine, events }
    }

    /// The cap's states the engine published since the last look.
    pub(super) fn told(&self) -> Vec<CpuCapState> {
        let cap = |event| match event {
            EngineEvent::CpuCap { state } => Some(state),
            _ => None,
        };
        self.events.try_iter().filter_map(cap).collect()
    }

    /// The journal file as it is now.
    pub(super) fn journal(&self) -> CapFile {
        journal::load(&self.dir, &test_trust()).unwrap()
    }

    pub(super) fn finish(mut self) {
        self.engine.shutdown();
        drop(self.engine);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_state_names_the_plan_its_caps_and_the_range() {
    let rig = CapRig::new("cap-state", FakePowerPlan::laptop());
    let state = rig.engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::None);
    assert_eq!(state.reason, None);
    assert_eq!(state.plan.as_deref(), Some(BALANCED));
    assert_eq!(state.mains_mhz, Some([0, 0, 0]));
    assert_eq!((state.applied_mhz, state.before_mhz, state.applied_at_unix_s), (None, None, None));
    assert_eq!((state.floor_mhz, state.step_mhz), (CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ));
    assert_eq!(state.highest_mhz, None, "no cap in the plan: no upper end");
    assert_eq!(state.last_incident, None);

    // A plan that already holds a cap on one class: that is the upper end.
    rig.plan.set_caps(BALANCED, [0, 2_500, 0]);
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.mains_mhz, state.highest_mhz), (Some([0, 2_500, 0]), Some(2_500)));
    assert!(rig.plan.writes().is_empty(), "reading the state writes nothing");
    assert!(!rig.dir.join(CPU_CAP_FILE).exists(), "nor any file");
    rig.finish();
}

#[test]
fn a_cap_is_journalled_first_written_read_back_and_published() {
    let rig = CapRig::new("cap-set", FakePowerPlan::laptop());
    // What the journal held at the moment of the write.
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let (seen, dir) = (Arc::clone(&seen), rig.dir.clone());
        rig.plan.before_each_write(move |_, _| {
            seen.lock().unwrap().push(journal::load(&dir, &test_trust()).unwrap());
        });
    }
    let change = rig.engine.set_cpu_cap(3_000, WHO).unwrap();

    let at_write = seen.lock().unwrap().clone();
    let [file] = &at_write[..] else { panic!("one write: {at_write:?}") };
    let entry = file.entry.as_ref().expect("the entry was there before the write");
    assert_eq!((entry.phase, entry.plan.as_str()), (Phase::Pending, BALANCED));
    assert_eq!((entry.before_mhz, entry.applied_mhz), ([0, 0, 0], 3_000));
    assert_eq!(entry.who, WHO);
    assert!(entry.is_this_process());

    assert_eq!(rig.plan.writes(), [(BALANCED.to_owned(), [3_000; 3])]);
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000; 3]));
    let state = &change.state;
    assert_eq!(state.status, CpuCapStatus::Applied);
    assert_eq!((state.applied_mhz, state.before_mhz), (Some(3_000), Some([0, 0, 0])));
    assert_eq!(state.mains_mhz, Some([3_000; 3]));
    assert!(state.applied_at_unix_s.is_some());
    assert_eq!(state.highest_mhz, None, "the plan held no cap before this app's");
    let entry = rig.journal().entry.expect("an applied entry");
    assert_eq!(entry.phase, Phase::Applied);
    assert_eq!(rig.told(), [state.clone()]);
    let [line] = &change.lines[..] else { panic!("{:?}", change.lines) };
    for part in [BALANCED, "no cap -> 3000 MHz", WHO, "what a put-back writes: no cap"] {
        assert!(line.contains(part), "{part:?} is missing from {line}");
    }
    assert_eq!(rig.engine.cpu_cap_entry(), Some(entry));
    rig.finish();
}

#[test]
fn every_refusal_is_said_by_name_and_writes_nothing() {
    let rig = CapRig::new("cap-refused", FakePowerPlan::laptop());
    let refused = |mhz| match rig.engine.set_cpu_cap(mhz, WHO) {
        Err(CpuCapError::Refused(refusal)) => refusal,
        other => panic!("{mhz} MHz was not refused: {other:?}"),
    };
    assert_eq!(refused(900), CpuCapRefusal::BelowFloor { asked: 900, floor: 1_000 });
    assert_eq!(refused(3_050), CpuCapRefusal::OffGrid { asked: 3_050, step: 100 });
    assert_eq!(refused(20_100), CpuCapRefusal::Absurd { asked: 20_100, bound: 20_000 });
    rig.plan.set_caps(BALANCED, [0, 2_500, 0]);
    assert_eq!(refused(2_600), CpuCapRefusal::WouldRaise { asked: 2_600, existing: 2_500 });
    // The text the client is shown is the refusal's own sentence.
    let error = rig.engine.set_cpu_cap(2_600, WHO).unwrap_err();
    assert!(error.to_string().contains("only lowers"), "{error}");
    assert!(rig.plan.writes().is_empty());
    assert_eq!(rig.journal().entry, None);
    assert!(rig.told().is_empty());
    rig.finish();
}

#[test]
fn a_second_cap_replaces_the_first_and_keeps_what_was_there_before() {
    let rig = CapRig::new("cap-second", FakePowerPlan::laptop());
    rig.plan.set_caps(BALANCED, [0, 2_500, 0]);
    rig.engine.set_cpu_cap(2_000, WHO).unwrap();
    let state = rig.engine.set_cpu_cap(1_500, "S-1-5-21-10-20-30-1002").unwrap().state;
    assert_eq!(state.before_mhz, Some([0, 2_500, 0]), "the values from before the first");
    assert_eq!(state.applied_mhz, Some(1_500));
    assert_eq!(state.highest_mhz, Some(2_500), "the upper end is what was there before");
    // Up to that, and not beyond, though the plan now holds 1500 MHz.
    let state = rig.engine.set_cpu_cap(2_500, WHO).unwrap().state;
    assert_eq!(state.mains_mhz, Some([2_500; 3]));
    assert!(matches!(
        rig.engine.set_cpu_cap(2_600, WHO),
        Err(CpuCapError::Refused(CpuCapRefusal::WouldRaise { existing: 2_500, .. }))
    ));
    assert_eq!(rig.journal().entry.unwrap().before_mhz, [0, 2_500, 0]);

    // A clear puts back the values from before the first.
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 2_500, 0]));
    rig.finish();
}

#[test]
fn clear_puts_back_what_was_there_and_with_nothing_applied_changes_nothing() {
    let rig = CapRig::new("cap-clear", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    let _ = rig.told();
    let change = rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(rig.plan.writes().last(), Some(&(BALANCED.to_owned(), [0, 0, 0])));
    assert_eq!(change.state.status, CpuCapStatus::None);
    assert_eq!((change.state.applied_mhz, change.state.before_mhz), (None, None));
    assert_eq!(rig.journal().entry, None);
    assert_eq!(rig.told(), [change.state.clone()]);
    let [line] = &change.lines[..] else { panic!("{:?}", change.lines) };
    assert!(line.contains("3000 MHz -> no cap") && line.contains(WHO), "{line}");

    // Nothing applied: nothing written, no event, the state.
    let writes = rig.plan.writes().len();
    let change = rig.engine.clear_cpu_cap(WHO).unwrap();
    assert!(change.lines.is_empty());
    assert_eq!(change.state.status, CpuCapStatus::None);
    assert_eq!(rig.plan.writes().len(), writes);
    assert!(rig.told().is_empty());
    rig.finish();
}

#[test]
fn a_value_that_does_not_read_back_is_put_back_and_reported() {
    let rig = CapRig::new("cap-readback", FakePowerPlan::laptop());
    // Windows takes the write, and one class reads otherwise.
    rig.plan.script_writes(vec![FakePlanWrite::Becomes([3_000, 3_000, 2_800])]);
    let error = rig.engine.set_cpu_cap(3_000, WHO).unwrap_err();
    assert!(matches!(error, CpuCapError::ReadbackMismatch(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("reads back as 3000 MHz / 3000 MHz / 2800 MHz"), "{text}");
    assert!(text.contains("put back"), "{text}");
    // Every class is put back, the one that read otherwise too.
    assert_eq!(rig.plan.writes()[1], (BALANCED.to_owned(), [0, 0, 0]));
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    let state = rig.engine.cpu_cap_state();
    assert_eq!(state.status, CpuCapStatus::None);
    let incident = state.last_incident.expect("the failure is recorded");
    assert_eq!(incident.kind, CpuCapIncidentKind::ApplyFailed);
    assert_eq!(rig.journal().entry, None);
    assert_eq!(rig.journal().incident, Some(incident));

    // A write Windows refuses half way is put back the same way.
    rig.plan.script_writes(vec![FakePlanWrite::Partly(1)]);
    let error = rig.engine.set_cpu_cap(2_000, WHO).unwrap_err();
    assert!(matches!(error, CpuCapError::Windows(_)), "{error:?}");
    assert!(error.to_string().contains("refused"), "{error}");
    assert_eq!(rig.plan.caps(BALANCED), Some([0, 0, 0]));
    assert_eq!(rig.journal().entry, None);
    rig.finish();
}

#[test]
fn engines_that_cannot_set_the_cap_say_why_and_write_nothing() {
    let plan = FakePowerPlan::laptop();
    let unavailable = |engine: &Engine, part: &str| {
        let state = engine.cpu_cap_state();
        assert_eq!(state.status, CpuCapStatus::Unavailable);
        let reason = state.reason.clone().unwrap();
        assert!(reason.contains(part), "{part:?} is missing from {reason}");
        let error = engine.set_cpu_cap(3_000, WHO).unwrap_err();
        assert!(matches!(error, CpuCapError::NotAvailable(_)), "{error:?}");
        assert!(engine.check_cpu_cap().is_empty());
        state
    };

    // No data folder: nothing could be journalled.
    let mut engine = start_in(Vec::new(), BaselineStore::Memory);
    engine.use_power_plan(Arc::new(plan.clone()));
    let state = unavailable(&engine, "only through the installed service");
    // The plan is read all the same.
    assert_eq!((state.plan.as_deref(), state.mains_mhz), (Some(BALANCED), Some([0, 0, 0])));
    engine.shutdown();

    // The command line's direct mode: a folder it only reads.
    let dir = temp_dir("cap-direct");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let system = Arc::new(FakeSystem::default());
    let mut direct = Engine::read_only_with(
        discovery_of(Vec::new()),
        store,
        JournalFinding::default(),
        SamplerConfig::new(5_000),
        system,
    )
    .unwrap();
    direct.use_power_plan(Arc::new(plan.clone()));
    unavailable(&direct, "only reads");
    direct.shutdown();
    let _ = fs::remove_dir_all(&dir);

    // Safe Mode.
    let dir = temp_dir("cap-safe-mode");
    let mut engine = cap_engine(&dir, &plan);
    engine.set_safe_mode(true);
    unavailable(&engine, "Safe Mode");
    assert!(matches!(engine.clear_cpu_cap(WHO), Err(CpuCapError::NotAvailable(_))));
    assert!(engine.cpu_cap_at_start().is_empty());
    engine.shutdown();
    let _ = fs::remove_dir_all(&dir);

    // No power plan given: nothing is read at all.
    let dir = temp_dir("cap-no-plan");
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let mut engine = start_in(Vec::new(), store);
    let state = unavailable(&engine, "no power plan");
    assert_eq!((state.plan, state.mains_mhz), (None, None));
    engine.shutdown();
    let _ = fs::remove_dir_all(&dir);

    assert!(plan.writes().is_empty(), "nothing was written by any of them");
}

#[test]
fn a_plan_that_cannot_be_read_or_a_processor_at_the_floor_has_no_cap() {
    let rig = CapRig::new("cap-unreadable", FakePowerPlan::laptop());
    let reason = |rig: &CapRig| rig.engine.cpu_cap_state().reason.unwrap_or_default();
    rig.plan.set_nominal(Some(1_000));
    assert!(reason(&rig).contains("1000 MHz, is at or below 1000 MHz"), "{}", reason(&rig));
    rig.plan.set_nominal(None);
    assert!(reason(&rig).contains("does not report"), "{}", reason(&rig));
    rig.plan.set_nominal(Some(2_200));
    rig.plan.fail_reads(Some("the setting is not there"));
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.status, state.mains_mhz), (CpuCapStatus::Unavailable, None));
    assert!(reason(&rig).contains("the setting is not there"), "{}", reason(&rig));
    rig.plan.fail_reads(None);
    rig.plan.fail_active(Some("no active plan"));
    let state = rig.engine.cpu_cap_state();
    assert_eq!((state.plan, state.status), (None, CpuCapStatus::Unavailable));
    assert!(reason(&rig).contains("no active plan"), "{}", reason(&rig));
    rig.plan.fail_active(None);
    assert_eq!(rig.engine.cpu_cap_state().status, CpuCapStatus::None);
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

#[test]
fn a_closed_engine_still_reads_sets_watches_and_clears_the_cap() {
    let rig = CapRig::new("cap-closed", FakePowerPlan::laptop());
    let report = rig.engine.close_hardware(std::time::Duration::from_secs(1));
    assert!(report.complete() && rig.engine.is_closed());
    assert_eq!(rig.engine.cpu_cap_state().status, CpuCapStatus::None);
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([3_000; 3]));
    rig.plan.set_caps(BALANCED, [2_600; 3]);
    assert_eq!(rig.engine.check_cpu_cap().len(), 1, "the watch saw the change");
    rig.engine.set_cpu_cap(2_000, WHO).unwrap();
    rig.engine.clear_cpu_cap(WHO).unwrap();
    assert_eq!(rig.plan.caps(BALANCED), Some([2_600; 3]));
    rig.finish();
}

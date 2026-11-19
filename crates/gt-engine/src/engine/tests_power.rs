//! The power limit and the platform power budget through the engine, on
//! fake controls that live in memory: what clients are shown, and applying
//! and reverting both, each on its own, in the fixed order. Which values are
//! accepted is in `tests_power_values`. No hardware is touched.

use std::fs;
use std::sync::mpsc::Receiver;

use gt_core::{ControlId, ControlInfo, TuningSource, TuningState, TuningStatus, TuningValues};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_tuning::{id, rig, start_in, tuning_events};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::events::EngineEvent;
use crate::testing::{identity, Fake, FakeControls};
use crate::tuning::store::{self, Confirmed, Journal, Phase, CONFIRMED_FILE, JOURNAL_FILE};
use crate::tuning::{TuningError, UNVERIFIED_NOTE};

pub(super) const TEMP: ControlId = ControlId::GpuTempLimit;
pub(super) const LIMIT: ControlId = ControlId::PowerLimit;
pub(super) const BUDGET: ControlId = ControlId::PlatformEnvelope;

/// An engine over one GPU, `g0`, whose controls are `controls`, with its
/// data folder in `dir`.
pub(super) struct PowerRig {
    pub dir: PathBuf,
    pub controls: FakeControls,
    pub engine: Engine,
}

/// A set of values that names the power limit, the platform power budget,
/// or both, in milliwatts.
pub(super) fn power(limit: Option<u32>, budget: Option<u32>) -> TuningValues {
    TuningValues { power_limit_mw: limit, platform_envelope_mw: budget, ..TuningValues::default() }
}

/// Both: a power limit and a platform power budget.
pub(super) fn both(limit: u32, budget: u32) -> TuningValues {
    power(Some(limit), Some(budget))
}

/// `g0` on a fake backend whose controls are `controls`.
pub(super) fn controls_gpu(controls: &FakeControls) -> DiscoveredGpu {
    gpu("g0", Fake { name: "fake", controls: Some(controls.clone()), ..Fake::default() })
}

/// A new engine over the same data folder and the same hardware: what a
/// restart of the service comes to.
pub(super) fn power_engine_in(dir: &Path, controls: &FakeControls) -> Engine {
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    start_in(vec![controls_gpu(controls)], store)
}

/// A rig over `controls`.
pub(super) fn power_rig_over(name: &str, controls: FakeControls) -> PowerRig {
    let dir = temp_dir(name);
    let engine = power_engine_in(&dir, &controls);
    PowerRig { dir, controls, engine }
}

/// A rig over what the development laptop reports: a temperature limit of
/// 75 to 87 C, a power limit of 5 to 175 W at 175 W, and a platform power
/// budget of 305 W whose reported minimum (the controller's GPU target) is
/// 175 W.
pub(super) fn power_rig(name: &str) -> PowerRig {
    power_rig_over(name, FakeControls::laptop())
}

impl PowerRig {
    pub(super) fn apply(&self, values: TuningValues) -> Result<gt_core::Applied, TuningError> {
        self.engine.apply(&id(), &values, crate::ApplyLevel::Tune)
    }

    pub(super) fn state(&self) -> TuningState {
        self.engine.tuning_state(&id())
    }

    /// The control `control`, as clients see it now.
    pub(super) fn control(&self, control: ControlId) -> ControlInfo {
        let controls = self.engine.controls(&id()).unwrap();
        let found = controls.into_iter().find(|info| info.id == control);
        found.unwrap_or_else(|| panic!("{control} is listed"))
    }

    pub(super) fn journal(&self) -> Journal {
        store::load_journal(&self.dir, &test_trust()).unwrap()
    }

    pub(super) fn confirmed(&self) -> Confirmed {
        store::load_confirmed(&self.dir, &test_trust()).unwrap()
    }

    /// What the hardware holds: the power limit and the platform budget.
    pub(super) fn held(&self) -> (Option<i64>, Option<i64>) {
        (self.controls.power_limit().current(), self.controls.budget().current())
    }

    /// The writes made since the last look, across the controls, in order.
    pub(super) fn written(&self) -> Vec<(ControlId, i64)> {
        let writes = self.controls.writes();
        self.controls.forget_writes();
        writes
    }

    /// The service is restarted: the engine goes, and a new one comes up
    /// over the same folder and the same hardware.
    pub(super) fn restarted(self) -> PowerRig {
        let PowerRig { dir, controls, engine } = self;
        drop(engine);
        PowerRig { engine: power_engine_in(&dir, &controls), dir, controls }
    }

    pub(super) fn finish(self) {
        drop(self.engine);
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn events_of(events: &Receiver<EngineEvent>) -> Vec<TuningState> {
    tuning_events(events)
}

#[test]
fn the_three_controls_are_shown_with_their_ranges_and_start_unverified() {
    let rig = power_rig("power-controls");
    let controls = rig.engine.controls(&id()).unwrap();
    let ids: Vec<ControlId> = controls.iter().map(|info| info.id).collect();
    assert_eq!(ids, [TEMP, LIMIT, BUDGET], "in the order they are written in");
    for info in &controls {
        assert_eq!(info.state, CapabilityState::Unverified, "{}", info.id);
        assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE), "{}", info.id);
        assert_eq!(info.applied, None);
    }
    let [temp, limit, budget] = &controls[..] else { panic!("three controls") };
    // The temperature limit is as it always was.
    assert_eq!((temp.min, temp.max, temp.step), (Some(75_000), Some(87_000), Some(1_000)));
    assert!(temp.reduce_only);
    // The power limit: from the reported minimum to the factory maximum (a
    // trusted baseline, so the reported one), in whole watts.
    assert!(rig.engine.baseline(&id()).unwrap().is_trusted());
    assert_eq!((limit.min, limit.max, limit.step), (Some(5_000), Some(175_000), Some(1_000)));
    assert_eq!((limit.current, limit.unit), (Some(175_000), gt_core::ControlUnit::Milliwatts));
    assert!(!limit.reduce_only);
    // The budget: from the minimum the backend reports for it (the
    // controller's GPU target) to where it stands.
    assert_eq!((budget.min, budget.max, budget.step), (Some(175_000), Some(305_000), Some(1_000)));
    assert_eq!((budget.current, budget.unit), (Some(305_000), gt_core::ControlUnit::Milliwatts));
    assert!(!budget.reduce_only);
    // Looking wrote nothing, anywhere.
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists() && !rig.dir.join(CONFIRMED_FILE).exists());
    assert_eq!(rig.state(), TuningState::none(id()));
    rig.finish();
}

#[test]
fn a_backend_with_a_temperature_limit_only_has_no_power_controls() {
    // The backend of every earlier build: nothing changes for it.
    let rig = rig("power-none");
    assert_eq!(rig.engine.controls(&id()).unwrap().len(), 1);
    for (values, label) in [
        (power(Some(150_000), None), "the power limit"),
        (power(None, Some(250_000)), "the platform power budget"),
    ] {
        let refused = rig.engine.apply(&id(), &values, crate::ApplyLevel::Tune).unwrap_err();
        assert!(matches!(refused, TuningError::NotAvailable(_)), "{refused:?}");
        let expected = format!("{label} cannot be changed here: this GPU has no such control");
        assert_eq!(refused.to_string(), expected);
    }
    // One value that cannot be applied refuses the whole request.
    let mixed = TuningValues { gpu_temp_limit_mc: Some(80_000), ..power(Some(150_000), None) };
    assert!(matches!(rig.engine.apply(&id(), &mixed, crate::ApplyLevel::Tune), Err(TuningError::NotAvailable(_))));
    assert!(rig.limit.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    rig.finish();
}

#[test]
fn a_machine_without_the_platform_controller_shows_the_reason_as_the_backend_gave_it() {
    let sentence = "this machine has no platform power controller";
    let controls =
        FakeControls::laptop().without(BUDGET, GpuError::not_supported(sentence));
    let rig = power_rig_over("power-no-controller", controls);
    let budget = rig.control(BUDGET);
    assert_eq!(budget.state.reason(), Some(sentence));
    assert_eq!((budget.min, budget.max, budget.step, budget.current), (None, None, None, None));
    assert_eq!(budget.note, None);
    let refused = rig.apply(power(None, Some(250_000))).unwrap_err();
    assert!(matches!(refused, TuningError::NotAvailable(_)), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        format!("the platform power budget cannot be changed here: {sentence}")
    );
    // The power limit has no budget to be under, and is set by itself.
    assert_eq!(rig.control(LIMIT).max, Some(175_000));
    rig.apply(power(Some(150_000), None)).unwrap();
    assert_eq!(rig.controls.writes(), [(LIMIT, 150_000)]);
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, power(Some(175_000), None));
    rig.finish();
}

#[test]
fn both_are_journaled_before_the_first_write_and_confirmed_when_they_read_back() {
    let rig = power_rig("power-apply");
    let seen: Arc<Mutex<Vec<Journal>>> = Arc::default();
    for limit in [rig.controls.power_limit(), rig.controls.budget()] {
        let (dir, record) = (rig.dir.clone(), Arc::clone(&seen));
        // What the journal file holds at the moment each write is called.
        limit.on_write(move |_| {
            record.lock().unwrap().push(store::load_journal(&dir, &test_trust()).unwrap());
        });
    }
    let events = rig.engine.subscribe_events();
    let applied = rig.apply(both(100_000, 200_000)).unwrap();

    // Taken out of the lock: later writes are recorded there as well.
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "one write for each control");
    for at_write in seen.iter() {
        let entry = at_write.entry(&id()).expect("the entry was on disk when the write was called");
        assert_eq!(entry.phase, Phase::Pending);
        assert_eq!(entry.applied, both(100_000, 200_000), "the whole request, before its first write");
        assert_eq!(entry.before, both(175_000, 305_000));
        assert_eq!(entry.source, TuningSource::Manual);
    }
    // Both were written once, read back, and are the controls' first test.
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (BUDGET, 200_000)]);
    assert_eq!(rig.held(), (Some(100_000), Some(200_000)));
    assert_eq!(applied.first_confirmed, [LIMIT, BUDGET]);
    let state = &applied.state;
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(both(100_000, 200_000)), Some(both(175_000, 305_000))));
    assert_eq!(rig.state(), applied.state);
    assert_eq!(events_of(&events), [applied.state.clone()]);
    let journal = rig.journal();
    let entry = journal.entry(&id()).expect("an entry");
    assert_eq!((entry.phase, entry.applied), (Phase::Applied, both(100_000, 200_000)));
    let model = identity("g0", 0x10de, "1.0");
    let (pci, branch) = (model.pci.as_ref(), model.driver.branch.as_deref());
    let confirmed = rig.confirmed();
    assert!(confirmed.holds(pci, branch, LIMIT) && confirmed.holds(pci, branch, BUDGET));
    assert!(!confirmed.holds(pci, branch, TEMP), "it was not written");
    // Both are available from now on and show what is applied; the
    // temperature limit is as it was.
    for (control, value) in [(LIMIT, 100_000), (BUDGET, 200_000)] {
        let info = rig.control(control);
        assert_eq!((info.state, info.note), (CapabilityState::Available, None));
        assert_eq!((info.current, info.applied), (Some(value), Some(value)));
    }
    assert_eq!(rig.control(TEMP).state, CapabilityState::Unverified);

    // On top of it: the first "before" is kept for each control, also for
    // one that joins later, and nothing is confirmed twice.
    let third = TuningValues { gpu_temp_limit_mc: Some(80_000), ..power(Some(90_000), None) };
    let on_top = rig.apply(third).unwrap();
    assert_eq!(on_top.first_confirmed, [TEMP]);
    let all = TuningValues { gpu_temp_limit_mc: Some(80_000), ..both(90_000, 200_000) };
    let before = TuningValues { gpu_temp_limit_mc: Some(87_000), ..both(175_000, 305_000) };
    assert_eq!((on_top.state.applied, on_top.state.before), (Some(all), Some(before)));
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, before);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.controls.temp_limit().current(), Some(87_000));
    rig.finish();
}

#[test]
fn every_apply_and_every_put_back_writes_in_the_fixed_order() {
    let rig = power_rig("power-order");
    // Lowering both, and putting both back up by an apply: the power limit
    // first either way.
    rig.apply(both(100_000, 180_000)).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 100_000), (BUDGET, 180_000)]);
    rig.apply(both(175_000, 305_000)).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    // One going up while the other comes down, both ways round.
    rig.apply(both(120_000, 250_000)).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 120_000), (BUDGET, 250_000)]);
    rig.apply(both(170_000, 200_000)).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 170_000), (BUDGET, 200_000)]);
    // Only one named: one write.
    rig.apply(power(Some(150_000), None)).unwrap();
    assert_eq!(rig.written(), [(LIMIT, 150_000)]);
    rig.apply(power(None, Some(250_000))).unwrap();
    assert_eq!(rig.written(), [(BUDGET, 250_000)]);
    // All three: the temperature limit first.
    let all = TuningValues { gpu_temp_limit_mc: Some(80_000), ..both(100_000, 180_000) };
    rig.apply(all).unwrap();
    assert_eq!(rig.written(), [(TEMP, 80_000), (LIMIT, 100_000), (BUDGET, 180_000)]);
    let up = TuningValues { gpu_temp_limit_mc: Some(82_000), ..both(110_000, 200_000) };
    rig.apply(up).unwrap();
    assert_eq!(rig.written(), [(TEMP, 82_000), (LIMIT, 110_000), (BUDGET, 200_000)]);
    // A revert puts all three back in the same order.
    let reverted = rig.engine.revert(&id()).unwrap();
    let before = TuningValues { gpu_temp_limit_mc: Some(87_000), ..both(175_000, 305_000) };
    assert_eq!(reverted.restored, before);
    assert_eq!(rig.written(), [(TEMP, 87_000), (LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.state(), TuningState::none(id()));
    rig.finish();
}

#[test]
fn a_power_limit_that_reads_back_differently_is_put_back_and_said_with_both_numbers() {
    let rig = power_rig("power-mismatch");
    let events = rig.engine.subscribe_events();
    rig.controls.power_limit().next_write_lands_on(120_000);
    let error = rig.apply(power(Some(100_000), None)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let text = "the power limit was written as 100.0 W but reads back as 120.0 W; it was put back \
                and nothing stays applied";
    assert_eq!(error.to_string(), text);
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (LIMIT, 175_000)], "written back");
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    // Nothing stays applied, and the incident says what happened.
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.clone().expect("the failure is recorded");
    assert_eq!((incident.kind, incident.detail.as_str()), (gt_core::IncidentKind::ApplyFailed, text));
    assert!(rig.journal().entries.is_empty());
    assert_eq!(events_of(&events), [state]);
    // A write that did not read back confirms nothing, and the control is
    // read-only for the rest of this run.
    assert!(rig.confirmed().writes.is_empty());
    let limit = rig.control(LIMIT);
    assert_eq!(limit.state, CapabilityState::ReadOnly);
    let note = limit.note.expect("the reason");
    assert!(note.contains("failed earlier in this run") && note.contains(text), "{note}");
    let again = rig.apply(power(Some(150_000), None)).unwrap_err();
    assert!(matches!(again, TuningError::NotAvailable(_)), "{again:?}");
    assert!(again.to_string().starts_with("the power limit cannot be changed here: "));
    // The other controls are not held back by it.
    assert_eq!(rig.control(BUDGET).state, CapabilityState::Unverified);
    rig.apply(power(None, Some(250_000))).unwrap();
    rig.engine.revert(&id()).unwrap();
    // A new run of the service starts with a clean slate.
    let rig = rig.restarted();
    assert_eq!(rig.control(LIMIT).state, CapabilityState::Unverified);
    rig.finish();
}

#[test]
fn a_driver_that_ignores_the_write_of_a_power_limit_is_a_mismatch_too() {
    let rig = power_rig("power-ignored");
    rig.controls.power_limit().ignore_next_writes(1);
    let error = rig.apply(both(100_000, 200_000)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the power limit was written as 100.0 W but reads back as 175.0 W; it was put back and \
         nothing stays applied"
    );
    // The limit goes first; the budget was never written, and nothing had
    // to be written back.
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.control(LIMIT).state, CapabilityState::ReadOnly);
    assert_eq!(rig.control(BUDGET).state, CapabilityState::Unverified, "it was not the one that failed");
    rig.finish();
}

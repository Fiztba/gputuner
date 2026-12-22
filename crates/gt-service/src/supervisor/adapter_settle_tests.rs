//! What the engine of the discovery after a display adapter came back does
//! with what the closed one left: an applied value gone with the driver is
//! dropped, a limit above the factory maximum is set aside and its profile
//! is suspect, and the hold waits until three seconds (here: a moment)
//! after the arrival. Then a stop of the service while the engine is
//! closed, which neither hangs nor writes. On engines over the engine
//! crate's fake backend, whose controls live in memory; the data folder is
//! a fresh folder under the system temp directory. No hardware is touched,
//! and no registry value is created, changed or deleted anywhere.

use std::fs;
use std::sync::Mutex;

use gt_core::{GpuId, IncidentKind, ProfileDraft, ProfileState, TuningValues};
use gt_engine::testing::FakeControls;
use gt_engine::ApplyLevel;
use gt_platform::adapter_watch::AdapterEvent::{Arrived, Stopping};

use super::adapter_tests::{adapter_of, quiet};
use super::tests::Rig;
use super::*;
use crate::applied::{look, settle_at_stop, Stopping as WhyStopping};
use crate::testing::{
    limit_mc, raised_engine, temp_dir, tuning_engine, unique_gpu, wait_for, HandWatcher,
};
use gt_engine::testing::FakeLimit;

/// A GPU of its own with its adapter, a watcher over that adapter, and the
/// data folder the engines share.
struct Folder {
    dir: std::path::PathBuf,
    gpu: String,
    adapter: String,
    watcher: Arc<HandWatcher>,
}

impl Folder {
    fn new(tag: &str) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        let adapter = format!(r"PCI\VEN_10DE&DEV_1234\{gpu}");
        let watcher = HandWatcher::new(vec![adapter_of(&adapter)]);
        Self { dir, gpu, adapter, watcher }
    }

    fn id(&self) -> GpuId {
        GpuId::new(&self.gpu)
    }

    fn fire(&self, event: gt_platform::adapter_watch::AdapterEvent) {
        assert!(self.watcher.fire(event, Some(&self.adapter)));
    }

    /// Restarts the adapter: the stop, then the arrival, and waits for the
    /// engine that replaces `before`.
    fn restart(&self, rig: &Rig, before: &Arc<Engine>, reload: impl FnOnce()) -> Arc<Engine> {
        self.fire(Stopping);
        assert!(before.is_closed());
        // While it is closed, the watch's look finds nothing gone.
        assert_eq!(rig.slot.change_hardware(|| look(before)), Ok(0));
        reload();
        self.fire(Arrived);
        wait_for("the new engine", || rig.slot.get().is_some_and(|e| !Arc::ptr_eq(&e, before)));
        rig.slot.get().unwrap()
    }

    fn tidy(self, rig: Rig) {
        rig.end();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn power(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

#[test]
fn an_applied_value_that_went_with_the_driver_is_dropped_by_the_new_engine() {
    let folder = Folder::new("adapter-dropped");
    let limit = FakeLimit::laptop();
    let rig = {
        let (dir, gpu, limit) = (folder.dir.clone(), folder.gpu.clone(), limit.clone());
        Rig::start_watched(quiet(), folder.watcher.clone(), move || Ok(tuning_engine(&dir, &gpu, &limit)))
    };
    wait_for("the engine", || rig.slot.get().is_some());
    // The watch is started once the engine is in use.
    wait_for("the watch", || folder.watcher.live() == 1);
    let first = rig.slot.get().unwrap();
    first.apply(&folder.id(), &limit_mc(80_000), ApplyLevel::Tune).unwrap();
    // The driver goes and comes back at its default.
    let second = folder.restart(&rig, &first, || limit.set_current(87_000));
    assert_eq!(rig.slot.change_hardware(|| look(&second)), Ok(1));
    let state = second.tuning_state(&folder.id());
    let incident = state.last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::Dropped, "{incident:?}");
    let lines = log::capture::containing(&format!("tuning: what was applied to GPU {} is gone", folder.gpu));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(limit.writes(), [80_000], "nothing was written after the apply");
    folder.tidy(rig);
}

#[test]
fn a_raised_limit_that_went_with_the_driver_is_set_aside_and_its_profile_is_suspect() {
    let folder = Folder::new("adapter-raised");
    let controls = FakeControls::laptop();
    controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
    let rig = {
        let (dir, gpu, controls) = (folder.dir.clone(), folder.gpu.clone(), controls.clone());
        Rig::start_watched(quiet(), folder.watcher.clone(), move || {
            Ok(raised_engine(&dir, &gpu, &controls, (175_000, 200_000)))
        })
    };
    wait_for("the engine", || rig.slot.get().is_some());
    // The watch is started once the engine is in use.
    wait_for("the watch", || folder.watcher.live() == 1);
    let first = rig.slot.get().unwrap();
    let draft = ProfileDraft {
        id: None,
        name: "Raised".into(),
        gpu: Some(folder.id()),
        values: power(190_000),
        automatic: gt_core::Automatic::NONE,
    };
    let raised = first.put_profile_as(&draft, ApplyLevel::Override).unwrap();
    first.apply_profile(&folder.id(), &raised.id, ApplyLevel::Override).unwrap();
    let (kept, _) = first.keep(&folder.id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    let second =
        folder.restart(&rig, &first, || controls.power_limit().set_current(150_000));
    assert_eq!(rig.slot.change_hardware(|| look(&second)), Ok(1));
    let incident = second.tuning_state(&folder.id()).last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SetAside, "{incident:?}");
    let profile = second.profiles().into_iter().find(|p| p.id == raised.id).unwrap();
    assert_eq!(profile.state, ProfileState::Suspect);
    folder.tidy(rig);
}

#[test]
fn the_hold_of_the_new_engine_waits_until_the_moment_after_the_arrival() {
    let folder = Folder::new("adapter-hold");
    let controls = FakeControls::laptop();
    controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let rig = {
        let (dir, gpu, controls) = (folder.dir.clone(), folder.gpu.clone(), controls.clone());
        let starts = Arc::clone(&starts);
        let timing = Timing { settle_after_arrival: Duration::from_millis(600), ..quiet() };
        Rig::start_watched(timing, folder.watcher.clone(), move || {
            starts.lock().unwrap().push(Instant::now());
            Ok(raised_engine(&dir, &gpu, &controls, (175_000, 200_000)))
        })
    };
    wait_for("the engine", || rig.slot.get().is_some());
    // The watch is started once the engine is in use.
    wait_for("the watch", || folder.watcher.live() == 1);
    let first = rig.slot.get().unwrap();
    assert!(controls.power_limit().writes().is_empty(), "nothing to hold at the start");
    let writes = Arc::new(Mutex::new(Vec::new()));
    {
        let writes = Arc::clone(&writes);
        controls.power_limit().on_write(move |mw| writes.lock().unwrap().push((Instant::now(), mw)));
    }
    folder.fire(Stopping);
    // The driver loads again with the raised maximum in force, and the
    // policy holds no limit of its own: the power limit reads 200 W.
    controls.power_limit().set_current(200_000);
    let arrived = Instant::now();
    folder.fire(Arrived);
    wait_for("the new engine", || rig.slot.get().is_some_and(|e| !Arc::ptr_eq(&e, &first)));
    let started = starts.lock().unwrap()[1];
    assert!(started - arrived < Duration::from_millis(300), "discovery at once");
    let writes = writes.lock().unwrap().clone();
    assert_eq!(writes.iter().map(|(_, mw)| *mw).collect::<Vec<_>>(), [175_000], "held once");
    let held_after = writes[0].0 - arrived;
    assert!(held_after >= Duration::from_millis(600), "held {held_after:?} after the arrival");
    folder.tidy(rig);
}

#[test]
fn a_stop_of_the_service_while_the_engine_is_closed_writes_nothing() {
    let folder = Folder::new("adapter-stop");
    let limit = FakeLimit::laptop();
    let slot = Arc::new(EngineSlot::new());
    let (engine, _) = slot.install(tuning_engine(&folder.dir, &folder.gpu, &limit));
    engine.apply(&folder.id(), &limit_mc(80_000), ApplyLevel::Tune).unwrap();
    engine.close_hardware(Duration::from_secs(3));
    let begun = Instant::now();
    settle_at_stop(&slot, WhyStopping::Requested);
    assert!(begun.elapsed() < Duration::from_secs(1));
    assert_eq!(limit.writes(), [80_000], "nothing was put back");
    let line = log::capture::containing(&format!("what is applied to GPU {} (gpu_temp_limit 80.0 C) is not put back", folder.gpu));
    assert_eq!(line.len(), 1, "{line:?}");
    let journal = gt_engine::tuning::store::load_journal(&folder.dir, &crate::testing::test_trust()).unwrap();
    assert!(journal.entry(&folder.id()).is_some(), "the entry stays for the next start");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop((slot.take(), engine));
    let _ = fs::remove_dir_all(&folder.dir);
}

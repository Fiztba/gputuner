//! A graphics driver that comes up after the service: a GPU that the first
//! discovery could not find is taken in, when its adapter's arrival is told
//! and when it is not; an adapter this app cannot read is not looked for
//! without end; and a client's search is not cut off for it. On engines
//! that touch no hardware, over a watch the test drives.

use std::sync::atomic::AtomicU32;

use gt_core::search::SearchGoal;
use gt_core::GpuId;
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{identity, Fake as EngineFake, FakeControls, FakeCurve};
use gt_engine::{BaselineStore, JournalFinding, SamplerConfig};
use gt_platform::adapter_watch::AdapterEvent::{Arrived, Stopping};
use gt_platform::devices::DisplayAdapter;

use super::adapter_tests::quiet;
use super::tests::Rig;
use super::*;
use crate::testing::{
    adapter_at, discovery_of, engine_with_gpus, temp_dir, test_trust, unique_gpu, wait_for, HandWatcher,
    OnAcDischarging,
};

/// Repeats after a fifth of a second, so that a test sees every one of them
/// and an arrival is told first.
fn soon() -> Timing {
    Timing { retry: |_| Duration::from_millis(200), ..quiet() }
}

fn gpu(id: &str, vendor: u16) -> DiscoveredGpu {
    DiscoveredGpu {
        identity: identity(id, vendor, "1.0"),
        backend: Guarded::new(Box::new(EngineFake { name: "fake", ..EngineFake::default() })),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

fn adapter(id: &str, bus: u8, vendor: u16) -> DisplayAdapter {
    adapter_at(id, bus, identity("x", vendor, "1.0").pci)
}

/// A machine with two adapters: one whose GPU every discovery finds, and
/// one whose GPU is found from the discovery `found_from` on (the first is
/// 0).
struct Machine {
    late: String,
    watcher: Arc<HandWatcher>,
    starts: Arc<AtomicU32>,
    rig: Rig,
}

impl Machine {
    fn new(tag: &str, timing: Timing, found_from: u32, interface: bool) -> Self {
        let (first, second) = (unique_gpu(tag), unique_gpu(tag));
        let late = format!(r"PCI\VEN_10DE&DEV_1234\{second}");
        let there = format!(r"PCI\VEN_8086&DEV_1234\{first}");
        // An adapter that is no PCI device is never looked for.
        let other = r"ROOT\DISPLAY\0000";
        let present =
            vec![adapter(&there, 0, 0x8086), adapter(&late, 1, 0x10de), adapter_at(other, 9, None)];
        let watcher = HandWatcher::new(present);
        watcher.set_interface(&there, true);
        watcher.set_interface(other, true);
        watcher.set_interface(&late, interface);
        let starts = Arc::new(AtomicU32::new(0));
        let started = Arc::clone(&starts);
        let rig = Rig::start_watched(timing, watcher.clone(), move || {
            let mut found = vec![gpu(&first, 0x8086)];
            if started.fetch_add(1, Ordering::SeqCst) >= found_from {
                found.push(gpu(&second, 0x10de));
            }
            Ok(engine_with_gpus(found))
        });
        wait_for("the watch", || watcher.live() == 1);
        Self { late, watcher, starts, rig }
    }

    fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }

    fn gpus(&self) -> usize {
        self.rig.slot.get().expect("an engine in use").system().gpus.len()
    }

    fn lines(&self, part: &str) -> usize {
        let mine = log::capture::containing(&self.late);
        mine.iter().filter(|line| line.contains(part)).count()
    }
}

#[test]
fn a_gpu_whose_driver_comes_up_later_is_taken_in_at_its_arrival() {
    let machine = Machine::new("late-told", quiet(), 1, false);
    let first = machine.rig.slot.get().unwrap();
    assert_eq!((machine.gpus(), first.degraded()), (1, None));
    machine.watcher.set_interface(&machine.late, true);
    machine.watcher.fire(Arrived, Some(&machine.late));
    wait_for("the GPU", || machine.gpus() == 2);
    wait_for("the new watch", || machine.watcher.started().len() == 2);
    assert_eq!(machine.watcher.started()[1].len(), 2, "the watch is over both adapters");
    wait_for("the old sampler to stop", || first.last_pass_age().is_none());
    assert_eq!((machine.starts(), machine.rig.sessions.epoch()), (2, 1));
    // Nothing is left to look for.
    assert_eq!(machine.lines("no GPU was found for the display adapter"), 0);
    machine.rig.end();
}

#[test]
fn it_is_taken_in_as_well_when_nothing_told_of_its_arrival() {
    // Its driver came up between the first discovery and the watch, and its
    // library answers one discovery later still.
    let machine = Machine::new("late-untold", soon(), 2, true);
    wait_for("the GPU", || machine.gpus() == 2);
    assert_eq!((machine.starts(), machine.rig.sessions.epoch()), (3, 1));
    thread::sleep(Duration::from_millis(600));
    assert_eq!(machine.starts(), 3, "nothing is left to look for");
    assert_eq!(machine.lines("discovery will be repeated: no GPU was found"), 1);
    machine.rig.end();
}

#[test]
fn an_adapter_no_gpu_is_found_for_is_looked_for_three_times_and_again_at_an_arrival() {
    let machine = Machine::new("late-never", soon(), u32::MAX, true);
    let engine = machine.rig.slot.get().unwrap();
    wait_for("the last repeat", || machine.starts() == 4);
    thread::sleep(Duration::from_millis(600));
    assert_eq!((machine.starts(), machine.rig.sessions.epoch()), (4, 0));
    assert!(Arc::ptr_eq(&engine, &machine.rig.slot.get().unwrap()), "no client was disconnected");
    assert_eq!(machine.lines("discovery will be repeated: no GPU was found"), 1);
    assert_eq!(machine.lines("discovery runs again when a display adapter arrives"), 1);
    machine.watcher.fire(Arrived, Some(&machine.late));
    wait_for("three more after it", || machine.starts() == 8);
    thread::sleep(Duration::from_millis(600));
    assert_eq!(machine.starts(), 8);
    machine.rig.end();
}

#[test]
fn an_adapter_without_its_drivers_interface_is_not_looked_for() {
    let machine = Machine::new("late-off", soon(), 1, false);
    thread::sleep(Duration::from_millis(600));
    assert_eq!((machine.starts(), machine.gpus()), (1, 1));
    machine.rig.end();
}

/// A machine whose first GPU is being searched when the adapter of its
/// second, which every discovery but the first finds, arrives.
struct Searched {
    ids: [String; 2],
    watcher: Arc<HandWatcher>,
    starts: Arc<AtomicU32>,
    engine: Arc<Engine>,
    dir: std::path::PathBuf,
    rig: Rig,
}

impl Searched {
    fn new(tag: &str) -> Self {
        let (dir, tag) = (temp_dir(tag), unique_gpu(tag));
        let (searched, second) = (format!("{tag}-a"), format!("{tag}-b"));
        let ids =
            [format!(r"PCI\VEN_10DE&DEV_1234\{searched}"), format!(r"PCI\VEN_8086&DEV_1234\{second}")];
        let watcher = HandWatcher::new(vec![adapter(&ids[0], 1, 0x10de), adapter(&ids[1], 0, 0x8086)]);
        let (starts, folder, id) = (Arc::new(AtomicU32::new(0)), dir.clone(), searched.clone());
        let started = Arc::clone(&starts);
        let rig = Rig::start_watched(quiet(), watcher.clone(), move || {
            let fake = EngineFake {
                name: "fake",
                controls: Some(FakeControls::laptop()),
                curve: Some(FakeCurve::laptop()),
                ..EngineFake::default()
            };
            let mut found =
                vec![DiscoveredGpu { backend: Guarded::new(Box::new(fake)), ..gpu(&id, 0x10de) }];
            if started.fetch_add(1, Ordering::SeqCst) > 0 {
                found.push(gpu(&second, 0x8086));
            }
            let store = BaselineStore::Dir { dir: folder.clone(), trust: test_trust() };
            let (journal, config) = (JournalFinding::default(), SamplerConfig::new(250).counting(5_000));
            Engine::start_with(discovery_of(found), store, journal, config, Arc::new(OnAcDischarging))
        });
        wait_for("the watch", || watcher.live() == 1);
        let engine = rig.slot.get().unwrap();
        let gpu_id = GpuId::new(searched.as_str());
        wait_for("some samples", || engine.history(&gpu_id, None, 9).len() >= 3);
        engine.start_search(&gpu_id, SearchGoal::Faster, "1", false).unwrap();
        watcher.set_interface(&ids[1], true);
        watcher.fire(Arrived, Some(&ids[1]));
        thread::sleep(Duration::from_millis(500));
        let this = Self { ids, watcher, starts, engine, dir, rig };
        assert_eq!((this.starts(), this.rig.sessions.epoch()), (1, 0));
        assert!(this.engine.search_under_way() && !this.engine.is_closed());
        this
    }

    fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }

    /// Both GPUs are in use after one more discovery.
    fn taken_in(self) {
        let gpus = || self.rig.slot.get().map(|engine| engine.system().gpus.len());
        wait_for("the GPU", || gpus() == Some(2));
        assert_eq!((self.starts(), self.rig.sessions.epoch()), (2, 1));
        drop(self.engine);
        self.rig.end();
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn a_search_under_way_is_not_cut_off_for_it() {
    let machine = Searched::new("late-search");
    machine.engine.cancel_search("the test").unwrap();
    machine.taken_in();
}

#[test]
fn a_discovery_held_back_is_not_made_while_a_driver_goes() {
    let machine = Searched::new("late-held");
    // The searched GPU's own adapter restarts: its return brings the
    // discovery, and nothing opens the vendor's libraries before.
    machine.watcher.fire(Stopping, Some(&machine.ids[0]));
    thread::sleep(Duration::from_millis(500));
    assert!(machine.engine.is_closed());
    assert_eq!(machine.starts(), 1);
    machine.watcher.fire(Arrived, Some(&machine.ids[0]));
    machine.taken_in();
}

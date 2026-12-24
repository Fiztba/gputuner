//! The supervisor with the watch over display adapters, its events driven
//! by hand ([`HandWatcher`]): a stop of the adapter closes the engine within
//! the limit, its arrival brings a discovery at once whose engine replaces
//! the closed one, the watch follows the engine in use, and the cases
//! around it (no warning, a stop that did not happen, two restarts in a row,
//! an event while a discovery runs, a watch that cannot be started). On
//! engines that touch no hardware; nothing asks Windows anything.

use std::sync::atomic::AtomicU32;

use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{identity, Fake as EngineFake, FakeClose};
use gt_platform::adapter_watch::AdapterEvent::{Arrived, Gone, StopCancelled, Stopping};

use super::tests::{fast, Rig};
use super::*;
use crate::testing::{adapter_at, engine_with_gpus, unique_gpu, wait_for, Gate, HandWatcher};

/// A GPU `id` on the engine crate's fake backend, whose closing is `close`;
/// its PCI ids are those of [`adapter_of`].
pub(crate) fn closable_gpu(id: &str, close: &FakeClose) -> DiscoveredGpu {
    let backend = EngineFake { name: "fake", close: Some(close.clone()), ..EngineFake::default() };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

/// The present display adapter behind [`closable_gpu`].
pub(crate) fn adapter_of(instance_id: &str) -> gt_platform::devices::DisplayAdapter {
    adapter_at(instance_id, 1, identity("x", 0x10de, "1.0").pci)
}

/// What a test shares with the rig: the GPU's id, which every line about
/// this test's engines names, its adapter, the closing of its backends,
/// the watcher, and how many engines were started.
pub(super) struct Scene {
    pub(super) gpu: String,
    pub(super) adapter: String,
    pub(super) close: FakeClose,
    pub(super) watcher: Arc<HandWatcher>,
    pub(super) starts: Arc<AtomicU32>,
}

impl Scene {
    pub(super) fn new(tag: &str) -> Self {
        let gpu = unique_gpu(tag);
        let adapter = format!(r"PCI\VEN_10DE&DEV_1234\{gpu}");
        let watcher = HandWatcher::new(vec![adapter_of(&adapter)]);
        let (close, starts) = (FakeClose::closing(), Arc::new(AtomicU32::new(0)));
        Self { gpu, adapter, close, watcher, starts }
    }

    /// A rig whose every discovery finds this scene's GPU, whole.
    pub(super) fn rig(&self, timing: Timing) -> Rig {
        let (gpu, close, starts) = (self.gpu.clone(), self.close.clone(), Arc::clone(&self.starts));
        Rig::start_watched(timing, self.watcher.clone(), move || {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(engine_with_gpus(vec![closable_gpu(&gpu, &close)]))
        })
    }

    pub(super) fn fire(&self, event: gt_platform::adapter_watch::AdapterEvent) {
        assert!(self.watcher.fire(event, Some(&self.adapter)), "no watch was started");
    }

    pub(super) fn lines(&self, part: &str) -> Vec<String> {
        let mine = log::capture::containing(&self.adapter);
        mine.into_iter().filter(|line| line.contains(part)).collect()
    }

    pub(super) fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }
}

/// Timing whose repeats never come by themselves within a test, and whose
/// wait after an arrival is short.
pub(super) fn quiet() -> Timing {
    Timing {
        retry: |_| Duration::from_secs(3_600),
        settle_after_arrival: Duration::from_millis(50),
        ..fast()
    }
}

fn in_use(rig: &Rig) -> Arc<Engine> {
    rig.slot.get().expect("an engine in use")
}

#[test]
fn the_watch_starts_with_the_engine_over_its_adapters_and_says_what_windows_asks_about() {
    let scene = Scene::new("watch-start");
    scene.watcher.make_late("someone else's adapter", "access denied");
    let rig = scene.rig(quiet());
    wait_for("the watch", || scene.watcher.live() == 1);
    assert_eq!(scene.watcher.started(), [vec![scene.adapter.clone()]]);
    assert_eq!(scene.lines("watching the display adapters of the engine's GPUs: ").len(), 1);
    let asked = scene.lines("Windows asks the service before it stops the display adapter");
    assert_eq!(asked.len(), 1, "{asked:?}");
    rig.end();
    // The supervisor's thread drops the watch when it ends.
    assert_eq!((scene.watcher.live(), scene.watcher.dropped_on()), (0, vec!["gt-supervisor".to_owned()]));
}

#[test]
fn stopping_closes_the_engine_within_the_limit_and_returns_whatever_happened() {
    let scene = Scene::new("watch-stopping");
    let rig = scene.rig(Timing { adapter_close: Duration::from_millis(400), ..quiet() });
    wait_for("the watch", || scene.watcher.live() == 1);
    let engine = in_use(&rig);
    let begun = Instant::now();
    scene.fire(Stopping);
    assert!(begun.elapsed() < Duration::from_millis(400), "{:?}", begun.elapsed());
    assert!(engine.is_closed());
    assert_eq!(scene.close.calls().len(), 1);
    assert!(scene.close.calls()[0] <= Duration::from_millis(400));
    let closed = scene.lines("is about to stop the display adapter");
    assert!(closed[0].contains(&format!("the engine in use was closed (closed: {} (fake); it took ", scene.gpu)), "{closed:?}");
    assert_eq!(scene.lines("the service has answered Windows about").len(), 1);
    // Closed, the engine stays in use: nothing replaces it until the adapter
    // is back, however long that takes.
    thread::sleep(Duration::from_millis(200));
    assert!(Arc::ptr_eq(&in_use(&rig), &engine));
    assert_eq!(scene.starts(), 1);

    rig.end();

    // A call in flight that does not end: the handler returns all the same,
    // and says the service may not survive.
    let scene = Scene::new("watch-stopping-late");
    scene.close.refuse(true);
    let rig = scene.rig(Timing { adapter_close: Duration::from_millis(400), ..quiet() });
    wait_for("the watch", || scene.watcher.live() == 1);
    let begun = Instant::now();
    scene.fire(Stopping);
    assert!(begun.elapsed() < Duration::from_millis(400), "{:?}", begun.elapsed());
    assert!(in_use(&rig).is_closed(), "closed whatever the backends answer");
    let late = scene.lines("so the service may not survive this restart");
    assert_eq!(late.len(), 1, "{late:?}");
    assert!(late[0].contains("did not close in time"), "{late:?}");
    rig.end();
}

#[test]
fn an_arrival_brings_a_discovery_at_once_and_its_engine_replaces_the_closed_one() {
    let scene = Scene::new("watch-arrival");
    let rig = scene.rig(quiet());
    wait_for("the watch", || scene.watcher.live() == 1);
    let first = in_use(&rig);
    scene.fire(Stopping);
    let begun = Instant::now();
    scene.fire(Arrived);
    wait_for("the second discovery", || scene.starts() == 2);
    assert!(begun.elapsed() < Duration::from_secs(1), "at once: {:?}", begun.elapsed());
    wait_for("the new engine", || !Arc::ptr_eq(&in_use(&rig), &first));
    let second = in_use(&rig);
    assert!(!second.is_closed() && first.is_closed());
    // The closed engine was retired, and the clients told to read again.
    wait_for("the old sampler to stop", || first.last_pass_age().is_none());
    assert_eq!(rig.sessions.epoch(), 1);
    // The watch follows the engine: a new one, the old dropped on the
    // supervisor's thread, never on the handler's.
    wait_for("the new watch", || scene.watcher.started().len() == 2);
    assert_eq!(scene.watcher.live(), 1);
    assert_eq!(scene.watcher.dropped_on(), ["gt-supervisor"]);
    let replaced = log::capture::containing(&format!("before: 1 GPU, complete, closed while a display adapter restarts"));
    assert!(!replaced.is_empty());
    assert_eq!(scene.lines("is there; hardware discovery runs now").len(), 1);
    // Nothing more: the new engine is whole.
    thread::sleep(Duration::from_millis(200));
    assert_eq!(scene.starts(), 2);
    rig.end();
}

#[test]
fn gone_without_a_warning_closes_the_engine_then_and_says_it_was_too_late() {
    let scene = Scene::new("watch-gone");
    let rig = scene.rig(quiet());
    wait_for("the watch", || scene.watcher.live() == 1);
    let engine = in_use(&rig);
    scene.fire(Gone);
    assert!(engine.is_closed());
    let late = scene.lines("Windows did not warn the service before: the engine in use was closed only now, too late to be sure");
    assert_eq!(late.len(), 1, "{late:?}");
    // Gone after a warning: nothing to close any more.
    scene.fire(Gone);
    assert_eq!(scene.lines("the engine in use was closed before it went").len(), 1);
    assert_eq!(scene.close.calls().len(), 1);
    // An adapter the engine does not use goes: nothing is done.
    assert!(scene.watcher.fire(Gone, Some(r"PCI\VEN_8086&DEV_0001\other")));
    scene.fire(Arrived);
    wait_for("the new engine", || !Arc::ptr_eq(&in_use(&rig), &engine));
    rig.end();
}

#[test]
fn a_stop_that_did_not_happen_brings_a_discovery_too() {
    let scene = Scene::new("watch-cancelled");
    let rig = scene.rig(quiet());
    wait_for("the watch", || scene.watcher.live() == 1);
    let first = in_use(&rig);
    scene.fire(Stopping);
    scene.fire(StopCancelled);
    wait_for("the new engine", || !Arc::ptr_eq(&in_use(&rig), &first));
    assert!(!in_use(&rig).is_closed());
    assert_eq!(scene.lines("did not stop the display adapter").len(), 1);
    rig.end();
}

#[test]
fn two_restarts_in_a_row_each_close_and_replace_the_engine() {
    let scene = Scene::new("watch-twice");
    let rig = scene.rig(quiet());
    wait_for("the watch", || scene.watcher.live() == 1);
    let mut engines = vec![in_use(&rig)];
    for round in 1..=2 {
        scene.fire(Stopping);
        scene.fire(Arrived);
        wait_for("the next engine", || !Arc::ptr_eq(&in_use(&rig), &engines[round - 1]));
        engines.push(in_use(&rig));
        wait_for("the next watch", || scene.watcher.started().len() == round + 1);
    }
    assert!(engines[0].is_closed() && engines[1].is_closed() && !engines[2].is_closed());
    assert_eq!((scene.starts(), rig.sessions.epoch()), (3, 2));
    assert_eq!(scene.watcher.live(), 1);
    assert_eq!(scene.close.calls().len(), 2);
    rig.end();
}

#[test]
fn an_event_while_a_discovery_runs_is_run_once_more_and_a_starting_engine_is_closed() {
    let scene = Scene::new("watch-running");
    let gate = Gate::new();
    let (gpu, close, starts, held) =
        (scene.gpu.clone(), scene.close.clone(), Arc::clone(&scene.starts), gate.clone());
    let timing = Timing { adapter_close: Duration::from_secs(2), ..quiet() };
    let rig = Rig::start_watched(timing, scene.watcher.clone(), move || {
        // The second discovery opens its libraries slowly.
        if starts.fetch_add(1, Ordering::SeqCst) == 1 {
            held.wait();
        }
        Ok(engine_with_gpus(vec![closable_gpu(&gpu, &close)]))
    });
    wait_for("the watch", || scene.watcher.live() == 1);
    let first = in_use(&rig);
    scene.fire(Stopping);
    scene.fire(Arrived);
    wait_for("the second discovery to be opening its libraries", || gate.reached());
    // Windows stops the adapter again meanwhile: the handler waits for the
    // engine that is starting, and closes it as well.
    let stopping = {
        let (watcher, adapter) = (scene.watcher.clone(), scene.adapter.clone());
        thread::spawn(move || watcher.fire(Stopping, Some(&adapter)))
    };
    thread::sleep(Duration::from_millis(100));
    assert!(!stopping.is_finished(), "the handler did not wait for the engine being started");
    gate.open();
    assert!(stopping.join().unwrap());
    // Closed by the handler, or by the discovery itself as soon as it saw
    // that an adapter was stopped while it started: whichever came first.
    // The discovery writes its line after its close, on its own thread: the
    // handler, which found the engine closed and had nothing to say, may
    // have answered before that line is there (seen once under load,
    // 2026-12-02), so the line is waited for.
    let closed_as_well = |line: &&String| {
        line.contains("an engine a hardware discovery had just started was closed as well")
            || line.contains("was stopped while a hardware discovery started its engine")
    };
    let lines = || log::capture::containing(&scene.gpu).iter().filter(closed_as_well).count();
    wait_for("the line of the starting engine's close", || lines() >= 1);
    let mine = log::capture::containing(&scene.gpu);
    assert_eq!(mine.iter().filter(closed_as_well).count(), 1, "{mine:?}");
    // That engine is closed and replaces nothing; the arrival brings the
    // third, which does.
    thread::sleep(Duration::from_millis(100));
    assert!(Arc::ptr_eq(&in_use(&rig), &first));
    scene.fire(Arrived);
    wait_for("the third engine", || !Arc::ptr_eq(&in_use(&rig), &first));
    assert!(!in_use(&rig).is_closed());
    assert_eq!(scene.starts(), 3);

    // Two arrivals while one discovery runs: one more after it, not two.
    let before = scene.starts();
    let engine = in_use(&rig);
    scene.fire(Stopping);
    scene.fire(Arrived);
    scene.fire(Arrived);
    scene.fire(Arrived);
    wait_for("the next engine", || !Arc::ptr_eq(&in_use(&rig), &engine));
    thread::sleep(Duration::from_millis(300));
    assert!(scene.starts() - before <= 2, "{} discoveries", scene.starts() - before);
    rig.end();
}

#[test]
fn a_watch_that_cannot_be_started_is_a_line_in_the_log_and_nothing_more() {
    let gpu = unique_gpu("watch-refused");
    let close = FakeClose::closing();
    let rig = Rig::start_watched(quiet(), HandWatcher::refusing(), {
        let gpu = gpu.clone();
        move || Ok(engine_with_gpus(vec![closable_gpu(&gpu, &close)]))
    });
    wait_for("the engine", || rig.slot.get().is_some());
    wait_for("the line", || {
        !log::capture::containing("the watch over the display adapters could not be started").is_empty()
    });
    assert!(!rig.stop.is_set());
    assert!(!in_use(&rig).is_closed());
    rig.end();
}

#[test]
fn a_closed_engine_is_worse_than_any_open_one() {
    let quality = |closed: bool, degraded: bool, gpus: usize| Quality {
        degraded,
        gpus,
        fallbacks: 0,
        lacking: 0,
        closed,
    };
    // Any open engine replaces a closed one, even one that found less.
    for new in [quality(false, false, 1), quality(false, true, 0), quality(false, true, 2)] {
        assert!(is_better(&quality(true, false, 2), &new), "{new:?}");
    }
    // A closed one replaces nothing, closed or not.
    for current in [quality(false, true, 0), quality(true, false, 1), quality(false, false, 1)] {
        assert!(!is_better(&current, &quality(true, false, 3)), "{current:?}");
    }
    assert_eq!(quality(true, false, 1).summary(), "1 GPU, complete, closed while a display adapter restarts");
    // An engine reads as closed once it has closed its hardware.
    let engine = engine_with_gpus(vec![closable_gpu("g0", &FakeClose::closing())]);
    assert!(!quality_of(&engine).closed);
    engine.close_hardware(Duration::from_secs(3));
    let read = quality_of(&engine);
    assert!(read.closed && read.degraded, "{read:?}");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

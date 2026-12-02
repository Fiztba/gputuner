//! Taking a fresh engine into use while display adapters restart (brief
//! P46-F, finding 4): the quality of a fresh engine is read on the
//! discovery's thread, and the engine can be closed after that (a
//! `Stopping` notice, or a reload's close of the fresh engines). The
//! supervisor is driven by hand here, one step at a time, with engines that
//! have no GPU and a watch over adapters that a test drives; nothing asks
//! Windows anything.

use std::sync::atomic::AtomicBool;

use super::at_start::{Found, FoundEngine};
use super::*;
use crate::testing::{adapter_at, engine_without_gpus, HandWatcher};

const ADAPTER: &str = r"PCI\VEN_10DE&DEV_2860\adopt";

/// A supervisor that is not running, over a slot with a closed engine in
/// use: closed for `ADAPTER`, as the handler of a `Stopping` notice leaves
/// it.
fn closed_in_use() -> (Supervisor, Arc<HandWatcher>, Notes) {
    let watcher = HandWatcher::new(vec![adapter_at(ADAPTER, 1, None)]);
    let supervisor = Supervisor {
        slot: Arc::new(EngineSlot::new()),
        stop: Stop::new(),
        sessions: Arc::new(Sessions::new()),
        start: Arc::new(|| Ok(engine_without_gpus())),
        timing: adapter_tests::quiet(),
        discovering: Arc::new(AtomicBool::new(false)),
        adapters: Adapters::new(watcher.clone(), Duration::from_millis(300)),
    };
    let (in_use, _) = supervisor.slot.install(engine_without_gpus());
    let notes = Notes { current: Some(quality_of(&in_use)), ..Notes::default() };
    supervisor.adapters.count_close(Some(ADAPTER));
    in_use.close_hardware(Duration::from_secs(1));
    (supervisor, watcher, notes)
}

/// A fresh engine whose quality was read while it was open.
fn fresh_read_open() -> (Engine, Quality) {
    let engine = engine_without_gpus();
    let quality = quality_of(&engine);
    assert!(!quality.closed);
    (engine, quality)
}

#[test]
fn a_fresh_engine_closed_after_its_quality_was_read_is_not_taken_into_use() {
    let (supervisor, watcher, mut notes) = closed_in_use();
    let in_use = supervisor.slot.get().unwrap();
    let (fresh, quality) = fresh_read_open();
    // Closed afterwards, as a reload's close of the fresh engines does it.
    fresh.close_hardware(Duration::from_secs(1));
    let found = Found {
        engine: FoundEngine::Fresh(fresh),
        quality,
        power: Vec::new(),
        recovery: Vec::new(),
        start_up: Vec::new(),
    };
    let taken = supervisor.adopt(found, &mut notes);
    assert!(taken.is_none(), "a closed engine was taken into use");
    assert!(Arc::ptr_eq(&supervisor.slot.get().unwrap(), &in_use), "the engine in use stays");
    // What the adapter is closed for is not forgotten: its return is still
    // looked for.
    watcher.set_interface(ADAPTER, true);
    assert_eq!(supervisor.adapters.back_without_notice(), Some(vec![ADAPTER.to_owned()]));
    let said = log::capture::containing("was closed after its discovery read it");
    assert!(!said.is_empty(), "the log says why");
    assert!(in_use.shutdown_within(Duration::from_secs(5)));
}

/// The rest of the race: an adapter is closed for between the moment the
/// engine is taken into use and the moment its watch starts. The watch of
/// the new engine does not forget it.
#[test]
fn a_close_after_the_engine_was_taken_is_not_forgotten_by_its_watch() {
    let (supervisor, watcher, _) = closed_in_use();
    let (fresh, _) = fresh_read_open();
    let closes = supervisor.adapters.closes();
    let (taken, _) = supervisor.slot.install(fresh);
    // A `Stopping` notice comes now.
    supervisor.adapters.on_event(&supervisor.slot, gt_platform::adapter_watch::AdapterEvent::Stopping, Some(ADAPTER));
    assert!(taken.is_closed());
    let mut watch = None;
    supervisor.adapters.watch_engine(&supervisor.slot, &taken, &mut watch, closes);
    watcher.set_interface(ADAPTER, true);
    assert_eq!(supervisor.adapters.back_without_notice(), Some(vec![ADAPTER.to_owned()]));
    // With no close since it was taken, the watch starts afresh.
    let (other, _) = fresh_read_open();
    let closes = supervisor.adapters.closes();
    let (other, _) = supervisor.slot.install(other);
    supervisor.adapters.watch_engine(&supervisor.slot, &other, &mut watch, closes);
    assert_eq!(supervisor.adapters.back_without_notice(), None);
    drop(watch);
    for engine in [taken, other] {
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
}

//! The idle GPU through the engine: an engine with no seam is what it was;
//! with one, a GPU that rests is not looked at for its identity by the
//! engine's own work but still by a client's request; an applied tuning
//! and an override in the key keep a GPU awake, and the budget counts a
//! GPU that is switched off at 0 W. On fake backends and fake "Windows":
//! nothing touches hardware, and the only files are in fresh folders under
//! the system temp folder.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use gt_core::{GpuState, KeepsAwake};

use super::tests::{discovery_of, gpu, temp_dir, test_trust};
use super::tests_tuning::{id, limit_gpu, limit_mc};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::ceiling::journal::{self, tests::ceiling_journal};
use crate::idle::{EngineWatch, Watch};
use crate::testing::{discrete, switched_off, Fake, FakeAsked, FakeLimit, FakeSystem, FakeWindows};
use crate::ApplyLevel::Tune;

/// An engine as the service starts it over `gpus`, sampling every few
/// milliseconds with every pass counted as a second.
fn quick(gpus: Vec<DiscoveredGpu>, store: BaselineStore) -> Engine {
    let system = Arc::new(FakeSystem::default());
    let config = SamplerConfig::fast(3).counting(1_000);
    Engine::start_with(discovery_of(gpus), store, JournalFinding::default(), config, system).unwrap()
}

fn counted(name: &str, asked: &FakeAsked) -> DiscoveredGpu {
    let driver = Some(Arc::new(Mutex::new("1.0".to_owned())));
    gpu(name, Fake { name: "fake", asked: Some(asked.clone()), driver_now: driver, ..Fake::default() })
}

/// Waits until `done` holds, for at most ten seconds.
fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} within 10 s");
        thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn an_engine_with_no_seam_samples_every_gpu_in_every_pass_as_before() {
    let asked = FakeAsked::default();
    let engine = quick(vec![counted("g0", &asked)], BaselineStore::Memory);
    let g0 = GpuId::new("g0");
    until("forty samples", || engine.history(&g0, None, usize::MAX).len() >= 40);
    engine.shutdown_within(Duration::from_secs(5));
    let samples = engine.history(&g0, None, usize::MAX);
    assert!(samples.iter().all(|s| s.state == GpuState::Awake && s.kept_awake_by.is_none()));
    assert_eq!(asked.samples(), samples.len());
    assert_eq!(engine.gpu_state(&g0), GpuState::Awake);
    assert!(engine.gpus_left_alone().is_empty() && engine.take_idle_lines().is_empty());
}

#[test]
fn a_resting_gpu_is_not_looked_at_by_the_engine_itself_but_by_a_client_it_is() {
    let (rests, used) = (FakeAsked::default(), FakeAsked::default());
    let mut engine =
        quick(vec![counted("rests", &rests), counted("used", &used)], BaselineStore::Memory);
    let windows = FakeWindows::shared();
    windows.set("rests", discrete(false));
    windows.set("used", discrete(true));
    engine.use_windows_facts(windows.clone());
    let (resting, in_use) = (GpuId::new("rests"), GpuId::new("used"));
    until("the GPU rests", || engine.gpu_state(&resting) == GpuState::Resting);
    assert_eq!(engine.gpus_left_alone(), [resting.clone()]);
    // The sampler's pass sets the state and writes its line after it: a
    // look between the two finds the state and no line yet (seen once under
    // load, 2026-12-02), so the line is waited for.
    let lines = Mutex::new(Vec::new());
    until("the line about it", || {
        let mut lines = lines.lock().unwrap();
        lines.extend(engine.take_idle_lines());
        !lines.is_empty()
    });
    let lines = lines.into_inner().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("idle GPU: GPU rests rests (Windows says"), "{lines:?}");

    // A client asks about the resting GPU: it is read again, and so is the
    // one in use.
    let before = (rests.identities(), used.identities());
    assert!(engine.identity(&resting).is_some());
    assert_eq!((rests.identities(), used.identities()), (before.0 + 1, before.1 + 1));
    // The engine's own look, once the two seconds have passed: only the
    // GPU in use is read.
    thread::sleep(IDENTITY_RECHECK + Duration::from_millis(100));
    engine.refresh_baselines();
    assert_eq!((rests.identities(), used.identities()), (before.0 + 1, before.1 + 2));
    // A pass after it is used again: awake, and asked.
    let asked_before = rests.samples();
    windows.set("rests", discrete(true));
    until("the GPU is awake", || engine.gpu_state(&resting) == GpuState::Awake);
    until("it is sampled", || rests.samples() > asked_before);
    assert_eq!(engine.gpu_state(&in_use), GpuState::Awake);
}

#[test]
fn an_applied_tuning_keeps_its_gpu_awake_and_named_until_it_is_put_back() {
    let dir = temp_dir("idle-applied");
    let limit = FakeLimit::laptop();
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let mut engine = quick(vec![limit_gpu(&limit)], store);
    engine.apply(&id(), &limit_mc(80_000), Tune).unwrap();
    let windows = FakeWindows::shared();
    windows.set("g0", switched_off());
    engine.use_windows_facts(windows.clone());
    let kept = |engine: &Engine| {
        engine.latest(&id()).is_some_and(|s| s.kept_awake_by == Some(KeepsAwake::Applied))
    };
    until("a sample kept awake by the tuning", || kept(&engine));
    let sample = engine.latest(&id()).unwrap();
    assert_eq!(sample.state, GpuState::Awake);
    assert_eq!(engine.gpu_state(&id()), GpuState::Awake);
    // Put back: nothing of this app's is left on it, and Windows has it off.
    engine.revert(&id()).unwrap();
    until("the GPU is left alone", || engine.gpu_state(&id()) == GpuState::PoweredDown);
    // The line about it may wait for the quiet after the one before.
    let lines = Mutex::new(Vec::new());
    until("the line about it", || {
        let mut lines = lines.lock().unwrap();
        lines.extend(engine.take_idle_lines());
        lines.last().is_some_and(|line: &String| line.contains("is switched off"))
    });
    let lines = lines.into_inner().unwrap();
    assert!(lines[0].contains("is kept awake by a tuning of GPUTuner's"), "{lines:?}");
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_override_journal_keeps_its_gpu_awake_and_one_that_cannot_be_read_does_too() {
    let dir = temp_dir("idle-override");
    let store = Some((dir.clone(), test_trust()));
    let tuning = crate::tuning::Tuning::for_store(None);
    let watch = EngineWatch::new(tuning, store);
    let g0 = GpuId::new("g0");
    assert_eq!(watch.watched(&g0), None);
    journal::save(&dir, &test_trust(), &ceiling_journal("g0")).unwrap();
    assert_eq!(watch.watched(&g0), Some(KeepsAwake::Override));
    // Another GPU's journal says nothing of this one.
    assert_eq!(watch.watched(&GpuId::new("g1")), None);
    // A journal file that cannot be used: what this app wrote is not known.
    let path = dir.join(journal::journal_file_name(&g0));
    fs::write(&path, b"not a journal").unwrap();
    assert_eq!(watch.watched(&g0), Some(KeepsAwake::Override));
    // Without a folder there is no journal.
    let none = EngineWatch::new(crate::tuning::Tuning::for_store(None), None);
    assert_eq!(none.watched(&g0), None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_budget_counts_a_gpu_that_is_switched_off_at_0_w() {
    let off = TelemetrySample { state: GpuState::PoweredDown, ..TelemetrySample::empty(1) };
    assert_eq!(budget::counted_draw_mw(&off), Some(0));
    let resting = TelemetrySample { state: GpuState::Resting, ..TelemetrySample::empty(1) };
    assert_eq!(budget::counted_draw_mw(&resting), None);
    let awake = TelemetrySample { power_mw: Some(42_000), ..TelemetrySample::empty(1) };
    assert_eq!(budget::counted_draw_mw(&awake), Some(42_000));
}

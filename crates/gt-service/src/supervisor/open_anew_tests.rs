//! A GPU that is no longer read though its adapter is there, as after a
//! reset of the graphics driver: the supervisor closes the engine and runs
//! discovery at once, once within its pace, and not for a GPU that never
//! gave its readings. A search of the auto-tuner has it done at every reset
//! it sees, and not in between. On engines that touch no hardware.

use std::sync::atomic::{AtomicU32, AtomicU64};

use gt_core::search::{SearchGoal, SearchOutcome, SearchStep};
use gt_core::validation::LoadEnd;
use gt_core::{GpuId, TelemetrySample};
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{identity, Fake as EngineFake, FakeClose, FakeControls, FakeCurve};
use gt_engine::validation::{LoadNext, LoadSaid, Moment};
use gt_engine::{BaselineStore, JournalFinding, SampleEvent, SamplerConfig};

use super::adapter_tests::quiet;
use super::tests::Rig;
use super::*;
use crate::testing::{
    discovery_of, engine_with_config, temp_dir, test_trust, unique_gpu, wait_for, OnAcDischarging,
};

const SAID: &str = "nothing was read of ";

/// A service whose every discovery finds one GPU, which gives its readings
/// while `reads` says so. A sample stands for five seconds.
struct Scene {
    gpu: String,
    reads: Arc<AtomicBool>,
    close: FakeClose,
    starts: Arc<AtomicU32>,
    rig: Rig,
}

impl Scene {
    fn new(tag: &str, reads: bool, pace: Duration) -> Self {
        let gpu = unique_gpu(tag);
        let (reads, close) = (Arc::new(AtomicBool::new(reads)), FakeClose::closing());
        let starts = Arc::new(AtomicU32::new(0));
        let (id, read, closes, started) = (gpu.clone(), Arc::clone(&reads), close.clone(), Arc::clone(&starts));
        let rig = Rig::start(Timing { open_anew_pace: pace, ..quiet() }, move || {
            started.fetch_add(1, Ordering::SeqCst);
            let fake = EngineFake {
                name: "fake",
                reads: Some(Arc::clone(&read)),
                close: Some(closes.clone()),
                ..EngineFake::default()
            };
            let found = DiscoveredGpu {
                identity: identity(&id, 0x10de, "1.0"),
                backend: Guarded::new(Box::new(fake)),
                fallback_reason: None,
                identity_errors: Vec::new(),
            };
            Ok(engine_with_config(vec![found], SamplerConfig::new(250).counting(5_000)))
        });
        wait_for("the first engine", || rig.slot.get().is_some());
        Self { gpu, reads, close, starts, rig }
    }

    fn engine(&self) -> Arc<Engine> {
        self.rig.slot.get().expect("an engine in use")
    }

    fn samples(&self, engine: &Engine) -> usize {
        engine.history(&gt_core::GpuId::new(&self.gpu), None, 1_000).len()
    }

    fn said(&self) -> usize {
        let mine = log::capture::containing(&self.gpu);
        mine.iter().filter(|line| line.contains(SAID)).count()
    }

    fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }
}

#[test]
fn a_gpu_that_is_no_longer_read_has_its_libraries_opened_anew_and_not_at_once_again() {
    let scene = Scene::new("open-anew", true, Duration::from_secs(3_600));
    let first = scene.engine();
    wait_for("some samples", || scene.samples(&first) >= 3);
    scene.reads.store(false, Ordering::SeqCst);
    wait_for("the next engine", || !Arc::ptr_eq(&scene.engine(), &first));
    assert!(first.is_closed() && !scene.engine().is_closed());
    assert_eq!((scene.close.calls().len(), scene.starts(), scene.said()), (1, 2, 1));

    // Read again, and lost again: not within the pace.
    let second = scene.engine();
    scene.reads.store(true, Ordering::SeqCst);
    wait_for("some samples", || scene.samples(&second) >= 3);
    scene.reads.store(false, Ordering::SeqCst);
    wait_for("its loss", || !second.lost_touch().is_empty());
    thread::sleep(Duration::from_millis(200));
    assert!(Arc::ptr_eq(&scene.engine(), &second) && !second.is_closed());
    assert_eq!(scene.starts(), 2);
    scene.rig.end();
}

#[test]
fn a_gpu_that_never_gave_its_readings_is_left_as_it_is() {
    let scene = Scene::new("open-anew-never", false, Duration::ZERO);
    let engine = scene.engine();
    wait_for("some samples", || scene.samples(&engine) >= 5);
    assert!(engine.lost_touch().is_empty());
    assert_eq!((scene.starts(), scene.said()), (1, 0));
    scene.rig.end();
}

#[test]
fn a_search_has_it_done_at_every_reset_and_not_during_a_step() {
    let (dir, gpu) = (temp_dir("open-anew-search"), unique_gpu("open-anew-search"));
    let (curve, reads) = (FakeCurve::laptop(), Arc::new(AtomicBool::new(true)));
    let (folder, id, held, read) = (dir.clone(), gpu.clone(), curve.clone(), Arc::clone(&reads));
    let timing = Timing { open_anew_pace: Duration::from_secs(3_600), ..quiet() };
    let rig = Rig::start(timing, move || {
        let fake = EngineFake {
            name: "fake",
            reads: Some(Arc::clone(&read)),
            controls: Some(FakeControls::laptop()),
            curve: Some(held.clone()),
            ..EngineFake::default()
        };
        let found = DiscoveredGpu {
            identity: identity(&id, 0x10de, "1.0"),
            backend: Guarded::new(Box::new(fake)),
            fallback_reason: None,
            identity_errors: Vec::new(),
        };
        let store = BaselineStore::Dir { dir: folder.clone(), trust: test_trust() };
        // A sample stands for five seconds.
        let (journal, config) = (JournalFinding::default(), SamplerConfig::new(250).counting(5_000));
        Engine::start_with(discovery_of(vec![found]), store, journal, config, Arc::new(OnAcDischarging))
    });
    wait_for("the first engine", || rig.slot.get().is_some());
    let engine = || rig.slot.get().expect("an engine in use");
    let first = engine();
    let seconds = Arc::new(AtomicU64::new(0));
    let clock = Arc::clone(&seconds);
    first.use_test_clock(Arc::new(move || Moment {
        awake_ms: clock.load(Ordering::SeqCst) * 1000,
        slept_ms: 0,
    }));
    let gpu_id = GpuId::new(gpu.as_str());
    wait_for("some samples", || first.history(&gpu_id, None, 9).len() >= 3);
    let search = first.start_search(&gpu_id, SearchGoal::Faster, "1", false).unwrap().0;
    // The next test and its offset in kHz, once the driver is there.
    let next = || loop {
        match engine().next_search_step(search).unwrap().0 {
            SearchStep::Wait => thread::sleep(Duration::from_millis(20)),
            SearchStep::Test { id, seconds, .. } => {
                break Ok((id, seconds, engine().search_state().run.unwrap().offset_khz));
            }
            SearchStep::Done { result } => break Err(result),
        }
    };
    let end = |test: u64, end: LoadEnd| {
        let (measured, memory_bytes_per_s) = (None, None);
        let said =
            LoadSaid { end, detail: None, every_kind_checked: true, checks: 9, measured, memory_bytes_per_s };
        engine().end_test(test, said).unwrap();
    };
    let whole = |test: u64, length: u32| {
        for second in 0..u64::from(length) {
            seconds.fetch_add(1, Ordering::SeqCst);
            let sample = TelemetrySample { gpu_util_percent: Some(100), ..TelemetrySample::empty(0) };
            engine().test_sample(&SampleEvent::Gpu { gpu: gpu_id.clone(), sample });
            if engine().report_test(test, "heavy", second, None).unwrap() != LoadNext::GoOn {
                break;
            }
        }
        end(test, LoadEnd::Clean);
    };

    // During a step a GPU that is no longer read is left as it is.
    let (test, length, _) = next().unwrap();
    reads.store(false, Ordering::SeqCst);
    wait_for("its loss", || !first.lost_touch().is_empty());
    thread::sleep(Duration::from_millis(200));
    assert!(Arc::ptr_eq(&engine(), &first) && !first.is_closed());
    reads.store(true, Ordering::SeqCst);
    whole(test, length);

    // Up to +90 MHz, which resets the driver, and so does +30 later.
    let mut resets = Vec::new();
    let result = loop {
        let before = engine();
        let (test, length, offset) = match next() {
            Ok(step) => step,
            Err(result) => break result,
        };
        if offset == 90_000 || (offset == 30_000 && !resets.is_empty()) {
            resets.push(offset);
            curve.reset();
            end(test, LoadEnd::Lost);
            wait_for("the next engine", || !Arc::ptr_eq(&engine(), &before));
            assert!(before.is_closed());
        } else {
            whole(test, length);
        }
    };
    assert_eq!(resets, [90_000, 30_000]);
    assert_eq!((result.outcome, result.failures.len()), (SearchOutcome::Nothing, 2));
    let mine = || log::capture::containing(&gpu);
    assert!(!mine().iter().any(|line| line.contains(SAID)));

    // None of them counted against the pace.
    let last = engine();
    wait_for("some samples", || last.history(&gpu_id, None, 9).len() >= 3);
    reads.store(false, Ordering::SeqCst);
    wait_for("the next engine", || !Arc::ptr_eq(&engine(), &last));
    assert!(mine().iter().any(|line| line.contains(SAID)));
    drop((first, last));
    rig.end();
    std::fs::remove_dir_all(&dir).unwrap();
}

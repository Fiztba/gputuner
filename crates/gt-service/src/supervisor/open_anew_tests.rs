//! A GPU that is no longer read though its adapter is there, as after a
//! reset of the graphics driver: the supervisor closes the engine and runs
//! discovery at once, once within its pace, and not for a GPU that never
//! gave its readings. On engines that touch no hardware.

use std::sync::atomic::AtomicU32;

use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{identity, Fake as EngineFake, FakeClose};
use gt_engine::SamplerConfig;

use super::adapter_tests::quiet;
use super::tests::Rig;
use super::*;
use crate::testing::{engine_with_config, unique_gpu, wait_for};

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

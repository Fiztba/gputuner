//! The profiles follow the supply while the service runs: the watch's own
//! thread hands the samples on and the change passes through the gate. On a
//! fake temperature limit and a fake of what Windows says of the supply;
//! ten seconds take a tenth of one.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::{Automatic, GpuId, ProfileDraft, SystemSample};
use gt_engine::baseline_store::{BaselineStore, JournalFinding};
use gt_engine::testing::{FakeLimit, FakeSystem};
use gt_engine::{Engine, SamplerConfig, SystemSource};

use super::{Watch, DISCOVERY_MINUTE, START_UP_SURVIVAL};
use crate::log;
use crate::slot::EngineSlot;
use crate::stop::Stop;
use crate::testing::{
    discovery_of, in_session, kept_and_marked, limit_gpu, temp_dir, test_trust, unique_gpu, wait_for, MONDAY,
};

fn supply(on_ac: bool) -> SystemSample {
    SystemSample { on_ac: Some(on_ac), battery_present: Some(true), ..SystemSample::empty(0) }
}

#[test]
fn the_watch_has_the_profiles_follow_the_supply_and_logs_each_change_once() {
    let dir = temp_dir("applied-supply");
    let (gpu, limit) = (unique_gpu("supply"), FakeLimit::laptop());
    let quiet = kept_and_marked(&dir, &gpu, &limit);
    let system = Arc::new(FakeSystem::answering(Ok(supply(true))));
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let source: Arc<dyn SystemSource> = Arc::<FakeSystem>::clone(&system);
    let config = SamplerConfig::new(250);
    let found = discovery_of(vec![limit_gpu(&gpu, &limit)]);
    let engine = Engine::start_with(found, store, JournalFinding::default(), config, source).unwrap();
    let battery_only = ProfileDraft {
        id: Some(quiet.id.clone()),
        name: quiet.name.clone(),
        gpu: Some(GpuId::new(gpu.as_str())),
        values: quiet.values,
        automatic: Automatic { mains: false, battery: true },
    };
    engine.put_profile(&battery_only).unwrap();
    let begun = Instant::now();
    engine.use_test_clock(Arc::new(move || gt_engine::Moment {
        awake_ms: u64::try_from(begun.elapsed().as_millis()).unwrap() * 100,
        slept_ms: 0,
    }));

    let (slot, stop) = (Arc::new(EngineSlot::new()), Stop::new());
    slot.install(in_session(engine, Some(MONDAY)));
    let watch = Watch {
        slot: Arc::clone(&slot),
        stop: Arc::clone(&stop),
        every: Duration::from_secs(60),
        poll: Duration::from_millis(10),
        settle_after: START_UP_SURVIVAL,
        check_after: gt_engine::OVERRIDE_CHECK_AFTER,
        discovery_minute: DISCOVERY_MINUTE,
    };
    let thread = watch.spawn().unwrap();
    let lines = |part: &str| {
        let mine = log::capture::containing(&gpu);
        mine.into_iter().filter(|line| line.contains(part)).count()
    };
    let samples = || slot.get().unwrap().history(&GpuId::new(gpu.as_str()), None, 100).len();
    wait_for("samples on mains", || samples() >= 3);
    assert_eq!(limit.current(), Some(87_000));
    system.set(Ok(supply(false)));
    wait_for("the battery's profile", || limit.current() == Some(80_000));
    wait_for("its line", || lines("the machine went on battery, and the profile `Quiet`") == 1);
    system.set(Ok(supply(true)));
    wait_for("its put-back", || limit.current() == Some(87_000));
    wait_for("its line", || lines("the machine was plugged in, and the profile `Quiet`") == 1);
    stop.request();
    thread.join().unwrap();
    assert!(slot.get().unwrap().shutdown_within(Duration::from_secs(5)));
    drop(slot);
    std::fs::remove_dir_all(&dir).unwrap();
}

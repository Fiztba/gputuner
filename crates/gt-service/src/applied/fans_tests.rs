//! The stop and the watch over applied fans, on the engine crate's fake
//! fans, which live in memory. No hardware is touched.

use std::fs;

use gt_core::{FanSetting, GpuId, IncidentKind};
use gt_engine::testing::{FakeControls, FakeFans};
use gt_engine::tuning::store::load_journal;

use super::*;
use crate::testing::{fans_engine, temp_dir, test_trust, unique_gpu, wait_for};

/// The log lines about `gpu` that contain `part`.
fn lines(gpu: &str, part: &str) -> Vec<String> {
    log::capture::containing(gpu).into_iter().filter(|line| line.contains(part)).collect()
}

/// A power limit and the fans.
fn limit_and_fans(limit_mw: u32, fans: FanSetting) -> TuningValues {
    TuningValues { power_limit_mw: Some(limit_mw), fans: Some(fans), ..TuningValues::default() }
}

#[test]
fn the_fans_read_in_words_in_the_log_after_every_number() {
    let all = TuningValues {
        memory_clock_offset_khz: Some(-200_000),
        ..limit_and_fans(150_000, FanSetting::Fixed { percent: 60 })
    };
    assert_eq!(
        values_text(&all),
        "power_limit 150.0 W, mem_clock_offset -200 MHz, fans fixed 60 %"
    );
    let target = FanSetting::Target { temp_mc: 70_000, floor_percent: Some(30) };
    assert_eq!(
        values_text(&TuningValues { fans: Some(target), ..TuningValues::default() }),
        "fans target 70 C, floor 30 %"
    );
}

#[test]
fn a_stop_hands_the_fans_to_the_driver_and_a_shutdown_writes_nothing() {
    for shutdown in [false, true] {
        let dir = temp_dir(if shutdown { "applied-fans-shutdown" } else { "applied-fans-stop" });
        let gpu = unique_gpu("fans-settle");
        let (controls, fans) = (FakeControls::laptop(), FakeFans::new(2));
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(fans_engine(&dir, &gpu, &controls, &fans));
        let id = GpuId::new(gpu.as_str());
        let fixed = FanSetting::Fixed { percent: 60 };
        engine.apply(&id, &limit_and_fans(100_000, fixed), gt_engine::ApplyLevel::Tune).unwrap();
        let before = fans.calls().len();

        let stopping = if shutdown { Stopping::Shutdown } else { Stopping::Requested };
        settle_at_stop(&slot, stopping);

        let journal = load_journal(&dir, &test_trust()).unwrap();
        let calls = fans.calls()[before..].to_vec();
        if shutdown {
            assert!(calls.is_empty(), "{calls:?}");
            assert_eq!(fans.now(), [(1, 60), (1, 60)]);
            assert!(journal.entry(&id).is_some(), "{journal:?}");
        } else {
            assert_eq!(calls, [(0, None), (1, None)]);
            assert_eq!(fans.now(), [(0, 60), (0, 60)]);
            assert!(!engine.tuning_state(&id).is_applied());
            assert!(journal.entries.is_empty(), "{journal:?}");
            let put_back = lines(&gpu, "was put back");
            assert_eq!(put_back.len(), 1, "{put_back:?}");
            assert!(
                put_back[0].ends_with(&format!(
                    "stopping: what was applied to GPU {gpu} (power_limit 100.0 W, fans fixed \
                     60 %) was put back: power_limit 175.0 W, fans automatic"
                )),
                "{put_back:?}"
            );
        }
        drop(engine);
        if let Some(engine) = slot.take() {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_samples_run_the_fan_loop_and_a_stop_hands_the_fans_back_while_it_runs() {
    for shutdown in [false, true] {
        let dir = temp_dir(if shutdown { "applied-loop-shutdown" } else { "applied-loop-stop" });
        let gpu = unique_gpu(if shutdown { "loop-shutdown" } else { "loop-stop" });
        let (controls, fans) = (FakeControls::laptop(), FakeFans::new(2));
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(fans_engine(&dir, &gpu, &controls, &fans));
        let id = GpuId::new(gpu.as_str());
        let fixed = TuningValues { fans: Some(FanSetting::Fixed { percent: 50 }), ..TuningValues::default() };
        engine.apply(&id, &fixed, gt_engine::ApplyLevel::Tune).unwrap();
        // The sampler's samples reach the loop: at 84 C the guard takes
        // hold, and says so once.
        let mut samples = Samples::default();
        fans.set_temps(Some(84_000), Some(87_000));
        let mut fed = 0;
        wait_for("the guard", || {
            fed += feed_brakes(&engine, &slot, samples.of(&engine));
            fed >= 4 && fans.now() == [(1, 100), (1, 100)]
        });
        let guard = lines(&gpu, "the guard sent every fan to its maximum of 100 %");
        assert_eq!(guard.len(), 1, "{guard:?}");
        assert_eq!(fans.speed_writes(), [100]);
        let before = fans.calls().len();

        let stopping = if shutdown { Stopping::Shutdown } else { Stopping::Requested };
        settle_at_stop(&slot, stopping);
        let calls = fans.calls()[before..].to_vec();
        if shutdown {
            assert!(calls.is_empty(), "a shutdown writes nothing: {calls:?}");
            assert_eq!(fans.now(), [(1, 100), (1, 100)]);
        } else {
            assert_eq!(calls, [(0, None), (1, None)]);
            assert_eq!(fans.now(), [(0, 100), (0, 100)]);
            assert!(!engine.tuning_state(&id).is_applied());
        }
        // From now on the samples are let go unread: nothing more is written.
        fans.set_temps(Some(60_000), Some(87_000));
        thread::sleep(Duration::from_millis(600));
        assert_eq!(feed_brakes(&engine, &slot, samples.of(&engine)), 0);
        assert_eq!(fans.calls().len(), before + calls.len());
        assert_eq!(fans.speed_writes(), [100]);
        drop(engine);
        if let Some(engine) = slot.take() {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_look_logs_fans_that_changed_once_and_writes_nothing() {
    let dir = temp_dir("applied-fans-look");
    let (gpu, controls, fans) = (unique_gpu("fans-look"), FakeControls::laptop(), FakeFans::new(2));
    let engine = fans_engine(&dir, &gpu, &controls, &fans);
    let id = GpuId::new(gpu.as_str());
    let max = TuningValues { fans: Some(FanSetting::Max), ..TuningValues::default() };
    engine.apply(&id, &max, gt_engine::ApplyLevel::Tune).unwrap();
    let before = fans.calls().len();
    assert_eq!(look(&engine), 0);
    fans.set_all(0, 40);
    assert_eq!(look(&engine), 1);
    assert_eq!(look(&engine), 0);
    let gone = lines(&gpu, "is gone");
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert!(gone[0].contains("fan control reads automatic where maximum was applied"), "{gone:?}");
    assert_eq!(fans.calls().len(), before, "nothing is written");
    let state = engine.tuning_state(&id);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::Dropped));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_apply_that_rounds_by_one_percent_carries_the_note_for_its_log_line() {
    let dir = temp_dir("applied-fans-rounds");
    let gpu = unique_gpu("fans-rounds");
    let controls = FakeControls::laptop();
    let fans = FakeFans::new(1).with_driver(gt_engine::testing::FanDriver::RoundsByOne);
    let engine = fans_engine(&dir, &gpu, &controls, &fans);
    let id = GpuId::new(gpu.as_str());
    let fixed = TuningValues {
        fans: Some(FanSetting::Fixed { percent: 60 }),
        ..TuningValues::default()
    };
    let applied = engine.apply(&id, &fixed, gt_engine::ApplyLevel::Tune).unwrap();
    assert_eq!(
        applied.notes,
        ["the fans were set to 60 % and fan 0 reads 59 %: taken as in place, since a driver may \
          round a speed by one percent"]
    );
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

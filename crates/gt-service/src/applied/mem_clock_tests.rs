//! The stop and the watch over an applied memory clock offset, on the
//! engine crate's fake controls, which live in memory. No hardware is
//! touched.

use std::fs;

use gt_core::{GpuId, IncidentKind};
use gt_engine::testing::FakeControls;
use gt_engine::tuning::store::load_journal;

use super::*;
use crate::testing::{controls_engine, temp_dir, test_trust, unique_gpu};

const LIMIT: ControlId = ControlId::PowerLimit;
const MEM: ControlId = ControlId::MemClockOffset;

/// The log lines about `gpu` that contain `part`.
fn lines(gpu: &str, part: &str) -> Vec<String> {
    log::capture::containing(gpu).into_iter().filter(|line| line.contains(part)).collect()
}

/// A power limit and a memory clock offset.
fn limit_and_offset(limit_mw: u32, khz: i32) -> TuningValues {
    TuningValues {
        power_limit_mw: Some(limit_mw),
        memory_clock_offset_khz: Some(khz),
        ..TuningValues::default()
    }
}

#[test]
fn the_offset_reads_in_signed_mhz_in_the_log_after_the_budget() {
    let all = TuningValues {
        platform_envelope_mw: Some(250_000),
        ..limit_and_offset(150_000, -200_000)
    };
    assert_eq!(
        values_text(&all),
        "power_limit 150.0 W, platform_envelope 250.0 W, mem_clock_offset -200 MHz"
    );
    assert_eq!(value_text(MEM, 0), "0 MHz");
}

#[test]
fn a_stop_puts_the_offset_back_last_and_a_shutdown_writes_nothing() {
    for shutdown in [false, true] {
        let dir = temp_dir(if shutdown { "applied-mem-shutdown" } else { "applied-mem-stop" });
        let (gpu, controls) = (unique_gpu("mem-settle"), FakeControls::laptop_with_mem_clock());
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(controls_engine(&dir, &gpu, &controls));
        let id = GpuId::new(gpu.as_str());
        engine.apply(&id, &limit_and_offset(100_000, 150_000), gt_engine::ApplyLevel::Tune).unwrap();
        controls.forget_writes();

        let stopping = if shutdown { Stopping::Shutdown } else { Stopping::Requested };
        settle_at_stop(&slot, stopping);

        let journal = load_journal(&dir, &test_trust()).unwrap();
        if shutdown {
            assert!(controls.writes().is_empty());
            assert_eq!(controls.mem_clock().current(), Some(150_000));
            assert!(journal.entry(&id).is_some(), "{journal:?}");
        } else {
            assert_eq!(controls.writes(), [(LIMIT, 175_000), (MEM, 0)]);
            assert_eq!(controls.mem_clock().current(), Some(0));
            assert!(!engine.tuning_state(&id).is_applied());
            assert!(journal.entries.is_empty(), "{journal:?}");
            let put_back = lines(&gpu, "was put back");
            assert_eq!(put_back.len(), 1, "{put_back:?}");
            assert!(
                put_back[0].ends_with(&format!(
                    "stopping: what was applied to GPU {gpu} (power_limit 100.0 W, \
                     mem_clock_offset +150 MHz) was put back: power_limit 175.0 W, \
                     mem_clock_offset 0 MHz"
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
fn a_look_logs_an_offset_that_changed_once_and_puts_the_limit_beside_it_back() {
    let dir = temp_dir("applied-mem-look");
    let (gpu, controls) = (unique_gpu("mem-look"), FakeControls::laptop_with_mem_clock());
    let engine = controls_engine(&dir, &gpu, &controls);
    let id = GpuId::new(gpu.as_str());
    engine.apply(&id, &limit_and_offset(150_000, 150_000), gt_engine::ApplyLevel::Tune).unwrap();
    controls.forget_writes();
    assert_eq!(look(&engine), 0);
    controls.mem_clock().set_current(0);
    assert_eq!(look(&engine), 0);
    assert_eq!(look(&engine), 0);
    let gone = lines(&gpu, "is gone");
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert!(gone[0].contains("the memory clock offset reads 0 MHz where +150 MHz was applied"), "{gone:?}");
    assert!(gone[0].contains("the power limit of 150.0 W, applied with it, was put back"), "{gone:?}");
    assert_eq!(controls.writes().len(), 1);
    let state = engine.tuning_state(&id);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::Dropped));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

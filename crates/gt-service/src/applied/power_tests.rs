//! The watch and the stop over an applied power limit, current limits and
//! platform power budget, on the engine crate's fake controls, which live in memory. No
//! hardware is touched.

use std::fs;

use gt_core::{GpuId, IncidentKind};
use gt_engine::testing::FakeControls;
use gt_engine::tuning::store::load_journal;

use super::*;
use crate::testing::{controls_engine, limit_mc, power_mw, temp_dir, test_trust, unique_gpu};

const LIMIT: ControlId = ControlId::PowerLimit;
const CORE: ControlId = ControlId::CoreRailCurrentLimit;
const INPUT: ControlId = ControlId::InputCurrentLimit;
const BUDGET: ControlId = ControlId::PlatformEnvelope;

/// The log lines about `gpu` that contain `part`.
fn lines(gpu: &str, part: &str) -> Vec<String> {
    log::capture::containing(gpu).into_iter().filter(|line| line.contains(part)).collect()
}

/// Stops the engine in `slot` and removes its folder.
fn tidy(slot: &EngineSlot, dir: &std::path::Path) {
    if let Some(engine) = slot.take() {
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn every_value_reads_in_its_unit_in_the_log() {
    assert_eq!(
        values_text(&power_mw(150_000, 250_000)),
        "power_limit 150.0 W, platform_envelope 250.0 W"
    );
    let limit_only = TuningValues { power_limit_mw: Some(150_500), ..TuningValues::default() };
    assert_eq!(values_text(&limit_only), "power_limit 150.5 W");
    // All three, in the order they are written in.
    let all = TuningValues { gpu_temp_limit_mc: Some(80_000), ..power_mw(100_000, 150_000) };
    assert_eq!(
        values_text(&all),
        "gpu_temp_limit 80.0 C, power_limit 100.0 W, platform_envelope 150.0 W"
    );
    assert_eq!(values_text(&limit_mc(80_000)), "gpu_temp_limit 80.0 C", "as it always was");
    assert_eq!(value_text(BUDGET, 305_000), "305.0 W");
    assert_eq!(value_text(LIMIT, 1), "0.001 W", "a milliwatt is not shown as zero");
    // The current limits, in amperes, between the power limit and the budget.
    let currents = TuningValues {
        core_rail_current_limit_ma: Some(188_000),
        input_current_limit_ma: Some(12_000),
        memory_rail_current_limit_ma: Some(30_500),
        ..power_mw(150_000, 250_000)
    };
    assert_eq!(
        values_text(&currents),
        "power_limit 150.0 W, core_rail_current_limit 188.0 A, input_current_limit 12.0 A, \
         memory_rail_current_limit 30.5 A, platform_envelope 250.0 W"
    );
    assert_eq!(value_text(ControlId::InputCurrentLimit, 12_434), "12.434 A");
}

#[test]
fn a_stop_puts_current_limits_back_in_the_fixed_order() {
    let dir = temp_dir("applied-current-stop");
    let (gpu, controls) = (unique_gpu("current-settle"), FakeControls::laptop_with_currents());
    let slot = EngineSlot::new();
    let (engine, _) = slot.install(controls_engine(&dir, &gpu, &controls));
    let id = GpuId::new(gpu.as_str());
    let values = TuningValues {
        core_rail_current_limit_ma: Some(188_000),
        input_current_limit_ma: Some(12_000),
        ..power_mw(100_000, 200_000)
    };
    engine.apply(&id, &values, gt_engine::ApplyLevel::Tune).unwrap();
    controls.forget_writes();

    settle_at_stop(&slot, Stopping::Requested);

    assert_eq!(
        controls.writes(),
        [(LIMIT, 175_000), (CORE, 189_000), (INPUT, 12_434), (BUDGET, 305_000)]
    );
    assert_eq!(controls.current_limit(CORE).current(), Some(189_000));
    assert!(!engine.tuning_state(&id).is_applied());
    assert!(load_journal(&dir, &test_trust()).unwrap().entries.is_empty());
    let put_back = lines(&gpu, "was put back");
    assert_eq!(put_back.len(), 1, "{put_back:?}");
    assert!(
        put_back[0].ends_with(&format!(
            "stopping: what was applied to GPU {gpu} (power_limit 100.0 W, \
             core_rail_current_limit 188.0 A, input_current_limit 12.0 A, platform_envelope \
             200.0 W) was put back: power_limit 175.0 W, core_rail_current_limit 189.0 A, \
             input_current_limit 12.434 A, platform_envelope 305.0 W"
        )),
        "{put_back:?}"
    );
    drop(engine);
    tidy(&slot, &dir);
}

#[test]
fn a_stop_puts_both_back_in_the_fixed_order_and_a_shutdown_writes_nothing() {
    for shutdown in [false, true] {
        let dir = temp_dir(if shutdown { "applied-power-shutdown" } else { "applied-power-stop" });
        let (gpu, controls) = (unique_gpu("power-settle"), FakeControls::laptop());
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(controls_engine(&dir, &gpu, &controls));
        let id = GpuId::new(gpu.as_str());
        engine.apply(&id, &power_mw(100_000, 200_000), gt_engine::ApplyLevel::Tune).unwrap();
        controls.forget_writes();

        let stopping = if shutdown { Stopping::Shutdown } else { Stopping::Requested };
        settle_at_stop(&slot, stopping);

        let journal = load_journal(&dir, &test_trust()).unwrap();
        let held = (controls.power_limit().current(), controls.budget().current());
        if shutdown {
            // Nothing was written: the values go with the driver, and the
            // journal keeps the entry for the next start of the service.
            assert!(controls.writes().is_empty());
            assert_eq!(held, (Some(100_000), Some(200_000)));
            assert!(engine.tuning_state(&id).is_applied());
            assert!(journal.entry(&id).is_some(), "{journal:?}");
            let left = lines(&gpu, "Windows is shutting down");
            assert_eq!(left.len(), 1, "{left:?}");
            assert!(
                left[0].contains("(power_limit 100.0 W, platform_envelope 200.0 W) is left as it is"),
                "{left:?}"
            );
        } else {
            // Put back to what was there before, in the fixed order.
            assert_eq!(controls.writes(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
            assert_eq!(held, (Some(175_000), Some(305_000)));
            assert!(!engine.tuning_state(&id).is_applied());
            assert!(journal.entries.is_empty(), "{journal:?}");
            let put_back = lines(&gpu, "was put back");
            assert_eq!(put_back.len(), 1, "{put_back:?}");
            assert!(
                put_back[0].ends_with(&format!(
                    "stopping: what was applied to GPU {gpu} (power_limit 100.0 W, \
                     platform_envelope 200.0 W) was put back: power_limit 175.0 W, \
                     platform_envelope 305.0 W"
                )),
                "{put_back:?}"
            );
        }
        drop(engine);
        tidy(&slot, &dir);
    }
}

#[test]
fn a_look_logs_a_power_limit_the_platform_changed_once_and_writes_nothing() {
    let dir = temp_dir("applied-power-look");
    let (gpu, controls) = (unique_gpu("power-look"), FakeControls::laptop());
    let engine = controls_engine(&dir, &gpu, &controls);
    let id = GpuId::new(gpu.as_str());
    engine.apply(&id, &power_mw(150_000, 250_000), gt_engine::ApplyLevel::Tune).unwrap();
    controls.forget_writes();
    assert_eq!(look(&engine), 0);
    assert!(lines(&gpu, "is gone").is_empty());

    // Something else sets the power limit behind the engine's back.
    controls.power_limit().set_current(170_000);
    assert_eq!(look(&engine), 1);
    for _ in 0..3 {
        assert_eq!(look(&engine), 0);
    }
    let gone = lines(&gpu, "is gone");
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert!(gone[0].contains("the power limit reads 170.0 W where 150.0 W was applied"), "{gone:?}");
    // What is still in place is said, so that it is not taken for gone.
    assert!(
        gone[0].contains("the platform power budget of 250.0 W, applied with it, is still in place"),
        "{gone:?}"
    );
    assert!(gone[0].contains("nothing was written"), "{gone:?}");
    assert!(controls.writes().is_empty());
    let state = engine.tuning_state(&id);
    assert!(!state.is_applied());
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::Dropped));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_stop_puts_a_limit_above_the_factory_maximum_back_at_the_factory_maximum() {
    let dir = temp_dir("applied-raised-stop");
    let gpu = unique_gpu("raised-stop");
    // A power ceiling of 200 W in force over a factory maximum of 175 W; the
    // driver reports the raised maximum, and the power limit is at 175 W.
    let controls = FakeControls::laptop();
    controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
    let slot = EngineSlot::new();
    let raised = crate::testing::raised_engine(&dir, &gpu, &controls, (175_000, 200_000));
    let (engine, _) = slot.install(raised);
    let id = GpuId::new(gpu.as_str());
    let raised = TuningValues { power_limit_mw: Some(190_000), ..TuningValues::default() };
    engine.apply(&id, &raised, gt_engine::ApplyLevel::Override).unwrap();
    assert_eq!(controls.power_limit().current(), Some(190_000));
    controls.forget_writes();

    settle_at_stop(&slot, Stopping::Requested);

    assert_eq!(controls.writes(), [(LIMIT, 175_000)], "the factory maximum, read back");
    assert!(!engine.tuning_state(&id).is_applied());
    assert!(load_journal(&dir, &test_trust()).unwrap().entries.is_empty());
    let put_back = lines(&gpu, "was put back");
    assert_eq!(put_back.len(), 1, "{put_back:?}");
    assert!(
        put_back[0].ends_with(&format!(
            "stopping: what was applied to GPU {gpu} (power_limit 190.0 W) was put back: \
             power_limit 175.0 W"
        )),
        "{put_back:?}"
    );
    drop(engine);
    tidy(&slot, &dir);
}

#[test]
fn a_stop_puts_the_platform_target_back_first_and_the_policy_after_it() {
    use gt_engine::testing::FakePlatform;
    use gt_engine::testing::FakeWrite::{Policy, Target};
    let dir = temp_dir("applied-raised-target-stop");
    let gpu = unique_gpu("raised-target-stop");
    let controls = FakeControls::laptop();
    controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
    let platform = FakePlatform::clearing(&controls.power_limit(), 175_000);
    let slot = EngineSlot::new();
    let raised = crate::testing::raised_engine_with(
        &dir,
        &gpu,
        &controls,
        (175_000, 200_000),
        Some(&platform),
    );
    let (engine, _) = slot.install(raised);
    let id = GpuId::new(gpu.as_str());
    let raised = TuningValues { power_limit_mw: Some(190_000), ..TuningValues::default() };
    engine.apply(&id, &raised, gt_engine::ApplyLevel::Override).unwrap();
    assert_eq!((platform.target(), controls.power_limit().current()), (Some(190_000), Some(190_000)));
    platform.forget_writes();

    settle_at_stop(&slot, Stopping::Requested);

    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!((platform.target(), controls.power_limit().current()), (Some(175_000), Some(175_000)));
    assert!(load_journal(&dir, &test_trust()).unwrap().entries.is_empty());
    let put_back = lines(&gpu, "was put back");
    assert_eq!(put_back.len(), 1, "{put_back:?}");
    drop(engine);
    tidy(&slot, &dir);
}

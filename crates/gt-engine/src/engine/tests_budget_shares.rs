//! The budget's figures as shares, through the engine: a low-power CPU's
//! calibration on a 65 W adapter, which a fixed 8 W ended after three
//! points, and the development laptop's measured curve, which is judged as
//! it was. Fakes throughout: a power plan in memory, a load that makes
//! none, samples the test chooses and a clock the test moves. No real power
//! plan is read or written and no core is kept busy.

use gt_core::budget::{
    clamp_band_mw, curve_draw_mw, curve_headroom_mw, curve_rise_end_mhz, standing_cap, CalibrationStep,
    CurvePoint, StandingCap,
};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::tests_budget::{on_mains, BudgetRig, WHO};
use super::tests_budget_curve::drive_curve;
use crate::budget::BudgetFile;
use crate::testing::BALANCED;

fn points(list: &[(u32, u32)]) -> Vec<CurvePoint> {
    list.iter().map(|&(cap_mhz, mw)| CurvePoint { cap_mhz, mw }).collect()
}

/// A CPU of the 15 W class: 5 W with every core busy at 1000 MHz, 1 to
/// 1.5 W more for every 500 MHz, and 15 W from 4500 MHz up, where its cores
/// can go no faster.
fn small_draw(cap: Option<u32>) -> u32 {
    let table = points(&[
        (1_000, 5_000),
        (1_500, 6_500),
        (2_000, 8_000),
        (2_500, 9_500),
        (3_000, 11_000),
        (3_500, 12_500),
        (4_000, 14_000),
        (4_500, 15_000),
    ]);
    curve_draw_mw(&table, cap.unwrap_or(u32::MAX)).unwrap_or(0)
}

#[test]
fn a_low_power_cpus_calibration_runs_to_its_real_end_and_gives_a_cap_above_the_floor_on_65_w() {
    let rig = BudgetRig::new("budget-shares-small");
    // A 65 W adapter and a reserve of 10 W: an allowance of 55 W, and a
    // headroom of two bands, 3.2 W.
    rig.engine.set_adapter_rating(Some(65_000)).unwrap();
    rig.engine.set_system_reserve(Some(10_000), WHO).unwrap();
    assert_eq!(curve_headroom_mw(65_000), 3_200);
    rig.pass(0, on_mains(Some(4_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    let (lines, second) = drive_curve(&rig, 1, small_draw, None);
    // Ten points, to 5500 MHz: every rise of 1 to 1.5 W is a rise (5 %
    // of the highest draw so far is at most 0.8 W), and the curve ends
    // where 5000 and 5500 MHz stay level at 15 W. A fixed 8 W ended it
    // after three points, at 2000 MHz.
    assert_eq!(second, 8 + 9 * 6, "{lines:?}");
    let state = rig.engine.budget_state();
    let outcome = state.last_calibration.clone().unwrap();
    assert!(outcome.stored, "{}", outcome.text);
    assert!(outcome.text.contains("10 points") && outcome.text.contains("no longer binds"), "{}", outcome.text);
    assert!(outcome.text.contains("less than 0.8 W (5 % of 15.0 W"), "{}", outcome.text);
    let caps: Vec<u32> = state.cpu_curve.iter().map(|point| point.cap_mhz).collect();
    assert_eq!(caps, (0..10).map(|i| 1_000 + i * 500).collect::<Vec<u32>>());
    assert_eq!(state.cpu_curve[2], CurvePoint { cap_mhz: 2_000, mw: 8_000 });
    assert_eq!(state.cpu_minimum.map(|minimum| minimum.mw), Some(5_000));
    // The stored curve stops rising at 4500 MHz, and on the 65 W adapter
    // the standing cap stands above the floor: with no GPU the whole 55 W
    // is the share, and the cap stands where the curve stops rising.
    assert_eq!(curve_rise_end_mhz(&state.cpu_curve), Some(4_500));
    assert_eq!(state.curve_rise_end_mhz, Some(4_500));
    assert_eq!((state.limit_in_use_mw, state.clamp.allowance_mw), (Some(65_000), Some(55_000)));
    assert_eq!(state.clamp.standing_cap_mhz, Some(4_500));
    // Beside a GPU whose highest limit is 40 W the share is 15 W and the
    // target 14.2 W (half a band of 1.6 W under it): 3400 MHz (12.2 W)
    // reads 14.03 W with the margin, 3500 MHz (12.5 W) 14.375 W.
    let band = clamp_band_mw(65_000);
    assert_eq!(standing_cap(&state.cpu_curve, 15_000, band), Some(StandingCap::Cap(3_400)));
    assert!(standing_cap(&state.cpu_curve, 15_000, band).unwrap() != StandingCap::Cap(CPU_CAP_FLOOR_MHZ));
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(!rig.load.running());
    rig.finish();
}

/// The development laptop's curve as measured on 2026-11-26.
fn measured() -> Vec<CurvePoint> {
    points(&[
        (1_000, 24_600),
        (1_500, 31_400),
        (2_000, 41_300),
        (2_500, 57_400),
        (3_000, 79_400),
        (3_500, 118_900),
        (4_000, 149_300),
        (4_500, 147_600),
        (5_000, 140_400),
    ])
}

#[test]
fn the_development_laptops_measured_curve_is_judged_as_before() {
    let rig = BudgetRig::seeded("budget-shares-laptop", &BudgetFile::default(), true);
    // A limit of 300 W of the 330 W adapter, a reserve of 27.8 W, beside a
    // GPU whose highest limit is 175 W.
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(27_800), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(300_000), WHO).unwrap();
    rig.gpu_at(Some(20_000));
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    let draw = |cap: Option<u32>| curve_draw_mw(&measured(), cap.unwrap_or(u32::MAX)).unwrap_or(0);
    let (_, second) = drive_curve(&rig, 1, draw, Some(&|_| 20_000));
    // Nine points: 4500 and 5000 MHz fell, within 7.5 W (5 % of 149.3 W),
    // so the calibration ends at 5000 MHz; and the fall of 7.2 W from 4500
    // to 5000 MHz is under it, so the curve holds together.
    assert_eq!(second, 8 + 8 * 6);
    let state = rig.engine.budget_state();
    let outcome = state.last_calibration.clone().unwrap();
    assert!(outcome.stored && outcome.text.contains("9 points"), "{}", outcome.text);
    assert_eq!(state.cpu_curve, measured());
    // Its rise ends at 4000 MHz, and at 300 W the standing cap is 3000 MHz:
    // a share of 97.2 W less half a band of 7.5 W aims at 93.45 W; 3000 MHz
    // reads 91.3 W with the margin, 3100 MHz 100.4 W.
    assert_eq!(state.curve_rise_end_mhz, Some(4_000));
    assert_eq!((state.clamp.allowance_mw, state.clamp.cpu_share_mw), (Some(272_200), Some(97_200)));
    assert_eq!(state.clamp.standing_cap_mhz, Some(3_000));
    assert_eq!(standing_cap(&measured(), 97_200, clamp_band_mw(300_000)), Some(StandingCap::Cap(3_000)));
    rig.finish();
}

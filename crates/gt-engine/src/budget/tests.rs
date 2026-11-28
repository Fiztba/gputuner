//! The numbers' file's rules, and the account a calibration's cap is
//! written for. Nothing here touches a file or the power plan.

use gt_core::budget::{CpuMinimum, Reserve, ReserveOrigin};

use super::*;
use crate::tuning::store::Versioned;

fn reserve(mw: u32) -> Reserve {
    Reserve {
        mw,
        origin: ReserveOrigin::Entered,
        at_unix_s: 1_764_050_000,
        idle_mw: None,
        loaded_mw: None,
        gpu_uncounted: false,
    }
}

#[test]
fn a_file_with_a_number_that_could_not_have_been_stored_is_refused() {
    let mut file = BudgetFile::default();
    assert_eq!(file.flaw(), None);
    file.reserve = Some(reserve(35_000));
    file.cpu_minimum =
        Some(CpuMinimum { mw: 26_000, at_unix_s: 1, cap_mhz: 1_000, uncapped_mw: 152_000 });
    assert_eq!(file.flaw(), None);
    let too_low = BudgetFile { reserve: Some(reserve(1_999)), ..file.clone() };
    assert!(too_low.flaw().unwrap().contains("out of bounds"));
    let too_high = BudgetFile { reserve: Some(reserve(150_001)), ..file.clone() };
    assert!(too_high.flaw().is_some());
    let minimum = CpuMinimum { mw: 152_000, at_unix_s: 1, cap_mhz: 1_000, uncapped_mw: 152_000 };
    let not_below = BudgetFile { cpu_minimum: Some(minimum), ..file };
    assert!(not_below.flaw().unwrap().contains("not below"));
}

#[test]
fn a_file_whose_curve_or_draws_seen_are_outside_their_bounds_is_refused() {
    use gt_core::budget::{CurvePoint, CURVE_DRAW_SANITY_MW};
    use gt_core::cpu_cap::CPU_CAP_SANITY_MHZ;

    let at = |cap_mhz: u32, mw: u32| CurvePoint { cap_mhz, mw };
    let good = vec![at(1_000, 26_000), at(1_500, 34_000), at(4_000, 152_000)];
    let file = BudgetFile { cpu_curve: good.clone(), curve_draw_seen_mw: vec![at(3_200, 120_000)], ..BudgetFile::default() };
    assert_eq!(file.flaw(), None);
    // A point at the top of `u32`, which once made the standing cap's rule
    // loop for ever: refused, in the curve and in the draws seen.
    let mut wild = good.clone();
    wild.push(at(u32::MAX, 160_000));
    let curve = BudgetFile { cpu_curve: wild, ..file.clone() };
    assert!(curve.flaw().unwrap().starts_with("its CPU curve holds a cap of 4294967295 MHz"), "{:?}", curve.flaw());
    let seen = BudgetFile { curve_draw_seen_mw: vec![at(CPU_CAP_SANITY_MHZ + 100, 1)], ..file.clone() };
    assert!(seen.flaw().unwrap().starts_with("its draws seen at each cap holds a cap"), "{:?}", seen.flaw());
    let below = BudgetFile { curve_draw_seen_mw: vec![at(900, 1)], ..file.clone() };
    assert!(below.flaw().is_some());
    // A draw above the bound, in either.
    let mut hot = good.clone();
    hot[2].mw = CURVE_DRAW_SANITY_MW + 1;
    assert!(BudgetFile { cpu_curve: hot, ..file.clone() }.flaw().unwrap().contains("above 2000000 mW"));
    let hot_seen = BudgetFile { curve_draw_seen_mw: vec![at(3_200, u32::MAX)], ..file.clone() };
    assert!(hot_seen.flaw().unwrap().contains("draw of 4294967295 mW"));
    // Out of order, as before.
    let order = BudgetFile { cpu_curve: vec![at(2_000, 1), at(1_500, 2)], ..file };
    assert_eq!(order.flaw().unwrap(), "its CPU curve is not in rising order of cap");
}

#[test]
fn a_draw_the_file_would_refuse_is_never_noted_as_seen() {
    use gt_core::budget::{CurvePoint, CURVE_DRAW_SANITY_MW};

    let curve = vec![CurvePoint { cap_mhz: 1_000, mw: 26_000 }, CurvePoint { cap_mhz: 4_000, mw: 152_000 }];
    let mut seen = Vec::new();
    let glitch = CurvePoint { cap_mhz: 3_200, mw: CURVE_DRAW_SANITY_MW + 1 };
    assert!(!curve::note_seen(&mut seen, &curve, glitch));
    assert!(!curve::note_seen(&mut seen, &curve, CurvePoint { cap_mhz: u32::MAX, mw: 200_000 }));
    assert!(seen.is_empty());
    assert!(curve::note_seen(&mut seen, &curve, CurvePoint { cap_mhz: 3_250, mw: 150_000 }));
    assert_eq!(seen, vec![CurvePoint { cap_mhz: 3_200, mw: 150_000 }]);
}

#[test]
fn the_file_round_trips_as_json() {
    let file = BudgetFile { reserve: Some(reserve(35_000)), ..BudgetFile::default() };
    let json = serde_json::to_value(&file).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["reserve"]["origin"], "entered");
    assert_eq!(serde_json::from_value::<BudgetFile>(json).unwrap(), file);
}

#[test]
fn the_calibrations_cap_says_that_the_calibration_set_it() {
    assert_eq!(
        ops::cap_account("S-1-5-21-1-2-3-1001"),
        "the calibration of the CPU minimum, for S-1-5-21-1-2-3-1001"
    );
}

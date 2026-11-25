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

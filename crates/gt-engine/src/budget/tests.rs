//! The numbers' file's rules, what is missing before switching on, and the
//! account the guard's hold is written for. Nothing here touches a file or
//! the power plan.

use gt_core::budget::{CalibrationOutcome, CalibrationStep, Reserve, ReserveOrigin};
use gt_core::cpu_cap::CoreGroupKind;
use gt_core::guard::{ClassHold, Drain, DrainSign};

use super::switch::missing_of;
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
fn a_file_with_a_reserve_that_could_not_have_been_stored_is_refused() {
    let mut file = BudgetFile::default();
    assert_eq!(file.flaw(), None);
    file.reserve = Some(reserve(35_000));
    assert_eq!(file.flaw(), None);
    let too_low = BudgetFile { reserve: Some(reserve(1_999)), ..file.clone() };
    assert!(too_low.flaw().unwrap().contains("out of bounds"));
    let too_high = BudgetFile { reserve: Some(reserve(150_001)), ..file };
    assert!(too_high.flaw().is_some());
}

/// The installed service's file: the curve, the CPU minimum, the draws
/// seen, the floor's draw and a learned limit beside the fields that stay,
/// and an outcome and a stamp of the CPU minimum's calibration.
const INSTALLED: &str = r#"{
  "version": 1,
  "reserve": {"mw": 31000, "origin": "measured", "at_unix_s": 1762790790, "idle_mw": 24000, "loaded_mw": 31000, "gpu_uncounted": false},
  "cpu_minimum": {"mw": 26000, "at_unix_s": 1762790500, "cap_mhz": 1000, "uncapped_mw": 152000},
  "last_calibration": {"step": "cpu_minimum", "at_unix_s": 1762790600, "stored": true, "text": "the CPU minimum is 26.0 W"},
  "enabled": true,
  "total_draw_limit_mw": 300000,
  "floor_draw_seen_mw": 27000,
  "cpu_curve": [{"cap_mhz": 1000, "mw": 26000}, {"cap_mhz": 4000, "mw": 152000}],
  "curve_draw_seen_mw": [{"cap_mhz": 3200, "mw": 120000}],
  "learned": {"mw": 285000, "at_unix_s": 1762790700, "draw_mw": 262000, "proof": "discharging"},
  "under_way": {"step": "cpu_minimum", "started_at_unix_s": 1762790800}
}"#;

#[test]
fn the_installed_services_file_loads_and_is_written_back_without_the_old_fields() {
    let file: BudgetFile = serde_json::from_str(INSTALLED).unwrap();
    assert_eq!(file.flaw(), None);
    assert_eq!(file.reserve.map(|reserve| reserve.mw), Some(31_000));
    assert!(file.enabled);
    assert_eq!(file.total_draw_limit_mw, Some(300_000));
    assert_eq!(file.last_calibration, None, "the CPU minimum's outcome reads as none");
    assert_eq!(file.under_way, None, "the CPU minimum's stamp reads as none");
    assert_eq!(file.last_drain, None);
    let json = serde_json::to_value(&file).unwrap();
    let keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys.len(), 5, "{keys:?}");
    for key in ["version", "reserve", "last_calibration", "enabled", "total_draw_limit_mw"] {
        assert!(keys.contains(&key), "{key} missing from {keys:?}");
    }
    for old in ["cpu_minimum", "floor_draw_seen_mw", "cpu_curve", "curve_draw_seen_mw", "learned"] {
        assert!(!keys.contains(&old), "{old} written again");
    }
    // A reserve's outcome and stamp stay.
    let mut json: serde_json::Value = serde_json::from_str(INSTALLED).unwrap();
    json["last_calibration"]["step"] = "reserve".into();
    json["under_way"]["step"] = "reserve".into();
    let file: BudgetFile = serde_json::from_value(json).unwrap();
    assert_eq!(file.last_calibration.map(|outcome| outcome.step), Some(CalibrationStep::Reserve));
    assert_eq!(file.under_way.map(|stamp| stamp.started_at_unix_s), Some(1_762_790_800));
}

#[test]
fn a_file_from_before_the_switch_reads_with_the_budget_off() {
    let file: BudgetFile = serde_json::from_str(r#"{"version": 1, "reserve": null, "last_calibration": null}"#).unwrap();
    assert_eq!(file, BudgetFile::default());
    assert!(!file.enabled);
}

#[test]
fn the_file_round_trips_as_json_with_the_newest_drain() {
    let file = BudgetFile {
        version: 1,
        reserve: Some(reserve(35_000)),
        last_calibration: Some(CalibrationOutcome {
            step: CalibrationStep::Reserve,
            at_unix_s: 1,
            stored: true,
            text: "stored".to_owned(),
        }),
        enabled: true,
        total_draw_limit_mw: Some(300_000),
        last_drain: Some(Drain {
            at_unix_s: 1_762_791_900,
            sign: DrainSign::Discharging,
            total_mw: Some(281_000),
            lowest: vec![
                ClassHold { class: 1, mhz: 1_000, kind: Some(CoreGroupKind::Performance) },
                ClassHold { class: 0, mhz: 1_000, kind: Some(CoreGroupKind::Efficiency) },
            ],
        }),
        under_way: None,
    };
    let mut json = serde_json::to_value(&file).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["reserve"]["origin"], "entered");
    assert_eq!(json["last_drain"]["sign"], "discharging");
    assert_eq!(json["last_drain"]["lowest"][0]["mhz"], 1_000);
    assert_eq!(json["last_drain"]["lowest"][0]["kind"], "performance");
    assert!(json.get("under_way").is_none(), "none is not written");
    assert_eq!(serde_json::from_value::<BudgetFile>(json.clone()).unwrap(), file);
    // A drain stored before the kind was kept is read, its groups by class alone.
    for low in json["last_drain"]["lowest"].as_array_mut().unwrap() {
        low.as_object_mut().unwrap().remove("kind");
    }
    let old = serde_json::from_value::<BudgetFile>(json).unwrap();
    let lowest = old.last_drain.unwrap().lowest;
    assert_eq!(lowest, [ClassHold { class: 1, mhz: 1_000, kind: None }, ClassHold { class: 0, mhz: 1_000, kind: None }]);
    // No drain yet: not written.
    let json = serde_json::to_value(BudgetFile::default()).unwrap();
    assert!(json.get("last_drain").is_none());
}

#[test]
fn what_is_missing_before_switching_on_each_in_a_short_sentence() {
    let stored = BudgetFile { reserve: Some(reserve(31_000)), ..BudgetFile::default() };
    assert!(missing_of(Some(330_000), &stored, Some(Some(true))).is_empty());
    assert_eq!(
        missing_of(None, &BudgetFile::default(), None),
        [NO_RATING, NO_RESERVE, BATTERY_NOT_READ]
    );
    assert_eq!(missing_of(Some(330_000), &stored, Some(Some(false))), [NO_BATTERY]);
    assert_eq!(missing_of(Some(330_000), &stored, Some(None)), [NO_BATTERY]);
    // The user's own limit is no limit in use without the rating it stays
    // within.
    let own = BudgetFile { total_draw_limit_mw: Some(120_000), ..stored.clone() };
    assert_eq!(missing_of(None, &own, Some(Some(true))), [NO_RATING]);
    assert!(missing_of(Some(330_000), &own, Some(Some(true))).is_empty());
    // A limit at or under the reserve leaves nothing.
    let tight = BudgetFile { total_draw_limit_mw: Some(31_000), ..stored };
    assert_eq!(
        missing_of(Some(330_000), &tight, Some(Some(true))),
        ["The limit of 31.0 W leaves nothing beside the reserve of 31.0 W."]
    );
    assert_eq!(
        (NO_RATING, NO_RESERVE, NO_BATTERY, BATTERY_NOT_READ),
        ("No adapter rating.", "No system reserve.", "No battery found.", "The battery has not been read yet.")
    );
}

#[test]
fn the_guards_hold_is_written_for_the_drain_guard() {
    assert_eq!(HOLD_ACCOUNT, "the drain guard");
}

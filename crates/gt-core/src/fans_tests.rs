//! Tests of the fan setting on the wire, its words, its validation, and
//! what a reading of the fans comes to.

use serde_json::json;

use super::*;
use crate::control::{ControlId, ControlValue, TuningValues};

fn point(temp_c: i32, percent: u32) -> FanPoint {
    FanPoint { temp_mc: temp_c * 1000, percent }
}

fn curve(points: &[(i32, u32)]) -> FanSetting {
    let points: Vec<FanPoint> = points.iter().map(|(t, p)| point(*t, *p)).collect();
    FanSetting::Curve { points: FanCurve::new(&points).unwrap() }
}

fn bounds() -> FanBounds {
    FanBounds {
        min_percent: 30,
        max_percent: 100,
        temp_mc: Some(55_000),
        limit_mc: Some(87_000),
        to_apply: true,
    }
}

fn refused(setting: FanSetting, bounds: &FanBounds) -> String {
    validate_fans(&setting, bounds).unwrap_err().to_string()
}

fn fan(index: u32, policy: FanPolicy, target: u32) -> FanRead {
    FanRead { index, policy: Ok(policy), target_percent: Ok(target) }
}

fn reading(fans: Vec<FanRead>) -> FansReading {
    FansReading { min_percent: 30, max_percent: 100, fans }
}

#[test]
fn the_five_modes_are_on_the_wire_as_the_contract_shows_them() {
    let cases = [
        (FanSetting::Automatic, json!({"mode": "automatic"})),
        (FanSetting::Fixed { percent: 60 }, json!({"mode": "fixed", "percent": 60})),
        (FanSetting::Max, json!({"mode": "max"})),
        (
            curve(&[(40, 30), (80, 100)]),
            json!({"mode": "curve", "points": [
                {"temp_mc": 40000, "percent": 30}, {"temp_mc": 80000, "percent": 100}
            ]}),
        ),
        (
            FanSetting::Target { temp_mc: 70_000, floor_percent: Some(30) },
            json!({"mode": "target", "temp_mc": 70000, "floor_percent": 30}),
        ),
        (
            FanSetting::Target { temp_mc: 70_000, floor_percent: None },
            json!({"mode": "target", "temp_mc": 70000}),
        ),
    ];
    for (setting, wire) in cases {
        assert_eq!(serde_json::to_value(setting).unwrap(), wire);
        assert_eq!(serde_json::from_value::<FanSetting>(wire).unwrap(), setting);
    }
}

#[test]
fn unknown_modes_unknown_fields_and_fields_of_another_mode_are_refused() {
    let refuse = |wire: serde_json::Value| {
        serde_json::from_value::<FanSetting>(wire.clone()).expect_err(&wire.to_string()).to_string()
    };
    assert!(refuse(json!({"mode": "turbo"})).contains("turbo"));
    assert!(refuse(json!({"mode": "fixed", "percent": 60, "rpm": 2000})).contains("rpm"));
    assert_eq!(
        refuse(json!({"mode": "automatic", "percent": 60})),
        "the fan mode `automatic` has no field `percent`"
    );
    assert_eq!(
        refuse(json!({"mode": "max", "floor_percent": 30})),
        "the fan mode `max` has no field `floor_percent`"
    );
    assert_eq!(refuse(json!({"mode": "fixed"})), "the fan mode `fixed` needs `percent`");
    assert_eq!(refuse(json!({"mode": "curve"})), "the fan mode `curve` needs `points`");
    assert_eq!(refuse(json!({"mode": "target"})), "the fan mode `target` needs `temp_mc`");
    assert!(refuse(json!({"percent": 60})).contains("mode"));
    // A negative speed is not a speed.
    assert!(serde_json::from_value::<FanSetting>(json!({"mode": "fixed", "percent": -5})).is_err());
    // A point with a field of its own is refused too.
    let odd = json!({"mode": "curve", "points": [{"temp_mc": 40000, "percent": 30, "x": 1}]});
    assert!(refuse(odd).contains('x'));
    // More points than a curve holds cannot be read at all.
    let nine: Vec<serde_json::Value> =
        (0..9).map(|i| json!({"temp_mc": 30000 + i * 5000, "percent": 30 + i})).collect();
    assert_eq!(
        refuse(json!({"mode": "curve", "points": nine})),
        "a fan curve has at most 8 points; this one has 9"
    );
}

#[test]
fn a_curve_is_held_in_place_and_equal_by_its_points() {
    fn copy<T: Copy>(_: T) {}
    let a = curve(&[(40, 30), (60, 55), (80, 100)]);
    copy(a);
    copy(TuningValues { fans: Some(a), ..TuningValues::default() });
    assert_eq!(a, curve(&[(40, 30), (60, 55), (80, 100)]));
    assert_ne!(a, curve(&[(40, 30), (60, 55)]));
    let eight: Vec<FanPoint> = (0..8).map(|i| point(30 + i * 5, 30)).collect();
    assert_eq!(FanCurve::new(&eight).unwrap().points(), &eight[..]);
    let nine: Vec<FanPoint> = (0..9).map(|i| point(30 + i * 5, 30)).collect();
    assert_eq!(FanCurve::new(&nine), None);
    assert!(FanCurve::new(&[]).unwrap().points().is_empty());
}

#[test]
fn each_mode_reads_in_the_words_people_use() {
    assert_eq!(FanSetting::Automatic.text(), "automatic");
    assert_eq!(FanSetting::Fixed { percent: 60 }.text(), "fixed 60 %");
    assert_eq!(FanSetting::Max.text(), "maximum");
    assert_eq!(curve(&[(40, 30), (60, 55), (80, 100)]).text(), "curve 40 C 30 %, 60 C 55 %, 80 C 100 %");
    let target = FanSetting::Target { temp_mc: 70_000, floor_percent: Some(30) };
    assert_eq!(target.text(), "target 70 C, floor 30 %");
    assert_eq!(FanSetting::Target { temp_mc: 70_000, floor_percent: None }.text(), "target 70 C");
    assert_eq!(FanSetting::Target { temp_mc: 70_500, floor_percent: None }.text(), "target 70.5 C");
    assert_eq!(ControlValue::Fans(FanSetting::Max).show(ControlId::Fans), "maximum");
    assert_eq!(ControlValue::Number(80_000).show(ControlId::GpuTempLimit), "80.0 C");
}

#[test]
fn the_fans_are_a_control_of_the_values_that_holds_no_number() {
    let none = TuningValues::default();
    let fixed = FanSetting::Fixed { percent: 60 };
    let values = TuningValues { gpu_temp_limit_mc: Some(80_000), fans: Some(fixed), ..none };
    assert_eq!(values.controls(), [ControlId::GpuTempLimit, ControlId::Fans]);
    assert_eq!(
        values.settings(),
        [
            (ControlId::GpuTempLimit, ControlValue::Number(80_000)),
            (ControlId::Fans, ControlValue::Fans(fixed)),
        ]
    );
    // Not one number: `value` and `with` say nothing of it.
    assert_eq!(values.value(ControlId::Fans), None);
    assert_eq!(none.with(ControlId::Fans, 60), None);
    assert_eq!(values.setting(ControlId::Fans), Some(ControlValue::Fans(fixed)));
    // `only`, `overlaid_with` and `with_setting` carry it.
    assert_eq!(values.only(ControlId::Fans), TuningValues { fans: Some(fixed), ..none });
    let newer = TuningValues { fans: Some(FanSetting::Max), ..none };
    let merged = values.overlaid_with(&newer);
    assert_eq!((merged.fans, merged.gpu_temp_limit_mc), (Some(FanSetting::Max), Some(80_000)));
    assert_eq!(none.overlaid_with(&values), values);
    assert_eq!(none.with_setting(ControlId::Fans, ControlValue::Number(60)), None);
    assert_eq!(none.with_setting(ControlId::PowerLimit, ControlValue::Fans(fixed)), None);
    assert!(!newer.is_empty());
    // Of the kind applied at start, alone or beside a safe value, now that
    // the guard is built (the fans' second slice).
    assert!(newer.safe_for_start_up());
    assert!(values.safe_for_start_up());
    // On the wire under `fans`, and left out when none is named.
    let json = serde_json::to_value(values).unwrap();
    assert_eq!(json, json!({"gpu_temp_limit_mc": 80000, "fans": {"mode": "fixed", "percent": 60}}));
    assert_eq!(serde_json::from_value::<TuningValues>(json).unwrap(), values);
    assert_eq!(serde_json::to_value(none).unwrap(), json!({}));
}

#[test]
fn fixed_speeds_and_floors_must_lie_in_the_range_the_card_reports() {
    let b = bounds();
    assert_eq!(validate_fans(&FanSetting::Fixed { percent: 30 }, &b), Ok(()));
    assert_eq!(validate_fans(&FanSetting::Fixed { percent: 100 }, &b), Ok(()));
    assert_eq!(
        refused(FanSetting::Fixed { percent: 20 }, &b),
        "a fixed speed of 20 % is outside the 30 % to 100 % this GPU allows for its fans"
    );
    assert_eq!(
        refused(FanSetting::Fixed { percent: 101 }, &b),
        "a fixed speed of 101 % is outside the 30 % to 100 % this GPU allows for its fans"
    );
    assert_eq!(
        refused(FanSetting::Target { temp_mc: 70_000, floor_percent: Some(10) }, &b),
        "a floor of 10 % is outside the 30 % to 100 % this GPU allows for its fans"
    );
    assert!(validate_fans(&FanSetting::Target { temp_mc: 70_000, floor_percent: None }, &b).is_ok());
    // Automatic and maximum take nothing to check.
    assert!(validate_fans(&FanSetting::Automatic, &b).is_ok());
    assert!(validate_fans(&FanSetting::Max, &b).is_ok());
    // Every refusal of a value is out of range.
    let error = validate_fans(&FanSetting::Fixed { percent: 20 }, &b).unwrap_err();
    assert!(error.is_out_of_range());
}

#[test]
fn a_curve_has_two_to_eight_points_whole_degrees_rising_and_never_falling_in_speed() {
    let b = bounds();
    assert!(validate_fans(&curve(&[(40, 30), (80, 100)]), &b).is_ok());
    assert!(validate_fans(&curve(&[(40, 30), (60, 30), (80, 100)]), &b).is_ok(), "level is allowed");
    assert_eq!(refused(curve(&[(40, 30)]), &b), "a fan curve has 2 to 8 points; this one has 1");
    assert_eq!(refused(curve(&[]), &b), "a fan curve has 2 to 8 points; this one has 0");
    let half = FanSetting::Curve {
        points: FanCurve::new(&[FanPoint { temp_mc: 40_500, percent: 30 }, point(80, 100)]).unwrap(),
    };
    assert_eq!(
        refused(half, &b),
        "the temperature of point 1 of the fan curve, 40.5 C, is not a whole number of degrees, \
         and fan temperatures are whole degrees"
    );
    assert_eq!(
        refused(curve(&[(40, 30), (60, 50), (60, 60)]), &b),
        "the temperatures of a fan curve must rise from point to point: point 3 is at 60 C, not \
         above the 60 C of point 2"
    );
    assert_eq!(
        refused(curve(&[(40, 30), (60, 55), (80, 40)]), &b),
        "the speed of a fan curve may not fall as the temperature rises: point 3 asks for 40 %, \
         below the 55 % of point 2"
    );
    assert_eq!(
        refused(curve(&[(40, 20), (80, 100)]), &b),
        "the speed of point 1 of the fan curve, 20 %, is outside the 30 % to 100 % this GPU \
         allows for its fans"
    );
}

#[test]
fn a_target_is_whole_degrees_from_40_c_to_10_c_under_the_limit() {
    let b = bounds();
    let target = |c: i32| FanSetting::Target { temp_mc: c * 1000, floor_percent: None };
    assert!(validate_fans(&target(40), &b).is_ok());
    assert!(validate_fans(&target(77), &b).is_ok());
    assert_eq!(
        refused(target(39), &b),
        "a temperature target of 39 C is below 40 C, the lowest temperature the fans are held at"
    );
    assert_eq!(
        refused(target(78), &b),
        "a temperature target of 78 C is above 77 C: it must stay at least 10 C under the GPU \
         temperature limit of 87 C"
    );
    // The limit named in the same apply is the one the caller hands in.
    let lower = FanBounds { limit_mc: Some(80_000), ..b };
    assert!(refused(target(71), &lower).contains("under the GPU temperature limit of 80 C"));
    assert_eq!(
        refused(FanSetting::Target { temp_mc: 70_500, floor_percent: None }, &b),
        "a temperature target of 70.5 C is not a whole number of degrees, and fan temperatures \
         are whole degrees"
    );
}

#[test]
fn a_speed_this_app_holds_needs_the_temperature_and_the_limit_to_be_read() {
    let no_temp = FanBounds { temp_mc: None, ..bounds() };
    let no_limit = FanBounds { limit_mc: None, ..bounds() };
    let fixed = FanSetting::Fixed { percent: 60 };
    let error = validate_fans(&fixed, &no_temp).unwrap_err();
    assert!(!error.is_out_of_range());
    assert_eq!(
        error.to_string(),
        "the fans are not set to fixed 60 % here, because the GPU's temperature cannot be read: a \
         speed this app holds has to be watched against the temperature. Automatic and maximum \
         need no temperature"
    );
    assert!(refused(fixed, &no_limit).contains("the GPU's temperature limit cannot be read"));
    assert!(refused(curve(&[(40, 30), (80, 100)]), &no_temp).contains("temperature cannot be read"));
    let target = FanSetting::Target { temp_mc: 70_000, floor_percent: None };
    assert!(refused(target, &no_limit).contains("temperature limit cannot be read"));
    // Automatic and maximum need neither.
    let neither = FanBounds { temp_mc: None, limit_mc: None, ..bounds() };
    assert!(validate_fans(&FanSetting::Automatic, &neither).is_ok());
    assert!(validate_fans(&FanSetting::Max, &neither).is_ok());
    // A check without a write judges the numbers only.
    let saving = FanBounds { to_apply: false, ..neither };
    assert!(validate_fans(&fixed, &saving).is_ok());
    assert!(validate_fans(&target, &saving).is_ok());
    assert!(validate_fans(&FanSetting::Fixed { percent: 10 }, &saving).is_err());
}

#[test]
fn what_the_fans_hold_is_one_setting_only_where_every_fan_agrees() {
    use FanPolicy::{Driver, Manual};
    let driver = reading(vec![fan(0, Driver, 40), fan(1, Driver, 45)]);
    assert_eq!(present(&driver), Present::One(FanSetting::Automatic));
    let fixed = reading(vec![fan(0, Manual, 60), fan(1, Manual, 60)]);
    assert_eq!(present(&fixed), Present::One(FanSetting::Fixed { percent: 60 }));
    let mixed = reading(vec![fan(0, Manual, 60), fan(1, Driver, 45)]);
    assert_eq!(
        present(&mixed).text(),
        "not at one setting (fan 0 under manual control at 60 %, fan 1 under the driver's control)"
    );
    let apart = reading(vec![fan(0, Manual, 60), fan(1, Manual, 70)]);
    assert!(matches!(present(&apart), Present::NotOne(_)));
    let odd = reading(vec![fan(0, FanPolicy::Unknown(7), 60)]);
    assert_eq!(
        present(&odd).text(),
        "not at one setting (fan 0 under a control policy this app does not know (7))"
    );
    let unread = reading(vec![FanRead {
        index: 1,
        policy: Err(GpuError::DeviceNotFound),
        target_percent: Ok(50),
    }]);
    assert!(matches!(present(&unread), Present::Unread(why) if why.contains("fan 1")));
    assert!(matches!(present(&reading(Vec::new())), Present::Unread(_)));
    assert_eq!(FanPolicy::from_raw(0), Driver);
    assert_eq!(FanPolicy::from_raw(1), Manual);
    assert_eq!(FanPolicy::from_raw(2), FanPolicy::Unknown(2));
}

#[test]
fn a_setting_is_in_place_by_policy_and_speed_with_one_percent_of_slack() {
    use FanPolicy::{Driver, Manual};
    let fixed = FanSetting::Fixed { percent: 60 };
    let at = |a: u32, b: u32| reading(vec![fan(0, Manual, a), fan(1, Manual, b)]);
    assert_eq!(in_place(&fixed, &at(60, 60)), InPlace::Yes(None));
    match in_place(&fixed, &at(61, 60)) {
        InPlace::Yes(Some(note)) => assert_eq!(
            note,
            "the fans were set to 60 % and fan 0 reads 61 %: taken as in place, since a driver \
             may round a speed by one percent"
        ),
        other => panic!("{other:?}"),
    }
    assert!(matches!(in_place(&fixed, &at(62, 60)), InPlace::No(_)));
    let driver = reading(vec![fan(0, Driver, 60), fan(1, Driver, 60)]);
    assert_eq!(in_place(&fixed, &driver), InPlace::No("automatic".into()));
    assert_eq!(in_place(&FanSetting::Automatic, &driver), InPlace::Yes(None));
    assert_eq!(in_place(&FanSetting::Automatic, &at(60, 60)), InPlace::No("fixed 60 %".into()));
    // Maximum is the top of the range read with it.
    assert!(matches!(in_place(&FanSetting::Max, &at(100, 99)), InPlace::Yes(Some(n)) if n.contains("fan 1 reads 99 %")));
    assert!(matches!(in_place(&FanSetting::Max, &at(100, 100)), InPlace::Yes(None)));
    assert!(matches!(in_place(&FanSetting::Max, &at(98, 100)), InPlace::No(_)));
    // The loop's modes: every fan under manual control, whatever its speed.
    assert_eq!(in_place(&curve(&[(40, 30), (80, 100)]), &at(35, 70)), InPlace::Yes(None));
    assert!(matches!(in_place(&curve(&[(40, 30), (80, 100)]), &driver), InPlace::No(_)));
    // What cannot be read is not judged.
    let unread = reading(vec![FanRead {
        index: 0,
        policy: Ok(Manual),
        target_percent: Err(GpuError::DeviceNotFound),
    }]);
    assert!(matches!(in_place(&fixed, &unread), InPlace::Unread(_)));
}

#[test]
fn clients_are_shown_the_setting_now_the_applied_one_and_every_fan() {
    use FanPolicy::Manual;
    let read = reading(vec![
        fan(0, Manual, 60),
        FanRead { index: 1, policy: Ok(Manual), target_percent: Err(GpuError::DeviceNotFound) },
    ]);
    let info = FansInfo::from_reading(&read, Some(FanSetting::Fixed { percent: 60 }));
    assert_eq!(info.setting, None);
    assert_eq!(info.applied, Some(FanSetting::Fixed { percent: 60 }));
    assert_eq!(info.fans[1], FanNow { index: 1, policy: Some(Manual), target_percent: None });
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["fans"][0], json!({"index": 0, "policy": "manual", "target_percent": 60}));
    assert_eq!(serde_json::to_value(FanPolicy::Unknown(7)).unwrap(), json!({"unknown": 7}));
    assert_eq!(serde_json::from_value::<FansInfo>(json.clone()).unwrap(), info);
    // Nothing of the loop or the guard until the engine says so; on the
    // wire always, and a client of slice A that sends none is read.
    assert_eq!(json["commanded_percent"], json!(null));
    assert_eq!((json["guard_holds"].clone(), json["guard_times"].clone()), (json!(false), json!(0)));
    assert_eq!((json["guard_last_at_unix_s"].clone(), json["not_given_back"].clone()), (json!(null), json!(null)));
    let older = json!({"setting": null, "applied": null, "fans": []});
    let read_back = serde_json::from_value::<FansInfo>(older).unwrap();
    assert!(!read_back.guard_holds && read_back.commanded_percent.is_none());
}

#[test]
fn a_curve_is_read_on_straight_lines_rounded_and_level_outside_its_points() {
    let FanSetting::Curve { points } = curve(&[(40, 30), (60, 55), (80, 100)]) else { unreachable!() };
    let at = |c: i64| points.percent_at(c * 1000).unwrap();
    // At the points.
    assert_eq!((at(40), at(60), at(80)), (30, 55, 100));
    // Level below the first and above the last.
    assert_eq!((at(0), at(-10), at(39), at(81), at(120)), (30, 30, 30, 100, 100));
    // Between them: 30 + 25 * 10 / 20 = 42.5, rounded up; 55 + 45 * 5 / 20 = 66.25.
    assert_eq!((at(50), at(65), at(70)), (43, 66, 78));
    assert_eq!(at(41), 31, "30 + 1.25");
    // In milli-degrees too, on the same line.
    assert_eq!(points.percent_at(50_400).unwrap(), 43);
    // A flat stretch stays flat.
    let FanSetting::Curve { points: flat } = curve(&[(40, 50), (60, 50)]) else { unreachable!() };
    assert_eq!(flat.percent_at(50_000), Some(50));
    // A curve without points gives nothing; a malformed one never divides by zero.
    assert_eq!(FanCurve::new(&[]).unwrap().percent_at(50_000), None);
    let same = FanCurve::new(&[point(50, 30), point(50, 60)]).unwrap();
    assert_eq!(same.percent_at(50_000), Some(30));
}

#[test]
fn a_setting_the_loop_runs_is_in_place_at_the_speed_it_last_commanded() {
    use FanPolicy::{Driver, Manual};
    let at = |a: u32, b: u32| reading(vec![fan(0, Manual, a), fan(1, Manual, b)]);
    assert_eq!(in_place_commanded(Commanded::Speed(55), &at(55, 55)), InPlace::Yes(None));
    assert!(matches!(in_place_commanded(Commanded::Speed(55), &at(54, 56)), InPlace::Yes(Some(_))));
    assert_eq!(in_place_commanded(Commanded::Speed(55), &at(57, 55)), InPlace::No("not at one setting (fan 0 under manual control at 57 %, fan 1 under manual control at 55 %)".into()));
    assert_eq!(in_place_commanded(Commanded::Speed(55), &at(70, 70)), InPlace::No("fixed 70 %".into()));
    let driver = reading(vec![fan(0, Driver, 55), fan(1, Driver, 55)]);
    assert_eq!(in_place_commanded(Commanded::Speed(55), &driver), InPlace::No("automatic".into()));
    // After a write that failed part of the way: any manual speed.
    assert_eq!(in_place_commanded(Commanded::AnyManual, &at(55, 70)), InPlace::Yes(None));
    assert_eq!(in_place_commanded(Commanded::AnyManual, &driver), InPlace::No("automatic".into()));
    // Unread stays unread.
    let unread = FansReading { fans: vec![FanRead { index: 0, policy: Err(GpuError::DeviceNotFound), target_percent: Ok(1) }], ..at(1, 1) };
    assert!(matches!(in_place_commanded(Commanded::Speed(1), &unread), InPlace::Unread(_)));
    // Who the guard watches.
    assert!(curve(&[(40, 30), (80, 100)]).guarded());
    assert!(FanSetting::Fixed { percent: 50 }.guarded());
    assert!(FanSetting::Target { temp_mc: 70_000, floor_percent: None }.guarded());
    assert!(!FanSetting::Max.guarded() && !FanSetting::Automatic.guarded());
}

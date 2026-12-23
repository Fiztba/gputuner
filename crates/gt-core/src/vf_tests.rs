use super::*;

/// The step of the laptop's curve, in kHz.
const STEP: i64 = 15_000;
/// NVML's range on the laptop brought inward to the step, in kHz.
const LOW: i64 = -990_000;
const HIGH: i64 = 990_000;

/// The development laptop's curve as it was read on 8 December
/// (`local/analysis/vf/read.txt`): for each of its 127 points, the voltage
/// in microvolts and the frequency the driver reported, in kHz, with every
/// offset 0.
const LAPTOP_READ: [(u32, u32); 127] = [
    (450000, 210000), (460000, 210000), (465000, 210000), (470000, 255000), (475000, 285000),
    (485000, 330000), (490000, 375000), (495000, 420000), (500000, 450000), (510000, 495000),
    (515000, 525000), (520000, 570000), (525000, 615000), (535000, 645000), (540000, 690000),
    (545000, 720000), (550000, 750000), (560000, 795000), (565000, 825000), (570000, 870000),
    (575000, 900000), (585000, 945000), (590000, 975000), (595000, 1005000), (600000, 1050000),
    (610000, 1080000), (615000, 1110000), (620000, 1140000), (625000, 1170000), (635000, 1215000),
    (640000, 1245000), (645000, 1275000), (650000, 1305000), (660000, 1335000), (665000, 1365000),
    (670000, 1395000), (675000, 1425000), (685000, 1455000), (690000, 1470000), (695000, 1500000),
    (700000, 1530000), (710000, 1545000), (715000, 1575000), (720000, 1605000), (725000, 1620000),
    (735000, 1650000), (740000, 1665000), (745000, 1695000), (750000, 1710000), (760000, 1725000),
    (765000, 1755000), (770000, 1770000), (775000, 1800000), (785000, 1815000), (790000, 1830000),
    (795000, 1860000), (800000, 1890000), (810000, 1920000), (815000, 1935000), (820000, 1965000),
    (825000, 1995000), (835000, 2010000), (840000, 2040000), (845000, 2055000), (850000, 2085000),
    (860000, 2100000), (865000, 2130000), (870000, 2145000), (875000, 2160000), (885000, 2190000),
    (890000, 2205000), (895000, 2220000), (900000, 2250000), (910000, 2265000), (915000, 2280000),
    (920000, 2295000), (925000, 2310000), (935000, 2340000), (940000, 2355000), (945000, 2370000),
    (950000, 2400000), (960000, 2415000), (965000, 2430000), (970000, 2445000), (975000, 2445000),
    (985000, 2460000), (990000, 2475000), (995000, 2490000), (1000000, 2505000), (1010000, 2505000),
    (1015000, 2520000), (1020000, 2535000), (1025000, 2535000), (1035000, 2550000), (1040000, 2550000),
    (1045000, 2565000), (1050000, 2565000), (1060000, 2580000), (1065000, 2580000), (1070000, 2580000),
    (1075000, 2595000), (1085000, 2595000), (1090000, 2595000), (1095000, 2595000), (1100000, 2595000),
    (1110000, 2595000), (1115000, 2595000), (1120000, 2595000), (1125000, 2595000), (1135000, 2595000),
    (1140000, 2595000), (1145000, 2595000), (1150000, 2595000), (1160000, 2595000), (1165000, 2595000),
    (1170000, 2595000), (1175000, 2595000), (1185000, 2595000), (1190000, 2595000), (1195000, 2595000),
    (1200000, 2595000), (1210000, 2595000), (1215000, 2595000), (1220000, 2595000), (1225000, 2595000),
    (1235000, 2595000), (1240000, 2595000),
];

/// A curve from `(voltage, own frequency)` rows, the first point fixed,
/// every changeable point with `offset_khz`; the reported frequency follows
/// the offset brought down to the step, as the laptop's did.
fn curve_of(rows: &[(u32, u32)], offset_khz: i32) -> VfCurve {
    VfCurve::new(
        rows.iter()
            .enumerate()
            .map(|(i, &(uv, own))| {
                let delta = (i >= 1).then_some(offset_khz);
                let follows = offset_in_steps(i64::from(delta.unwrap_or(0)), STEP);
                VfPoint {
                    index: i as u32,
                    voltage_uv: Some(uv),
                    stock_frequency_khz: Some(own),
                    effective_frequency_khz: Some((i64::from(own) + follows) as u32),
                    delta_khz: delta,
                    editable: i >= 1,
                }
            })
            .collect(),
    )
}

/// The laptop's curve as it was read, every offset `offset_khz`.
fn real_laptop(offset_khz: i32) -> VfCurve {
    curve_of(&LAPTOP_READ, offset_khz)
}

/// The voltage of point `i` of a curve like the development laptop's, in
/// microvolts: 450 mV, then 10 mV apart for 32 points and 5 mV apart after,
/// up to 1240 mV at point 126.
fn laptop_voltage_uv(i: u32) -> u32 {
    (450 + 10 * i.min(32) + 5 * i.saturating_sub(32)) * 1000
}

/// The frequency without offset of point `i`, in kHz: 210 MHz to 2595 MHz
/// in steps of 15 MHz.
fn laptop_frequency_khz(i: u32) -> u32 {
    (210 + 15 * (i * 159 / 126)) * 1000
}

/// A curve like the development laptop's: 127 points, the first fixed,
/// every offset `offset_khz`.
fn laptop(offset_khz: i32) -> VfCurve {
    let rows: Vec<(u32, u32)> = (0..127).map(|i| (laptop_voltage_uv(i), laptop_frequency_khz(i))).collect();
    curve_of(&rows, offset_khz)
}

/// Offsets for points `1..=n`, each from `offset`.
fn offsets(n: u32, offset: impl Fn(u32) -> i32) -> VfOffsets {
    let points: Vec<VfOffset> =
        (1..=n).map(|index| VfOffset { index, offset_khz: offset(index) }).collect();
    VfOffsets::new(&points).unwrap()
}

/// A shape setting.
fn shape(offset_khz: i32, limit_uv: Option<u32>) -> VfShapeSetting {
    VfShapeSetting { offset_khz, limit_uv }
}

#[test]
fn the_laptop_curve_is_as_measured() {
    let curve = laptop(0);
    assert_eq!(curve.len(), 127);
    assert_eq!(curve.editable_count(), 126);
    assert_eq!(laptop_voltage_uv(0), 450_000);
    assert_eq!(laptop_voltage_uv(126), 1_240_000);
    assert_eq!(laptop_frequency_khz(0), 210_000);
    assert_eq!(laptop_frequency_khz(126), 2_595_000);
    let real = real_laptop(0);
    assert_eq!((real.len(), real.editable_count()), (127, 126));
}

#[test]
fn the_step_of_the_laptops_curve_as_read_is_15_mhz() {
    assert_eq!(vf_step_khz(&real_laptop(0).points), 15_000);
    assert_eq!(vf_step_khz(&laptop(0).points), 15_000);
    // The reported frequencies are on the steps whatever the offsets: +10
    // MHz moves nothing, +15 MHz moves every changeable point by a step.
    assert_eq!(vf_step_khz(&real_laptop(10_000).points), 15_000);
    assert_eq!(vf_step_khz(&real_laptop(15_000).points), 15_000);
}

/// A curve of `count` points whose reported frequencies are `khz(i)`.
fn reported(count: u32, khz: impl Fn(u32) -> u32) -> VfCurve {
    VfCurve::new(
        (0..count)
            .map(|i| VfPoint {
                index: i,
                voltage_uv: Some(500_000 + i * 5_000),
                stock_frequency_khz: Some(khz(i)),
                effective_frequency_khz: Some(khz(i)),
                delta_khz: (i >= 1).then_some(0),
                editable: i >= 1,
            })
            .collect(),
    )
}

#[test]
fn the_step_is_the_divisor_of_the_reported_frequencies_made_whole_mhz() {
    // A divisor of 7500 kHz: 15 MHz, the smallest whole MHz it divides.
    let curve = reported(20, |i| 300_000 + 7_500 * (2 * i + 1));
    assert_eq!(vf_step_khz(&curve.points), 15_000);
    // 12500 kHz: 25 MHz.
    let curve = reported(20, |i| 500_000 + 12_500 * (2 * i + 1));
    assert_eq!(vf_step_khz(&curve.points), 25_000);
    // A divisor of 1 kHz: 1 MHz.
    let curve = reported(20, |i| 1_000_001 + 1_000 * i);
    assert_eq!(vf_step_khz(&curve.points), 1_000);
    // Fewer than 16 points read: 1 MHz, whatever they hold.
    let short = reported(15, |i| 210_000 + 15_000 * i);
    assert_eq!(vf_step_khz(&short.points), 1_000);
    assert_eq!(vf_step_khz(&reported(16, |i| 210_000 + 15_000 * i).points), 15_000);
    // A point whose frequency was not read is not counted.
    let mut unread = reported(16, |i| 210_000 + 15_000 * i);
    unread.points[3].effective_frequency_khz = None;
    assert_eq!(vf_step_khz(&unread.points), 1_000);
    assert_eq!(vf_step_khz(&[]), VF_STEP_FLOOR_KHZ);
}

#[test]
fn an_offset_is_brought_down_to_the_step_and_a_range_inward() {
    assert_eq!(offset_in_steps(10_000, STEP), 0);
    assert_eq!(offset_in_steps(50_000, STEP), 45_000);
    assert_eq!(offset_in_steps(45_000, STEP), 45_000);
    assert_eq!(offset_in_steps(-10_000, STEP), -15_000);
    assert_eq!(offset_in_steps(-30_000, STEP), -30_000);
    assert_eq!(inward_range(-1_000_000, 1_000_000, STEP), (LOW, HIGH));
    assert_eq!(inward_range(-1_000_000, 1_000_000, 1_000), (-1_000_000, 1_000_000));
    // Nothing but 0, and nothing at all.
    assert_eq!(inward_range(-10_000, 10_000, STEP), (0, 0));
    let (low, high) = inward_range(5_000, 10_000, STEP);
    assert!(low > high, "{low} {high}");
}

#[test]
fn the_wire_form_is_the_contracts() {
    let one = VfOffsets::new(&[VfOffset { index: 1, offset_khz: 15_000 }]).unwrap();
    let json = serde_json::to_string(&one).unwrap();
    assert_eq!(json, r#"{"points":[{"index":1,"offset_khz":15000}]}"#);
    assert_eq!(serde_json::from_str::<VfOffsets>(&json).unwrap(), one);
    // Unknown fields are refused, at the top and in a point.
    let extra = r#"{"points":[],"shape":"offset"}"#;
    assert!(serde_json::from_str::<VfOffsets>(extra).is_err());
    let extra_point = r#"{"points":[{"index":1,"offset_khz":0,"mv":900}]}"#;
    assert!(serde_json::from_str::<VfOffsets>(extra_point).is_err());
    assert!(serde_json::from_str::<VfOffsets>("{}").is_err());
}

#[test]
fn a_setting_is_points_or_a_shape_on_the_wire_and_what_is_applied_is_both() {
    let points = VfOffsets::new(&[VfOffset { index: 1, offset_khz: 15_000 }]).unwrap();
    let as_points = VfSetting::of_points(points);
    let json = serde_json::to_string(&as_points).unwrap();
    assert_eq!(json, r#"{"points":[{"index":1,"offset_khz":15000}]}"#);
    assert_eq!(serde_json::from_str::<VfSetting>(&json).unwrap(), as_points);
    let limit = VfSetting::of_shape(shape(45_000, Some(900_000)));
    let json = serde_json::to_string(&limit).unwrap();
    assert_eq!(json, r#"{"shape":{"offset_khz":45000,"limit_uv":900000}}"#);
    assert_eq!(serde_json::from_str::<VfSetting>(&json).unwrap(), limit);
    // No limit: null or absent.
    let plain = VfSetting::of_shape(shape(45_000, None));
    assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"shape":{"offset_khz":45000,"limit_uv":null}}"#);
    let absent = r#"{"shape":{"offset_khz":45000}}"#;
    assert_eq!(serde_json::from_str::<VfSetting>(absent).unwrap(), plain);
    // What is applied: the offsets written beside the shape.
    let made = VfSetting::made(points, shape(45_000, Some(900_000)));
    let json = serde_json::to_string(&made).unwrap();
    assert_eq!(
        json,
        r#"{"points":[{"index":1,"offset_khz":15000}],"shape":{"offset_khz":45000,"limit_uv":900000}}"#
    );
    assert_eq!(serde_json::from_str::<VfSetting>(&json).unwrap(), made);
    assert!(made.is_both() && !limit.is_both() && !as_points.is_both());
    assert_eq!(made.asked(), limit);
    assert_eq!(as_points.asked(), as_points);
    // Neither, and unknown fields, are refused.
    let error = serde_json::from_str::<VfSetting>("{}").unwrap_err().to_string();
    assert!(error.contains("names its points (\"points\") or a shape (\"shape\")"), "{error}");
    assert!(serde_json::from_str::<VfSetting>(r#"{"shape":{"offset_khz":0,"limit_mv":900}}"#).is_err());
    assert!(serde_json::from_str::<VfSetting>(r#"{"points":[],"offset_khz":0}"#).is_err());
    // The words: the shape where there is one.
    assert_eq!(limit.text(), "offset +45 MHz, voltage limit 900 mV");
    assert_eq!(made.text(), "offset +45 MHz, voltage limit 900 mV");
    assert_eq!(plain.text(), "offset +45 MHz");
    assert_eq!(VfSetting::of_shape(shape(0, None)).text(), "the GPU's own curve");
    assert_eq!(VfSetting::of_shape(shape(0, Some(900_000))).text(), "voltage limit 900 mV");
    assert_eq!(as_points.text(), "offset +15 MHz");
}

#[test]
fn a_setting_holds_at_most_254_points_and_unused_slots_stay_zero() {
    let full = offsets(254, |_| 1_000);
    assert_eq!(full.points().len(), MAX_VF_POINTS);
    let too_many: Vec<VfOffset> =
        (0..255).map(|index| VfOffset { index, offset_khz: 0 }).collect();
    assert!(VfOffsets::new(&too_many).is_none());
    let json = serde_json::to_string(&VfWire { points: too_many }).unwrap();
    let error = serde_json::from_str::<VfOffsets>(&json).unwrap_err().to_string();
    assert!(error.contains("at most 254 points; this one has 255"), "{error}");
    let error = serde_json::from_str::<VfSetting>(&json).unwrap_err().to_string();
    assert!(error.contains("at most 254 points; this one has 255"), "{error}");
    // Two settings with the same points are equal, however they were made.
    let a = offsets(3, |_| 5_000);
    let b = serde_json::from_str::<VfOffsets>(&serde_json::to_string(&a).unwrap()).unwrap();
    assert_eq!(a, b);
    assert_eq!(VfOffsets::default().points(), &[]);
}

#[test]
fn the_words_without_a_curve() {
    assert_eq!(offsets(126, |_| 0).text(), "the GPU's own curve");
    assert_eq!(offsets(126, |_| 45_000).text(), "offset +45 MHz");
    assert_eq!(offsets(126, |_| -30_000).text(), "offset -30 MHz");
    let some = offsets(126, |i| if i > 100 { -15_000 } else { 0 });
    assert_eq!(some.text(), "a curve changed at 26 points");
    assert_eq!(offsets(3, |i| if i == 2 { 1_000 } else { 0 }).text(), "a curve changed at 1 point");
}

#[test]
fn the_offsets_in_force_are_read_from_every_changeable_point() {
    let curve = laptop(30_000);
    let now = VfOffsets::in_force(&curve).unwrap();
    assert_eq!(now, offsets(126, |_| 30_000));
    let mut unread = curve.clone();
    unread.points[5].delta_khz = None;
    assert_eq!(VfOffsets::in_force(&unread), None);
}

#[test]
fn an_offset_on_every_point_within_the_range_is_accepted() {
    let curve = laptop(0);
    for offset in [0, 45_000, -30_000, 990_000, -990_000] {
        let curve_offsets = offset_shape(&curve, offset).unwrap();
        assert_eq!(validate_vf(&curve_offsets, &curve, LOW, HIGH, STEP), Ok(()), "{offset}");
    }
}

#[test]
fn the_points_must_be_the_changeable_points_once_each_in_order() {
    let curve = laptop(0);
    let fewer = offsets(125, |_| 0);
    let error = validate_vf(&fewer, &curve, LOW, HIGH, STEP).unwrap_err();
    assert_eq!(
        error.to_string(),
        "a V/F curve names every point of this GPU's curve that can be changed, once each and in \
         order (126 points, 1 to 126); this one names 125 points"
    );
    let more = offsets(127, |_| 0);
    let error = validate_vf(&more, &curve, LOW, HIGH, STEP).unwrap_err();
    assert!(error.to_string().ends_with("this one names 127 points"), "{error}");
    // The fixed first point is not one of them.
    let with_first: Vec<VfOffset> =
        (0..127).map(|index| VfOffset { index, offset_khz: 0 }).collect();
    let error = validate_vf(&VfOffsets::new(&with_first).unwrap(), &curve, LOW, HIGH, STEP);
    assert!(error.unwrap_err().to_string().ends_with("names point 0 where point 1 comes"));
    // Twice the same point.
    let mut twice: Vec<VfOffset> = offsets(126, |_| 0).points().to_vec();
    twice[4].index = 4;
    let error = validate_vf(&VfOffsets::new(&twice).unwrap(), &curve, LOW, HIGH, STEP);
    assert!(error.unwrap_err().to_string().ends_with("names point 4 where point 5 comes"));
    // A curve with nothing to change takes nothing.
    let error = validate_vf(&VfOffsets::default(), &VfCurve::default(), -1, 1, 1_000).unwrap_err();
    assert!(error.to_string().contains("has no point that can be changed"), "{error}");
    assert!(error.is_out_of_range());
}

#[test]
fn an_offset_must_be_on_the_step_and_within_the_range() {
    let curve = laptop(0);
    let off = offsets(126, |i| if i == 12 { 50_000 } else { 45_000 });
    let error = validate_vf(&off, &curve, LOW, HIGH, STEP).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the V/F curve moves in steps of 15 MHz on this GPU: the offset of point 12 (570 mV), +50 \
         MHz, is not one (the nearest are +45 MHz and +60 MHz)"
    );
    assert!(error.is_out_of_range());
    // Below zero, the nearest are the steps either side of it.
    let below = offsets(126, |_| -10_000);
    let error = validate_vf(&below, &curve, LOW, HIGH, STEP).unwrap_err();
    assert!(error.to_string().ends_with("-10 MHz, is not one (the nearest are -15 MHz and 0 MHz)"), "{error}");
    // On a step of 1 MHz, a part of a MHz is off it.
    let half = offsets(126, |_| 50_500);
    let error = validate_vf(&half, &curve, -1_000_000, 1_000_000, 1_000).unwrap_err();
    assert!(error.to_string().starts_with("the V/F curve moves in steps of 1 MHz on this GPU"), "{error}");
    assert!(error.to_string().ends_with("(the nearest are +50 MHz and +51 MHz)"), "{error}");
    // The range is the inward one.
    let high = offsets(126, |_| 1_005_000);
    let error = validate_vf(&high, &curve, LOW, HIGH, STEP).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the offset of point 1 (460 mV), +1005 MHz, is outside the -990 MHz to +990 MHz this GPU \
         allows for the V/F curve"
    );
    assert!(error.is_out_of_range());
}

#[test]
fn a_raised_curve_reaches_a_clock_at_a_lower_voltage() {
    let curve = laptop(0);
    // Its own curve has 1680 MHz at 1000 mV.
    let own = curve.points[78].stock_frequency_khz.unwrap();
    assert_eq!((own, limit_reaching(&curve, 0, own)), (1_680_000, Some(1_000_000)));
    let limit = limit_reaching(&curve, 90_000, own).unwrap();
    let there = curve.points.iter().find(|point| point.voltage_uv == Some(limit)).unwrap();
    assert!(there.stock_frequency_khz.unwrap() + 90_000 >= own && limit < 1_000_000, "{there:?}");
    // The nearest step counts, as for a clock that was measured.
    assert_eq!(limit_reaching(&curve, 0, own + 7_000), Some(1_000_000));
    assert!(limit_reaching(&curve, 0, own + 8_000) > Some(1_000_000));
    // The last point is no limit, and what no point reaches has none.
    let last = curve.points.last().unwrap().stock_frequency_khz.unwrap();
    assert_eq!((limit_reaching(&curve, 0, last), limit_reaching(&curve, 0, last + 90_000)), (None, None));
    assert_eq!(limit_reaching(&VfCurve::new(Vec::new()), 0, own), None);
}

#[test]
fn a_curve_may_not_fall_but_may_be_flat() {
    let curve = laptop(0);
    // Point 60 drops 105 MHz under point 59.
    let falling = offsets(126, |i| if i == 60 { -105_000 } else { 0 });
    let error = validate_vf(&falling, &curve, LOW, HIGH, STEP).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the V/F curve may not fall: point 60 (910 mV) would run at 1230 MHz, below the 1320 MHz \
         of point 59 (905 mV)"
    );
    // Flat from point 78 (1000 mV) up: allowed.
    let flat = limit_shape(&curve, 0, 1_000_000).unwrap();
    assert_eq!(validate_vf(&flat, &curve, LOW, HIGH, STEP), Ok(()));
    // Below zero on every point is allowed: the fixed first point is not
    // part of the rule, though point 1 then runs under it.
    let under = offsets(126, |_| -105_000);
    assert!(laptop_frequency_khz(1) - 105_000 < laptop_frequency_khz(0));
    assert_eq!(validate_vf(&under, &curve, LOW, HIGH, STEP), Ok(()));
}

#[test]
fn a_frequency_that_was_not_read_stops_the_check() {
    let mut curve = laptop(0);
    curve.points[7].stock_frequency_khz = None;
    let error = validate_vf(&offsets(126, |_| 0), &curve, LOW, HIGH, STEP).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the frequency of point 7 (520 mV) could not be read, so whether the curve falls cannot \
         be told; nothing is written"
    );
    assert!(!error.is_out_of_range());
}

#[test]
fn the_offset_shape_both_ways() {
    let curve = laptop(0);
    let made = offset_shape(&curve, 45_000).unwrap();
    assert_eq!(made, offsets(126, |_| 45_000));
    assert_eq!(shape_of(&curve, &made), VfShape::Offset { offset_khz: 45_000 });
    assert_eq!(shape_of(&curve, &made).text(), "offset +45 MHz");
    let own = offset_shape(&curve, 0).unwrap();
    assert_eq!(shape_of(&curve, &own), VfShape::Own);
    assert_eq!(shape_of(&curve, &own).text(), "the GPU's own");
    assert_eq!(offset_shape(&VfCurve::default(), 0), Err(VfShapeError::NoPoints));
}

#[test]
fn the_voltage_limit_shape_both_ways() {
    let curve = laptop(0);
    let made = limit_shape(&curve, 45_000, 1_000_000).unwrap();
    // Point 78 is at 1000 mV: it and every point below have the offset.
    assert_eq!(laptop_voltage_uv(78), 1_000_000);
    let top = i64::from(laptop_frequency_khz(78)) + 45_000;
    for point in made.points() {
        let stock = i64::from(laptop_frequency_khz(point.index));
        if point.index <= 78 {
            assert_eq!(point.offset_khz, 45_000, "point {}", point.index);
        } else {
            assert_eq!(stock + i64::from(point.offset_khz), top, "point {}", point.index);
        }
    }
    assert_eq!(validate_vf(&made, &curve, LOW, HIGH, STEP), Ok(()));
    let shape = shape_of(&curve, &made);
    assert_eq!(shape, VfShape::Limit { offset_khz: 45_000, limit_uv: 1_000_000 });
    assert_eq!(shape.text(), "offset +45 MHz, voltage limit 1000 mV");
    assert_eq!(
        VfShape::Limit { offset_khz: 45_000, limit_uv: 900_000 }.text(),
        "offset +45 MHz, voltage limit 900 mV"
    );
    // A limit between two points is taken at the one at or below it.
    assert_eq!(limit_shape(&curve, 45_000, 1_004_999).unwrap(), made);
    // No offset: only the limit is named.
    let plain = limit_shape(&curve, 0, 1_000_000).unwrap();
    assert_eq!(shape_of(&curve, &plain).text(), "voltage limit 1000 mV");
    // At or above the top point it is the offset alone.
    assert_eq!(limit_shape(&curve, 45_000, 1_300_000).unwrap(), offset_shape(&curve, 45_000).unwrap());
    // Under the lowest changeable point there is nothing to take it at.
    assert_eq!(
        limit_shape(&curve, 0, 455_000).unwrap_err().to_string(),
        "no point of the V/F curve that can be changed is at or under 455 mV: the lowest is at \
         460 mV"
    );
}

#[test]
fn every_offset_a_shape_makes_on_the_laptops_curve_is_on_its_step() {
    let curve = real_laptop(0);
    for offset_khz in [-90_000, -15_000, 0, 15_000, 45_000, 105_000] {
        for limit_mv in (460..=1240).step_by(5) {
            let made = limit_shape(&curve, offset_khz, limit_mv * 1000).unwrap();
            for point in made.points() {
                assert_eq!(i64::from(point.offset_khz) % STEP, 0, "{offset_khz} {limit_mv} {point:?}");
            }
        }
    }
    // Flat from 900 mV with +45 MHz: the top sits 300 MHz lower, on a step.
    let made = limit_shape(&curve, 45_000, 900_000).unwrap();
    assert_eq!(made.points()[125].offset_khz, 2_250_000 + 45_000 - 2_595_000);
    assert_eq!(validate_vf(&made, &curve, LOW, HIGH, STEP), Ok(()));
}

#[test]
fn a_low_voltage_limit_needs_offsets_outside_the_laptops_range() {
    // Flat from 630 mV (point 18, 540 MHz) asks the top point (2595 MHz)
    // for -2055 MHz: the range refuses it, and nothing is clamped.
    let curve = laptop(0);
    let made = limit_shape(&curve, 0, 630_000).unwrap();
    let error = validate_vf(&made, &curve, LOW, HIGH, STEP).unwrap_err();
    assert!(matches!(error, VfRefusal::OutOfRange { .. }), "{error}");
}

#[test]
fn the_flat_stretch_brings_its_offsets_down_to_the_step() {
    let mut curve = laptop(0);
    // Point 3 sits half a MHz above a whole MHz: the curve's step is 1 MHz.
    curve.points[3].stock_frequency_khz = Some(laptop_frequency_khz(2) + 500);
    curve.points[3].effective_frequency_khz = Some(laptop_frequency_khz(2) + 500);
    assert_eq!(vf_step_khz(&curve.points), 1_000);
    let made = limit_shape(&curve, 0, laptop_voltage_uv(2)).unwrap();
    // 0.5 MHz under: brought down to -1 MHz.
    assert_eq!(made.points()[2], VfOffset { index: 3, offset_khz: -1_000 });
}

#[test]
fn a_flat_stretch_of_the_curve_itself_is_found_again_at_its_last_point() {
    let mut curve = laptop(0);
    // Points 40 to 42 have one frequency without offset.
    for i in [41, 42] {
        curve.points[i].stock_frequency_khz = Some(laptop_frequency_khz(40));
        curve.points[i].effective_frequency_khz = Some(laptop_frequency_khz(40));
    }
    let made = limit_shape(&curve, 30_000, laptop_voltage_uv(40)).unwrap();
    // The offsets at 41 and 42 are the offset too: the limit read back is
    // the last point of that stretch, and it makes the same offsets.
    let shape = shape_of(&curve, &made);
    assert_eq!(shape, VfShape::Limit { offset_khz: 30_000, limit_uv: laptop_voltage_uv(42) });
    assert_eq!(limit_shape(&curve, 30_000, laptop_voltage_uv(42)).unwrap(), made);
}

#[test]
fn any_other_curve_is_named_by_how_many_points_changed() {
    let curve = laptop(0);
    let odd = offsets(126, |i| if i % 2 == 0 { 15_000 } else { 0 });
    assert_eq!(shape_of(&curve, &odd), VfShape::Other { changed: 63 });
    assert_eq!(shape_of(&curve, &odd).text(), "changed at 63 points");
    // Offsets for other points are another curve, whatever they hold.
    assert_eq!(shape_of(&curve, &offsets(5, |_| 15_000)), VfShape::Other { changed: 5 });
}

#[test]
fn a_shape_is_made_with_its_limit_at_the_voltage_of_its_point() {
    let curve = real_laptop(0);
    // 905 mV is between the points at 900 mV and 910 mV.
    let made = make_shape(&curve, shape(45_000, Some(905_000))).unwrap();
    assert_eq!(made.shape(), Some(shape(45_000, Some(900_000))));
    assert_eq!(made.offsets(), Some(limit_shape(&curve, 45_000, 900_000).unwrap()));
    assert_eq!(made.text(), "offset +45 MHz, voltage limit 900 mV");
    // At or above the last point nothing is flat: no limit.
    let top = make_shape(&curve, shape(45_000, Some(1_300_000))).unwrap();
    assert_eq!(top.shape(), Some(shape(45_000, None)));
    assert_eq!(top.offsets(), Some(offset_shape(&curve, 45_000).unwrap()));
    // No limit: the offset everywhere; 0 is the GPU's own curve.
    let own = make_shape(&curve, shape(0, None)).unwrap();
    assert!(own.offsets().unwrap().is_own());
    assert_eq!(own.text(), "the GPU's own curve");
    assert_eq!(
        make_shape(&curve, shape(0, Some(300_000))).unwrap_err(),
        VfShapeError::BelowCurve { limit_uv: 300_000, lowest_uv: 460_000 }
    );
}

#[test]
fn an_apply_resolves_points_as_they_are_and_a_shape_into_offsets_and_refuses_both() {
    let curve = real_laptop(0);
    let points = VfSetting::of_points(offsets(126, |_| 45_000));
    assert_eq!(resolve_vf(&points, &curve, LOW, HIGH), Ok(points));
    let asked = VfSetting::of_shape(shape(45_000, Some(905_000)));
    let made = resolve_vf(&asked, &curve, LOW, HIGH).unwrap();
    assert_eq!(made, make_shape(&curve, shape(45_000, Some(905_000))).unwrap());
    assert!(made.is_both());
    // Both in one request.
    let both = VfSetting::made(offsets(126, |_| 45_000), shape(45_000, None));
    let error = resolve_vf(&both, &curve, LOW, HIGH).unwrap_err();
    assert_eq!(
        error.to_string(),
        "a V/F curve is asked for either as points or as a shape, and this one names both; send \
         one of them"
    );
    assert!(error.is_out_of_range());
    // No changeable point at or under the limit.
    let low = VfSetting::of_shape(shape(45_000, Some(300_000)));
    let error = resolve_vf(&low, &curve, LOW, HIGH).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the V/F curve cannot be set to offset +45 MHz, voltage limit 300 mV: no point of the V/F \
         curve that can be changed is at or under 300 mV: the lowest is at 460 mV"
    );
    assert!(error.is_out_of_range());
    // An offset off the step.
    let off = VfSetting::of_shape(shape(50_000, None));
    let error = resolve_vf(&off, &curve, LOW, HIGH).unwrap_err();
    assert!(matches!(error, VfRefusal::NotOnStep { .. }), "{error}");
    // The flat part needs an offset outside the range: flat from 700 mV
    // (1530 MHz), point 91 (2535 MHz) would need -1005 MHz, and the top
    // point -1065 MHz.
    let flat = VfSetting::of_shape(shape(0, Some(700_000)));
    let error = resolve_vf(&flat, &curve, LOW, HIGH).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the offset of point 91 (1020 mV), -1005 MHz, is outside the -990 MHz to +990 MHz this \
         GPU allows for the V/F curve"
    );
}

#[test]
fn a_limit_made_on_one_day_keeps_its_name_while_its_offsets_stay_though_the_curve_moves() {
    let day_one = real_laptop(0);
    let applied = make_shape(&day_one, shape(45_000, Some(900_000))).unwrap();
    let written = applied.offsets().unwrap();
    let on = |curve: &VfCurve| {
        let mut curve = curve.clone();
        for point in curve.points.iter_mut().filter(|point| point.editable) {
            let offset = written.points().iter().find(|w| w.index == point.index).unwrap().offset_khz;
            point.delta_khz = Some(offset);
            let own = i64::from(point.stock_frequency_khz.unwrap());
            point.effective_frequency_khz = Some((own + offset_in_steps(i64::from(offset), STEP)) as u32);
        }
        curve
    };
    let now = on(&day_one);
    assert_eq!(in_place(&written, &now), VfInPlace::Yes);
    assert_eq!(curve_name(&now, &written, Some(&applied)), VfShape::Limit { offset_khz: 45_000, limit_uv: 900_000 });
    // The next day 29 points from 925 mV up read a step higher, 14 between
    // 470 mV and 775 mV a step lower; the offsets in force are untouched.
    let mut day_two = day_one.clone();
    for point in day_two.points.iter_mut() {
        let uv = point.voltage_uv.unwrap();
        let shift: i64 = if uv >= 925_000 { 15_000 } else if (470_000..=775_000).contains(&uv) && point.index % 3 == 0 { -15_000 } else { 0 };
        let moved = |khz: Option<u32>| khz.map(|khz| (i64::from(khz) + shift) as u32);
        point.stock_frequency_khz = moved(point.stock_frequency_khz);
        point.effective_frequency_khz = moved(point.effective_frequency_khz);
    }
    let later = on(&day_two);
    assert_eq!(in_place(&written, &later), VfInPlace::Yes, "the offsets in force are the ones written");
    assert_ne!(shape_of(&later, &written), VfShape::Limit { offset_khz: 45_000, limit_uv: 900_000 });
    assert_eq!(
        curve_name(&later, &written, Some(&applied)),
        VfShape::Limit { offset_khz: 45_000, limit_uv: 900_000 },
        "named by the shape it was made from"
    );
    // Made afresh that day, the same shape makes a flat top again.
    let again = make_shape(&day_two, shape(45_000, Some(900_000))).unwrap();
    assert_eq!(shape_of(&day_two, &again.offsets().unwrap()), VfShape::Limit { offset_khz: 45_000, limit_uv: 900_000 });
    // Offsets in force that are not the ones written are named by what
    // they make; so are points applied without a shape.
    let other = offsets(126, |_| 15_000);
    assert_eq!(curve_name(&later, &other, Some(&applied)), VfShape::Offset { offset_khz: 15_000 });
    let points = VfSetting::of_points(other);
    assert_eq!(curve_name(&later, &other, Some(&points)), VfShape::Offset { offset_khz: 15_000 });
    assert_eq!(curve_name(&later, &other, None), VfShape::Offset { offset_khz: 15_000 });
}

#[test]
fn what_clients_are_shown_gives_the_curve_back() {
    let curve = laptop(15_000);
    let applied = Some(VfSetting::of_points(offsets(126, |_| 15_000)));
    let info = VfCurveInfo::from_curve(&curve, applied, Some(0));
    assert_eq!(info.offsets, Some(offsets(126, |_| 15_000)));
    assert_eq!(info.points.len(), 127);
    assert_eq!(info.points[0].offset_khz, None);
    assert_eq!(info.curve(STEP), curve);
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["graphics_clock_offset_khz"], 0);
    assert_eq!(json["points"][1]["offset_khz"], 15_000);
    assert_eq!(json["applied"]["points"][0]["index"], 1);
    assert!(json["applied"].get("shape").is_none());
    assert_eq!(serde_json::from_value::<VfCurveInfo>(json).unwrap(), info);
    // An offset off the step: the reported frequency follows the part on
    // the step, and the curve comes back exactly with the control's step.
    let ten = real_laptop(10_000);
    let info = VfCurveInfo::from_curve(&ten, None, None);
    assert_eq!(info.curve(STEP), ten);
    assert_eq!(info.name(STEP), Some(VfShape::Offset { offset_khz: 10_000 }));
    // Applied from a shape: the shape beside the offsets, and the name.
    let made = make_shape(&real_laptop(0), shape(45_000, Some(905_000))).unwrap();
    let written = real_laptop(0);
    let mut held = written.clone();
    for (point, set) in held.points.iter_mut().skip(1).zip(made.offsets().unwrap().points()) {
        point.delta_khz = Some(set.offset_khz);
        let own = i64::from(point.stock_frequency_khz.unwrap());
        point.effective_frequency_khz = Some((own + i64::from(set.offset_khz)) as u32);
    }
    let info = VfCurveInfo::from_curve(&held, Some(made), Some(0));
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["applied"]["shape"]["limit_uv"], 900_000);
    assert_eq!(info.name(STEP), Some(VfShape::Limit { offset_khz: 45_000, limit_uv: 900_000 }));
}

#[test]
fn a_curve_holds_what_was_set_only_when_every_point_reads_it_exactly() {
    let wanted = offsets(126, |_| 15_000);
    assert_eq!(in_place(&wanted, &laptop(15_000)), VfInPlace::Yes);
    // A driver that rounds to 15 MHz steps: +20 MHz reads +15 MHz.
    let twenty = offsets(126, |_| 20_000);
    assert_eq!(
        in_place(&twenty, &laptop(15_000)),
        VfInPlace::Differs(
            "other offsets at 126 points, the first point 1 (460 mV) at +15 MHz in place of +20 \
             MHz"
                .to_owned()
        )
    );
    let mut one_off = laptop(15_000);
    one_off.points[12].delta_khz = Some(0);
    assert_eq!(
        in_place(&wanted, &one_off),
        VfInPlace::Differs(
            "another offset at 1 point, point 12 (570 mV) at 0 MHz in place of +15 MHz".to_owned()
        )
    );
    let mut unread = laptop(15_000);
    unread.points[3].delta_khz = None;
    assert_eq!(
        in_place(&wanted, &unread),
        VfInPlace::Unread("the offset of point 3 (480 mV) could not be read".to_owned())
    );
    assert_eq!(
        in_place(&offsets(5, |_| 15_000), &laptop(15_000)),
        VfInPlace::Differs("a curve of 126 points that can be changed, where 5 were set".to_owned())
    );
}

#[test]
fn millivolts_are_shown_with_no_more_decimals_than_needed() {
    assert_eq!(millivolts_text(900_000), "900 mV");
    assert_eq!(millivolts_text(706_250), "706.25 mV");
    assert_eq!(millivolts_text(1_000), "1 mV");
}

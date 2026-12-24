use super::*;

#[test]
fn control_ids_have_their_wire_names_in_write_order() {
    let names: Vec<&str> = ControlId::ALL.iter().map(|id| id.as_str()).collect();
    // The memory clock offset is written after the limits and the platform
    // power budget.
    let expected = [
        "gpu_temp_limit",
        "vf_curve",
        "power_limit",
        "core_rail_current_limit",
        "input_current_limit",
        "memory_rail_current_limit",
        "platform_envelope",
        "mem_clock_offset",
        "fans",
    ];
    assert_eq!(names, expected);
    for id in ControlId::ALL {
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{}\"", id.as_str()));
        assert_eq!(id.to_string(), id.as_str());
        assert!(!id.label().is_empty());
    }
    assert!(ControlId::ALL.windows(2).all(|pair| pair[0] < pair[1]));
    // Only the temperature limit is reduce-only.
    let reduce_only: Vec<ControlId> =
        ControlId::ALL.into_iter().filter(|id| id.reduce_only()).collect();
    assert_eq!(reduce_only, [ControlId::GpuTempLimit]);
    assert_eq!(ControlId::GpuTempLimit.unit(), ControlUnit::MillidegreesC);
    assert_eq!(serde_json::to_string(&ControlUnit::MillidegreesC).unwrap(), r#""millidegrees_c""#);
    assert_eq!(serde_json::to_string(&ControlId::PowerLimit.unit()).unwrap(), r#""milliwatts""#);
    assert_eq!(ControlId::PlatformEnvelope.unit(), ControlUnit::Milliwatts);
    assert_eq!(ControlId::PlatformEnvelope.label(), "the platform power budget");
    assert_eq!(serde_json::to_string(&ControlId::VfCurve.unit()).unwrap(), r#""kilohertz""#);
    assert_eq!(serde_json::to_string(&ControlId::Fans.unit()).unwrap(), r#""percent""#);
}

#[test]
fn tuning_values_leave_out_what_is_not_touched() {
    let none = TuningValues::default();
    assert!(none.is_empty() && none.controls().is_empty());
    assert_eq!(serde_json::to_string(&none).unwrap(), "{}");
    assert_eq!(serde_json::from_str::<TuningValues>("{}").unwrap(), none);
    assert_eq!(serde_json::from_str::<TuningValues>(r#"{"gpu_temp_limit_mc":null}"#).unwrap(), none);

    let some = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
    assert_eq!(some.controls(), [ControlId::GpuTempLimit]);
    assert_eq!(some.value(ControlId::GpuTempLimit), Some(80_000));
    assert_eq!(some.value(ControlId::PowerLimit), None);
    let json = serde_json::to_string(&some).unwrap();
    assert_eq!(json, r#"{"gpu_temp_limit_mc":80000}"#);
    assert_eq!(serde_json::from_str::<TuningValues>(&json).unwrap(), some);
    // A control this build does not know is refused, not silently dropped.
    assert!(serde_json::from_str::<TuningValues>(r#"{"core_voltage_uv":900000}"#).is_err());
    let mixed = r#"{"gpu_temp_limit_mc":80000,"core_clock_offset_khz":500000}"#;
    assert!(serde_json::from_str::<TuningValues>(mixed).is_err());
    // A fraction of a milli-degree, or text, is not a value.
    assert!(serde_json::from_str::<TuningValues>(r#"{"gpu_temp_limit_mc":80000.5}"#).is_err());
    assert!(serde_json::from_str::<TuningValues>(r#"{"gpu_temp_limit_mc":"80"}"#).is_err());
}

#[test]
fn tuning_values_combine_by_control() {
    let older = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
    let newer = TuningValues { gpu_temp_limit_mc: Some(78_000), ..TuningValues::default() };
    let none = TuningValues::default();
    assert_eq!(older.overlaid_with(&newer), newer);
    assert_eq!(older.overlaid_with(&none), older);
    assert_eq!(none.overlaid_with(&newer), newer);
    // One control out of a set, for one write.
    assert_eq!(older.only(ControlId::GpuTempLimit), older);
    assert_eq!(older.only(ControlId::PowerLimit), none);
    assert_eq!(none.only(ControlId::GpuTempLimit), none);
}

#[test]
fn the_vf_curve_is_named_carried_and_shown_but_is_no_number() {
    use crate::vf::{VfOffset, VfOffsets, VfSetting};
    let none = TuningValues::default();
    let curve = VfSetting::from(
        VfOffsets::new(&[
            VfOffset { index: 1, offset_khz: 15_000 },
            VfOffset { index: 2, offset_khz: 15_000 },
        ])
        .unwrap(),
    );
    let values = TuningValues {
        gpu_temp_limit_mc: Some(80_000),
        vf_curve: Some(curve),
        power_limit_mw: Some(150_000),
        ..none
    };
    // On the wire as the contract shows it, after the temperature limit.
    let json = serde_json::to_string(&values).unwrap();
    assert_eq!(
        json,
        r#"{"gpu_temp_limit_mc":80000,"vf_curve":{"points":[{"index":1,"offset_khz":15000},{"index":2,"offset_khz":15000}]},"power_limit_mw":150000}"#
    );
    assert_eq!(serde_json::from_str::<TuningValues>(&json).unwrap(), values);
    let unknown = r#"{"vf_curve":{"points":[],"limit_mv":900}}"#;
    assert!(serde_json::from_str::<TuningValues>(unknown).is_err());
    // Written second, after the temperature limit.
    let order = [ControlId::GpuTempLimit, ControlId::VfCurve, ControlId::PowerLimit];
    assert_eq!(values.controls(), order);
    // Not one number: `value` and `with` answer `None`.
    assert_eq!(values.value(ControlId::VfCurve), None);
    assert_eq!(none.with(ControlId::VfCurve, 15_000), None);
    assert_eq!(values.setting(ControlId::VfCurve), Some(ControlValue::Curve(curve)));
    assert_eq!(ControlValue::Curve(curve).number(), None);
    assert_eq!(ControlValue::Curve(curve).fans(), None);
    assert_eq!(ControlValue::Number(1).curve(), None);
    assert_eq!(ControlValue::Curve(curve).show(ControlId::VfCurve), "offset +15 MHz");
    // Set, taken alone and overlaid like every other control.
    let alone = TuningValues { vf_curve: Some(curve), ..none };
    assert_eq!(none.with_setting(ControlId::VfCurve, ControlValue::Curve(curve)), Some(alone));
    assert_eq!(none.with_setting(ControlId::Fans, ControlValue::Curve(curve)), None);
    assert_eq!(none.with_setting(ControlId::VfCurve, ControlValue::Number(1)), None);
    assert_eq!(values.only(ControlId::VfCurve), alone);
    let own = VfSetting::from(
        VfOffsets::new(&[
            VfOffset { index: 1, offset_khz: 0 },
            VfOffset { index: 2, offset_khz: 0 },
        ])
        .unwrap(),
    );
    let newer = TuningValues { vf_curve: Some(own), ..none };
    assert_eq!(values.overlaid_with(&newer).vf_curve, Some(own));
    assert_eq!(values.overlaid_with(&none).vf_curve, Some(curve));
    // A shape is carried whole, and replaces points whole.
    let shape = VfSetting::of_shape(crate::vf::VfShapeSetting { offset_khz: 45_000, limit_uv: Some(900_000) });
    let shaped = TuningValues { vf_curve: Some(shape), ..none };
    assert_eq!(
        serde_json::to_string(&shaped).unwrap(),
        r#"{"vf_curve":{"shape":{"offset_khz":45000,"limit_uv":900000}}}"#
    );
    assert_eq!(values.overlaid_with(&shaped).vf_curve, Some(shape));
    assert_eq!(ControlValue::Curve(shape).show(ControlId::VfCurve), "offset +45 MHz, voltage limit 900 mV");
    // A clock: never applied at start, and not reduce-only.
    assert!(!alone.safe_for_start_up());
    assert!(!ControlId::VfCurve.reduce_only());
    assert_eq!(ControlId::VfCurve.label(), "the V/F curve");
}

#[test]
fn only_values_that_cannot_make_the_gpu_unstable_are_safe_for_start_up() {
    // The temperature limit, and the power and current values this build
    // applies within the factory range only.
    let safe: Vec<ControlId> =
        ControlId::ALL.into_iter().filter(|id| id.safe_for_start_up()).collect();
    let expected = [
        ControlId::GpuTempLimit,
        ControlId::PowerLimit,
        ControlId::CoreRailCurrentLimit,
        ControlId::InputCurrentLimit,
        ControlId::MemoryRailCurrentLimit,
        ControlId::PlatformEnvelope,
        // With the guard of the fans' second slice.
        ControlId::Fans,
    ];
    assert_eq!(safe, expected);
    let none = TuningValues::default();
    let fans = Some(crate::fans::FanSetting::Target { temp_mc: 70_000, floor_percent: None });
    assert!(TuningValues { fans, ..none }.safe_for_start_up());
    let clock = TuningValues { fans, memory_clock_offset_khz: Some(100_000), ..none };
    assert!(!clock.safe_for_start_up(), "a clock beside them is not");
    assert!(TuningValues { gpu_temp_limit_mc: Some(80_000), ..none }.safe_for_start_up());
    // Whatever the value: the range is the engine's to check, not this rule's.
    assert!(TuningValues { gpu_temp_limit_mc: Some(i32::MAX), ..none }.safe_for_start_up());
    assert!(TuningValues { power_limit_mw: Some(150_000), ..none }.safe_for_start_up());
    let both = TuningValues {
        power_limit_mw: Some(150_000),
        platform_envelope_mw: Some(230_000),
        ..none
    };
    assert!(both.safe_for_start_up());
    // Nothing named is nothing to apply, and so not safe.
    assert!(!none.safe_for_start_up());
}

#[test]
fn the_power_values_are_named_read_set_and_kept_apart_by_control() {
    let none = TuningValues::default();
    let values = TuningValues {
        gpu_temp_limit_mc: Some(85_000),
        power_limit_mw: Some(150_000),
        platform_envelope_mw: Some(230_000),
        ..none
    };
    // Written in the fixed order: temperature, power limit, platform budget.
    let order = [ControlId::GpuTempLimit, ControlId::PowerLimit, ControlId::PlatformEnvelope];
    assert_eq!(values.controls(), order);
    assert_eq!(values.value(ControlId::PowerLimit), Some(150_000));
    assert_eq!(values.value(ControlId::PlatformEnvelope), Some(230_000));
    assert_eq!(values.only(ControlId::PowerLimit), TuningValues { power_limit_mw: Some(150_000), ..none });
    let budget = values.only(ControlId::PlatformEnvelope);
    assert_eq!(budget, TuningValues { platform_envelope_mw: Some(230_000), ..none });
    assert_eq!(values.only(ControlId::Fans), none);
    // On the wire each carries its unit in its name, and what is not named is left out.
    let json = serde_json::to_string(&values.only(ControlId::PowerLimit)).unwrap();
    assert_eq!(json, r#"{"power_limit_mw":150000}"#);
    let json = serde_json::to_string(&values).unwrap();
    assert_eq!(serde_json::from_str::<TuningValues>(&json).unwrap(), values);
    assert!(json.contains(r#""platform_envelope_mw":230000"#));
    // Newer values replace older ones control by control.
    let newer = TuningValues { power_limit_mw: Some(140_000), ..none };
    let merged = values.overlaid_with(&newer);
    assert_eq!(merged.power_limit_mw, Some(140_000));
    assert_eq!(merged.platform_envelope_mw, Some(230_000));
    assert_eq!(merged.gpu_temp_limit_mc, Some(85_000));
    // `with` sets one control's value, and refuses what does not fit.
    assert_eq!(none.with(ControlId::PowerLimit, 150_000), Some(newer.overlaid_with(&TuningValues {
        power_limit_mw: Some(150_000),
        ..none
    })));
    assert_eq!(none.with(ControlId::PlatformEnvelope, 230_000).unwrap().platform_envelope_mw, Some(230_000));
    assert_eq!(none.with(ControlId::GpuTempLimit, 80_000).unwrap().gpu_temp_limit_mc, Some(80_000));
    assert_eq!(none.with(ControlId::PowerLimit, -1), None);
    assert_eq!(none.with(ControlId::PowerLimit, i64::from(u32::MAX) + 1), None);
    assert_eq!(none.with(ControlId::Fans, 50), None);
}

#[test]
fn the_current_limits_are_controls_in_milliamperes_between_power_limit_and_budget() {
    let none = TuningValues::default();
    let rails = [
        (ControlId::CoreRailCurrentLimit, "core_rail_current_limit_ma", 189_000),
        (ControlId::InputCurrentLimit, "input_current_limit_ma", 12_000),
        (ControlId::MemoryRailCurrentLimit, "memory_rail_current_limit_ma", 30_000),
    ];
    for (id, field, value) in rails {
        assert_eq!(id.unit(), ControlUnit::Milliamperes);
        assert!(id.safe_for_start_up() && !id.reduce_only());
        let one = none.with(id, value).unwrap();
        assert_eq!(one.controls(), [id]);
        assert_eq!(one.value(id), Some(value));
        // On the wire the field carries its unit in its name.
        let json = serde_json::to_string(&one).unwrap();
        assert_eq!(json, format!("{{\"{field}\":{value}}}"));
        assert_eq!(serde_json::from_str::<TuningValues>(&json).unwrap(), one);
        assert_eq!(one.only(id), one);
        assert_eq!(one.only(ControlId::PowerLimit), none);
        assert_eq!(none.with(id, -1), None);
    }
    assert_eq!(serde_json::to_string(&ControlUnit::Milliamperes).unwrap(), r#""milliamperes""#);
    assert_eq!(ControlId::CoreRailCurrentLimit.label(), "the core rail current limit");
    assert_eq!(ControlId::InputCurrentLimit.label(), "the input current limit");
    assert_eq!(ControlId::MemoryRailCurrentLimit.label(), "the memory rail current limit");

    // Every field of the set belongs to one control, and they come in the
    // fixed order: a field added later cannot be left out.
    let mut all = none;
    let numbers = ControlId::ALL.into_iter().filter(|id| none.with(*id, 1).is_some());
    for (n, id) in numbers.enumerate() {
        all = all.with(id, 1_000 * (n as i64 + 1)).unwrap();
    }
    let json: serde_json::Value = serde_json::to_value(all).unwrap();
    assert_eq!(json.as_object().unwrap().len(), all.controls().len());
    assert_eq!(all.controls().len(), 7);
    let in_order: Vec<ControlId> =
        ControlId::ALL.into_iter().filter(|id| all.value(*id).is_some()).collect();
    assert_eq!(all.controls(), in_order);
    // The memory clock offset is among them, and is not of the safe kind.
    assert!(!all.safe_for_start_up());
    let mut limits = all;
    limits.memory_clock_offset_khz = None;
    assert!(limits.safe_for_start_up());
    // Newer values replace older ones control by control.
    let newer = none.with(ControlId::InputCurrentLimit, 11_500).unwrap();
    let merged = all.overlaid_with(&newer);
    assert_eq!(merged.input_current_limit_ma, Some(11_500));
    assert_eq!(merged.core_rail_current_limit_ma, all.core_rail_current_limit_ma);
    assert_eq!(merged.platform_envelope_mw, all.platform_envelope_mw);

    // A current limit: tenths of an ampere, or a value the GPU reports.
    let id = ControlId::InputCurrentLimit;
    let check = |value| validate_value(id, value, 1_000, 12_434, CURRENT_STEP_MA, &[1_000, 12_434]);
    for good in [1_000, 1_100, 12_000, 12_400, 12_434] {
        assert_eq!(check(good), Ok(()), "{good}");
    }
    assert_eq!(check(12_050), Err(ValueError::NotOnStep { control: id, value: 12_050, step: 100 }));
    let out = check(12_500).unwrap_err();
    let expected =
        "12.5 A is outside the 1.0 A to 12.434 A this GPU allows for the input current limit";
    assert_eq!(out.to_string(), expected);
    let step = check(12_050).unwrap_err();
    let expected = "12.05 A is not a whole multiple of 0.1 A, the step of the input current limit";
    assert_eq!(step.to_string(), expected);
    assert_eq!(ControlUnit::Milliamperes.format(189_000), "189.0 A");
    assert_eq!(ControlUnit::Milliamperes.format(1), "0.001 A");
}

#[test]
fn a_power_value_must_be_in_range_and_a_whole_watt_or_a_value_the_gpu_reports() {
    let id = ControlId::PowerLimit;
    let check = |value| validate_value(id, value, 5_000, 175_000, POWER_STEP_MW, &[5_000, 150_000, 175_000]);
    for good in [5_000, 6_000, 150_000, 174_000, 175_000] {
        assert_eq!(check(good), Ok(()), "{good}");
    }
    assert_eq!(check(4_000), Err(ValueError::OutOfRange { control: id, value: 4_000, min: 5_000, max: 175_000 }));
    assert_eq!(check(176_000), Err(ValueError::OutOfRange { control: id, value: 176_000, min: 5_000, max: 175_000 }));
    assert_eq!(check(150_500), Err(ValueError::NotOnStep { control: id, value: 150_500, step: 1_000 }));
    // A value the hardware itself reports is accepted off the grid, but
    // only inside the range.
    let odd = |value| validate_value(id, value, 5_000, 175_000, POWER_STEP_MW, &[12_434, 180_500]);
    assert_eq!(odd(12_434), Ok(()));
    assert!(matches!(odd(180_500), Err(ValueError::OutOfRange { .. })));
    assert!(matches!(odd(12_435), Err(ValueError::NotOnStep { .. })));
    // An empty range accepts nothing; a step that is not positive accepts
    // only what the hardware reports.
    assert!(validate_value(id, 10_000, 20_000, 10_000, 1_000, &[10_000]).is_err());
    assert!(validate_value(id, 10_000, 5_000, 20_000, 0, &[]).is_err());
    assert_eq!(validate_value(id, 10_000, 5_000, 20_000, 0, &[10_000]), Ok(()));
}

#[test]
fn refusals_of_a_power_value_are_plain_sentences_in_watts() {
    let out = ValueError::OutOfRange {
        control: ControlId::PowerLimit,
        value: 180_000,
        min: 5_000,
        max: 175_000,
    };
    let expected = "180.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit";
    assert_eq!(out.to_string(), expected);
    let step = ValueError::NotOnStep { control: ControlId::PlatformEnvelope, value: 230_500, step: 1_000 };
    let expected = "230.5 W is not a whole multiple of 1.0 W, the step of the platform power budget";
    assert_eq!(step.to_string(), expected);
    // Each unit as people write it; a milliwatt is not shown as zero.
    assert_eq!(ControlUnit::Milliwatts.format(175_000), "175.0 W");
    assert_eq!(ControlUnit::Milliwatts.format(1), "0.001 W");
    assert_eq!(ControlUnit::MillidegreesC.format(87_000), "87.0 C");
    assert_eq!(ControlUnit::Percent.format(40), "40 %");
}

#[test]
fn the_memory_clock_offset_is_a_signed_control_in_khz_written_last() {
    let id = ControlId::MemClockOffset;
    assert_eq!(id.unit(), ControlUnit::Kilohertz);
    assert_eq!(id.label(), "the memory clock offset");
    assert!(!id.reduce_only() && !id.safe_for_start_up());
    assert_eq!(ControlId::ALL[ControlId::ALL.len() - 2], id);
    assert!(id > ControlId::PlatformEnvelope && id < ControlId::Fans);

    let none = TuningValues::default();
    let up = none.with(id, 150_000).unwrap();
    assert_eq!(up.memory_clock_offset_khz, Some(150_000));
    assert_eq!(up.controls(), [id]);
    assert_eq!(up.value(id), Some(150_000));
    assert_eq!(up.only(id), up);
    assert_eq!(up.only(ControlId::PowerLimit), none);
    // Below zero is a value like any other.
    let down = none.with(id, -200_000).unwrap();
    assert_eq!(down.value(id), Some(-200_000));
    assert_eq!(none.with(id, 0).unwrap().value(id), Some(0));
    assert_eq!(none.with(id, i64::from(i32::MAX) + 1), None);
    assert_eq!(none.with(id, i64::from(i32::MIN) - 1), None);
    // On the wire it carries its unit in its name, signed.
    let json = serde_json::to_string(&down).unwrap();
    assert_eq!(json, r#"{"memory_clock_offset_khz":-200000}"#);
    assert_eq!(serde_json::from_str::<TuningValues>(&json).unwrap(), down);
    // As earlier builds wrote it, in the vendor library's scale: half of it.
    let read = |json: &str| serde_json::from_str::<TuningValues>(json);
    assert_eq!(read(r#"{"mem_clock_offset_khz":-400000}"#).unwrap(), down);
    assert_eq!(read(r#"{"mem_clock_offset_khz":1201000}"#).unwrap().value(id), Some(600_500));
    let twice = read(r#"{"mem_clock_offset_khz":2000,"memory_clock_offset_khz":1000}"#).unwrap_err();
    assert!(twice.to_string().contains("named twice"), "{twice}");
    // Written after the limits and the platform power budget.
    let mut values = up;
    values.gpu_temp_limit_mc = Some(80_000);
    values.platform_envelope_mw = Some(230_000);
    let order = [ControlId::GpuTempLimit, ControlId::PlatformEnvelope, id];
    assert_eq!(values.controls(), order);
    // A profile that holds it cannot be applied at start, whatever else it holds.
    assert!(!values.safe_for_start_up() && !up.safe_for_start_up());
    // Newer values replace older ones control by control.
    let merged = values.overlaid_with(&down);
    assert_eq!(merged.memory_clock_offset_khz, Some(-200_000));
    assert_eq!(merged.gpu_temp_limit_mc, Some(80_000));
}

#[test]
fn an_offset_reads_in_signed_mhz_and_must_be_whole_mhz() {
    let unit = ControlUnit::Kilohertz;
    assert_eq!(unit.format(150_000), "+150 MHz");
    assert_eq!(unit.format(-200_000), "-200 MHz");
    assert_eq!(unit.format(0), "0 MHz");
    assert_eq!(unit.format(150_500), "+150.5 MHz");
    assert_eq!(unit.format(-1), "-0.001 MHz");
    assert_eq!(unit.format(3_000_000), "+3000 MHz");
    // A step carries no sign.
    assert_eq!(unit.format_step(MEM_CLOCK_OFFSET_STEP_KHZ), "1 MHz");
    assert_eq!(ControlUnit::Milliwatts.format_step(1_000), "1.0 W");

    let id = ControlId::MemClockOffset;
    let check = |value| {
        validate_value(id, value, -1_000_000, 3_000_000, MEM_CLOCK_OFFSET_STEP_KHZ, &[])
    };
    for good in [-1_000_000, -200_000, 0, 150_000, 3_000_000] {
        assert_eq!(check(good), Ok(()), "{good}");
    }
    let off = check(150_500).unwrap_err();
    assert_eq!(off, ValueError::NotOnStep { control: id, value: 150_500, step: 1_000 });
    assert_eq!(
        off.to_string(),
        "+150.5 MHz is not a whole multiple of 1 MHz, the step of the memory clock offset"
    );
    let out = check(3_001_000).unwrap_err();
    assert_eq!(
        out.to_string(),
        "+3001 MHz is outside the -1000 MHz to +3000 MHz this GPU allows for the memory clock \
         offset"
    );
}

#[test]
fn control_info_is_flat_on_the_wire_and_keeps_its_nulls() {
    let info = ControlInfo {
        id: ControlId::GpuTempLimit,
        state: CapabilityState::Unverified,
        unit: ControlUnit::MillidegreesC,
        min: Some(75_000),
        max: Some(87_000),
        step: Some(1_000),
        current: Some(87_000),
        applied: None,
        reduce_only: true,
        note: Some("the first change is a test".into()),
        ceiling: None,
        fans: None,
        vf_curve: None,
    };
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "gpu_temp_limit", "state": "unverified", "unit": "millidegrees_c",
            "min": 75000, "max": 87000, "step": 1000, "current": 87000, "applied": null,
            "reduce_only": true, "note": "the first change is a test", "ceiling": null
        })
    );
    assert_eq!(serde_json::from_value::<ControlInfo>(json).unwrap(), info);

    let gone = ControlInfo {
        id: ControlId::PowerLimit,
        state: CapabilityState::unavailable("not settable here"),
        unit: ControlUnit::Milliwatts,
        min: None,
        max: None,
        step: None,
        current: None,
        applied: None,
        reduce_only: false,
        note: None,
        ceiling: None,
        fans: None,
        vf_curve: None,
    };
    let json = serde_json::to_value(&gone).unwrap();
    assert_eq!(json["state"], "unavailable");
    assert_eq!(json["reason"], "not settable here");
    assert!(json["min"].is_null() && json["note"].is_null());
    assert_eq!(json.as_object().unwrap().len(), 12);
    assert_eq!(serde_json::from_value::<ControlInfo>(json).unwrap(), gone);
}

#[test]
fn a_trusted_baseline_bounds_by_its_factory_default_and_the_reported_maximum() {
    let bound = |reading_default, reading_max, factory| {
        reduce_only_upper_bound(reading_default, reading_max, true, factory, Some(1))
    };
    // The lower of the two, whichever it is; the value observed at baseline
    // time and the default reported now play no part.
    assert_eq!(bound(Some(99_000), Some(90_000), Some(87_000)), Some(87_000));
    assert_eq!(bound(Some(70_000), Some(85_000), Some(87_000)), Some(85_000));
    assert_eq!(bound(None, None, Some(87_000)), Some(87_000));
    // A default another tool raised since the baseline does not raise it.
    assert_eq!(bound(Some(95_000), Some(95_000), Some(87_000)), Some(87_000));
    // No factory default in the baseline: nothing in it can be trusted as
    // one, so the untrusted rule decides.
    assert_eq!(bound(Some(88_000), Some(90_000), None), Some(1));
    assert_eq!(
        reduce_only_upper_bound(Some(88_000), Some(90_000), true, None, None),
        Some(88_000)
    );
}

#[test]
fn an_untrusted_baseline_bounds_by_the_lowest_value_that_is_known() {
    let bound = |reading_default, reading_max, observed| {
        // The baseline's own "default" is not a factory value and is ignored.
        reduce_only_upper_bound(reading_default, reading_max, false, Some(1), observed)
    };
    assert_eq!(bound(Some(87_000), Some(90_000), Some(85_000)), Some(85_000));
    assert_eq!(bound(Some(84_000), Some(90_000), Some(85_000)), Some(84_000));
    assert_eq!(bound(Some(87_000), Some(83_000), Some(85_000)), Some(83_000));
    // Whatever is missing is left out.
    assert_eq!(bound(None, Some(90_000), Some(85_000)), Some(85_000));
    assert_eq!(bound(Some(87_000), None, None), Some(87_000));
    assert_eq!(bound(None, Some(90_000), None), Some(90_000));
    assert_eq!(bound(None, None, Some(85_000)), Some(85_000));
    // Nothing known: no bound, and so no change.
    assert_eq!(bound(None, None, None), None);
    assert_eq!(reduce_only_upper_bound(None, None, true, None, None), None);
}

#[test]
fn a_temperature_limit_must_be_in_range_and_a_whole_degree() {
    let check = |value| validate_gpu_temp_limit(value, 75_000, 87_000, GPU_TEMP_LIMIT_STEP_MC);
    for ok in [75_000, 80_000, 87_000] {
        assert_eq!(check(ok), Ok(()), "{ok}");
    }
    let out = |value_mc| TempLimitError::OutOfRange { value_mc, min_mc: 75_000, max_mc: 87_000 };
    assert_eq!(check(74_000), Err(out(74_000)));
    assert_eq!(check(88_000), Err(out(88_000)));
    assert_eq!(check(87_001), Err(out(87_001)));
    assert_eq!(check(i64::MAX), Err(out(i64::MAX)));
    assert_eq!(check(i64::MIN), Err(out(i64::MIN)));
    let off = |value_mc| TempLimitError::NotOnStep { value_mc, step_mc: 1_000 };
    assert_eq!(check(80_500), Err(off(80_500)));
    assert_eq!(check(86_999), Err(off(86_999)));
    // An empty range and a step that is not positive accept nothing.
    assert!(validate_gpu_temp_limit(80_000, 87_000, 75_000, 1_000).is_err());
    assert!(validate_gpu_temp_limit(80_000, 75_000, 87_000, 0).is_err());
    assert!(validate_gpu_temp_limit(80_000, 75_000, 87_000, -1_000).is_err());
    // Below zero the step still counts whole degrees.
    assert_eq!(validate_gpu_temp_limit(-5_000, -10_000, 0, 1_000), Ok(()));
    assert!(validate_gpu_temp_limit(-5_500, -10_000, 0, 1_000).is_err());
}

#[test]
fn refusals_are_plain_sentences_in_degrees() {
    let out = TempLimitError::OutOfRange { value_mc: 90_000, min_mc: 75_000, max_mc: 87_000 };
    assert_eq!(
        out.to_string(),
        "90.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit"
    );
    let off = TempLimitError::NotOnStep { value_mc: 80_500, step_mc: 1_000 };
    assert_eq!(
        off.to_string(),
        "80.5 C is not a whole multiple of 1.0 C, the step of the GPU temperature limit"
    );
    assert_eq!(format_temp_mc(87_000), "87.0 C");
    assert_eq!(format_temp_mc(87_301), "87.301 C");
    assert_eq!(format_temp_mc(80_250), "80.25 C");
    assert_eq!(format_temp_mc(0), "0.0 C");
    assert_eq!(format_temp_mc(-500), "-0.5 C");
    assert_eq!(format_temp_mc(-12_000), "-12.0 C");
    assert_eq!(format_temp_mc(i64::MIN), "-9223372036854775.808 C");
}

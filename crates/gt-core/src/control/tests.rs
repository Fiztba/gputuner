use super::*;

#[test]
fn control_ids_have_their_wire_names_in_write_order() {
    let names: Vec<&str> = ControlId::ALL.iter().map(|id| id.as_str()).collect();
    assert_eq!(names, ["gpu_temp_limit", "vf_curve", "mem_clock_offset", "power_limit", "fans"]);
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

    let some = TuningValues { gpu_temp_limit_mc: Some(80_000) };
    assert_eq!(some.controls(), [ControlId::GpuTempLimit]);
    assert_eq!(some.value(ControlId::GpuTempLimit), Some(80_000));
    assert_eq!(some.value(ControlId::PowerLimit), None);
    let json = serde_json::to_string(&some).unwrap();
    assert_eq!(json, r#"{"gpu_temp_limit_mc":80000}"#);
    assert_eq!(serde_json::from_str::<TuningValues>(&json).unwrap(), some);
    // A control this build does not know is refused, not silently dropped.
    assert!(serde_json::from_str::<TuningValues>(r#"{"core_voltage_uv":900000}"#).is_err());
    let mixed = r#"{"gpu_temp_limit_mc":80000,"mem_clock_offset_khz":500000}"#;
    assert!(serde_json::from_str::<TuningValues>(mixed).is_err());
    // A fraction of a milli-degree, or text, is not a value.
    assert!(serde_json::from_str::<TuningValues>(r#"{"gpu_temp_limit_mc":80000.5}"#).is_err());
    assert!(serde_json::from_str::<TuningValues>(r#"{"gpu_temp_limit_mc":"80"}"#).is_err());
}

#[test]
fn tuning_values_combine_by_control() {
    let older = TuningValues { gpu_temp_limit_mc: Some(80_000) };
    let newer = TuningValues { gpu_temp_limit_mc: Some(78_000) };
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
fn only_values_that_cannot_make_the_gpu_unstable_are_safe_for_start_up() {
    // Today that is the temperature limit alone.
    let safe: Vec<ControlId> =
        ControlId::ALL.into_iter().filter(|id| id.safe_for_start_up()).collect();
    assert_eq!(safe, [ControlId::GpuTempLimit]);
    assert!(TuningValues { gpu_temp_limit_mc: Some(80_000) }.safe_for_start_up());
    // Whatever the value: the range is the engine's to check, not this rule's.
    assert!(TuningValues { gpu_temp_limit_mc: Some(i32::MAX) }.safe_for_start_up());
    // Nothing named is nothing to apply, and so not safe.
    assert!(!TuningValues::default().safe_for_start_up());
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
    };
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "gpu_temp_limit", "state": "unverified", "unit": "millidegrees_c",
            "min": 75000, "max": 87000, "step": 1000, "current": 87000, "applied": null,
            "reduce_only": true, "note": "the first change is a test"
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
    };
    let json = serde_json::to_value(&gone).unwrap();
    assert_eq!(json["state"], "unavailable");
    assert_eq!(json["reason"], "not settable here");
    assert!(json["min"].is_null() && json["note"].is_null());
    assert_eq!(json.as_object().unwrap().len(), 11);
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

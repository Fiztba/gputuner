use gt_core::limits::ThermalLimits;
use gt_core::{BaselineKey, ExternalModification, GpuLimits, ModificationKind};

use super::*;
use crate::baseline_store::values_from_limits;

fn reading(min: Option<i64>, default: Option<i64>, max: Option<i64>, current: Option<i64>) -> ControlReading {
    ControlReading { id: ControlId::GpuTempLimit, min, default, max, current, writable: true }
}

/// What the development laptop reports: 75 to 87 C, at 87 C.
fn laptop() -> Partial<Vec<ControlReading>> {
    Partial::complete(vec![reading(Some(75_000), Some(87_000), Some(87_000), Some(87_000))])
}

/// A baseline taken when the hardware reported `default_mc` as its default
/// and held `observed_mc`; untrusted when `modified`.
fn baseline(default_mc: i32, observed_mc: i32, modified: bool) -> Baseline {
    let thermal = ThermalLimits {
        min_temp_mc: Some(75_000),
        default_temp_mc: Some(default_mc),
        max_temp_mc: Some(default_mc),
        current_temp_mc: Some(observed_mc),
    };
    let limits = GpuLimits { thermal: Some(thermal), ..GpuLimits::default() };
    let finding = ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "an override is present".into(),
        evidence: "romOverride".into(),
    };
    let key = BaselineKey { pci: None, vbios_version: None, driver_version: None };
    let modifications = if modified { vec![finding] } else { Vec::new() };
    Baseline::new(key, values_from_limits(&limits), modifications, 1)
}

fn confirmed() -> Known<'static> {
    Known { confirmed: true, ..Known::default() }
}

#[test]
fn the_baseline_values_are_the_ones_the_baseline_store_writes() {
    // The two names this module looks up must be the names values are
    // recorded under, with the provenance the rule relies on.
    let recorded = baseline(87_000, 85_000, false);
    assert_eq!(
        recorded.reset_value(&BaselineValueId::new(BASELINE_TEMP_LIMIT_DEFAULT)).value(),
        Some(87_000)
    );
    let observed = &recorded.values[&BaselineValueId::new(BASELINE_TEMP_LIMIT_OBSERVED)];
    assert_eq!(observed.value, Some(85_000));
    assert_eq!(observed.provenance, gt_core::Provenance::ObservedCurrent);
}

#[test]
fn a_confirmed_control_is_available_with_its_range_in_whole_degrees() {
    let info = temp_limit_info(&laptop(), &confirmed());
    assert_eq!(info.state, CapabilityState::Available);
    assert_eq!((info.min, info.max, info.step), (Some(75_000), Some(87_000), Some(1_000)));
    assert_eq!((info.current, info.applied), (Some(87_000), None));
    assert!(info.reduce_only && info.note.is_none());
    assert_eq!(info.unit, gt_core::ControlUnit::MillidegreesC);
    assert_eq!(why_not_writable(&info), None);
    // What is applied is shown next to what the hardware holds.
    let known = Known { applied: Some(80_000), ..confirmed() };
    let applied = Partial::complete(vec![reading(Some(75_000), Some(87_000), Some(87_000), Some(80_000))]);
    let info = temp_limit_info(&applied, &known);
    assert_eq!((info.current, info.applied), (Some(80_000), Some(80_000)));
}

#[test]
fn a_control_never_written_here_is_unverified_and_says_what_that_means() {
    let info = temp_limit_info(&laptop(), &Known::default());
    assert_eq!(info.state, CapabilityState::Unverified);
    assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE));
    assert_eq!((info.min, info.max, info.step), (Some(75_000), Some(87_000), Some(1_000)));
    assert_eq!(why_not_writable(&info), None, "its first change is allowed: it is the test");
    // A confirmation that could not be recorded is said, not hidden.
    let known = Known { unrecorded: Some("the disk is full"), ..Known::default() };
    let note = temp_limit_info(&laptop(), &known).note.unwrap();
    assert!(note.starts_with(UNVERIFIED_NOTE) && note.ends_with("the disk is full"), "{note}");
}

#[test]
fn the_upper_bound_is_the_factory_value_not_the_reported_maximum() {
    // The driver now reports 95 C as default and maximum: another tool
    // raised it after the baseline was taken at factory state.
    let raised = Partial::complete(vec![reading(Some(75_000), Some(95_000), Some(95_000), Some(95_000))]);
    let trusted = baseline(87_000, 87_000, false);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    let info = temp_limit_info(&raised, &known);
    assert_eq!((info.min, info.max), (Some(75_000), Some(87_000)));
    assert_eq!(info.current, Some(95_000), "what is there is shown as it is");
    // A reported maximum below the factory value wins.
    let lowered = Partial::complete(vec![reading(Some(75_000), Some(87_000), Some(85_000), Some(85_000))]);
    assert_eq!(temp_limit_info(&lowered, &known).max, Some(85_000));

    // Untrusted: the reported default is not a factory value, so the bound
    // is the lowest of it, the reported maximum and what was observed when
    // the baseline was taken.
    let untrusted = baseline(95_000, 83_000, true);
    let known = Known { baseline: Some(&untrusted), ..confirmed() };
    assert_eq!(temp_limit_info(&raised, &known).max, Some(83_000));
    assert_eq!(temp_limit_info(&laptop(), &known).max, Some(83_000));
    let observed_high = baseline(95_000, 95_000, true);
    let known = Known { baseline: Some(&observed_high), ..confirmed() };
    assert_eq!(temp_limit_info(&laptop(), &known).max, Some(87_000));
    // No baseline at all: only what is reported now is known.
    assert_eq!(temp_limit_info(&raised, &confirmed()).max, Some(95_000));
    assert_eq!(temp_limit_info(&lowered, &confirmed()).max, Some(85_000));
}

#[test]
fn a_control_without_a_reading_is_unavailable_with_the_reason() {
    // A backend with no controls.
    let none = temp_limit_info(&Partial::complete(Vec::new()), &confirmed());
    let reason = none.state.reason().expect("unavailable").to_owned();
    assert!(reason.contains("no way to read or set it"), "{reason}");
    assert_eq!((none.min, none.max, none.step, none.current, none.applied), (None, None, None, None, None));
    assert!(none.reduce_only && none.note.is_none());
    assert_eq!(why_not_writable(&none), Some(reason));
    // A read that failed as a whole.
    let failed: Partial<Vec<ControlReading>> = Partial::failed("controls", GpuError::DeviceNotFound);
    let info = temp_limit_info(&failed, &confirmed());
    assert_eq!(info.state.reason(), Some("it could not be read: GPU not found"));
    // The current value is missing: there would be nothing to put back.
    let mut read = Partial::complete(vec![reading(Some(75_000), Some(87_000), Some(87_000), None)]);
    read.push_error("gpu_temp_limit", GpuError::vendor_call("NVAPI", -5));
    let info = temp_limit_info(&read, &confirmed());
    assert_eq!(
        info.state.reason(),
        Some("its current value could not be read: NVAPI failed with vendor status -5")
    );
    assert_eq!(info.min, None, "an unavailable control shows no numbers");
}

#[test]
fn a_control_that_cannot_be_changed_here_is_read_only_and_its_note_says_why() {
    let note = |read: &Partial<Vec<ControlReading>>, known: &Known<'_>| {
        let info = temp_limit_info(read, known);
        assert_eq!(info.state, CapabilityState::ReadOnly);
        assert_eq!(why_not_writable(&info), info.note);
        assert!(info.current.is_some(), "it can still be read");
        (info.note.unwrap(), info.step)
    };
    // The driver does not report a range.
    let no_range = Partial::complete(vec![reading(None, None, None, Some(87_000))]);
    assert_eq!(note(&no_range, &confirmed()), (NO_RANGE_NOTE.to_owned(), None));
    let no_min = Partial::complete(vec![reading(None, Some(87_000), Some(87_000), Some(87_000))]);
    assert_eq!(note(&no_min, &confirmed()).0, NO_RANGE_NOTE);
    // The range is empty once the machine's own limit bounds it.
    let high_min = Partial::complete(vec![reading(Some(90_000), Some(87_000), Some(95_000), Some(87_000))]);
    assert!(note(&high_min, &confirmed()).0.contains("holds no value"));
    // The backend has no write path.
    let mut fixed = laptop();
    fixed.value[0].writable = false;
    assert_eq!(note(&fixed, &confirmed()).0, "this driver offers no way to set it");
    // A write failed or did not read back in this run.
    let known = Known { failed: Some("it read back as 87.0 C"), ..confirmed() };
    let (text, step) = note(&laptop(), &known);
    assert!(text.contains("failed earlier in this run") && text.ends_with("87.0 C"), "{text}");
    assert_eq!(step, Some(1_000), "the range is still shown");
    // This engine cannot apply anything at all.
    let known = Known { blocked: Some("nothing can be applied here: no data folder"), ..confirmed() };
    assert_eq!(note(&laptop(), &known).0, "nothing can be applied here: no data folder");
    // An earlier failure outranks "unverified": it is the more useful news.
    let known = Known { failed: Some("x"), ..Known::default() };
    assert!(note(&laptop(), &known).0.contains("failed earlier"));
}

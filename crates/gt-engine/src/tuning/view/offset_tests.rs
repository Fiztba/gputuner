use gt_core::{CapabilityState, GpuError};

use super::super::{all, why_not_writable, UNVERIFIED_NOTE};
use super::*;

const ID: ControlId = ControlId::MemClockOffset;

/// A memory clock offset of `min..=max` at `current`, in kHz.
fn reading(min: Option<i64>, max: Option<i64>, current: Option<i64>) -> ControlReading {
    ControlReading { id: ID, min, default: Some(0), max, current, writable: true }
}

/// What the development laptop reports: -2000 to +6000 MHz, at 0.
fn laptop() -> Partial<Vec<ControlReading>> {
    Partial::complete(vec![reading(Some(-2_000_000), Some(6_000_000), Some(0))])
}

fn seen(read: &Partial<Vec<ControlReading>>, known: &Known<'_>) -> Seen {
    mem_clock_offset(read, known).expect("the backend said something about it")
}

#[test]
fn the_range_is_what_the_library_reports_in_whole_mhz() {
    let one = seen(&laptop(), &Known { confirmed: true, applied: Some(150_000), ..Known::default() });
    let info = &one.info;
    assert_eq!(info.state, CapabilityState::Available);
    assert_eq!((info.min, info.max, info.step), (Some(-2_000_000), Some(6_000_000), Some(1_000)));
    assert_eq!((info.current, info.applied), (Some(0), Some(150_000)));
    assert!(!info.reduce_only && info.note.is_none() && info.ceiling.is_none());
    assert_eq!(info.unit, gt_core::ControlUnit::Kilohertz);
    let own = one.own.expect("a range");
    assert_eq!((own.min, own.max, own.step), (-2_000_000, 6_000_000, 1_000));
    // Nothing is accepted off the grid.
    assert!(own.reported.is_empty());
    // Unverified until a write has read back on this GPU model and driver.
    let first = seen(&laptop(), &Known::default());
    assert_eq!(first.info.state, CapabilityState::Unverified);
    assert_eq!(first.info.note.as_deref(), Some(UNVERIFIED_NOTE));
}

#[test]
fn neither_the_baseline_nor_the_value_from_before_bounds_it() {
    // What was there before this app's first change plays no part, unlike
    // the platform power budget: the range is the library's.
    let known = Known { confirmed: true, before: Some(-500_000), ..Known::default() };
    let one = seen(&laptop(), &known);
    assert_eq!((one.info.min, one.info.max), (Some(-2_000_000), Some(6_000_000)));
}

#[test]
fn a_range_whose_ends_are_equal_is_read_only_and_says_why() {
    let read = Partial::complete(vec![reading(Some(0), Some(0), Some(0))]);
    let one = seen(&read, &Known { confirmed: true, ..Known::default() });
    assert_eq!(one.info.state, CapabilityState::ReadOnly);
    let note = "the driver reports 0 MHz as both the lowest and the highest offset, so there is \
                nothing to change";
    assert_eq!(one.info.note.as_deref(), Some(note));
    assert_eq!(why_not_writable(&one.info).as_deref(), Some(note));
}

#[test]
fn no_set_call_or_no_range_is_read_only_and_says_why() {
    let mut no_set = reading(Some(-2_000_000), Some(6_000_000), Some(0));
    no_set.writable = false;
    let one = seen(&Partial::complete(vec![no_set]), &Known::default());
    assert_eq!(one.info.state, CapabilityState::ReadOnly);
    assert_eq!(one.info.note.as_deref(), Some("this graphics driver offers no way to set it"));

    let no_range = reading(None, None, Some(0));
    let one = seen(&Partial::complete(vec![no_range]), &Known::default());
    assert_eq!(one.info.state, CapabilityState::ReadOnly);
    assert_eq!(one.info.note.as_deref(), Some("the driver does not report its range"));
    assert!(one.own.is_none() && one.info.step.is_none());
}

#[test]
fn a_library_without_the_call_makes_it_unavailable_with_the_reason() {
    let sentence = "this graphics driver does not offer the call that reads the memory clock offset";
    let mut read = Partial::complete(Vec::new());
    read.push_error(ID.as_str(), GpuError::not_supported(sentence));
    let one = seen(&read, &Known::default());
    assert_eq!(one.info.state, CapabilityState::unavailable(sentence));
    assert!(one.own.is_none());
    // A read that failed otherwise says that it could not be read.
    let mut read = Partial::complete(Vec::new());
    read.push_error(ID.as_str(), GpuError::DeviceNotFound);
    let one = seen(&read, &Known::default());
    assert_eq!(one.info.state, CapabilityState::unavailable("it could not be read: GPU not found"));
    // A backend that says nothing about it has no such control.
    assert!(mem_clock_offset(&Partial::complete(Vec::new()), &Known::default()).is_none());
}

#[test]
fn it_is_listed_after_the_platform_power_budget() {
    let mut read = laptop();
    let budget = ControlReading {
        id: ControlId::PlatformEnvelope,
        min: Some(175_000),
        default: None,
        max: None,
        current: Some(305_000),
        writable: true,
    };
    read.value.insert(0, budget);
    let ids: Vec<ControlId> = all(&read, None, None, |_| Known::default(), None).iter().map(|s| s.info.id).collect();
    assert_eq!(ids, [ControlId::GpuTempLimit, ControlId::PlatformEnvelope, ID]);
}

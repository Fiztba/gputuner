//! What clients are shown of the V/F curve, from a reading and a read of the
//! curve. Pure.

use gt_core::{ItemError, VfOffset, VfOffsets, VfSetting};

use super::*;
use crate::testing::FakeCurve;

fn reading(range: Option<(i64, i64)>, writable: bool) -> ControlReading {
    ControlReading {
        id: ControlId::VfCurve,
        min: range.map(|(min, _)| min),
        default: Some(0),
        max: range.map(|(_, max)| max),
        current: Some(0),
        writable,
    }
}

fn confirmed() -> Known<'static> {
    Known { confirmed: true, ..Known::default() }
}

fn laptop() -> Partial<Option<VfCurve>> {
    Partial::complete(Some(FakeCurve::laptop().curve()))
}

#[test]
fn the_curve_shows_its_range_its_points_and_what_this_app_applied() {
    let read = Partial::complete(vec![reading(Some((-1_000_000, 1_000_000)), true)]);
    let fake = FakeCurve::laptop();
    fake.change(5, 15_000);
    let curve = Partial::complete(Some(fake.curve()));
    let applied = VfOffsets::new(&[VfOffset { index: 5, offset_khz: 15_000 }]).map(VfSetting::from);
    let known = Known { applied_curve: applied, ..confirmed() };
    let seen = vf_curve(&read, Some(&curve), &known).unwrap();
    let info = &seen.info;
    assert_eq!(info.state, CapabilityState::Available);
    // The curve's step, and the library's range brought inward to it.
    assert_eq!((info.min, info.max, info.step), (Some(-990_000), Some(990_000), Some(15_000)));
    assert_eq!((info.current, info.applied), (None, None));
    let shown = info.vf_curve.as_ref().unwrap();
    assert_eq!(shown.points.len(), 127);
    assert_eq!(shown.graphics_clock_offset_khz, Some(0));
    assert_eq!(shown.applied, applied);
    let offsets = shown.offsets.unwrap();
    assert_eq!(offsets.points().len(), 126);
    assert_eq!(offsets.points()[4], VfOffset { index: 5, offset_khz: 15_000 });
    let own = seen.own.unwrap();
    assert_eq!((own.min, own.max, own.step), (-990_000, 990_000, 15_000));
    assert_eq!(own.curve, Some(fake.curve()));
    // Never confirmed: unverified, as every control.
    let seen = vf_curve(&read, Some(&curve), &Known::default()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::Unverified);
}

#[test]
fn no_reading_or_no_curve_leaves_it_unavailable_with_the_reason() {
    let none = GpuError::not_supported("this graphics driver does not offer the V/F table");
    let read = Partial::with_errors(Vec::new(), vec![ItemError::new("vf_curve", none)]);
    let seen = vf_curve(&read, None, &confirmed()).unwrap();
    assert_eq!(
        seen.info.state,
        CapabilityState::unavailable("this graphics driver does not offer the V/F table")
    );
    assert!(seen.info.vf_curve.is_none());
    assert!(seen.own.is_none());
    // A backend that says nothing about it lists no such control.
    assert!(vf_curve(&Partial::complete(Vec::new()), None, &confirmed()).is_none());
    // A reading, and the curve itself not read.
    let read = Partial::complete(vec![reading(Some((-1_000_000, 1_000_000)), true)]);
    let failed = Partial::failed("vf_curve", GpuError::DeviceNotFound);
    let seen = vf_curve(&read, Some(&failed), &confirmed()).unwrap();
    assert_eq!(
        seen.info.state,
        CapabilityState::unavailable("the curve could not be read: GPU not found")
    );
    let seen = vf_curve(&read, None, &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::unavailable("the curve could not be read"));
}

#[test]
fn no_range_equal_ends_or_no_set_call_leave_it_read_only() {
    // No range: the backend's reason, or the note when it gave none.
    let why = GpuError::other("the graphics clock offset could not be read, so the V/F curve has no range");
    let read = Partial::with_errors(
        vec![reading(None, true)],
        vec![ItemError::new("vf_curve", why.clone())],
    );
    let seen = vf_curve(&read, Some(&laptop()), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert_eq!(seen.info.note, Some(why.to_string()));
    assert!(seen.own.is_none(), "no value is checked without a range");
    assert_eq!(seen.info.step, None);
    assert!(seen.info.vf_curve.is_some(), "the curve is still shown");
    let read = Partial::complete(vec![reading(None, true)]);
    let seen = vf_curve(&read, Some(&laptop()), &confirmed()).unwrap();
    assert_eq!(seen.info.note.as_deref(), Some(NO_CLOCK_RANGE_NOTE));
    // Equal ends.
    let read = Partial::complete(vec![reading(Some((0, 0)), true)]);
    let seen = vf_curve(&read, Some(&laptop()), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert_eq!(
        seen.info.note.as_deref(),
        Some("the driver reports 0 MHz as both the lowest and the highest offset, so there is nothing to change")
    );
    // Brought inward to the step of 15 MHz, -10 to +10 MHz holds 0 alone,
    // and +5 to +10 MHz nothing at all.
    let read = Partial::complete(vec![reading(Some((-10_000, 10_000)), true)]);
    let seen = vf_curve(&read, Some(&laptop()), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert_eq!(
        seen.info.note.as_deref(),
        Some(
            "the V/F curve moves in steps of 15 MHz on this GPU, and the -10 MHz to +10 MHz the \
             driver reports holds no step but 0, so there is nothing to change"
        )
    );
    assert_eq!((seen.info.min, seen.info.max, seen.info.step), (Some(0), Some(0), Some(15_000)));
    let read = Partial::complete(vec![reading(Some((5_000, 10_000)), true)]);
    let seen = vf_curve(&read, Some(&laptop()), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert!(seen.info.note.as_deref().unwrap().ends_with("holds no step, so there is nothing to change"));
    assert_eq!((seen.info.min, seen.info.max), (Some(5_000), Some(10_000)), "the driver's own, shown");
    // A curve too short to show a step moves in whole MHz.
    let read = Partial::complete(vec![reading(Some((-1_000_000, 1_000_000)), true)]);
    let short = Partial::complete(Some(FakeCurve::laptop_first(5).curve()));
    let seen = vf_curve(&read, Some(&short), &confirmed()).unwrap();
    assert_eq!((seen.info.min, seen.info.max, seen.info.step), (Some(-1_000_000), Some(1_000_000), Some(1_000)));
    // No set call.
    let read = Partial::complete(vec![reading(Some((-1_000_000, 1_000_000)), false)]);
    let seen = vf_curve(&read, Some(&laptop()), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert_eq!(
        seen.info.note.as_deref(),
        Some("this graphics driver offers no way to set the V/F curve")
    );
}

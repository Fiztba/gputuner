//! What clients are shown of the fans, from a reading and a read of the
//! fans. Pure.

use gt_core::{FanPolicy, FanRead, FanSetting, ItemError};

use super::*;

fn reading(min: i64, max: i64, writable: bool) -> ControlReading {
    ControlReading {
        id: ControlId::Fans,
        min: Some(min),
        default: None,
        max: Some(max),
        current: None,
        writable,
    }
}

fn two_at(policy: FanPolicy, target: u32) -> Result<FansReading, GpuError> {
    let fan = |index| FanRead { index, policy: Ok(policy), target_percent: Ok(target) };
    Ok(FansReading { min_percent: 30, max_percent: 100, fans: vec![fan(0), fan(1)] })
}

fn confirmed() -> Known<'static> {
    Known { confirmed: true, ..Known::default() }
}

#[test]
fn the_fans_show_their_range_in_percent_and_what_they_hold() {
    let read = Partial::complete(vec![reading(30, 100, true)]);
    let fans_read = two_at(FanPolicy::Manual, 60);
    let known = Known { applied_fans: Some(FanSetting::Fixed { percent: 60 }), ..confirmed() };
    let seen = fans(&read, Some(&fans_read), &known).unwrap();
    let info = &seen.info;
    assert_eq!(info.state, CapabilityState::Available);
    assert_eq!((info.min, info.max, info.step), (Some(30), Some(100), Some(1)));
    assert_eq!((info.current, info.applied), (None, None));
    let shown = info.fans.as_ref().unwrap();
    assert_eq!(shown.setting, Some(FanSetting::Fixed { percent: 60 }));
    assert_eq!(shown.applied, Some(FanSetting::Fixed { percent: 60 }));
    assert_eq!(shown.fans.len(), 2);
    let own = seen.own.unwrap();
    assert_eq!((own.min, own.max, own.step), (30, 100, 1));
    // Never confirmed: unverified, as every control.
    let seen = fans(&read, Some(&fans_read), &Known::default()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::Unverified);
}

#[test]
fn a_gpu_without_fans_shows_the_reason_and_one_without_a_word_has_no_fans() {
    let none = GpuError::not_supported("this GPU reports no fans of its own");
    let read = Partial::with_errors(Vec::new(), vec![ItemError::new("fans", none)]);
    let seen = fans(&read, None, &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::unavailable("this GPU reports no fans of its own"));
    assert!(seen.info.fans.is_none());
    let lost = Partial::with_errors(Vec::new(), vec![ItemError::new("fans", GpuError::DeviceNotFound)]);
    let seen = fans(&lost, None, &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::unavailable("it could not be read: GPU not found"));
    assert!(fans(&Partial::complete(Vec::new()), None, &confirmed()).is_none());
    // A reading, and the fans themselves not read.
    let read = Partial::complete(vec![reading(30, 100, true)]);
    let seen = fans(&read, Some(&Err(GpuError::DeviceNotFound)), &confirmed()).unwrap();
    assert_eq!(
        seen.info.state,
        CapabilityState::unavailable("the fans could not be read: GPU not found")
    );
}

#[test]
fn equal_ends_or_no_set_call_leave_the_fans_read_only() {
    let fans_read = two_at(FanPolicy::Driver, 40);
    let read = Partial::complete(vec![reading(100, 100, true)]);
    let seen = fans(&read, Some(&fans_read), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert_eq!(
        seen.info.note.as_deref(),
        Some(
            "the driver reports 100 % as both the lowest and the highest fan speed, so there is \
             nothing to change"
        )
    );
    let read = Partial::complete(vec![reading(30, 100, false)]);
    let seen = fans(&read, Some(&fans_read), &confirmed()).unwrap();
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
    assert_eq!(
        seen.info.note.as_deref(),
        Some("this graphics driver offers no way to set the fans")
    );
    assert_eq!(seen.info.fans.unwrap().setting, Some(FanSetting::Automatic));
}

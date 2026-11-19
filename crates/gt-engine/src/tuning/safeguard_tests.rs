//! The pure parts of the safeguard: what a sample says about the hardware
//! brakes, and the count of such samples in a row.

use gt_core::{GpuId, LimiterReason as R, LimiterReasons};

use super::{brake_count, BrakeSample, Brakes, BRAKE_SAMPLES};

fn reasons(of: &[R]) -> LimiterReasons {
    LimiterReasons::new(of.iter().copied(), 0)
}

#[test]
fn a_sample_brakes_with_the_hardware_power_brake_or_the_hardware_thermal_slowdown() {
    assert_eq!(BrakeSample::of(Some(&reasons(&[R::PowerBrake]))), BrakeSample::Braking);
    assert_eq!(BrakeSample::of(Some(&reasons(&[R::ThermalHardware]))), BrakeSample::Braking);
    let both = reasons(&[R::Power, R::ThermalHardware, R::PowerBrake]);
    assert_eq!(BrakeSample::of(Some(&both)), BrakeSample::Braking);
    // The software limits and everything else are not a brake.
    for other in [R::None, R::Power, R::Thermal, R::Idle, R::BoardLimit, R::Other] {
        assert_eq!(BrakeSample::of(Some(&reasons(&[other]))), BrakeSample::Clean, "{other:?}");
    }
    assert_eq!(BrakeSample::of(Some(&LimiterReasons::default())), BrakeSample::Clean);
    assert_eq!(BrakeSample::of(None), BrakeSample::Unreadable);
}

#[test]
fn five_braking_samples_in_a_row_set_a_raised_limit_aside() {
    assert_eq!(BRAKE_SAMPLES, 5);
    let mut count = 0;
    for expected in 1..BRAKE_SAMPLES {
        let (after, set_aside) = brake_count(count, BrakeSample::Braking, true);
        assert_eq!((after, set_aside), (expected, false), "four do nothing");
        count = after;
    }
    assert_eq!(brake_count(count, BrakeSample::Braking, true), (0, true), "the fifth sets it aside");
}

#[test]
fn a_clean_or_unreadable_sample_starts_the_count_again() {
    for between in [BrakeSample::Clean, BrakeSample::Unreadable] {
        let (count, _) = brake_count(3, BrakeSample::Braking, true);
        assert_eq!(count, 4);
        assert_eq!(brake_count(count, between, true), (0, false), "{between:?}");
        // Four more after it still do nothing.
        let mut count = 0;
        for _ in 1..BRAKE_SAMPLES {
            let (after, set_aside) = brake_count(count, BrakeSample::Braking, true);
            assert!(!set_aside);
            count = after;
        }
        assert_eq!(count, BRAKE_SAMPLES - 1);
    }
}

#[test]
fn nothing_is_counted_without_a_raised_limit_applied() {
    for sample in [BrakeSample::Braking, BrakeSample::Clean, BrakeSample::Unreadable] {
        assert_eq!(brake_count(4, sample, false), (0, false), "{sample:?}");
    }
    let mut count = 0;
    for _ in 0..20 {
        let (after, set_aside) = brake_count(count, BrakeSample::Braking, false);
        assert!(!set_aside);
        count = after;
    }
    assert_eq!(count, 0);
}

#[test]
fn the_counts_are_kept_per_gpu() {
    let brakes = Brakes::default();
    let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
    for _ in 1..BRAKE_SAMPLES {
        assert!(!brakes.count(&g0, BrakeSample::Braking, true));
    }
    assert!(!brakes.count(&g1, BrakeSample::Braking, true));
    assert_eq!((brakes.of(&g0), brakes.of(&g1)), (4, 1));
    // A clean sample on one GPU leaves the other's count alone.
    assert!(!brakes.count(&g1, BrakeSample::Clean, true));
    assert_eq!((brakes.of(&g0), brakes.of(&g1)), (4, 0));
    assert!(brakes.count(&g0, BrakeSample::Braking, true));
    assert_eq!(brakes.of(&g0), 0, "the count starts again after a set aside");
    // A raised limit that is no longer applied ends the count.
    for _ in 0..3 {
        brakes.count(&g0, BrakeSample::Braking, true);
    }
    brakes.count(&g0, BrakeSample::Braking, false);
    assert_eq!(brakes.of(&g0), 0);
}

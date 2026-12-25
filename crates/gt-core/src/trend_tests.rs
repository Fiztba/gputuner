use super::*;
use crate::idle::GpuState;
use crate::telemetry::FanReading;

const START: u64 = 1_700_000_000_000;

fn reasons(list: &[LimiterReason]) -> Option<LimiterReasons> {
    Some(LimiterReasons::new(list.iter().copied(), 0))
}

/// A sample `at_ms` after the start, of a GPU at work.
fn at_work(at_ms: u64, power_mw: u32) -> TelemetrySample {
    TelemetrySample {
        power_mw: Some(power_mw),
        power_limit_mw: Some(115_000),
        temp_limit_mc: Some(87_000),
        core_temp_mc: Some(70_000),
        core_clock_khz: Some(2_200_000),
        gpu_util_percent: Some(97),
        limiter: reasons(&[LimiterReason::Power]),
        ..TelemetrySample::empty(START + at_ms)
    }
}

fn asleep(at_ms: u64) -> TelemetrySample {
    TelemetrySample { state: GpuState::PoweredDown, ..TelemetrySample::empty(START + at_ms) }
}

#[test]
fn a_point_holds_the_average_and_the_highest_of_its_samples() {
    let mut trend = Trend::default();
    for (at, mw) in [(0, 100_000), (3_000, 110_000), (9_999, 90_001)] {
        trend.saw(&at_work(at, mw));
    }
    assert!(trend.points(TrendSpan::Long, None).is_empty(), "the stretch is still being filled");
    trend.saw(&at_work(10_000, 1_000));
    let points = trend.points(TrendSpan::Long, None);
    assert_eq!(points.len(), 1);
    let point = points[0];
    assert_eq!(point.from_ms, START);
    assert_eq!(point.power_mw, Some(Reading { avg: 100_000, max: 110_000 }));
    assert_eq!(point.core_temp_mc, Some(Reading { avg: 70_000, max: 70_000 }));
    assert_eq!((point.temp_limit_mc, point.power_limit_mw), (Some(87_000), Some(115_000)));
    assert_eq!((point.fan_rpm, point.fan_percent), (None, None));
    assert_eq!(point.used, 3);
    assert_eq!(trend.seen_ms(), Some(START + 10_000));
}

#[test]
fn an_average_is_rounded_to_the_nearest_also_below_zero() {
    let mut sum = Sum::default();
    for value in [-3, -4] {
        sum.add(Some(value));
    }
    sum.add(None);
    assert_eq!(sum.reading(), Some(Reading { avg: -4, max: -3 }));
    let mut sum = Sum::default();
    for value in [1, 2, 2] {
        sum.add(Some(value));
    }
    assert_eq!(sum.reading(), Some(Reading { avg: 2, max: 2 }));
    assert_eq!(Sum::default().reading(), None);
}

#[test]
fn a_gpu_that_is_left_alone_leaves_a_gap_and_closes_what_was_open() {
    let mut trend = Trend::default();
    trend.saw(&at_work(0, 50_000));
    for second in 1..=60 {
        trend.saw(&asleep(second * 1_000));
    }
    trend.saw(&at_work(61_000, 60_000));
    trend.saw(&at_work(62_000, 60_000));
    let from: Vec<u64> =
        trend.points(TrendSpan::Recent, None).iter().map(|point| point.from_ms - START).collect();
    assert_eq!(from, [0, 61_000]);
    // Of the ten seconds only the first sample had readings.
    let long = trend.points(TrendSpan::Long, None);
    assert_eq!(long.len(), 1);
    assert_eq!(long[0].power_mw, Some(Reading { avg: 50_000, max: 50_000 }));
}

#[test]
fn what_holds_it_back_counts_only_while_it_is_in_use() {
    use LimiterReason as R;
    let mut trend = Trend::default();
    let mut second = 0;
    let mut saw = |util: Option<u32>, limiter: Option<LimiterReasons>| {
        let sample = at_work(second * 1_000, 50_000);
        trend.saw(&TelemetrySample { gpu_util_percent: util, limiter, ..sample });
        second += 1;
    };
    saw(Some(97), reasons(&[R::Power, R::Thermal, R::ThermalHardware]));
    saw(Some(97), reasons(&[R::VoltageReliability]));
    saw(Some(IN_USE_PERCENT), reasons(&[R::None]));
    saw(None, reasons(&[R::PowerBrake]));
    // None of these counts: hardly used, idle, and no reasons given.
    saw(Some(IN_USE_PERCENT - 1), reasons(&[R::VoltageReliability]));
    saw(None, reasons(&[R::Idle]));
    saw(Some(97), None);
    for _ in 0..4 {
        saw(Some(97), None);
    }
    let point = trend.points(TrendSpan::Long, None)[0];
    assert_eq!(point.used, 4);
    let held: Vec<(HeldBy, u32)> =
        HeldBy::ALL.into_iter().zip(point.held).filter(|(_, count)| *count > 0).collect();
    // Two of the vendor's reasons for heat in one sample are one.
    assert_eq!(
        held,
        [
            (HeldBy::Temperature, 1),
            (HeldBy::PowerSupply, 1),
            (HeldBy::Power, 1),
            (HeldBy::Voltage, 1),
        ]
    );
}

#[test]
fn the_fastest_fan_stands_for_all() {
    let fan = |index, rpm, percent| FanReading { index, speed_rpm: rpm, duty_percent: percent };
    let mut trend = Trend::default();
    let fans = vec![fan(0, Some(1_500), Some(40)), fan(1, Some(1_700), None)];
    trend.saw(&TelemetrySample { fans, ..at_work(0, 1) });
    trend.saw(&at_work(1_000, 1));
    let point = trend.points(TrendSpan::Recent, None)[0];
    assert_eq!(point.fan_rpm, Some(Reading { avg: 1_700, max: 1_700 }));
    assert_eq!(point.fan_percent, Some(Reading { avg: 40, max: 40 }));
}

#[test]
fn each_series_goes_back_as_far_as_it_says_and_no_further() {
    assert_eq!((TrendSpan::Recent.points(), TrendSpan::Long.points()), (1_800, 1_440));
    let mut trend = Trend::default();
    for second in 0..=(5 * 60 * 60) {
        trend.saw(&at_work(second * 1_000, 50_000));
    }
    for span in TrendSpan::ALL {
        let points = trend.points(span, None);
        assert_eq!(points.len(), span.points(), "{span:?}");
        assert!(points.windows(2).all(|pair| pair[1].from_ms == pair[0].from_ms + span.step_ms()));
        // Since the last but one: the last alone.
        let since = points[points.len() - 2].from_ms;
        assert_eq!(trend.points(span, Some(since)), points[points.len() - 1..]);
    }
    // What is older than the window goes also when nothing new comes in.
    for second in 0..=(3 * 60) {
        trend.saw(&asleep((5 * 60 * 60 + second * 60) * 1_000));
    }
    assert!(trend.points(TrendSpan::Recent, None).is_empty());
    assert_eq!(trend.points(TrendSpan::Long, None).len(), 361);
}

#[test]
fn every_reason_of_a_vendor_has_a_word_or_is_none() {
    use LimiterReason as R;
    for reason in [
        R::Power,
        R::Thermal,
        R::ThermalHardware,
        R::PowerBrake,
        R::VoltageReliability,
        R::BoardLimit,
        R::LockedClocks,
        R::Sync,
        R::DisplayClock,
        R::Other,
    ] {
        let held = HeldBy::of(reason).unwrap();
        assert!(HeldBy::ALL.contains(&held) && !held.word().is_empty());
    }
    assert_eq!((HeldBy::of(R::None), HeldBy::of(R::Idle)), (None, None));
}

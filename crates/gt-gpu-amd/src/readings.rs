//! What one reading of AMD's library says, in this app's units. Pure.
//!
//! A value counts when it can be true. Anything else is absent.

use std::ops::RangeInclusive;

use gt_core::telemetry::FanReading;

use crate::adlx::{Metric, Metrics};

/// The bounds within which a reading is believed: far beyond any graphics
/// card, not hardware values.
const CLOCK_MHZ: RangeInclusive<f64> = 0.0..=20_000.0;
const MILLIVOLTS: RangeInclusive<f64> = 1.0..=5_000.0;
const CELSIUS: RangeInclusive<f64> = 1.0..=150.0;
const FAN_RPM: RangeInclusive<f64> = 0.0..=30_000.0;
const WATTS: RangeInclusive<f64> = 0.001..=2_000.0;
const PERCENT: RangeInclusive<f64> = 0.0..=100.0;

/// One reading.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    /// How busy the GPU was.
    pub busy_percent: Option<u32>,
    /// Clock of the chip.
    pub clock_khz: Option<u32>,
    /// Clock of the memory.
    pub memory_clock_khz: Option<u32>,
    /// Voltage of the chip.
    pub voltage_uv: Option<u32>,
    /// Temperature at the edge of the chip.
    pub temperature_mc: Option<i32>,
    /// Highest temperature of the chip.
    pub hotspot_mc: Option<i32>,
    /// Temperature of the memory.
    pub memory_temperature_mc: Option<i32>,
    /// The whole board's power where the library has it, else what it gives
    /// for the chip. To be used for a card only.
    pub power_mw: Option<u32>,
    /// The fan, when the library knows something of it.
    pub fans: Vec<FanReading>,
}

impl Readings {
    /// Reads `raw`.
    pub fn of(raw: &Metrics) -> Self {
        let within = |metric, range: RangeInclusive<f64>| {
            raw.get(metric).filter(|value| range.contains(value))
        };
        let thousandths = |value: f64| (value * 1000.0).round();
        let clock = |metric| within(metric, CLOCK_MHZ).map(|mhz| thousandths(mhz) as u32);
        let temperature = |metric| within(metric, CELSIUS).map(|c| thousandths(c) as i32);
        let power = |metric| within(metric, WATTS).map(|watts| thousandths(watts) as u32);
        let whole = |metric, range| within(metric, range).map(|value| value.round() as u32);
        let fan = FanReading {
            index: 0,
            speed_rpm: whole(Metric::FanSpeed, FAN_RPM),
            duty_percent: whole(Metric::FanDuty, PERCENT),
        };
        Self {
            busy_percent: whole(Metric::Usage, PERCENT),
            clock_khz: clock(Metric::Clock),
            memory_clock_khz: clock(Metric::MemoryClock),
            voltage_uv: within(Metric::Voltage, MILLIVOLTS).map(|mv| thousandths(mv) as u32),
            temperature_mc: temperature(Metric::Temperature),
            hotspot_mc: temperature(Metric::Hotspot),
            memory_temperature_mc: temperature(Metric::MemoryTemperature),
            power_mw: power(Metric::BoardPower).or(power(Metric::ChipPower)),
            fans: Some(fan)
                .filter(|fan| fan.speed_rpm.is_some() || fan.duty_percent.is_some())
                .into_iter()
                .collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A card with everything the library can read. Made up: none was read.
    pub(crate) fn card() -> Metrics {
        Metrics::default()
            .with(Metric::Usage, 97.6)
            .with(Metric::Clock, 2_505.0)
            .with(Metric::MemoryClock, 2_487.0)
            .with(Metric::Temperature, 61.5)
            .with(Metric::Hotspot, 78.25)
            .with(Metric::ChipPower, 251.0)
            .with(Metric::BoardPower, 304.5)
            .with(Metric::FanSpeed, 1_480.0)
            .with(Metric::FanDuty, 42.0)
            .with(Metric::Voltage, 1_093.0)
            .with(Metric::MemoryTemperature, 84.0)
    }

    #[test]
    fn a_card_gives_everything() {
        let expected = Readings {
            busy_percent: Some(98),
            clock_khz: Some(2_505_000),
            memory_clock_khz: Some(2_487_000),
            voltage_uv: Some(1_093_000),
            temperature_mc: Some(61_500),
            hotspot_mc: Some(78_250),
            memory_temperature_mc: Some(84_000),
            power_mw: Some(304_500),
            fans: vec![FanReading { index: 0, speed_rpm: Some(1480), duty_percent: Some(42) }],
        };
        assert_eq!(Readings::of(&card()), expected);
        assert_eq!(Readings::of(&Metrics::default()), Readings::default());
    }

    #[test]
    fn without_the_whole_boards_power_the_chips_stands() {
        let chip = Metrics::default().with(Metric::ChipPower, 95.25);
        assert_eq!(Readings::of(&chip).power_mw, Some(95_250));
        // A board that says nothing useful is no board's power.
        let zero = chip.with(Metric::BoardPower, 0.0);
        assert_eq!(Readings::of(&zero).power_mw, Some(95_250));
    }

    #[test]
    fn a_fan_that_stands_still_is_a_fan() {
        let still = Metrics::default().with(Metric::FanSpeed, 0.0);
        let fan = FanReading { index: 0, speed_rpm: Some(0), duty_percent: None };
        assert_eq!(Readings::of(&still).fans, [fan]);
    }

    #[test]
    fn a_value_that_cannot_be_true_is_absent() {
        for (metric, wrong) in [
            (Metric::Usage, 101.0),
            (Metric::Usage, -1.0),
            (Metric::Clock, 1e9),
            (Metric::MemoryClock, -1.0),
            (Metric::Temperature, 0.0),
            (Metric::Hotspot, f64::NAN),
            (Metric::ChipPower, 0.0),
            (Metric::BoardPower, 1e6),
            (Metric::FanSpeed, -1.0),
            (Metric::FanDuty, 255.0),
            (Metric::Voltage, 0.0),
            (Metric::MemoryTemperature, f64::INFINITY),
        ] {
            let read = Readings::of(&Metrics::default().with(metric, wrong));
            assert_eq!(read, Readings::default(), "{metric:?} {wrong}");
        }
    }
}

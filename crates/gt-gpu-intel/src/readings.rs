//! What one reading of Intel's control library says, in this app's units.
//! Pure.
//!
//! An item counts when the library marks it as supported, gives it in the
//! unit its documentation names, and it can be true. Anything else is absent.

use gt_core::limiter::{LimiterReason, LimiterReasons};
use gt_core::telemetry::FanReading;

use crate::igcl::{Item, Telemetry};

/// Units of `ctl_units_t`.
mod unit {
    pub const MHZ: u32 = 0;
    pub const VOLTS: u32 = 3;
    pub const CELSIUS: u32 = 5;
    pub const JOULES: u32 = 6;
    pub const SECONDS: u32 = 7;
    pub const RPM: u32 = 9;
    pub const PERCENT: u32 = 11;
}

/// The bounds within which a reading is believed: far beyond any graphics
/// card, not hardware values.
const CLOCK_MHZ: std::ops::RangeInclusive<f64> = 0.0..=20_000.0;
const VOLTS: std::ops::RangeInclusive<f64> = 0.001..=5.0;
const CELSIUS: std::ops::RangeInclusive<f64> = 1.0..=150.0;
const FAN_RPM: std::ops::RangeInclusive<f64> = 0.0..=30_000.0;
const WATTS: std::ops::RangeInclusive<f64> = 0.001..=2_000.0;

/// Two readings of a counter say something about the time between them when
/// that is neither within the 50 ms in which the library repeats itself, nor
/// so long that the GPU was left alone in between.
const APART_S: std::ops::RangeInclusive<f64> = 0.1..=10.0;

impl Item {
    /// The value as a number, whatever type it came in. `None` when it is
    /// not supported or no number.
    fn number(&self) -> Option<f64> {
        if self.supported == 0 {
            return None;
        }
        let bytes = self.value.to_le_bytes();
        let low = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let number = match self.kind {
            0 => f64::from(bytes[0] as i8),
            1 => f64::from(bytes[0]),
            2 => f64::from(low as i16),
            3 => f64::from(low as u16),
            4 => f64::from(low as i32),
            5 => f64::from(low),
            6 => self.value as i64 as f64,
            7 => self.value as f64,
            8 => f64::from(f32::from_bits(low)),
            9 => f64::from_bits(self.value),
            _ => return None,
        };
        number.is_finite().then_some(number)
    }

    /// The value, when it is in `unit` and within `range`.
    fn within(&self, unit: u32, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
        self.number().filter(|number| self.units == unit && range.contains(number))
    }

    /// The value of a counter in `unit`.
    fn counter(&self, unit: u32) -> Option<f64> {
        self.within(unit, 0.0..=f64::MAX)
    }
}

/// The counters of one reading, in seconds and joules.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Counters {
    /// When they were read.
    time: f64,
    /// Time any engine was busy.
    busy: Option<f64>,
    /// Energy used: the whole card's where the library has that, else the
    /// chip's. Of integrated graphics this is the processor package's.
    energy: Option<f64>,
}

impl Counters {
    /// Whether the library counts energy.
    pub fn has_energy(&self) -> bool {
        self.energy.is_some()
    }
}

/// What two readings of the counters say about the time between them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rates {
    /// Share of the time any engine was busy, in percent.
    pub busy_percent: Option<u32>,
    /// Average power, in milliwatts.
    pub power_mw: Option<u32>,
}

/// One reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Readings {
    /// Clock of the chip.
    pub clock_khz: Option<u32>,
    /// Voltage of the chip.
    pub voltage_uv: Option<u32>,
    /// Highest temperature of the chip.
    pub temperature_mc: Option<i32>,
    /// Highest temperature of the memory.
    pub memory_temperature_mc: Option<i32>,
    /// Clock of the memory.
    pub memory_clock_khz: Option<u32>,
    /// The fans the library knows a speed of.
    pub fans: Vec<FanReading>,
    /// What holds the clock down. To be used for a card only.
    pub limiter: LimiterReasons,
    /// The counters, when the reading has a time.
    pub counters: Option<Counters>,
}

impl Readings {
    /// Reads `raw`.
    pub fn of(raw: &Telemetry) -> Self {
        let clock = |item: &Item| Some((item.within(unit::MHZ, CLOCK_MHZ)? * 1000.0).round() as u32);
        let temperature =
            |item: &Item| Some((item.within(unit::CELSIUS, CELSIUS)? * 1000.0).round() as i32);
        let energy = raw.card_energy.counter(unit::JOULES).or(raw.chip_energy.counter(unit::JOULES));
        Self {
            clock_khz: clock(&raw.clock),
            voltage_uv: raw.voltage.within(unit::VOLTS, VOLTS).map(|v| (v * 1e6).round() as u32),
            temperature_mc: temperature(&raw.temperature),
            memory_temperature_mc: temperature(&raw.memory_temperature),
            memory_clock_khz: clock(&raw.memory_clock),
            fans: raw.fans.iter().enumerate().filter_map(fan).collect(),
            limiter: limiter(raw.limited),
            counters: raw.time.counter(unit::SECONDS).map(|time| Counters {
                time,
                busy: raw.busy.counter(unit::SECONDS),
                energy,
            }),
        }
    }
}

/// One fan, when the library knows its speed.
fn fan((index, item): (usize, &Item)) -> Option<FanReading> {
    let speed_rpm = item.within(unit::RPM, FAN_RPM).map(|rpm| rpm.round() as u32);
    let duty_percent = item.within(unit::PERCENT, 0.0..=100.0).map(|duty| duty.round() as u32);
    (speed_rpm.is_some() || duty_percent.is_some())
        .then_some(FanReading { index: index as u32, speed_rpm, duty_percent })
}

/// What the five "limited by" flags say. The mask has a bit for each, in the
/// library's order. Whether the driver fills them in, the library does not
/// say: for integrated graphics it did not, so there they are not to be used.
fn limiter(limited: [u8; 5]) -> LimiterReasons {
    const REASONS: [LimiterReason; 5] = [
        LimiterReason::Power,
        LimiterReason::Thermal,
        LimiterReason::BoardLimit, // the current of the card's supply
        LimiterReason::VoltageReliability,
        LimiterReason::Idle, // the clock is lowered for want of work
    ];
    let set = || (0..REASONS.len()).filter(|bit| limited[*bit] != 0);
    let mask = set().fold(0, |mask, bit| mask | 1 << bit);
    if mask == 0 {
        return LimiterReasons::new([LimiterReason::None], 0);
    }
    LimiterReasons::new(set().map(|bit| REASONS[bit]), mask)
}

/// Whether `now` is too soon after `before` to say anything new.
pub fn is_same_moment(before: &Counters, now: &Counters) -> bool {
    (0.0..*APART_S.start()).contains(&(now.time - before.time))
}

/// What the counters `before` and `now` say about the time between them.
/// Nothing when that is too short or too long, or a counter went backwards.
pub fn rates(before: &Counters, now: &Counters) -> Rates {
    let apart = now.time - before.time;
    if !APART_S.contains(&apart) {
        return Rates::default();
    }
    let per_second = |before: Option<f64>, now: Option<f64>| {
        Some((now? - before?) / apart).filter(|rate| *rate >= 0.0)
    };
    Rates {
        // The two clocks are not read at the same instant, so a busy GPU can
        // come out a little over a whole.
        busy_percent: per_second(before.busy, now.busy)
            .filter(|share| *share <= 1.1)
            .map(|share| (share * 100.0).round().min(100.0) as u32),
        power_mw: per_second(before.energy, now.energy)
            .filter(|watts| WATTS.contains(watts))
            .map(|watts| (watts * 1000.0).round() as u32),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A supported item of type `double`.
    pub(crate) fn item(units: u32, value: f64) -> Item {
        Item { supported: 1, units, kind: 9, value: value.to_bits() }
    }

    /// Integrated graphics: what the library gave on hardware.
    pub(crate) fn integrated(time: f64) -> Telemetry {
        Telemetry {
            time: item(unit::SECONDS, time),
            chip_energy: item(unit::JOULES, 1000.0 + 30.0 * time),
            voltage: item(unit::VOLTS, 0.302),
            clock: item(unit::MHZ, 700.0),
            busy: item(unit::SECONDS, 0.25 * time),
            ..Telemetry::default()
        }
    }

    /// A card with everything the header names. Made up: none was read.
    pub(crate) fn card(time: f64) -> Telemetry {
        let mut fans = [Item::default(); 5];
        fans[0] = item(unit::RPM, 1450.4);
        fans[2] = item(unit::PERCENT, 40.0);
        Telemetry {
            card_energy: item(unit::JOULES, 190.0 * time),
            temperature: item(unit::CELSIUS, 61.5),
            memory_temperature: item(unit::CELSIUS, 70.0),
            memory_clock: item(unit::MHZ, 2187.5),
            limited: [1, 0, 0, 1, 0],
            fans,
            ..integrated(time)
        }
    }

    #[test]
    fn integrated_graphics_give_a_clock_and_a_voltage() {
        let read = Readings::of(&integrated(10.0));
        assert_eq!((read.clock_khz, read.voltage_uv), (Some(700_000), Some(302_000)));
        assert_eq!((read.temperature_mc, read.memory_temperature_mc), (None, None));
        assert_eq!(read.memory_clock_khz, None);
        assert!(read.fans.is_empty());
        assert_eq!(read.limiter.reasons(), [LimiterReason::None]);
    }

    #[test]
    fn a_card_gives_everything() {
        let read = Readings::of(&card(10.0));
        assert_eq!((read.temperature_mc, read.memory_temperature_mc), (Some(61_500), Some(70_000)));
        assert_eq!(read.memory_clock_khz, Some(2_187_500));
        assert_eq!(
            read.fans,
            [
                FanReading { index: 0, speed_rpm: Some(1450), duty_percent: None },
                FanReading { index: 2, speed_rpm: None, duty_percent: Some(40) },
            ]
        );
        assert_eq!(read.limiter.reasons(), [LimiterReason::Power, LimiterReason::VoltageReliability]);
        assert_eq!(read.limiter.raw_mask(), 0b1001);
    }

    #[test]
    fn an_item_that_cannot_be_true_is_absent() {
        let clock = |clock| Readings::of(&Telemetry { clock, ..Telemetry::default() }).clock_khz;
        assert_eq!(clock(item(unit::MHZ, 2400.0)), Some(2_400_000));
        // Not supported, in another unit, no number, out of any range.
        assert_eq!(clock(Item { supported: 0, ..item(unit::MHZ, 2400.0) }), None);
        assert_eq!(clock(item(1, 2400.0)), None);
        assert_eq!(clock(item(unit::MHZ, f64::NAN)), None);
        assert_eq!(clock(item(unit::MHZ, -1.0)), None);
        assert_eq!(clock(item(unit::MHZ, 1e9)), None);
        assert_eq!(clock(Item { kind: 10, ..item(unit::MHZ, 2400.0) }), None);
        let cold = Telemetry { temperature: item(unit::CELSIUS, 0.0), ..Telemetry::default() };
        assert_eq!(Readings::of(&cold).temperature_mc, None);
        assert_eq!(Readings::of(&Telemetry::default()).counters, None);
    }

    #[test]
    fn a_number_is_read_in_the_type_it_comes_in() {
        let number = |kind, value| Item { supported: 1, units: 0, kind, value }.number();
        assert_eq!(number(0, 0xFF), Some(-1.0));
        assert_eq!(number(1, 0xFF), Some(255.0));
        assert_eq!(number(2, 0xFFFE), Some(-2.0));
        assert_eq!(number(3, 0xFFFE), Some(65_534.0));
        assert_eq!(number(4, 0xFFFF_FFFD), Some(-3.0));
        assert_eq!(number(5, 0xFFFF_FFFD), Some(4_294_967_293.0));
        assert_eq!(number(6, (-4i64) as u64), Some(-4.0));
        assert_eq!(number(7, 1 << 40), Some(1_099_511_627_776.0));
        assert_eq!(number(8, u64::from(1.5f32.to_bits())), Some(1.5));
        assert_eq!(number(9, 2.5f64.to_bits()), Some(2.5));
        assert_eq!(number(11, 7), None);
    }

    #[test]
    fn the_rates_come_from_two_readings() {
        let at = |time| Readings::of(&card(time)).counters.unwrap();
        // 190 W and a quarter of the time busy, by the made-up counters.
        let both = rates(&at(10.0), &at(11.0));
        assert_eq!(both, Rates { busy_percent: Some(25), power_mw: Some(190_000) });
        // The same moment, a long pause and a clock set back say nothing.
        for (before, now) in [(10.0, 10.0), (10.0, 10.05), (10.0, 30.0), (11.0, 10.0)] {
            assert_eq!(rates(&at(before), &at(now)), Rates::default(), "{before} {now}");
        }
        assert!(is_same_moment(&at(10.0), &at(10.05)) && !is_same_moment(&at(10.0), &at(11.0)));
        assert!(!is_same_moment(&at(11.0), &at(10.0)));
        // A counter that began anew, and one that is not there.
        let older = Counters { energy: Some(9e9), busy: None, ..at(10.0) };
        assert_eq!(rates(&older, &at(11.0)), Rates::default());
        // Without the whole card's energy the chip's stands.
        let chip = |time| Readings::of(&integrated(time)).counters.unwrap();
        assert_eq!(rates(&chip(10.0), &chip(12.0)).power_mw, Some(30_000));
    }
}

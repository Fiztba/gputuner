//! The heat of a stability test: whether the GPU has stopped getting warmer,
//! and how it ran over the last two minutes. Pure: the samples and the
//! moments come from the caller.
//!
//! The load goes through a cycle of a minute, whose parts heat the GPU
//! differently, so the temperatures are averaged over two whole cycles and
//! compared with the two before. On the development laptop (2026-12-21) two
//! such averages in a row differed by 3 to 4 degrees after 4 minutes and by
//! less than one from the eighth minute on.

use std::collections::VecDeque;

use gt_core::{LimiterReason, TelemetrySample};

/// Over how long the heat is averaged, in milliseconds: two cycles of the
/// load, and the end of a test.
const AVERAGED_MS: u64 = 120_000;

/// By how much an average may lie above the one before it, in thousandths of
/// a degree, for that temperature to have settled.
const SETTLED_WITHIN_MC: i64 = 1_000;

/// The least readings an average is made of. A sample is taken once a second.
const LEAST_READINGS: usize = 30;

/// Whether the temperature limited the GPU when `sample` was taken.
pub(super) fn is_hot(sample: &TelemetrySample) -> bool {
    sample.limiter.as_ref().is_some_and(|limiter| {
        limiter.contains(LimiterReason::Thermal) || limiter.contains(LimiterReason::ThermalHardware)
    })
}

/// A reading under the full load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Full {
    power_mw: Option<u32>,
    by_heat: bool,
    by_power: bool,
}

/// What is kept of a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reading {
    at_ms: u64,
    /// The core, the hotspot and the memory.
    temps_mc: [Option<i32>; 3],
    full: Option<Full>,
}

/// How the full load ran.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FullLoad {
    /// The average power.
    pub power_mw: Option<u32>,
    /// What limited it for most of the time: the temperature or the power.
    pub limited_by: Option<LimiterReason>,
}

/// The readings of the last four minutes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Heat {
    readings: VecDeque<Reading>,
}

impl Heat {
    /// Takes a sample, taken at `now_ms` under the full load or not.
    pub(super) fn add(&mut self, sample: &TelemetrySample, full: bool, now_ms: u64) {
        let full = full.then(|| Full {
            power_mw: sample.power_mw,
            by_heat: is_hot(sample),
            by_power: sample.limiter.as_ref().is_some_and(|l| l.contains(LimiterReason::Power)),
        });
        let temps_mc = [sample.core_temp_mc, sample.hotspot_temp_mc, sample.memory_temp_mc];
        self.readings.push_back(Reading { at_ms: now_ms, temps_mc, full });
        while self.readings.front().is_some_and(|old| old.at_ms + 2 * AVERAGED_MS <= now_ms) {
            self.readings.pop_front();
        }
    }

    /// The readings of the last two minutes, or with `before` of the two
    /// before those.
    fn of(&self, before: bool, now_ms: u64) -> impl Iterator<Item = &Reading> {
        self.readings.iter().filter(move |one| (one.at_ms + AVERAGED_MS <= now_ms) == before)
    }

    /// The average of one of the temperatures.
    fn average(&self, which: usize, before: bool, now_ms: u64) -> Option<i64> {
        let read = self.of(before, now_ms).filter_map(|one| one.temps_mc[which]);
        let values: Vec<i64> = read.map(i64::from).collect();
        (values.len() >= LEAST_READINGS)
            .then(|| values.iter().sum::<i64>() / values.len() as i64)
    }

    /// Whether every temperature that can be read has stopped rising; `None`
    /// when none can.
    pub(super) fn has_settled(&self, now_ms: u64) -> Option<bool> {
        let rise = |which| {
            Some(self.average(which, false, now_ms)? - self.average(which, true, now_ms)?)
        };
        let rises: Vec<i64> = (0..3).filter_map(rise).collect();
        (!rises.is_empty()).then(|| rises.iter().all(|rise| *rise < SETTLED_WITHIN_MC))
    }

    /// The average temperatures of the last two minutes: the core, the
    /// hotspot and the memory.
    pub(super) fn temps_mc(&self, now_ms: u64) -> [Option<i32>; 3] {
        [0, 1, 2].map(|which| {
            self.average(which, false, now_ms).and_then(|mc| i32::try_from(mc).ok())
        })
    }

    /// The full load of the last two minutes.
    pub(super) fn under_full_load(&self, now_ms: u64) -> FullLoad {
        let full: Vec<Full> = self.of(false, now_ms).filter_map(|one| one.full).collect();
        let most = |is: fn(&&Full) -> bool| full.iter().filter(is).count() * 2 > full.len();
        let drawn: Vec<u64> = full.iter().filter_map(|one| one.power_mw).map(u64::from).collect();
        let average = drawn.iter().sum::<u64>().checked_div(drawn.len() as u64);
        FullLoad {
            power_mw: average.and_then(|mw| u32::try_from(mw).ok()),
            limited_by: if most(|one| one.by_heat) {
                Some(LimiterReason::Thermal)
            } else {
                most(|one| one.by_power).then_some(LimiterReason::Power)
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use gt_core::LimiterReasons;

    use super::*;

    fn sample(core_mc: Option<i32>, memory_mc: Option<i32>) -> TelemetrySample {
        TelemetrySample {
            core_temp_mc: core_mc,
            memory_temp_mc: memory_mc,
            power_mw: Some(150_000),
            ..TelemetrySample::empty(0)
        }
    }

    /// A sample a second, whose temperatures `of` gives by the second.
    fn heat_of(seconds: u64, of: impl Fn(u64) -> TelemetrySample) -> (Heat, u64) {
        let mut heat = Heat::default();
        (0..seconds).for_each(|second| heat.add(&of(second), second % 60 < 16, second * 1000));
        (heat, seconds * 1000)
    }

    #[test]
    fn the_heat_has_settled_when_two_minutes_are_as_warm_as_the_two_before() {
        // A minute's cycle of 6 degrees up and down is not a rise.
        let cycle = |second: u64| 80_000 + (second % 60) as i32 * 100;
        let (heat, now) = heat_of(600, |second| sample(Some(cycle(second)), None));
        assert_eq!(heat.has_settled(now), Some(true));
        // 119 readings: that of the first of these two minutes counts for the two before.
        assert_eq!(heat.temps_mc(now), [Some(82_974), None, None]);
        // Half a degree a minute is a degree between the two averages.
        let (heat, now) = heat_of(600, |second| sample(Some(60_000 + second as i32 * 1000 / 120), None));
        assert_eq!(heat.has_settled(now), Some(false));
        // Cooling down is settled as well.
        let (heat, now) = heat_of(600, |second| sample(Some(90_000 - second as i32 * 20), None));
        assert_eq!(heat.has_settled(now), Some(true));
    }

    #[test]
    fn every_temperature_has_to_settle_and_one_that_cannot_be_read_does_not_count() {
        let rising = |second: u64| 60_000 + second as i32 * 20;
        let (heat, now) = heat_of(300, |second| sample(Some(80_000), Some(rising(second))));
        assert_eq!(heat.has_settled(now), Some(false), "the memory is still warming up");
        let (heat, now) = heat_of(300, |_| sample(None, None));
        assert_eq!((heat.has_settled(now), heat.temps_mc(now)), (None, [None; 3]));
        // Too little to say so: two averages take four minutes.
        let (heat, now) = heat_of(140, |_| sample(Some(80_000), None));
        assert_eq!(heat.has_settled(now), None);
    }

    #[test]
    fn only_the_last_minutes_are_kept() {
        let (heat, _) = heat_of(1_200, |_| sample(Some(80_000), None));
        assert_eq!(heat.readings.len(), 240);
    }

    #[test]
    fn what_limited_the_full_load_is_what_did_for_most_of_it() {
        let limited = |by: [LimiterReason; 2]| {
            let (heat, now) = heat_of(300, |second| {
                let reason = by[usize::from(second % 60 >= 6)];
                TelemetrySample { limiter: Some(LimiterReasons::new([reason], 1)), ..sample(Some(80_000), None) }
            });
            heat.under_full_load(now)
        };
        use LimiterReason::{Idle, Power, Thermal};
        // Ten of the sixteen seconds of the full load.
        assert_eq!(limited([Power, Thermal]).limited_by, Some(Thermal));
        assert_eq!(limited([Thermal, Power]).limited_by, Some(Power));
        assert_eq!(limited([Thermal, Idle]), FullLoad { power_mw: Some(150_000), limited_by: None });
        assert_eq!(Heat::default().under_full_load(5), FullLoad::default());
    }
}

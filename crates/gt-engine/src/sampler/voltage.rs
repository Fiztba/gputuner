//! The battery's voltage in the system sample (`docs/ARCHITECTURE.md`, "The
//! drain guard, second design", its first step): the reader it comes from,
//! opened once and kept, and opened again when it keeps failing, as the
//! meter of the CPU package's draw is ([`super::cpu_power`]).
//!
//! A machine without a battery, or a reader that could not be opened, leaves
//! the field empty and costs one attempt to open a minute. Nothing is
//! steered by it.

use std::time::Instant;

use super::{SystemSource, REOPEN_AFTER_FAILURES, REOPEN_PACE};

/// The reason for a system source that does not read the battery's voltage.
pub const NO_VOLTAGE_METER: &str = "this system source does not read the battery's voltage";

/// A reader of the battery's voltage, as the sampler reads it. A trait so
/// that tests can give their own; the real one is `gt-platform`'s
/// [`BatteryVoltage`](gt_platform::battery_voltage::BatteryVoltage). Only
/// reads.
pub trait VoltageMeter: Send {
    /// The battery's voltage now, in millivolts (with more than one battery,
    /// the lowest); `None` when this reading could not be made.
    fn voltage_mv(&mut self) -> Option<u32>;
}

impl VoltageMeter for gt_platform::battery_voltage::BatteryVoltage {
    fn voltage_mv(&mut self) -> Option<u32> {
        gt_platform::battery_voltage::BatteryVoltage::voltage_mv(self)
    }
}

/// The reader as the sampler keeps it. Pure apart from the source's own
/// calls; the time is given.
pub(crate) struct Voltage {
    meter: Option<Box<dyn VoltageMeter>>,
    failures: u32,
    last_open: Instant,
}

impl Voltage {
    /// Opens the reader of `source`, once, at `now`.
    pub(crate) fn open(source: &dyn SystemSource, now: Instant) -> Self {
        let mut this = Self { meter: None, failures: 0, last_open: now };
        this.reopen(source, now);
        this
    }

    fn reopen(&mut self, source: &dyn SystemSource, now: Instant) {
        self.meter = None;
        self.failures = 0;
        self.last_open = now;
        self.meter = source.open_voltage_meter().ok();
    }

    /// One reading at `now`; `None` when there is no reader or this reading
    /// failed. After [`REOPEN_AFTER_FAILURES`] failed readings in a row the
    /// reader is opened again, and while there is none an opening is tried
    /// again, both at most once per [`REOPEN_PACE`].
    pub(crate) fn read(&mut self, source: &dyn SystemSource, now: Instant) -> Option<u32> {
        if let Some(meter) = &mut self.meter {
            if let Some(mv) = meter.voltage_mv() {
                self.failures = 0;
                return Some(mv);
            }
            self.failures = self.failures.saturating_add(1);
            if self.failures < REOPEN_AFTER_FAILURES {
                return None;
            }
        }
        if now.saturating_duration_since(self.last_open) >= REOPEN_PACE {
            self.reopen(source, now);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::{FakeSystem, FakeVoltageMeter};

    #[test]
    fn an_open_reader_gives_its_readings_and_one_that_keeps_failing_is_opened_again() {
        let meter = FakeVoltageMeter::reading(Some(16_255));
        let source = FakeSystem::default().with_voltage_meter(&meter);
        let t0 = Instant::now();
        let mut volts = Voltage::open(&source, t0);
        assert_eq!(volts.read(&source, t0), Some(16_255));
        // A battery withdrawn for a while: no readings, the sample goes on.
        meter.set_reading(None);
        for second in 1..=REOPEN_AFTER_FAILURES {
            assert_eq!(volts.read(&source, t0 + Duration::from_secs(u64::from(second))), None);
        }
        assert_eq!(meter.opens(), 1, "not before a minute since the last opening");
        meter.set_reading(Some(16_100));
        let later = t0 + REOPEN_PACE + Duration::from_secs(1);
        assert_eq!(volts.read(&source, later), Some(16_100), "the open reader recovers by itself");
    }

    #[test]
    fn no_reader_costs_one_attempt_a_minute() {
        let source = FakeSystem::default();
        let t0 = Instant::now();
        let mut volts = Voltage::open(&source, t0);
        assert_eq!(volts.read(&source, t0 + Duration::from_secs(1)), None);
        let meter = FakeVoltageMeter::unopenable("no battery");
        let source = FakeSystem::default().with_voltage_meter(&meter);
        let mut volts = Voltage::open(&source, t0);
        for second in 1..60 {
            assert_eq!(volts.read(&source, t0 + Duration::from_secs(second)), None);
        }
        meter.set_open_error(None);
        meter.set_reading(Some(16_000));
        assert_eq!(volts.read(&source, t0 + REOPEN_PACE), None, "opened in this pass, read next");
        assert_eq!(volts.read(&source, t0 + REOPEN_PACE + Duration::from_secs(1)), Some(16_000));
        assert_eq!(meter.opens(), 1);
    }
}

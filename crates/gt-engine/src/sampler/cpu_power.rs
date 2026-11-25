//! The CPU package's draw in the system sample: the meter it is read from,
//! opened once and kept, and opened again when it keeps failing
//! (`docs/ARCHITECTURE.md`, "The CPU's lever", its bullet "Reading").
//!
//! A meter that cannot be opened costs only this field: the battery
//! readings of the same sample come from the system source as before.

use std::time::{Duration, Instant};

use super::SystemSource;

/// How many readings in a row may fail before the meter is opened again.
pub const REOPEN_AFTER_FAILURES: u32 = 10;

/// The least time between two openings of the meter. It also paces the
/// attempts while no meter is open, so that a meter that was not there at
/// the start (a machine with none, or counters Windows had not loaded yet
/// when the service started) costs one attempt a minute.
pub const REOPEN_PACE: Duration = Duration::from_secs(60);

/// The reason for a system source that has no meter of the CPU package's
/// draw at all.
pub const NO_CPU_METER: &str = "this system source does not read the CPU package's draw";

/// A meter of the CPU package's draw, as the sampler reads it. A trait so
/// that tests can give their own; the real one is `gt-platform`'s
/// [`EnergyMeter`](gt_platform::energy_meter::EnergyMeter). Only reads.
pub trait CpuMeter: Send {
    /// What the CPU packages draw now, in milliwatts, summed over the
    /// packages; `None` when this reading could not be made.
    fn package_power_mw(&mut self) -> Option<u32>;
}

impl CpuMeter for gt_platform::energy_meter::EnergyMeter {
    fn package_power_mw(&mut self) -> Option<u32> {
        gt_platform::energy_meter::EnergyMeter::package_power_mw(self)
    }
}

/// The meter as the sampler keeps it: open or not, and how its readings
/// have gone. Pure apart from the source's own calls; the time is given.
pub(crate) struct CpuPower {
    meter: Option<Box<dyn CpuMeter>>,
    /// Readings in a row that gave nothing, since the meter was opened.
    failures: u32,
    /// When the meter was last opened, or an opening last tried.
    last_open: Instant,
    /// `Ok` while a meter is open; otherwise why the newest opening failed.
    status: Result<(), String>,
}

impl CpuPower {
    /// Opens the meter of `source`, once, at `now`.
    pub(crate) fn open(source: &dyn SystemSource, now: Instant) -> Self {
        let mut this =
            Self { meter: None, failures: 0, last_open: now, status: Ok(()) };
        this.reopen(source, now);
        this
    }

    fn reopen(&mut self, source: &dyn SystemSource, now: Instant) {
        // The old meter is closed before a new one is opened.
        self.meter = None;
        self.failures = 0;
        self.last_open = now;
        match source.open_cpu_meter() {
            Ok(meter) => {
                self.meter = Some(meter);
                self.status = Ok(());
            }
            Err(reason) => self.status = Err(reason),
        }
    }

    /// Whether a meter is open now, and the reason when not.
    pub(crate) fn status(&self) -> Result<(), String> {
        self.status.clone()
    }

    /// One reading at `now`. `None` when there is no meter or this reading
    /// failed. After [`REOPEN_AFTER_FAILURES`] failed readings in a row the
    /// meter is opened again, and while there is none an opening is tried
    /// again, both at most once per [`REOPEN_PACE`]; a reading is never
    /// made from a meter in the pass that opens it.
    pub(crate) fn read(&mut self, source: &dyn SystemSource, now: Instant) -> Option<u32> {
        if let Some(meter) = &mut self.meter {
            if let Some(mw) = meter.package_power_mw() {
                self.failures = 0;
                return Some(mw);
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
mod tests;

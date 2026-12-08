//! What the fan loop wants, sample by sample: the curve with its late fall,
//! the temperature target's controller, and the guard. Pure: no backend, no
//! clock, no lock. The loop ([`super`]) hands each sample's temperature and
//! timestamp in and writes what comes out.
//!
//! Every number here is in integers: temperatures in milli-degrees C as the
//! samples carry them (read in whole degrees where the contract says so),
//! the target controller's speed in thousandths of a percent.

use gt_core::{FanCurve, FanSetting};

/// The guard takes hold at the temperature limit in force less this, or
/// above.
pub(crate) const GUARD_WITHIN_MC: i64 = 5_000;
/// The guard lets go once the temperature has been at or below the limit
/// less this for [`GUARD_RELEASE_SAMPLES`] samples in a row.
pub(crate) const GUARD_RELEASE_UNDER_MC: i64 = 10_000;
/// How many samples in a row the temperature must stay that low.
pub(crate) const GUARD_RELEASE_SAMPLES: u32 = 10;
/// The curve is read at a temperature kept between the measured one and the
/// measured one plus this: it rises at once and falls late.
pub(crate) const CURVE_HOLD_MC: i64 = 3_000;

/// The temperature target's controller, in whole steps of a second on the
/// error (the measured temperature less the target, in whole degrees). The
/// speed moves by `kp_mp * (e - e_before) + ki_mp * e * dt` thousandths of a
/// percent, does not move while `|e| <= deadband_c`, falls by at most
/// `fall_mp * dt`, and stays between the floor and the card's maximum. `dt`
/// is the whole seconds since the last step, from the samples' timestamps,
/// at least 1 and at most `max_dt_s`; after a gap longer than `max_dt_s` the
/// controller forgets its previous error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gains {
    /// Thousandths of a percent for each degree the error changed.
    pub kp_mp: i64,
    /// Thousandths of a percent a second for each degree of error.
    pub ki_mp: i64,
    /// The most the speed falls in a second, in thousandths of a percent.
    pub fall_mp: i64,
    /// Within this many whole degrees of the target the speed holds still.
    pub deadband_c: i64,
    /// The longest step counted, in seconds.
    pub max_dt_s: i64,
}

/// The numbers the loop runs on, settled against the simulated family of
/// coolers in `family_tests.rs` (brief P61-B): 0.25 % a degree of change,
/// 0.075 % a second a degree, still within 1 C, falling at most 2 % a
/// second. The contract's starting values (3 % and 0.1 %) failed the
/// family: on a sensor that flickers by a degree the step on the change of
/// the error goes up in full and comes down cut by the limit on falling, so
/// the fans crept up on a cool GPU and the fast coolers never settled.
pub(crate) const GAINS: Gains =
    Gains { kp_mp: 250, ki_mp: 75, fall_mp: 2_000, deadband_c: 1, max_dt_s: 5 };

/// What the guard did in one step, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GuardEvent {
    /// It took hold: the fans go to maximum.
    TookHold {
        /// The temperature that made it, in milli-degrees C.
        temp_mc: i64,
        /// The limit in force, in milli-degrees C.
        limit_mc: i64,
    },
    /// It let go: the mode goes on.
    LetGo {
        /// The temperature then, in milli-degrees C.
        temp_mc: i64,
        /// The limit in force, in milli-degrees C.
        limit_mc: i64,
    },
}

/// The guard's state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Guard {
    /// Whether it holds the fans at maximum now.
    pub holds: bool,
    /// How many samples in a row have been cool enough to let go.
    pub cool: u32,
    /// How many times it took hold since the setting was applied.
    pub times: u32,
}

impl Guard {
    /// One sample at `temp_mc` under `limit_mc`. Returns what changed.
    fn step(&mut self, temp_mc: i64, limit_mc: i64) -> Option<GuardEvent> {
        if temp_mc >= limit_mc - GUARD_WITHIN_MC {
            self.cool = 0;
            if self.holds {
                return None;
            }
            self.holds = true;
            self.times = self.times.saturating_add(1);
            return Some(GuardEvent::TookHold { temp_mc, limit_mc });
        }
        if !self.holds {
            return None;
        }
        if temp_mc <= limit_mc - GUARD_RELEASE_UNDER_MC {
            self.cool += 1;
        } else {
            self.cool = 0;
        }
        if self.cool < GUARD_RELEASE_SAMPLES {
            return None;
        }
        self.holds = false;
        self.cool = 0;
        Some(GuardEvent::LetGo { temp_mc, limit_mc })
    }

    /// A sample without a temperature: nothing counts towards letting go.
    fn missed(&mut self) {
        self.cool = 0;
    }
}

/// The target controller's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Controller {
    /// The speed, in thousandths of a percent.
    speed_mp: i64,
    /// The error of the step before, in whole degrees.
    e_before: Option<i64>,
}

/// One setting's loop, without its input and output: what it wants at each
/// sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Core {
    /// The setting: `fixed`, `curve` or `target`.
    setting: FanSetting,
    /// The lowest speed of the card's range, in percent.
    min: u32,
    /// The highest, in percent: what the guard sends the fans to.
    max: u32,
    /// The temperature limit in force, in milli-degrees C.
    limit_mc: i64,
    /// The temperature the curve is read at, in milli-degrees C.
    held_mc: Option<i64>,
    controller: Controller,
    /// The timestamp of the last sample with a temperature, in ms.
    last_at_ms: Option<u64>,
    /// The guard.
    pub guard: Guard,
    gains: Gains,
}

/// What one step comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// The speed wanted now, in whole percent.
    pub percent: u32,
    /// What the guard did, if anything.
    pub guard: Option<GuardEvent>,
}

/// Rounds thousandths of a percent to the nearest whole percent.
fn whole(mp: i64) -> u32 {
    u32::try_from((mp + 500).div_euclid(1_000)).unwrap_or(0)
}

/// Whole degrees of a temperature in milli-degrees, rounded down.
fn degrees(mc: i64) -> i64 {
    mc.div_euclid(1_000)
}

impl Core {
    /// The loop of `setting` on a card whose range is `min` to `max` %,
    /// under the temperature limit `limit_mc`, starting from `first` % (the
    /// speed the apply wrote) at the temperature `temp_mc` of the apply's
    /// sample, with the loop's numbers [`GAINS`].
    pub(crate) fn new(setting: FanSetting, (min, max): (u32, u32), limit_mc: i64, first: u32, temp_mc: Option<i64>) -> Self {
        Self::with_gains(setting, (min, max), limit_mc, first, temp_mc, GAINS)
    }

    /// [`Core::new`] with other numbers for the target: for the tests that
    /// settle them.
    pub(crate) fn with_gains(
        setting: FanSetting,
        (min, max): (u32, u32),
        limit_mc: i64,
        first: u32,
        temp_mc: Option<i64>,
        gains: Gains,
    ) -> Self {
        Self {
            setting,
            min,
            max,
            limit_mc,
            held_mc: temp_mc,
            controller: Controller { speed_mp: i64::from(first) * 1_000, e_before: None },
            last_at_ms: None,
            guard: Guard::default(),
            gains,
        }
    }

    /// The setting this loop runs.
    pub(crate) fn setting(&self) -> FanSetting {
        self.setting
    }

    /// The temperature limit in force, in milli-degrees C.
    #[cfg(test)]
    pub(crate) fn limit_mc(&self) -> i64 {
        self.limit_mc
    }

    /// The card's maximum, in percent.
    pub(crate) fn max(&self) -> u32 {
        self.max
    }

    /// A newer reading of the temperature limit in force: the guard is
    /// judged against it from the next sample on.
    pub(crate) fn set_limit(&mut self, limit_mc: i64) {
        self.limit_mc = limit_mc;
    }

    /// The lowest speed of a target: its floor, else the card's minimum,
    /// never outside the card's range.
    fn floor(&self) -> u32 {
        match self.setting {
            FanSetting::Target { floor_percent: Some(floor), .. } => floor.clamp(self.min, self.max),
            _ => self.min,
        }
    }

    /// A sample without a temperature: the guard counts nothing towards
    /// letting go, and the target controller forgets its error.
    pub(crate) fn missed(&mut self) {
        self.guard.missed();
        self.controller.e_before = None;
    }

    /// One sample: the GPU at `temp_mc`, taken at `at_ms`. Returns the speed
    /// wanted now and what the guard did.
    pub(crate) fn step(&mut self, temp_mc: i64, at_ms: u64) -> Wanted {
        let dt_ms = self.last_at_ms.map(|last| at_ms.saturating_sub(last));
        self.last_at_ms = Some(at_ms);
        let event = self.guard.step(temp_mc, self.limit_mc);
        if self.guard.holds {
            return Wanted { percent: self.max, guard: event };
        }
        if let Some(GuardEvent::LetGo { .. }) = event {
            // The mode goes on: a curve from the measured temperature, a
            // target from maximum, falling slowly.
            self.held_mc = Some(temp_mc);
            self.controller = Controller { speed_mp: i64::from(self.max) * 1_000, e_before: None };
        }
        let percent = match self.setting {
            FanSetting::Fixed { percent } => percent,
            FanSetting::Curve { points } => self.curve(&points, temp_mc),
            FanSetting::Target { temp_mc: target_mc, .. } => {
                if event.is_some() {
                    self.max
                } else {
                    self.target(temp_mc, i64::from(target_mc), dt_ms)
                }
            }
            // Never run by a loop; held where they are.
            FanSetting::Max => self.max,
            FanSetting::Automatic => self.min,
        };
        Wanted { percent: percent.clamp(self.min, self.max), guard: event }
    }

    /// The curve at the held temperature: kept between the measured one and
    /// the measured one plus [`CURVE_HOLD_MC`].
    fn curve(&mut self, points: &FanCurve, temp_mc: i64) -> u32 {
        let held = self.held_mc.unwrap_or(temp_mc).clamp(temp_mc, temp_mc + CURVE_HOLD_MC);
        self.held_mc = Some(held);
        points.percent_at(held).unwrap_or(self.max)
    }

    /// The target controller's step (see [`Gains`]).
    fn target(&mut self, temp_mc: i64, target_mc: i64, dt_ms: Option<u64>) -> u32 {
        let gains = self.gains;
        let max_dt_ms = u64::try_from(gains.max_dt_s).unwrap_or(5) * 1_000;
        let gap = dt_ms.is_some_and(|dt| dt > max_dt_ms);
        if gap {
            self.controller.e_before = None;
        }
        let dt_s = dt_ms.map_or(1, |dt| i64::try_from(dt / 1_000).unwrap_or(i64::MAX)).clamp(1, gains.max_dt_s);
        let e = degrees(temp_mc) - degrees(target_mc);
        let before = self.controller.e_before.replace(e);
        let (floor, max) = (i64::from(self.floor()) * 1_000, i64::from(self.max) * 1_000);
        if e.abs() > gains.deadband_c {
            let proportional = before.map_or(0, |before| gains.kp_mp * (e - before));
            let integral = gains.ki_mp * e * dt_s;
            let delta = (proportional + integral).max(-gains.fall_mp * dt_s);
            self.controller.speed_mp = self.controller.speed_mp.saturating_add(delta);
        }
        self.controller.speed_mp = self.controller.speed_mp.clamp(floor, max);
        whole(self.controller.speed_mp)
    }
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "family_tests.rs"]
mod family;

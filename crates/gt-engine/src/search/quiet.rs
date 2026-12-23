//! Spending what a raised curve gains on less power ("Slice C" of
//! "Milestone 6: the auto-tuner" in `docs/ARCHITECTURE.md`): which power
//! limit is tried next, and which is taken. Pure.
//!
//! Each try is a comparison with the GPU's own settings. The first has no
//! power limit; the next ones aim at the GPU's own speed.

use gt_core::validation::{Comparison, Difference, Measured as Speeds, Side};
use serde::{Deserialize, Serialize};

/// Within how much of the GPU's own speed a tune is as fast, in hundredths of
/// a percent.
const AS_FAST: i32 = 50;

/// The most tries at one height of the curve.
const MOST_TRIES: usize = 5;

/// What another try must promise once there is one to take: at most this much
/// of the power that one draws, in percent.
const WORTH_BELOW_PERCENT: u64 = 99;

/// How much of the GPU's own power a tune may still draw, in percent. A few
/// watts are the difference between two pieces of the same side.
const SAVES_BELOW_PERCENT: u64 = 97;

/// How many percent of speed one percent of power is taken for, until two
/// tries have shown it; and what is believed of what they show. A GPU at its
/// lowest voltage loses nearly as much speed as power, one near its highest a
/// third of it. Taken high: a try that goes too far is lost, one that does not
/// go far enough can be taken.
const SPEED_FOR_POWER: f64 = 0.7;
const SPEED_FOR_POWER_ENDS: (f64, f64) = (0.2, 1.0);

/// The most by which the voltage limit is moved up to reach the GPU's own
/// highest clock after all, in hundredths of a percent of that clock.
const MOST_SHORT: i32 = 200;

/// How far one try goes from the one before it, as a factor.
const FACTOR_ENDS: (f64, f64) = (0.75, 1.25);

/// How much more power the next lower curve begins with, in thousandths: it
/// needs a little more for the same speed.
const MORE_WHEN_LOWER: u64 = 1_035;

/// What the power limit may be set to, in milliwatts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PowerRange {
    pub least_mw: u32,
    pub step_mw: u32,
}

impl PowerRange {
    /// The nearest value that can be set, no lower than the least.
    fn nearest(&self, mw: f64) -> u32 {
        let step = f64::from(self.step_mw.max(1));
        // In range: a float beyond it ends at the type's own ends.
        ((mw / step).round() * step).clamp(f64::from(self.least_mw), f64::from(u32::MAX)) as u32
    }
}

/// What a comparison came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Measured {
    /// How much faster the tune was at full load, in hundredths of a percent.
    pub faster: i32,
    /// The same of its highest clock, at light power.
    #[serde(default)]
    pub top_faster: i32,
    /// What the GPU drew at full load with its own settings, in milliwatts.
    pub own_mw: u32,
    /// The same with the tune.
    pub tune_mw: u32,
}

/// A try: its limits, and what it came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Try {
    #[serde(default)]
    limit_uv: Option<u32>,
    limit_mw: Option<u32>,
    came_to: Measured,
}

impl Try {
    fn is_as_fast(&self) -> bool {
        self.came_to.faster >= -AS_FAST
    }

    fn saves(&self) -> bool {
        u64::from(self.came_to.tune_mw) * 100 <= u64::from(self.came_to.own_mw) * SAVES_BELOW_PERCENT
    }
}

/// The voltage limit that belongs to the height of the curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Voltage {
    /// It has not been looked up yet.
    NotLooked,
    /// Looked up: this, in microvolts, or none.
    Looked(Option<u32>),
}

/// The GPU's own settings at full load while heat held them back: how fast
/// each piece was, and what they drew.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Hot {
    full: Vec<u64>,
    power_mw: Option<u32>,
    core_temp_mc: Option<i32>,
}

/// What comes after a try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    /// Another one.
    Again,
    /// The proof of the best.
    Settled,
    /// Nothing: no try was as fast for less power.
    NoGain,
}

/// The tries at one height of the curve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Quiet {
    /// `None` where the power limit cannot be changed.
    range: Option<PowerRange>,
    voltage: Voltage,
    /// By how much the clock came out short of what the curve says at the
    /// voltage limit, in hundredths of a percent: the limit is looked up for
    /// a clock that much higher.
    #[serde(default)]
    short: i32,
    /// The GPU's own settings held back by heat, as last seen beside a tune
    /// that was held back by it too.
    #[serde(default)]
    hot: Option<Hot>,
    /// The power limit of the try under way, or the one that was taken.
    limit_mw: Option<u32>,
    tries: Vec<Try>,
}

impl Quiet {
    pub(super) fn new(range: Option<PowerRange>) -> Self {
        Self { range, voltage: Voltage::NotLooked, short: 0, hot: None, limit_mw: None, tries: Vec::new() }
    }

    /// The curve is lower from now on: it is fitted anew.
    pub(super) fn is_lowered(&mut self) {
        let more = |mw: u32| f64::from(mw) * MORE_WHEN_LOWER as f64 / 1000.0;
        let limit_mw = self.range.zip(self.limit_mw).map(|(range, mw)| range.nearest(more(mw)));
        *self = Self { limit_mw, short: self.short, hot: self.hot.take(), ..Self::new(self.range) };
    }

    pub(super) fn wants_voltage(&self) -> bool {
        self.voltage == Voltage::NotLooked
    }

    /// The clock in kHz that the curve must reach at the voltage limit, for
    /// the GPU to reach `top_khz`.
    pub(super) fn to_reach(&self, top_khz: u32) -> u32 {
        let more = u64::from(top_khz) * u64::from(self.short.unsigned_abs()) / 10_000;
        top_khz.saturating_add(u32::try_from(more).unwrap_or(0))
    }

    /// The voltage limit that belongs to the curve as it is now, in
    /// microvolts.
    pub(super) fn has_voltage(&mut self, limit_uv: Option<u32>) {
        self.voltage = Voltage::Looked(limit_uv);
    }

    /// The voltage limit and the power limit in force beside the curve.
    pub(super) fn limits(&self) -> (Option<u32>, Option<u32>) {
        let limit_uv = match self.voltage {
            Voltage::NotLooked => None,
            Voltage::Looked(limit_uv) => limit_uv,
        };
        (limit_uv, self.limit_mw)
    }

    /// How many tries this height of the curve has had.
    pub(super) fn tried(&self) -> usize {
        self.tries.len()
    }

    /// `found`, which came from `speeds`, against the GPU's own settings as
    /// they are when they alone warm it. Where heat holds back both sides they
    /// draw the same, and one is measured as warm as the other. A tune that
    /// draws less cools the GPU, and the piece of its own settings after it is
    /// faster than those are in a long run: seen on hardware, 1550 MHz instead
    /// of 1400. So its own settings are then taken from the last comparison in
    /// which heat held back both.
    pub(super) fn fairly(&mut self, found: Comparison, speeds: &Speeds) -> Comparison {
        let full = |side: Side| -> Vec<u64> {
            speeds.pieces.iter().filter(|piece| piece.side == side).map(|piece| piece.full).collect()
        };
        if found.heat_limited {
            self.hot = Some(Hot {
                full: full(Side::Own),
                power_mw: found.power_own_mw,
                core_temp_mc: found.core_temp_own_mc,
            });
            return found;
        }
        let Some(hot) = &self.hot else { return found };
        let Some(full) = Difference::of(&hot.full, &full(Side::Tune)) else { return found };
        Comparison { full, power_own_mw: hot.power_mw, core_temp_own_mc: hot.core_temp_mc, ..found }
    }

    /// The try under way came to `came_to`. What comes after it, and whether
    /// it is the best one so far.
    pub(super) fn took(&mut self, came_to: Measured) -> (After, bool) {
        let (limit_uv, limit_mw) = self.limits();
        let one = Try { limit_uv, limit_mw, came_to };
        self.tries.push(one);
        let best = self.best();
        let is_best = best == Some(one);
        let (short, next) = (self.falls_short(&one), self.next());
        // Too slow with no power limit: the voltage limit is what held it.
        let higher = short.is_some() && limit_mw.is_none() && !one.is_as_fast();
        if next.is_some() || (higher && self.tries.len() < MOST_TRIES) {
            if let Some(short) = short {
                self.short += short;
                self.voltage = Voltage::NotLooked;
            }
            self.limit_mw = next.or(limit_mw);
            return (After::Again, is_best);
        }
        let Some(best) = best.filter(Try::saves) else { return (After::NoGain, is_best) };
        (self.voltage, self.limit_mw) = (Voltage::Looked(best.limit_uv), best.limit_mw);
        (After::Settled, is_best)
    }

    /// By how much more than is known the voltage limit held `one` below the
    /// GPU's own clock, in hundredths of a percent. A clock at a lower voltage
    /// can come out a step short of what its point says (seen on hardware).
    fn falls_short(&self, one: &Try) -> Option<i32> {
        one.limit_uv?;
        let Measured { faster, top_faster, .. } = one.came_to;
        // Below a power limit the full load says nothing of it.
        let slowest = if one.limit_mw.is_none() { faster.min(top_faster) } else { top_faster };
        let short = (-slowest).min(MOST_SHORT - self.short);
        (slowest < -AS_FAST && short > 0).then_some(short)
    }

    /// Of the tries that would save power, the fastest: its power limit and
    /// how much faster it was. For when none was fast enough.
    pub(super) fn nearest(&self) -> Option<(u32, i32)> {
        let saving = self.tries.iter().filter(|one| one.saves());
        let of = |one: &Try| Some((one.limit_mw?, one.came_to.faster));
        saving.filter_map(of).max_by_key(|(_, faster)| *faster)
    }

    /// Of the tries that were as fast, the one that drew least.
    fn best(&self) -> Option<Try> {
        self.tries.iter().filter(|one| one.is_as_fast()).min_by_key(|one| one.came_to.tune_mw).copied()
    }

    /// The power limit to try next; `None` when there is no more to learn.
    fn next(&self) -> Option<u32> {
        let (range, last) = (self.range?, self.tries.last()?);
        let Measured { faster, own_mw, tune_mw, .. } = last.came_to;
        if self.tries.len() >= MOST_TRIES || faster.abs() <= AS_FAST {
            return None;
        }
        let factor = 1.0 - f64::from(faster) / 10_000.0 / self.speed_for_power();
        let from = last.limit_mw.unwrap_or(tune_mw);
        let mut next = range.nearest(f64::from(from) * factor.clamp(FACTOR_ENDS.0, FACTOR_ENDS.1));
        if let Some(limit) = last.limit_mw.filter(|_| !last.is_as_fast()) {
            next = next.max(limit.saturating_add(range.step_mw));
        }
        // A limit above what is drawn without one holds nothing back, and one
        // above the GPU's own power saves nothing.
        let free = self.tries.iter().filter(|one| one.limit_mw.is_none());
        let most = free.map(|one| one.came_to.tune_mw).fold(own_mw, u32::min);
        // Nor is one tried that is known to be too slow, or that would save
        // next to nothing more than what can be taken already.
        let slow = self.tries.iter().filter(|one| !one.is_as_fast()).filter_map(|one| one.limit_mw).max();
        let taken = self.best().filter(Try::saves).map(|best| u64::from(best.came_to.tune_mw));
        let worth = taken.is_none_or(|mw| u64::from(next) * 100 <= mw * WORTH_BELOW_PERCENT);
        (next < most && slow.is_none_or(|slow| next > slow) && worth).then_some(next)
    }

    /// How many percent of speed one percent of power is, by the last two
    /// tries.
    fn speed_for_power(&self) -> f64 {
        let shown = self.tries.last_chunk::<2>().and_then(|[one, other]| {
            let (one, other) = (one.came_to, other.came_to);
            let power = f64::from(one.tune_mw) / f64::from(other.tune_mw.max(1)) - 1.0;
            let speed = f64::from(one.faster - other.faster) / 10_000.0;
            (power.abs() >= 0.01).then_some(speed / power)
        });
        shown.map_or(SPEED_FOR_POWER, |shown| {
            shown.clamp(SPEED_FOR_POWER_ENDS.0, SPEED_FOR_POWER_ENDS.1)
        })
    }
}

#[cfg(test)]
#[path = "quiet_heat.rs"]
mod heat;

#[cfg(test)]
mod tests {
    use super::*;

    const RANGE: PowerRange = PowerRange { least_mw: 80_000, step_mw: 1_000 };

    /// A GPU whose speed follows its power, `for_power` percent for each
    /// percent, and that is `gain` hundredths of a percent faster at `own_mw`.
    /// Its tries, and what they came to.
    fn fitted(quiet: &mut Quiet, own_mw: u32, gain: i32, for_power: f64) -> (Vec<Option<u32>>, After) {
        let mut limits = Vec::new();
        loop {
            let (_, limit_mw) = quiet.limits();
            limits.push(limit_mw);
            let tune_mw = limit_mw.unwrap_or(own_mw).min(own_mw);
            let lost = (1.0 - f64::from(tune_mw) / f64::from(own_mw)) * 10_000.0 * for_power;
            let (after, _) = quiet.took(Measured { faster: gain - lost.round() as i32, top_faster: 0, own_mw, tune_mw });
            if after != After::Again {
                return (limits, after);
            }
        }
    }

    #[test]
    fn it_finds_the_power_at_which_the_gpu_is_as_fast_as_before() {
        for (gain, for_power, watts) in
            [(500, 0.5, 90..=91), (500, 0.8, 92..=94), (500, 0.3, 82..=85), (200, 0.5, 95..=97), (900, 0.6, 84..=86)]
        {
            let mut quiet = Quiet::new(Some(RANGE));
            let (limits, after) = fitted(&mut quiet, 100_000, gain, for_power);
            assert_eq!((limits[0], after), (None, After::Settled), "{gain} {for_power}: {limits:?}");
            let limit = quiet.limits().1.unwrap();
            assert!(watts.contains(&(limit / 1000)), "{gain} {for_power}: {limits:?}, taken {limit}");
            let lost = (100.0 - f64::from(limit) / 1000.0) * for_power * 100.0;
            assert!(f64::from(gain) - lost >= -50.0, "{gain} {for_power}: {limit} is too slow");
        }
    }

    #[test]
    fn a_gpu_that_is_held_by_its_clock_needs_no_power_limit() {
        let mut quiet = Quiet::new(Some(RANGE));
        assert!(quiet.wants_voltage());
        quiet.has_voltage(Some(900_000));
        let one = Measured { faster: 10, top_faster: 0, own_mw: 150_000, tune_mw: 131_000 };
        assert_eq!(quiet.took(one), (After::Settled, true));
        assert_eq!(quiet.limits(), (Some(900_000), None));
    }

    #[test]
    fn where_the_power_limit_cannot_be_changed_there_is_one_try() {
        let faster = Measured { faster: 400, top_faster: 0, own_mw: 150_000, tune_mw: 140_000 };
        assert_eq!(Quiet::new(None).took(faster), (After::Settled, true));
        let for_nothing = Measured { tune_mw: 150_000, ..faster };
        assert_eq!(Quiet::new(None).took(for_nothing), (After::NoGain, true));
    }

    #[test]
    fn what_is_slower_or_saves_nothing_is_not_taken() {
        // Slower at the same power: more power than its own is no way out.
        let slower = Measured { faster: -200, top_faster: 0, own_mw: 150_000, tune_mw: 150_000 };
        assert_eq!(Quiet::new(Some(RANGE)).took(slower), (After::NoGain, false));
        // One percent of speed is worth two of power.
        let mut quiet = Quiet::new(Some(RANGE));
        assert_eq!(fitted(&mut quiet, 150_000, 100, 0.5).1, After::NoGain);
        // Half a percent more is no reason to go on.
        let mut quiet = Quiet::new(Some(RANGE));
        assert_eq!(fitted(&mut quiet, 150_000, 50, 0.5), (vec![None], After::NoGain));
    }

    #[test]
    fn a_try_that_went_too_far_leaves_the_best_before_it() {
        let mut quiet = Quiet::new(Some(RANGE));
        let one = |faster, tune_mw| Measured { faster, top_faster: 0, own_mw: 100_000, tune_mw };
        assert_eq!(quiet.took(one(500, 96_000)), (After::Again, true));
        assert_eq!(quiet.limits().1, Some(89_000));
        assert_eq!(quiet.took(one(-300, 89_000)), (After::Again, false));
        // Eight percent of speed for eight of power; then a step at a time,
        // as long as it is worth it.
        assert_eq!(quiet.limits().1, Some(92_000));
        assert_eq!(quiet.took(one(-80, 92_000)), (After::Again, false));
        assert_eq!(quiet.limits().1, Some(93_000));
        assert_eq!(quiet.took(one(-70, 93_000)), (After::Settled, false));
        assert_eq!(quiet.limits().1, None, "the first drew 4 % less and was as fast");
    }

    /// As measured on hardware: held back by heat, so that how fast its own
    /// settings are depends on how warm the piece before left it.
    #[test]
    fn three_tries_that_miss_are_not_the_end() {
        let mut quiet = Quiet::new(Some(PowerRange { least_mw: 5_000, step_mw: 1_000 }));
        let one = |faster, own_mw, tune_mw| Measured { faster, top_faster: 0, own_mw, tune_mw };
        assert_eq!(quiet.took(one(760, 122_000, 119_000)), (After::Again, true));
        assert_eq!(quiet.limits().1, Some(106_000));
        assert_eq!(quiet.took(one(-800, 135_000, 106_000)), (After::Again, false));
        assert_eq!(quiet.limits().1, Some(114_000));
        assert_eq!(quiet.took(one(-250, 134_000, 114_000)), (After::Again, false));
        assert_eq!(quiet.limits().1, Some(118_000));
        assert_eq!(quiet.took(one(40, 134_000, 117_800)), (After::Settled, true));
        assert_eq!(quiet.limits().1, Some(118_000));
    }

    #[test]
    fn another_try_must_be_worth_its_minutes() {
        let mut quiet = Quiet::new(Some(RANGE));
        let one = |faster, tune_mw| Measured { faster, top_faster: 0, own_mw: 150_000, tune_mw };
        assert_eq!(quiet.took(one(900, 150_000)).0, After::Again);
        assert_eq!(quiet.limits().1, Some(131_000));
        // A watt more could go: not for four minutes.
        assert_eq!(quiet.took(one(60, 131_000)), (After::Settled, true));
        // Nor is one tried again that is known to be too slow.
        let mut quiet = Quiet::new(Some(RANGE));
        quiet.took(one(900, 150_000));
        assert_eq!(quiet.took(one(-60, 131_000)), (After::Again, false));
        assert_eq!(quiet.limits().1, Some(132_000));
        assert_eq!(quiet.took(one(300, 132_000)), (After::Settled, true));
    }

    #[test]
    fn a_voltage_limit_that_holds_the_clock_short_is_moved_up() {
        let one = |faster, top_faster, tune_mw| Measured { faster, top_faster, own_mw: 150_000, tune_mw };
        // Held by its clock: a step short, and as fast with the next limit.
        let mut quiet = Quiet::new(Some(RANGE));
        quiet.has_voltage(Some(900_000));
        assert_eq!(quiet.took(one(-62, -60, 131_000)), (After::Again, false));
        assert!(quiet.wants_voltage());
        assert_eq!(quiet.to_reach(2_400_000), 2_414_880);
        quiet.has_voltage(Some(905_000));
        assert_eq!(quiet.limits(), (Some(905_000), None));
        assert_eq!(quiet.took(one(5, 0, 133_000)), (After::Settled, true));
        assert_eq!(quiet.limits(), (Some(905_000), None));

        // Held by its power: seen in the highest clock, on the way.
        let mut quiet = Quiet::new(Some(RANGE));
        quiet.has_voltage(Some(900_000));
        assert_eq!(quiet.took(one(600, -130, 150_000)).0, After::Again);
        assert!(quiet.wants_voltage());
        quiet.has_voltage(Some(910_000));
        // Too slow for its power, which is not the voltage limit's doing.
        assert_eq!(quiet.took(one(-300, 0, 137_000)).0, After::Again);
        assert!(!quiet.wants_voltage());
        // What is known of the GPU stays when the curve is lowered.
        quiet.is_lowered();
        assert_eq!(quiet.to_reach(2_000_000), 2_026_000);

        // One that stays slower whatever the limit ends.
        let mut quiet = Quiet::new(Some(RANGE));
        for _ in 0..4 {
            quiet.has_voltage(Some(900_000));
            if quiet.took(one(-120, 0, 131_000)).0 != After::Again {
                break;
            }
        }
        assert_eq!((quiet.tried(), quiet.to_reach(1_000_000)), (3, 1_020_000));
    }

    #[test]
    fn it_never_goes_below_what_can_be_set_nor_far_at_once() {
        let mut quiet = Quiet::new(Some(RANGE));
        let far = Measured { faster: 3_000, top_faster: 0, own_mw: 200_000, tune_mw: 200_000 };
        assert_eq!(quiet.took(far).0, After::Again);
        assert_eq!(quiet.limits().1, Some(150_000));
        let mut low = Quiet::new(Some(RANGE));
        let one = |tune_mw| Measured { faster: 3_000, top_faster: 0, own_mw: 100_000, tune_mw };
        assert_eq!(low.took(one(100_000)).0, After::Again);
        assert_eq!(low.limits().1, Some(80_000));
        // The least there is: nothing more to try.
        assert_eq!(low.took(one(80_000)), (After::Settled, true));
    }

    #[test]
    fn a_lower_curve_is_fitted_anew_from_a_little_more_power() {
        let mut quiet = Quiet::new(Some(RANGE));
        quiet.has_voltage(Some(900_000));
        fitted(&mut quiet, 100_000, 500, 0.5);
        assert_eq!(quiet.limits(), (Some(900_000), Some(90_000)));
        quiet.is_lowered();
        assert!(quiet.wants_voltage());
        assert_eq!((quiet.limits(), quiet.tried()), ((None, Some(93_000)), 0));
        // Without one before, without one again.
        let mut free = Quiet::new(Some(RANGE));
        free.is_lowered();
        assert_eq!(free.limits(), (None, None));
    }
}

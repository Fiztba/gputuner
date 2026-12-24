//! The course of a search: which value is tried next, and when it ends. Pure:
//! what each step came to is the caller's to say.
//!
//! Up in steps from the GPU's own curve, a short stretch of the hard load at
//! each, until one fails; then the long proof two steps below that, lower
//! with every failure; then the comparison. Short tries find the coarse limit
//! only, so what is offered is always what the proof has passed.
//!
//! A search for less power ([`Course::quieter`]) has its comparisons before
//! the proof: they find the limits that go with the curve ([`super::quiet`]),
//! and the last word on what is gained.
//!
//! A search for the memory clock ([`Course::memory`]) goes up until something
//! fails or the memory gets no faster: memory that corrects its errors sends
//! again what arrived wrong, so it is slower before it is wrong.

use gt_core::search::{
    offset_words, SearchFailure, SearchFault, SearchGoal, SearchOutcome, SearchStage,
};
use gt_core::validation::{Comparison, Measured as Speeds, CHECK_SECONDS};
use serde::{Deserialize, Serialize};

use super::quiet::{After, Measured, PowerRange, Quiet};

/// About how far a step goes, in kHz: the next multiple of the curve's own
/// step.
const STEP_KHZ: i64 = 30_000;

/// The same for the memory clock: about a percent of the memory's speed.
const MEMORY_STEP_KHZ: i64 = 100_000;

/// By how much the memory has to be faster than ever before to count as
/// faster, in ten-thousandths: a quarter of what a step should bring, and far
/// more than two measurements differ by.
const FASTER: u64 = 25;

/// How far below its best the memory has to be to count as slower.
const SLOWER: u64 = 100;

/// The most failures of a search. With the wait after each one, driver resets
/// never come close to Windows' own limit (more than five in a minute).
const MOST_FAILURES: usize = 5;

/// The hard load at the GPU's own curve before the first step: long enough to
/// warm up and to see that the GPU is free of errors, and on until the heat
/// has settled.
const SETTLING_SECONDS: (u32, u32) = (300, 540);

/// The same after a driver reset, when the GPU has cooled a little.
const AGAIN_SECONDS: (u32, u32) = (60, 60);

/// How long the proof lasts.
pub(super) const PROOF_SECONDS: (u32, u32) = (1200, 1200);

/// A proof that fails within this many seconds was far off: two steps down.
const EARLY_S: u32 = 300;

/// By how much a clock has to rise to count as risen, in kHz: less than the
/// smallest step of a curve.
const RISEN_KHZ: u32 = 8_000;

/// How many steps up a search is taken to need, for the time that is left.
const USUAL_STEPS: usize = 6;

/// The same for the memory clock.
const USUAL_MEMORY_STEPS: usize = 12;

/// About how long a comparison takes that begins warm, in seconds.
pub(super) const COMPARE_ABOUT_S: u32 = 210;

/// How many comparisons a search for less power is taken to need, for the
/// time that is left.
const USUAL_TRIES: usize = 3;

/// What a step puts in force. The default is the GPU's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tune {
    /// What the curve is raised by, in kHz.
    pub offset_khz: i32,
    /// Its voltage limit, in microvolts.
    pub limit_uv: Option<u32>,
    /// The power limit the search sets, in milliwatts.
    pub power_limit_mw: Option<u32>,
    /// What the memory clock is raised by, in kHz. A search raises this or the
    /// curve.
    pub memory_khz: i32,
}

impl Tune {
    /// The curve raised, and nothing else.
    pub(crate) fn raised(offset_khz: i32) -> Self {
        Self { offset_khz, ..Self::default() }
    }

    /// The memory clock raised, and nothing else.
    pub(crate) fn memory(memory_khz: i32) -> Self {
        Self { memory_khz, ..Self::default() }
    }

    /// What a value that did not hold was, in a search for `goal`.
    pub(crate) fn of_failure(goal: SearchGoal, failure: &SearchFailure) -> Self {
        let SearchFailure { offset_khz, limit_uv, power_limit_mw, .. } = *failure;
        match goal {
            SearchGoal::Memory => Self::memory(offset_khz),
            SearchGoal::Faster | SearchGoal::Quieter => {
                Self { limit_uv, power_limit_mw, ..Self::raised(offset_khz) }
            }
        }
    }

    /// Whether no clock is raised: then nothing else is set either.
    pub(crate) fn is_own(self) -> bool {
        self.clock_khz() == 0
    }

    /// What the clock the search looks for is raised by, in kHz.
    pub(crate) fn clock_khz(self) -> i32 {
        if self.memory_khz == 0 { self.offset_khz } else { self.memory_khz }
    }
}

/// How fast the GPU ran.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Clocks {
    /// The core clock under the full load, in kHz.
    pub full_khz: Option<u32>,
    /// The same at light power, where it reaches its highest.
    pub top_khz: Option<u32>,
    /// What the memory took and gave, in bytes a second.
    #[serde(default)]
    pub memory_per_s: Option<u64>,
}

/// A value that held, with the clocks it gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    offset_khz: i32,
    clocks: Clocks,
}

/// Whether the GPU is ready for a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Warm {
    /// Not yet: nothing has run.
    Cold,
    /// Its driver was reset.
    AfterReset,
    /// Yes.
    Yes,
}

/// What is done with a value, once the GPU is ready for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum At {
    Climb(i32),
    Fit(i32),
    Prove(i32),
    Compare(i32),
}

/// What a search does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Next {
    /// The hard load at the GPU's own curve, for at least and at most so many
    /// seconds.
    Settle(u32, u32),
    /// The hard load with this offset.
    Climb(i32),
    /// A comparison with this offset, to find the limits that go with it.
    Fit(i32),
    /// The stability test with this offset.
    Prove(i32),
    /// The comparison with this offset.
    Compare(i32),
    /// Nothing: it has ended.
    End(SearchOutcome, String),
}

/// How far a search has come. Kept on disk, so that one that was cut short can
/// be gone on with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Course {
    step_khz: i32,
    most_khz: i32,
    warm: Warm,
    at: At,
    held: Vec<Held>,
    failures: Vec<SearchFailure>,
    ended: Option<(SearchOutcome, String)>,
    /// The limits that go with the curve, for a search for less power.
    #[serde(default)]
    quiet: Option<Quiet>,
    /// Whether it is the memory clock that is raised, and not the curve.
    #[serde(default)]
    memory: bool,
    /// Whether a clock is changed already beside what is tried: then it is not
    /// the GPU's own settings that fail before the first value.
    #[serde(default)]
    clock_beside: bool,
}

impl Course {
    /// A search on a curve that moves in steps of `curve_step_khz` and may be
    /// raised by at most `most_khz`. `None` when not even one step fits.
    pub(crate) fn new(curve_step_khz: i64, most_khz: i64) -> Option<Self> {
        Self::up_to(STEP_KHZ, curve_step_khz, most_khz)
    }

    /// The same for the memory clock.
    pub(crate) fn memory(own_step_khz: i64, most_khz: i64) -> Option<Self> {
        let course = Self::up_to(MEMORY_STEP_KHZ, own_step_khz, most_khz)?;
        Some(Self { memory: true, ..course })
    }

    /// One in steps of about `about_khz`, on the `grid` of its clock.
    fn up_to(about_khz: i64, grid: i64, most_khz: i64) -> Option<Self> {
        let step = about_khz.div_ceil_by(grid.max(1000));
        let (step_khz, most_khz) = (i32::try_from(step).ok()?, i32::try_from(most_khz).ok()?);
        (step_khz <= most_khz).then(|| Self {
            step_khz,
            most_khz,
            warm: Warm::Cold,
            at: At::Climb(step_khz),
            held: Vec::new(),
            failures: Vec::new(),
            ended: None,
            quiet: None,
            memory: false,
            clock_beside: false,
        })
    }

    /// The same with every value of the clock halved: as earlier builds stored a
    /// search for the memory clock, they are in the vendor library's scale.
    pub(crate) fn halved(mut self) -> Self {
        let half = |khz: i32| khz / 2;
        (self.step_khz, self.most_khz) = (half(self.step_khz), half(self.most_khz));
        self.at = match self.at {
            At::Climb(khz) => At::Climb(half(khz)),
            At::Fit(khz) => At::Fit(half(khz)),
            At::Prove(khz) => At::Prove(half(khz)),
            At::Compare(khz) => At::Compare(half(khz)),
        };
        self.held.iter_mut().for_each(|held| held.offset_khz = half(held.offset_khz));
        self.failures.iter_mut().for_each(|failure| failure.offset_khz = half(failure.offset_khz));
        self
    }

    /// The same where a clock may be changed already beside what is tried.
    pub(crate) fn beside(self, clock_beside: bool) -> Self {
        Self { clock_beside, ..self }
    }

    /// The same as a search for less power, on a GPU whose power limit can be
    /// set in `range`.
    pub(crate) fn quieter(self, range: Option<PowerRange>) -> Self {
        Self { quiet: Some(Quiet::new(range)), ..self }
    }

    /// What comes next.
    pub(crate) fn next(&self) -> Next {
        if let Some((outcome, detail)) = &self.ended {
            return Next::End(*outcome, detail.clone());
        }
        match (self.warm, self.at) {
            (Warm::Cold, _) => Next::Settle(SETTLING_SECONDS.0, SETTLING_SECONDS.1),
            (Warm::AfterReset, _) => Next::Settle(AGAIN_SECONDS.0, AGAIN_SECONDS.1),
            (Warm::Yes, At::Climb(offset)) => Next::Climb(offset),
            (Warm::Yes, At::Fit(offset)) => Next::Fit(offset),
            (Warm::Yes, At::Prove(offset)) => Next::Prove(offset),
            (Warm::Yes, At::Compare(offset)) => Next::Compare(offset),
        }
    }

    /// The stage it is in, and what is in force for it.
    pub(crate) fn stage(&self) -> (SearchStage, Tune) {
        if self.warm != Warm::Yes {
            return (SearchStage::Settling, Tune::default());
        }
        let raised = |offset| if self.memory { Tune::memory(offset) } else { Tune::raised(offset) };
        let fitted = |offset| {
            let limits = self.quiet.as_ref().map(Quiet::limits);
            let (limit_uv, power_limit_mw) = limits.unwrap_or_default();
            Tune { limit_uv, power_limit_mw, ..raised(offset) }
        };
        match self.at {
            At::Climb(offset) => (SearchStage::Climbing, raised(offset)),
            At::Fit(offset) => (SearchStage::Fitting, fitted(offset)),
            At::Prove(offset) => (SearchStage::Proving, fitted(offset)),
            At::Compare(offset) => (SearchStage::Comparing, fitted(offset)),
        }
    }

    /// Whether it needs the voltage limit of the curve it fits next
    /// ([`Course::has_voltage`]): what that curve is raised by, in kHz, and
    /// the clock it must reach there: the highest of the GPU's own.
    pub(crate) fn wants_voltage(&self) -> Option<(i32, Option<u32>)> {
        let At::Fit(offset) = self.at else { return None };
        let wants = self.warm == Warm::Yes && self.quiet.as_ref().is_some_and(Quiet::wants_voltage);
        let top_khz = self.held.first().and_then(|own| own.clocks.top_khz);
        wants.then(|| (offset, top_khz.zip(self.quiet.as_ref()).map(|(khz, quiet)| quiet.to_reach(khz))))
    }

    /// The voltage limit it wanted, in microvolts; `None` where there is
    /// none.
    pub(crate) fn has_voltage(&mut self, limit_uv: Option<u32>) {
        if let Some(quiet) = &mut self.quiet {
            quiet.has_voltage(limit_uv);
        }
    }

    /// What is done with the curve raised by `offset` before it is offered.
    fn to_offer(&self, offset: i32) -> At {
        if self.quiet.is_some() { At::Fit(offset) } else { At::Prove(offset) }
    }

    /// The highest value that held on the way up.
    pub(crate) fn held_khz(&self) -> Option<i32> {
        self.held.iter().map(|held| held.offset_khz).filter(|&offset| offset > 0).max()
    }

    /// How much faster the memory was at the last value that held than before
    /// the first, in hundredths of a percent.
    pub(crate) fn memory_gain(&self) -> Option<i32> {
        let speed = |held: &Held| held.clocks.memory_per_s.filter(|_| self.memory);
        let (own, rest) = self.held.split_first()?;
        let (own, now) = (speed(own)?, speed(rest.last()?)?);
        let change = (i128::from(now) - i128::from(own)) * 10_000 / i128::from(own.max(1));
        i32::try_from(change).ok()
    }

    /// The clock it looks for, as a word.
    fn clock(&self) -> &'static str {
        if self.memory { "memory" } else { "core" }
    }

    /// What it says when it has nothing to offer.
    fn nothing_held(&self) -> String {
        format!("no higher {} clock held on this GPU", self.clock())
    }

    /// What did not hold, in order.
    pub(crate) fn failures(&self) -> &[SearchFailure] {
        &self.failures
    }

    fn end(&mut self, outcome: SearchOutcome, detail: impl Into<String>) {
        self.ended = Some((outcome, detail.into()));
    }

    /// The step under way ran to its end without an error, at `clocks`.
    pub(crate) fn passed(&mut self, clocks: Clocks) {
        let is_measured = self.held.is_empty() || (self.warm == Warm::Yes && matches!(self.at, At::Climb(_)));
        if self.memory && is_measured && clocks.memory_per_s.is_none() {
            self.end(SearchOutcome::Ended, "how fast this GPU's memory is could not be measured");
            return;
        }
        if self.warm != Warm::Yes {
            if self.held.is_empty() {
                self.held.push(Held { offset_khz: 0, clocks });
            }
            self.warm = Warm::Yes;
            return;
        }
        match self.at {
            At::Climb(offset) if self.memory => {
                self.held.push(Held { offset_khz: offset, clocks });
                self.memory_held(offset);
            }
            At::Climb(offset) => {
                self.held.push(Held { offset_khz: offset, clocks });
                // For less power a clock that does not rise is no end: it is
                // reached at a lower voltage.
                let flat = if self.quiet.is_some() { None } else { self.no_longer_rises() };
                self.at = match flat {
                    Some(0) => {
                        self.end(
                            SearchOutcome::Nothing,
                            "a higher curve does not make this GPU's clocks rise",
                        );
                        return;
                    }
                    Some(best) => self.to_offer(best),
                    None if offset + self.step_khz > self.most_khz => self.to_offer(offset),
                    None => At::Climb(offset + self.step_khz),
                };
            }
            At::Prove(offset) if self.quiet.is_none() => self.at = At::Compare(offset),
            // Its comparison came first: it is done.
            At::Prove(_) => {}
            // Only what they measured ends the comparisons.
            At::Fit(_) | At::Compare(_) => {}
        }
    }

    /// The memory held at `offset` on the way up: on, or to the proof when it
    /// gets no faster or the range ends. The first value that was no faster
    /// counts as one that failed: what is proved is two steps below it.
    fn memory_held(&mut self, offset: i32) {
        let (best, no_faster) = self.memory_best();
        if !no_faster && offset + self.step_khz <= self.most_khz {
            self.at = At::Climb(offset + self.step_khz);
            return;
        }
        let offer = if no_faster { best - self.step_khz } else { best };
        if best == 0 {
            let detail = "a higher memory clock does not make this GPU's memory faster";
            self.end(SearchOutcome::Nothing, detail);
        } else if offer <= 0 {
            let detail = format!("this GPU's memory gets no faster beyond {}", offset_words(best));
            self.end(SearchOutcome::Nothing, detail);
        } else {
            self.at = At::Prove(offer);
        }
    }

    /// The last value on the way up that made the memory faster, and whether
    /// it gets no faster any more: twice in a row it was not, or once it was
    /// slower.
    fn memory_best(&self) -> (i32, bool) {
        let speeds = self.held.iter().filter_map(|held| Some((held.offset_khz, held.clocks.memory_per_s?)));
        let (mut best, mut times) = ((0, 0), 0);
        for (offset, speed) in speeds {
            let part = |change: u64| best.1 / 10_000 * change;
            if speed > best.1 + part(FASTER) {
                (best, times) = ((offset, speed), 0);
            } else if speed + part(SLOWER) <= best.1 {
                return (best.0, true);
            } else {
                times += 1;
            }
        }
        (best.0, times >= 2)
    }

    /// The last value that made a clock rise, when the two after it did not.
    /// `None` while they rise, and while the clocks are not known.
    fn no_longer_rises(&self) -> Option<i32> {
        let (before, last_two) = self.held.split_last_chunk::<2>()?;
        let last_that_rose = before.last()?;
        let best = |clock: fn(&Clocks) -> Option<u32>| {
            before.iter().map(|held| clock(&held.clocks)).collect::<Option<Vec<_>>>()?.into_iter().max()
        };
        let (full, top) = (best(|c| c.full_khz)?, best(|c| c.top_khz)?);
        let flat = |held: &Held| {
            let still = |clock: Option<u32>, best: u32| clock.is_some_and(|c| c < best + RISEN_KHZ);
            still(held.clocks.full_khz, full) && still(held.clocks.top_khz, top)
        };
        last_two.iter().all(flat).then_some(last_that_rose.offset_khz)
    }

    /// The step under way failed after `after_s` seconds.
    pub(crate) fn failed(&mut self, after_s: u32, fault: SearchFault, detail: &str) {
        let (stage, tune) = self.stage();
        let (offset_khz, limit_uv, power_limit_mw) = (tune.clock_khz(), tune.limit_uv, tune.power_limit_mw);
        if stage == SearchStage::Settling {
            if self.clock_beside {
                let clock = self.clock();
                let detail = format!("what was applied already failed, before the {clock} clock was raised: {detail}");
                self.end(SearchOutcome::Ended, detail);
            } else {
                let detail = format!("this GPU makes errors at its own settings: {detail}");
                self.end(SearchOutcome::OwnErrors, detail);
            }
            return;
        }
        let detail = detail.to_owned();
        self.failures.push(SearchFailure {
            offset_khz,
            limit_uv,
            power_limit_mw,
            stage,
            after_s,
            fault,
            detail,
        });
        self.warm = match fault {
            SearchFault::Wrong => Warm::Yes,
            SearchFault::Reset => Warm::AfterReset,
            SearchFault::WentDown | SearchFault::Stopped => Warm::Cold,
        };
        if self.failures.len() >= MOST_FAILURES {
            let count = self.failures.len();
            self.end(SearchOutcome::Nothing, format!("{}: {count} values failed", self.nothing_held()));
            return;
        }
        let down = match self.at {
            At::Climb(_) | At::Fit(_) => 2,
            At::Prove(_) if after_s < EARLY_S => 2,
            At::Prove(_) | At::Compare(_) => 1,
        };
        let lower = offset_khz - down * self.step_khz;
        if lower <= 0 {
            let detail = format!("{}: {} failed", self.nothing_held(), offset_words(offset_khz));
            self.end(SearchOutcome::Nothing, detail);
        } else {
            if let Some(quiet) = &mut self.quiet {
                quiet.is_lowered();
            }
            self.at = self.to_offer(lower);
        }
    }

    /// What a comparison of the search for less power measured, against the
    /// GPU's own settings as they are in a long run ([`Quiet::fairly`]).
    pub(crate) fn fairly(&mut self, found: Comparison, speeds: &Speeds) -> Comparison {
        match &mut self.quiet {
            Some(quiet) => quiet.fairly(found, speeds),
            None => found,
        }
    }

    /// A comparison of the search for less power came to `came_to`. Whether
    /// it is the best so far of the curve as it is.
    pub(crate) fn fitted(&mut self, came_to: Measured) -> bool {
        let (At::Fit(offset), Some(quiet)) = (self.at, &mut self.quiet) else { return false };
        let (after, is_best) = quiet.took(came_to);
        match after {
            After::Again => {}
            After::Settled => self.at = At::Prove(offset),
            After::NoGain => {
                let near = quiet.nearest().filter(|(_, faster)| *faster < 0).map(|(mw, faster)| {
                    let (watts, tenths) = ((mw + 500) / 1000, (faster.unsigned_abs() + 5) / 10);
                    format!("; at {watts} W it was {}.{} % slower", tenths / 10, tenths % 10)
                });
                let offset = offset_words(offset);
                let near = near.unwrap_or_default();
                self.end(
                    SearchOutcome::Nothing,
                    format!("no setting with {offset} was as fast for less power{near}"),
                );
            }
        }
        is_best
    }

    /// The comparison ran to its end: whether anything was measurably faster.
    /// `Some` is the value that is found.
    pub(crate) fn compared(&mut self, faster: bool) -> Option<i32> {
        let At::Compare(offset) = self.at else { return None };
        if !faster {
            let (held, what) = (offset_words(offset), if self.memory { "GPU's memory" } else { "GPU" });
            self.end(SearchOutcome::Nothing, format!("{held} holds, but makes this {what} no faster"));
            return None;
        }
        Some(offset)
    }

    /// The machine went down during the step under way. Whether the search
    /// can be gone on with: once, and only when a value was being tried.
    pub(crate) fn went_down(&mut self) -> bool {
        let before = self.failures.iter().any(|failure| failure.fault == SearchFault::WentDown);
        self.failed(0, SearchFault::WentDown, "the machine went down");
        if before {
            self.end(SearchOutcome::Nothing, "the machine went down a second time");
        }
        self.ended.is_none()
    }

    /// The search as it can be gone on with when the user stops it, with what
    /// it tried for `after_s` seconds counted as failed. `None` at the GPU's
    /// own settings, and when nothing lower is left to try.
    pub(crate) fn stopped(mut self, after_s: u32) -> Option<Self> {
        if self.stage().1.is_own() {
            return None;
        }
        self.failed(after_s, SearchFault::Stopped, "it was stopped there");
        self.cut_short()
    }

    /// The same when what it tried has failed already.
    pub(crate) fn cut_short(self) -> Option<Self> {
        self.ended.is_none().then_some(Self { warm: Warm::Cold, ..self })
    }

    /// About how long the search still takes when nothing more fails, with
    /// `step_left_s` of the step under way to go, in seconds.
    pub(crate) fn left_s(&self, step_left_s: u32) -> u32 {
        let climbed = self.held.iter().filter(|held| held.offset_khz > 0).count();
        let steps = if self.memory { USUAL_MEMORY_STEPS } else { USUAL_STEPS };
        // The step under way is counted by what is left of it.
        let under_way = usize::from(self.warm == Warm::Yes);
        let left = |usual: usize, done: usize, seconds: u32| {
            u32::try_from(usual.saturating_sub(done)).unwrap_or(0) * seconds
        };
        let proof = |under_way: usize| left(1, under_way, PROOF_SECONDS.0);
        let compare = |done: usize| match &self.quiet {
            // Its comparisons come before the proof.
            Some(quiet) => left(USUAL_TRIES, quiet.tried() + done, COMPARE_ABOUT_S),
            None => left(1, done, COMPARE_ABOUT_S),
        };
        step_left_s
            + match self.at {
                At::Climb(_) => left(steps, climbed + under_way, CHECK_SECONDS) + compare(0) + proof(0),
                At::Fit(_) => compare(under_way) + proof(0),
                At::Prove(_) if self.quiet.is_some() => proof(under_way),
                At::Prove(_) => proof(under_way) + compare(0),
                At::Compare(_) => compare(under_way),
            }
    }
}

/// The next multiple of `grid` at or above a number.
trait DivCeilBy {
    fn div_ceil_by(self, grid: Self) -> Self;
}

impl DivCeilBy for i64 {
    fn div_ceil_by(self, grid: i64) -> i64 {
        (self + grid - 1).div_euclid(grid) * grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MHZ: i32 = 1000;

    fn course() -> Course {
        let mut course = Course::new(15_000, 990_000).unwrap();
        assert_eq!(course.next(), Next::Settle(300, 540));
        assert_eq!(course.stage(), (SearchStage::Settling, Tune::default()));
        course.passed(clocks(0));
        course
    }

    /// The clocks of a GPU whose top clock follows the curve.
    fn clocks(offset_khz: i32) -> Clocks {
        let top = u32::try_from(2_400_000 + offset_khz).unwrap();
        Clocks { full_khz: Some(1_800_000), top_khz: Some(top), memory_per_s: None }
    }

    /// Climbs until `limit` fails, by `fault`.
    fn climbed(limit: i32, fault: SearchFault) -> Course {
        let mut course = course();
        while let Next::Climb(offset) = course.next() {
            if offset < limit {
                course.passed(clocks(offset));
            } else {
                course.failed(20, fault, "it failed");
            }
        }
        course
    }

    #[test]
    fn it_climbs_until_something_fails_and_proves_two_steps_lower() {
        let mut course = course();
        for offset in [30, 60, 90, 120] {
            assert_eq!(course.next(), Next::Climb(offset * MHZ));
            course.passed(clocks(offset * MHZ));
        }
        assert_eq!((course.next(), course.held_khz()), (Next::Climb(150 * MHZ), Some(120 * MHZ)));
        course.failed(20, SearchFault::Wrong, "wrong");
        // A wrong answer leaves the driver as it was: straight on.
        assert_eq!(course.next(), Next::Prove(90 * MHZ));
        course.passed(Clocks::default());
        assert_eq!(course.next(), Next::Compare(90 * MHZ));
        assert_eq!(course.compared(true), Some(90 * MHZ));
        assert_eq!(course.failures().len(), 1);
    }

    #[test]
    fn after_a_reset_the_gpu_is_warmed_again_before_the_next_value() {
        let mut course = climbed(150 * MHZ, SearchFault::Reset);
        assert_eq!(course.next(), Next::Settle(60, 60));
        course.passed(clocks(0));
        assert_eq!(course.next(), Next::Prove(90 * MHZ));
        // Failed late: one step. Failed early: two.
        course.failed(700, SearchFault::Reset, "late");
        course.passed(clocks(0));
        assert_eq!(course.next(), Next::Prove(60 * MHZ));
        course.failed(100, SearchFault::Reset, "early");
        assert!(matches!(course.next(), Next::End(SearchOutcome::Nothing, _)));
    }

    #[test]
    fn five_failures_end_it_whatever_is_left_to_try() {
        let mut course = climbed(600 * MHZ, SearchFault::Reset);
        for failures in 2..=5 {
            assert_eq!(course.next(), Next::Settle(60, 60), "{failures}");
            course.passed(clocks(0));
            course.failed(700, SearchFault::Reset, "late");
            assert_eq!(course.failures().len(), failures);
        }
        let Next::End(outcome, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(outcome, SearchOutcome::Nothing);
        assert_eq!(detail, "no higher core clock held on this GPU: 5 values failed");
    }

    #[test]
    fn a_gpu_that_fails_at_once_has_nothing_to_gain() {
        for limit in [30, 60] {
            let course = climbed(limit * MHZ, SearchFault::Wrong);
            let Next::End(outcome, detail) = course.next() else { panic!("{limit}") };
            assert_eq!(outcome, SearchOutcome::Nothing);
            assert!(detail.ends_with(&format!("+{limit} MHz failed")), "{detail}");
        }
    }

    #[test]
    fn an_error_at_the_gpus_own_settings_ends_it() {
        let mut cold = Course::new(15_000, 990_000).unwrap();
        cold.failed(100, SearchFault::Reset, "the GPU stopped answering");
        assert!(matches!(cold.next(), Next::End(SearchOutcome::OwnErrors, _)));
        assert!(cold.failures().is_empty(), "no value is to blame");
        let mut again = climbed(150 * MHZ, SearchFault::Reset);
        again.failed(10, SearchFault::Wrong, "wrong");
        assert!(matches!(again.next(), Next::End(SearchOutcome::OwnErrors, _)));
    }

    #[test]
    fn it_stops_climbing_when_the_clocks_no_longer_rise() {
        let mut course = course();
        let capped = |offset: i32| clocks(offset.min(90 * MHZ));
        while let Next::Climb(offset) = course.next() {
            course.passed(capped(offset));
        }
        // 120 and 150 gave nothing over 90.
        assert_eq!((course.next(), course.held_khz()), (Next::Prove(90 * MHZ), Some(150 * MHZ)));
        // Clocks that are not known say nothing: it goes on to the range's end.
        let mut blind = Course::new(15_000, 200_000).unwrap();
        blind.passed(Clocks::default());
        while let Next::Climb(_) = blind.next() {
            blind.passed(Clocks::default());
        }
        assert_eq!(blind.next(), Next::Prove(180 * MHZ));
        // Never risen at all.
        let mut flat = Course::new(15_000, 990_000).unwrap();
        flat.passed(clocks(0));
        flat.passed(clocks(0));
        flat.passed(clocks(0));
        assert!(matches!(flat.next(), Next::End(SearchOutcome::Nothing, _)));
    }

    #[test]
    fn what_holds_but_gains_nothing_is_not_offered() {
        let mut course = climbed(150 * MHZ, SearchFault::Wrong);
        course.passed(Clocks::default());
        assert_eq!(course.compared(false), None);
        let Next::End(outcome, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(outcome, SearchOutcome::Nothing);
        assert_eq!(detail, "+90 MHz holds, but makes this GPU no faster");
    }

    #[test]
    fn a_comparison_that_fails_is_a_failure_of_the_value() {
        let mut course = climbed(150 * MHZ, SearchFault::Wrong);
        course.passed(Clocks::default());
        course.failed(90, SearchFault::Wrong, "wrong");
        assert_eq!(course.next(), Next::Prove(60 * MHZ));
        assert_eq!(course.failures()[1].stage, SearchStage::Comparing);
    }

    #[test]
    fn the_machine_may_go_down_once() {
        let mut course = course();
        course.passed(clocks(30 * MHZ));
        course.passed(clocks(60 * MHZ));
        course.passed(clocks(90 * MHZ));
        assert!(course.went_down());
        // From cold again, and below what it happened at.
        assert_eq!(course.next(), Next::Settle(300, 540));
        course.passed(clocks(0));
        assert_eq!(course.next(), Next::Prove(60 * MHZ));
        assert!(!course.went_down());
        assert!(matches!(course.next(), Next::End(SearchOutcome::Nothing, _)));
        // At its own settings no value is to blame.
        let mut own = Course::new(15_000, 990_000).unwrap();
        assert!(!own.went_down());
        assert!(matches!(own.next(), Next::End(SearchOutcome::OwnErrors, _)));
    }

    #[test]
    fn one_that_is_stopped_can_be_gone_on_with_below_what_it_tried() {
        let at = |steps: i32| {
            let mut course = course();
            (1..steps).for_each(|step| course.passed(clocks(step * 30 * MHZ)));
            assert_eq!(course.next(), Next::Climb(steps * 30 * MHZ));
            course
        };
        // Nothing raised yet.
        assert_eq!(Course::new(15_000, 990_000).unwrap().stopped(30), None);
        // The first two values have nothing below them that would be proved.
        assert_eq!(at(1).stopped(30), None);
        assert_eq!(at(2).stopped(30), None);
        // The third has: from cold, and it is a failure like any other.
        let mut left = at(3).stopped(30).unwrap();
        assert_eq!(left.next(), Next::Settle(300, 540));
        let failure = left.failures()[0].clone();
        assert_eq!((failure.offset_khz, failure.fault), (90 * MHZ, SearchFault::Stopped));
        assert_eq!((failure.stage, failure.after_s), (SearchStage::Climbing, 30));
        left.passed(clocks(0));
        assert_eq!(left.next(), Next::Prove(30 * MHZ));
        // Again and again, until nothing is left.
        assert_eq!(left.stopped(2000), None);
        let mut high = at(12);
        for count in 1..MOST_FAILURES {
            high = high.stopped(2000).unwrap();
            assert_eq!(high.failures().len(), count);
            high.passed(clocks(0));
        }
        assert_eq!(high.stopped(2000), None);
    }

    #[test]
    fn the_time_left_counts_what_is_usually_still_to_come() {
        let mut course = Course::new(15_000, 990_000).unwrap();
        assert_eq!(course.left_s(300), 300 + 6 * 60 + 1200 + 210);
        course.passed(clocks(0));
        assert_eq!(course.left_s(60), 60 + 5 * 60 + 1200 + 210);
        for offset in (30..=300).step_by(30) {
            course.passed(clocks(offset * MHZ));
        }
        // More steps than usual: only the one under way is counted.
        assert_eq!(course.left_s(60), 60 + 1200 + 210);
        course.failed(5, SearchFault::Wrong, "wrong");
        assert_eq!(course.left_s(1200), 1200 + 210);
    }

    #[test]
    fn a_step_is_on_the_curves_own_grid_and_within_its_range() {
        let first = |grid, most| {
            let mut course = Course::new(grid, most)?;
            course.passed(Clocks::default());
            Some(course.next())
        };
        assert_eq!(first(15_000, 990_000), Some(Next::Climb(30_000)));
        assert_eq!(first(12_500, 1_000_000), Some(Next::Climb(37_500)));
        assert_eq!(first(0, 1_000_000), Some(Next::Climb(30_000)));
        assert_eq!(first(15_000, 15_000), None);
    }
    const RANGE: PowerRange = PowerRange { least_mw: 60_000, step_mw: 1_000 };

    /// A search for less power that climbed until 180 failed.
    fn quieter() -> Course {
        let mut course = Course::new(15_000, 990_000).unwrap().quieter(Some(RANGE));
        course.passed(clocks(0));
        while let Next::Climb(offset) = course.next() {
            if offset < 180 * MHZ {
                // The clocks do not rise at all: no end for this one.
                course.passed(clocks(0));
            } else {
                course.failed(20, SearchFault::Wrong, "wrong");
            }
        }
        course
    }

    fn drew(faster: i32, tune_mw: u32) -> Measured {
        Measured { faster, top_faster: 0, own_mw: 150_000, tune_mw }
    }

    #[test]
    fn for_less_power_the_limits_are_found_before_the_proof() {
        let mut course = quieter();
        assert_eq!((course.next(), course.held_khz()), (Next::Fit(120 * MHZ), Some(150 * MHZ)));
        // The voltage limit is asked for once, with the GPU's own highest clock.
        assert_eq!(course.wants_voltage(), Some((120 * MHZ, Some(2_400_000))));
        course.has_voltage(Some(900_000));
        assert_eq!(course.wants_voltage(), None);
        let tune = |power_limit_mw| Tune { limit_uv: Some(900_000), power_limit_mw, ..Tune::raised(120 * MHZ) };
        assert_eq!(course.stage(), (SearchStage::Fitting, tune(None)));
        assert!(course.fitted(drew(500, 150_000)));
        assert_eq!(course.stage(), (SearchStage::Fitting, tune(Some(139_000))));
        assert!(course.fitted(drew(20, 135_000)));
        assert_eq!(course.next(), Next::Prove(120 * MHZ));
        assert_eq!(course.stage(), (SearchStage::Proving, tune(Some(139_000))));
        // Its comparison is done: nothing comes after the proof.
        course.passed(Clocks::default());
        assert_eq!(course.stage(), (SearchStage::Proving, tune(Some(139_000))));
    }

    #[test]
    fn for_less_power_the_voltage_limit_is_looked_up_again_for_a_clock_that_fell_short() {
        let mut course = quieter();
        course.has_voltage(Some(900_000));
        assert!(course.fitted(Measured { top_faster: -100, ..drew(500, 150_000) }));
        assert_eq!(course.wants_voltage(), Some((120 * MHZ, Some(2_424_000))));
        course.has_voltage(Some(910_000));
        assert_eq!(course.stage().1.limit_uv, Some(910_000));
    }

    #[test]
    fn for_less_power_a_failure_begins_a_new_fit_below_it() {
        let mut course = quieter();
        course.has_voltage(Some(900_000));
        course.fitted(drew(500, 150_000));
        // While it is fitted: two steps, the driver warmed again before it.
        course.failed(100, SearchFault::Reset, "a reset");
        let failure = course.failures()[1].clone();
        assert_eq!(
            (failure.offset_khz, failure.limit_uv, failure.power_limit_mw, failure.stage),
            (120 * MHZ, Some(900_000), Some(139_000), SearchStage::Fitting)
        );
        assert_eq!((course.next(), course.wants_voltage()), (Next::Settle(60, 60), None));
        course.passed(clocks(0));
        assert_eq!(course.wants_voltage(), Some((60 * MHZ, Some(2_400_000))));
        course.has_voltage(None);
        let begins = Tune { power_limit_mw: Some(144_000), ..Tune::raised(60 * MHZ) };
        assert_eq!(course.stage(), (SearchStage::Fitting, begins));
        course.fitted(drew(-10, 139_000));
        // A late failure of the proof: one step.
        assert_eq!(course.next(), Next::Prove(60 * MHZ));
        course.failed(700, SearchFault::Wrong, "late");
        assert_eq!(course.next(), Next::Fit(30 * MHZ));
    }

    #[test]
    fn for_less_power_what_saves_none_is_not_proved() {
        let mut course = quieter();
        course.has_voltage(None);
        course.fitted(drew(30, 149_000));
        let Next::End(outcome, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(outcome, SearchOutcome::Nothing);
        assert_eq!(detail, "no setting with +120 MHz was as fast for less power");

        // One that would save some and is too slow is named.
        let mut course = quieter();
        course.has_voltage(None);
        course.fitted(drew(100, 150_000));
        course.fitted(drew(-900, 145_000));
        let Next::End(_, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(detail, "no setting with +120 MHz was as fast for less power; at 148 W it was 9.0 % slower");
    }

    #[test]
    fn for_less_power_the_time_left_has_the_comparisons_before_the_proof() {
        let mut course = Course::new(15_000, 990_000).unwrap().quieter(Some(RANGE));
        assert_eq!(course.left_s(300), 300 + 6 * 60 + 3 * 210 + 1200);
        course = quieter();
        assert_eq!(course.left_s(210), 3 * 210 + 1200);
        course.has_voltage(None);
        course.fitted(drew(500, 150_000));
        assert_eq!(course.left_s(210), 2 * 210 + 1200);
        course.fitted(drew(20, 135_000));
        assert_eq!(course.left_s(1200), 1200);
    }

    /// The speed of a memory that is raised by so many MHz: 1.1 % more for
    /// every 100, and from 500 on ever more of it is sent twice.
    fn corrects(offset: i32) -> u64 {
        let raw = 534e9 * (1.0 + f64::from(offset) / 9_000.0);
        let twice = 0.001 * 2f64.powf(f64::from(offset - 500) / 50.0);
        (raw * (1.0 - twice)) as u64
    }

    /// A search for the memory clock up to `most` MHz, with the memory's speed
    /// from `speed`, until it no longer climbs.
    fn memory(most: i32, speed: impl Fn(i32) -> u64, fails_from: i32) -> (Course, Vec<i32>) {
        let mut course = Course::memory(1_000, i64::from(most * MHZ)).unwrap();
        assert_eq!(course.next(), Next::Settle(300, 540));
        let at = |offset| Clocks { memory_per_s: Some(speed(offset)), ..Clocks::default() };
        course.passed(at(0));
        let mut tried = Vec::new();
        while let Next::Climb(offset) = course.next() {
            assert_eq!(course.stage(), (SearchStage::Climbing, Tune::memory(offset)));
            let offset = offset / MHZ;
            tried.push(offset);
            if offset < fails_from {
                course.passed(at(offset));
            } else {
                course.failed(20, SearchFault::Reset, "a reset");
                course.passed(at(0));
            }
        }
        (course, tried)
    }

    #[test]
    fn the_memory_clock_goes_up_until_something_fails() {
        let raw = |offset: i32| (534e9 * (1.0 + f64::from(offset) / 9_000.0)) as u64;
        let (mut course, tried) = memory(3000, raw, 600);
        assert_eq!(tried, [100, 200, 300, 400, 500, 600]);
        assert_eq!((course.next(), course.stage().1), (Next::Prove(400 * MHZ), Tune::memory(400 * MHZ)));
        assert_eq!((course.held_khz(), course.memory_gain()), (Some(500 * MHZ), Some(555)));
        assert_eq!(course.failures()[0].offset_khz, 600 * MHZ);
        // Late in the proof: one step.
        course.failed(700, SearchFault::Wrong, "late");
        assert_eq!(course.next(), Next::Prove(300 * MHZ));
        course.passed(Clocks::default());
        assert_eq!(course.next(), Next::Compare(300 * MHZ));
        assert_eq!(course.compared(false), None);
        let Next::End(SearchOutcome::Nothing, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(detail, "+300 MHz holds, but makes this GPU's memory no faster");

        let (course, _) = memory(3000, raw, 200);
        let Next::End(SearchOutcome::Nothing, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(detail, "no higher memory clock held on this GPU: +200 MHz failed");
    }

    #[test]
    fn a_memory_that_corrects_its_errors_ends_the_climb_before_anything_fails() {
        let (course, tried) = memory(3000, corrects, 9999);
        // 600 still gains, 700 no more, and 800 loses.
        assert_eq!(tried, [100, 200, 300, 400, 500, 600, 700, 800]);
        assert!(course.failures().is_empty());
        assert_eq!(course.next(), Next::Prove(500 * MHZ));
        // Measurements that differ by a tenth of a percent change nothing.
        for sign in [1i64, -1] {
            let noisy = |offset: i32| {
                let off = if offset / 100 % 2 == 0 { sign } else { -sign };
                corrects(offset).saturating_add_signed(off * 270_000_000)
            };
            assert_eq!(memory(3000, noisy, 9999).0.next(), Next::Prove(500 * MHZ), "{sign}");
        }
        // One that loses much at once needs no second look.
        let cliff = |offset: i32| if offset < 400 { corrects(offset) } else { corrects(0) };
        let (course, tried) = memory(3000, cliff, 9999);
        assert_eq!((tried.last(), course.next()), (Some(&400), Next::Prove(200 * MHZ)));
    }

    #[test]
    fn a_memory_that_gets_no_faster_has_nothing_to_offer() {
        let detail = |course: &Course| match course.next() {
            Next::End(SearchOutcome::Nothing, detail) => detail,
            other => panic!("{other:?}"),
        };
        let (course, tried) = memory(3000, |_| 534_000_000_000, 9999);
        assert_eq!(tried, [100, 200]);
        assert_eq!(detail(&course), "a higher memory clock does not make this GPU's memory faster");
        let (course, _) = memory(3000, |offset| corrects(offset.min(100)), 9999);
        assert_eq!(detail(&course), "this GPU's memory gets no faster beyond +100 MHz");
        // One whose speed is not known cannot be searched at all.
        let mut course = Course::memory(1_000, 3_000_000).unwrap();
        course.passed(Clocks::default());
        assert!(matches!(course.next(), Next::End(SearchOutcome::Ended, _)));
    }

    #[test]
    fn at_the_end_of_the_range_the_best_is_proved() {
        let (course, tried) = memory(350, corrects, 9999);
        assert_eq!((tried.last(), course.next()), (Some(&300), Next::Prove(300 * MHZ)));
        // The last step gained nothing, and there is no second one.
        let (course, _) = memory(350, |offset| corrects(offset.min(200)), 9999);
        assert_eq!(course.next(), Next::Prove(200 * MHZ));
        assert_eq!(Course::memory(1_000, 50_000), None);
        assert_eq!(Course::memory(1_000, 3_000_000).unwrap().left_s(300), 300 + 12 * 60 + 1200 + 210);
    }

    #[test]
    fn what_was_applied_already_is_named_when_it_fails_before_the_first_value() {
        let mut course = Course::memory(1_000, 3_000_000).unwrap().beside(true);
        course.failed(100, SearchFault::Reset, "a reset");
        let Next::End(outcome, detail) = course.next() else { panic!("it goes on") };
        assert_eq!(outcome, SearchOutcome::Ended);
        assert_eq!(detail, "what was applied already failed, before the memory clock was raised: a reset");
        assert!(course.failures().is_empty());
        // The machine may be what went down.
        let mut course = Course::new(15_000, 990_000).unwrap().beside(true);
        assert!(!course.went_down());
        assert!(matches!(course.next(), Next::End(SearchOutcome::Ended, _)));
    }

    #[test]
    fn a_search_stored_before_there_was_a_goal_for_less_power_still_reads() {
        let mut course = climbed(150 * MHZ, SearchFault::Wrong);
        let mut stored = serde_json::to_value(&course).unwrap();
        assert_eq!(stored["at"], serde_json::json!({ "prove": 90_000 }));
        for later in ["quiet", "memory", "clock_beside"] {
            stored.as_object_mut().unwrap().remove(later).unwrap();
        }
        stored["held"][0]["clocks"].as_object_mut().unwrap().remove("memory_per_s").unwrap();
        assert_eq!(serde_json::from_value::<Course>(stored).unwrap(), course);
        // And one for less power, in the middle of its work.
        course = quieter();
        course.has_voltage(None);
        course.fitted(drew(500, 150_000));
        let stored = serde_json::to_string(&course).unwrap();
        assert_eq!(serde_json::from_str::<Course>(&stored).unwrap(), course);
    }
}

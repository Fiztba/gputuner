//! The comparison: how fast the GPU works with one setting and with another,
//! in turn (`docs/ARCHITECTURE.md`, "Slice D, the comparison").
//!
//! The load changes no setting and does not know what is set. It says which
//! of the two sides is next and goes on working until it is told that the
//! side is in force; then it measures. Heat alone moves the speed of a full
//! load further than a small tune does, so nothing is measured before that
//! speed holds still, the GPU never rests in between, and the order lets an
//! even drift fall on both sides alike.

use std::sync::atomic::AtomicU32;

use serde::Serialize;

use super::*;

/// One of the two settings that are compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The GPU's own settings.
    Own,
    /// The tune.
    Tune,
}

/// The pieces, in order. Each side stands four times, at places whose sums
/// and whose sums of squares are the same: a drift that is even, or that
/// levels off evenly, falls on both alike.
pub const ORDER: [Side; 8] = [
    Side::Own,
    Side::Tune,
    Side::Tune,
    Side::Own,
    Side::Tune,
    Side::Own,
    Side::Own,
    Side::Tune,
];

/// What a piece measures: the work, its name in the program's output, and
/// how long it lasts, in milliseconds.
const PARTS: [(Work, &str, u64); 3] = [
    (Work::Floats, "full", 8_000),
    (Work::Narrow, "narrow", 5_000),
    (Work::Memory, "memory", 5_000),
];

/// The start of each part, which is not counted: the GPU's clock follows a
/// change of the load, and the work finds its size.
const UNCOUNTED_MS: u64 = 2_000;

/// The warm-up compares the speeds of stretches of this length, in
/// milliseconds.
const STRETCH_MS: u64 = 30_000;

/// How far two stretches in a row may differ for the speed to hold still.
const STEADY: f64 = 0.005;

/// How long the warm-up lasts at most.
const WARM_UP_MOST_MS: u64 = 300_000;

/// How fast a piece ran: rounds of arithmetic a second, and bytes a second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Speeds {
    /// Under the full load.
    pub full: u64,
    /// Of the narrow work, which runs at the highest clock.
    pub narrow: u64,
    /// Of the memory, written and read.
    pub memory: u64,
}

/// A word of the comparison to whoever changes the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// Piece `number`, counted from 1, is next and needs `side` in force.
    Asks {
        /// Which piece.
        number: u32,
        /// What has to be in force.
        side: Side,
    },
    /// Piece `number` is done.
    Measured {
        /// Which piece.
        number: u32,
        /// What was in force.
        side: Side,
        /// How fast it ran.
        speeds: Speeds,
    },
}

/// What a comparison has measured.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Compared {
    /// How long the warm-up took.
    pub warm_up_ms: u64,
    /// Whether the speed held still at its end.
    pub settled: bool,
    /// The pieces that were measured, in order.
    pub pieces: Vec<Piece>,
}

/// One piece as measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Piece {
    /// What was in force.
    pub side: Side,
    /// How fast it ran.
    #[serde(flatten)]
    pub speeds: Speeds,
}

/// The longest a comparison lasts, in seconds, without the waits for a
/// change of the settings.
pub fn most_seconds() -> u64 {
    let piece: u64 = PARTS.iter().map(|(_, _, ms)| ms).sum();
    (WARM_UP_MOST_MS + piece * ORDER.len() as u64) / 1000
}

/// What was done of a kind of work, and how long the GPU worked on it.
type Done = (u64, f64);

/// The speed between two looks, a second; `None` when nothing was done.
fn speed((work_then, ms_then): Done, (work_now, ms_now): Done) -> Option<f64> {
    let ms = ms_now - ms_then;
    (ms > 0.0 && work_now > work_then).then(|| (work_now - work_then) as f64 * 1000.0 / ms)
}

impl Run<'_> {
    /// Warms the GPU up and measures the pieces of [`ORDER`]. `word` is told
    /// what is next; piece number n begins once `go` has reached n. Ends at
    /// the first wrong answer or trouble, as [`Run::go`] does.
    pub fn compare(
        mut self,
        go: &AtomicU32,
        word: &mut dyn FnMut(Word),
    ) -> (Outcome, Totals, Compared) {
        let mut compared = Compared::default();
        let ended = self.pieces(go, word, &mut compared);
        let outcome = self.outcome(ended);
        (outcome, self.totals, compared)
    }

    fn pieces(
        &mut self,
        go: &AtomicU32,
        word: &mut dyn FnMut(Word),
        compared: &mut Compared,
    ) -> Result<(), Halt> {
        compared.settled = self.warm_up()?;
        compared.warm_up_ms = self.clock.now_ms() - self.begun_ms;
        for (number, side) in (1u32..).zip(ORDER) {
            if self.stopped() {
                break;
            }
            word(Word::Asks { number, side });
            self.steady("change", Work::Floats, |_| go.load(Ordering::Acquire) >= number)?;
            let mut speeds = Speeds::default();
            for (work, name, lasts_ms) in PARTS {
                let ends = self.clock.now_ms() + lasts_ms;
                self.steady(name, work, |now| now + lasts_ms >= ends + UNCOUNTED_MS)?;
                let from = self.done(work);
                self.steady(name, work, |now| now >= ends)?;
                let ran = speed(from, self.done(work)).unwrap_or(0.0) as u64;
                match work {
                    Work::Narrow => speeds.narrow = ran,
                    Work::Memory => speeds.memory = ran,
                    Work::Floats | Work::Integers => speeds.full = ran,
                }
            }
            if self.stopped() {
                break;
            }
            compared.pieces.push(Piece { side, speeds });
            word(Word::Measured { number, side, speeds });
        }
        self.drain()
    }

    /// The full load until its speed holds still. Whether it does.
    fn warm_up(&mut self) -> Result<bool, Halt> {
        let mut last: Option<f64> = None;
        while !self.stopped() && self.clock.now_ms() - self.begun_ms < WARM_UP_MOST_MS {
            let (from, ends) = (self.done(Work::Floats), self.clock.now_ms() + STRETCH_MS);
            self.steady("warm-up", Work::Floats, |now| now >= ends)?;
            let now = speed(from, self.done(Work::Floats));
            if last.zip(now).is_some_and(|(last, now)| (now / last - 1.0).abs() < STEADY) {
                return Ok(true);
            }
            last = now;
        }
        Ok(false)
    }

    /// One kind of work without a gap, until `done` says so at some moment.
    fn steady(
        &mut self,
        name: &'static str,
        work: Work,
        done: impl Fn(u64) -> bool,
    ) -> Result<(), Halt> {
        let phase = Phase { name, work, pace: Pace::Full, seconds: 0 };
        while !done(self.clock.now_ms()) && !self.stopped() {
            self.fill(work, self.device.depth())?;
            self.settle()?;
            self.tell(&phase);
        }
        Ok(())
    }

    /// What was done so far of a kind of work.
    fn done(&self, work: Work) -> Done {
        let totals = &self.totals;
        let of = |tallies: &[&Tally]| {
            (tallies.iter().map(|t| t.work).sum(), tallies.iter().map(|t| t.gpu_ms).sum())
        };
        match work {
            Work::Integers => of(&[&totals.integers]),
            Work::Floats => of(&[&totals.floats]),
            Work::Narrow => of(&[&totals.narrow]),
            Work::Memory => of(&[&totals.memory_written, &totals.memory_read]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_even_drift_and_one_that_levels_off_fall_on_both_sides_alike() {
        let places = |side: Side| {
            (1u32..).zip(ORDER).filter(move |(_, which)| *which == side).map(|(at, _)| at)
        };
        for power in 0..=2 {
            let sum = |side| places(side).map(|at| at.pow(power)).sum::<u32>();
            assert_eq!(sum(Side::Own), sum(Side::Tune), "power {power}");
        }
        // It ends with the tune, which is what is applied.
        assert_eq!(ORDER.last(), Some(&Side::Tune));
        assert_eq!(most_seconds(), 444);
    }
}

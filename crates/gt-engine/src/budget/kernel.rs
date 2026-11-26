//! The work each thread of the calibration's load does.
//!
//! What it has to be was found by measuring, on the development laptop on
//! 2026-11-25 (`docs/ARCHITECTURE.md`, "Kinds of work compared"): with every
//! core busy at full speed, kinds of work differ by a factor of two in what
//! the package draws. Wide floating-point arithmetic kept in registers,
//! which this module first used, is among the light ones (104 W). What
//! draws is everything at once: integer multiplies, branches the processor
//! cannot predict, loads and stores beyond the first-level cache. This
//! kernel is the kind that drew the most of those tried, as much as an
//! interpreter's work in thirty-two processes (146 W against 142 to 147 W),
//! which was as much as that machine gave any work in that state.
//!
//! It is plain integer code: no instruction set to choose, nothing
//! allocated while it runs, the same on every processor.
//!
//! Nothing here starts a thread or keeps a core busy by itself: the load
//! ([`super::load::ThreadLoad`]) runs it on each of its threads.

use std::hint::black_box;

/// How many chains each thread keeps going side by side, so that one
/// chain's multiply does not wait for another's.
pub const LANES: usize = 8;

/// How many words the thread's table has: 128 KB, more than a first-level
/// cache holds and well inside a second-level one.
pub const TABLE_WORDS: usize = 1 << 14;

/// The odd multiplier of each chain's step.
const MULTIPLIER: u64 = 0x2545_F491_4F6C_DD1D;
/// Mixed into each chain before it is multiplied, so that no chain can come
/// to rest at zero.
const STIR: u64 = 0x9E37_79B9_7F4A_7C15;

/// One thread's work: its chains and its table.
#[derive(Debug, Clone)]
pub struct LoadWork {
    lanes: [u64; LANES],
    table: Vec<u64>,
}

impl LoadWork {
    /// Work that starts apart from every other thread's, from `seed`. The
    /// table is allocated here, once; [`Self::run`] allocates nothing.
    pub fn new(seed: u64) -> Self {
        let mut lanes = [0u64; LANES];
        for (index, lane) in lanes.iter_mut().enumerate() {
            *lane = STIR.wrapping_mul(seed.wrapping_add(1)).rotate_left(index as u32 * 7)
                ^ (2 * index as u64 + 3);
        }
        Self { lanes, table: vec![0; TABLE_WORDS] }
    }

    /// Runs `rounds` rounds over every chain and returns the chains folded
    /// together, so that the work is used and cannot be left out.
    ///
    /// Each step of a chain: a multiply, a rotation and a count of bits; a
    /// branch on one bit of the result, which is as good as random, one way
    /// reading the table and the other not; and a store into the table at a
    /// place the result picks.
    pub fn run(&mut self, rounds: u32) -> u64 {
        let mask = TABLE_WORDS - 1;
        for round in 0..rounds as usize {
            for lane in 0..LANES {
                let before = self.lanes[lane];
                let mut value = (before ^ STIR).wrapping_mul(MULTIPLIER).rotate_left(23)
                    ^ u64::from(before.count_ones());
                if value & 0x10 == 0 {
                    value = value.wrapping_add(self.table[(value as usize >> 7) & mask]);
                } else {
                    value ^= value >> 29;
                }
                let index = (value as usize ^ round ^ lane) & mask;
                self.table[index] = self.table[index].wrapping_add(value);
                self.lanes[lane] = value;
            }
        }
        black_box(self.lanes.iter().fold(0, |folded, lane| folded ^ lane))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// The work runs on this one thread for a few hundred rounds, far under
    /// 50 ms, and is the same for the same seed and different for another:
    /// it is done and it is used.
    #[test]
    fn the_work_runs_briefly_on_one_thread_and_is_used() {
        let started = Instant::now();
        let (mut one, mut same, mut other) = (LoadWork::new(3), LoadWork::new(3), LoadWork::new(4));
        let first = one.run(200);
        assert_eq!(same.run(200), first, "the same seed does the same work");
        assert_ne!(other.run(200), first, "another seed does other work");
        assert_ne!(one.run(200), first, "the work goes on from where it was");
        assert!(started.elapsed() < Duration::from_millis(50), "{:?}", started.elapsed());
    }

    /// No chain comes to rest, the branch goes both ways about equally, and
    /// the stores reach all of the table: the three things the work is for.
    #[test]
    fn the_chains_keep_moving_the_branch_goes_both_ways_and_the_table_fills() {
        let mut work = LoadWork::new(0);
        let mut seen = std::collections::HashSet::new();
        let (mut ones, mut steps) = (0u32, 0u32);
        for _ in 0..400 {
            work.run(1);
            for lane in work.lanes {
                assert!(seen.insert(lane), "a chain came back to {lane:#x}");
                // The way this chain's next step will branch.
                let next = (lane ^ STIR).wrapping_mul(MULTIPLIER).rotate_left(23)
                    ^ u64::from(lane.count_ones());
                ones += u32::from(next & 0x10 != 0);
                steps += 1;
            }
        }
        assert!((steps * 2 / 5..=steps * 3 / 5).contains(&ones), "{ones} of {steps}");
        work.run(4_000);
        let filled = work.table.iter().filter(|word| **word != 0).count();
        assert!(filled > TABLE_WORDS * 4 / 5, "{filled} of {TABLE_WORDS} words written");
    }
}

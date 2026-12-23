//! What a run does when: kinds of work, and how hard each is driven.
//!
//! A GPU at its power limit moves along its V/F curve with the weight of the
//! load, and a tune tends to fail at the changes between loads. So the full
//! run goes through heavy, middle and light work, memory, and bursts, and
//! begins again.

use serde::Serialize;

use crate::answer::mixed;

/// A kind of work with answers that are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    /// Integer arithmetic; the CPU knows the answer.
    Integers,
    /// Multiplications and additions of floats; the GPU's own answer.
    Floats,
    /// The float work on a few units only, for longer: the GPU is busy and
    /// draws little, so it runs at the top of its V/F curve.
    Narrow,
    /// Patterns written to memory and read back.
    Memory,
}

impl Work {
    /// Every kind.
    pub const ALL: [Work; 4] = [Work::Integers, Work::Floats, Work::Narrow, Work::Memory];
}

/// How the work of a phase is spread over time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Without a gap.
    Full,
    /// Work and rest in turn, in milliseconds.
    Rests {
        /// How long it works.
        work_ms: u64,
        /// How long it rests.
        rest_ms: u64,
    },
    /// Work and rest in turn, each of another length every time.
    Bursts,
}

/// The shortest and the longest burst, and rest between bursts.
const BURST_MS: (u64, u64) = (30, 400);

impl Pace {
    /// The `nth` stretch of work and the rest after it, in milliseconds;
    /// `None` when there are no rests.
    pub fn stretch(self, nth: u32) -> Option<(u64, u64)> {
        let burst = |n: u32| BURST_MS.0 + u64::from(mixed(n)) % (BURST_MS.1 - BURST_MS.0 + 1);
        match self {
            Pace::Full => None,
            Pace::Rests { work_ms, rest_ms } => Some((work_ms, rest_ms)),
            Pace::Bursts => {
                Some((burst(nth.wrapping_mul(2)), burst(nth.wrapping_mul(2).wrapping_add(1))))
            }
        }
    }
}

/// One stretch of a run with one kind of load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phase {
    /// The name in the program's output.
    pub name: &'static str,
    /// The kind of work.
    pub work: Work,
    /// How it is spread.
    pub pace: Pace,
    /// How long it lasts.
    pub seconds: u64,
}

/// The full cycle: one minute.
const CYCLE: [Phase; 6] = [
    Phase { name: "heavy", work: Work::Floats, pace: Pace::Full, seconds: 16 },
    Phase { name: "memory", work: Work::Memory, pace: Pace::Full, seconds: 10 },
    Phase {
        name: "middle",
        work: Work::Floats,
        pace: Pace::Rests { work_ms: 40, rest_ms: 40 },
        seconds: 8,
    },
    Phase { name: "integers", work: Work::Integers, pace: Pace::Full, seconds: 6 },
    Phase { name: "narrow", work: Work::Narrow, pace: Pace::Full, seconds: 12 },
    Phase { name: "bursts", work: Work::Floats, pace: Pace::Bursts, seconds: 8 },
];

/// A minute for a search of the auto-tuner: more of the quick changes between
/// work and rest, where a tune was seen to fail first.
const HARD: [Phase; 5] = [
    Phase { name: "heavy", work: Work::Floats, pace: Pace::Full, seconds: 10 },
    Phase {
        name: "middle",
        work: Work::Floats,
        pace: Pace::Rests { work_ms: 40, rest_ms: 40 },
        seconds: 25,
    },
    Phase { name: "narrow", work: Work::Narrow, pace: Pace::Full, seconds: 10 },
    Phase { name: "bursts", work: Work::Floats, pace: Pace::Bursts, seconds: 10 },
    Phase { name: "memory", work: Work::Memory, pace: Pace::Full, seconds: 5 },
];

/// A minute for a search of the memory clock: more than half of it is memory.
/// With every kind of work in it, it is a stability test as well.
const MEMORY: [Phase; 6] = [
    Phase { name: "heavy", work: Work::Floats, pace: Pace::Full, seconds: 10 },
    Phase { name: "memory", work: Work::Memory, pace: Pace::Full, seconds: 22 },
    Phase { name: "memory bursts", work: Work::Memory, pace: Pace::Bursts, seconds: 10 },
    Phase {
        name: "middle",
        work: Work::Floats,
        pace: Pace::Rests { work_ms: 40, rest_ms: 40 },
        seconds: 8,
    },
    Phase { name: "integers", work: Work::Integers, pace: Pace::Full, seconds: 4 },
    Phase { name: "narrow", work: Work::Narrow, pace: Pace::Full, seconds: 6 },
];

/// The phases of a run, repeated until its time is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The phases, in order.
    pub phases: Vec<Phase>,
    /// How long the whole run lasts.
    pub seconds: u64,
}

impl Plan {
    /// Every kind of load in turn.
    pub fn cycle(seconds: u64) -> Plan {
        Plan { phases: CYCLE.to_vec(), seconds }
    }

    /// The load of a search.
    pub fn hard(seconds: u64) -> Plan {
        Plan { phases: HARD.to_vec(), seconds }
    }

    /// The load of a search of the memory clock.
    pub fn memory(seconds: u64) -> Plan {
        Plan { phases: MEMORY.to_vec(), seconds }
    }

    /// One kind of work without a gap.
    pub fn steady(work: Work, seconds: u64) -> Plan {
        let name = "steady";
        Plan { phases: vec![Phase { name, work, pace: Pace::Full, seconds }], seconds }
    }

    /// The phase at `at_ms` of the run and when it ends, both counted from
    /// the start; `None` when the run is over.
    pub fn at(&self, at_ms: u64) -> Option<(Phase, u64)> {
        let whole_ms = self.seconds.saturating_mul(1000);
        let round_ms: u64 = self.phases.iter().map(|phase| phase.seconds * 1000).sum();
        if at_ms >= whole_ms || round_ms == 0 {
            return None;
        }
        let mut ends = at_ms - at_ms % round_ms;
        for phase in &self.phases {
            ends += phase.seconds * 1000;
            if at_ms < ends {
                return Some((*phase, ends.min(whole_ms)));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_is_a_minute_and_holds_every_kind_of_work() {
        assert_eq!(CYCLE.iter().map(|phase| phase.seconds).sum::<u64>(), 60);
        for work in Work::ALL {
            assert!(CYCLE.iter().any(|phase| phase.work == work), "{work:?}");
        }
    }

    #[test]
    fn the_hard_minute_changes_between_work_and_rest_for_most_of_it() {
        assert_eq!(HARD.iter().map(|phase| phase.seconds).sum::<u64>(), 60);
        let changing: u64 =
            HARD.iter().filter(|phase| phase.pace != Pace::Full).map(|phase| phase.seconds).sum();
        assert_eq!(changing, 35);
        assert_eq!(Plan::hard(60).at(10_000).map(|(phase, ends)| (phase.name, ends)), Some(("middle", 35_000)));
        // The service takes its clocks from phases with these names.
        for name in ["heavy", "narrow"] {
            assert!(HARD.iter().any(|phase| phase.name == name && phase.pace == Pace::Full), "{name}");
        }
    }

    #[test]
    fn the_memory_minute_is_mostly_memory_and_holds_every_kind_of_work() {
        assert_eq!(MEMORY.iter().map(|phase| phase.seconds).sum::<u64>(), 60);
        let memory: u64 =
            MEMORY.iter().filter(|phase| phase.work == Work::Memory).map(|phase| phase.seconds).sum();
        assert_eq!(memory, 32);
        for work in Work::ALL {
            assert!(MEMORY.iter().any(|phase| phase.work == work), "{work:?}");
        }
        // The service takes its clocks and its heat from phases with these names.
        for name in ["heavy", "narrow"] {
            assert!(MEMORY.iter().any(|phase| phase.name == name && phase.pace == Pace::Full), "{name}");
        }
    }

    #[test]
    fn the_phases_follow_each_other_and_begin_again() {
        let plan = Plan::cycle(150);
        let named = |at_ms| plan.at(at_ms).map(|(phase, ends)| (phase.name, ends));
        assert_eq!(named(0), Some(("heavy", 16_000)));
        assert_eq!(named(15_999), Some(("heavy", 16_000)));
        assert_eq!(named(16_000), Some(("memory", 26_000)));
        assert_eq!(named(59_999), Some(("bursts", 60_000)));
        assert_eq!(named(60_000), Some(("heavy", 76_000)));
        assert_eq!(named(149_999), Some(("middle", 150_000)));
        assert_eq!(plan.at(150_000), None);
    }

    #[test]
    fn a_phase_never_outlasts_the_run() {
        assert_eq!(Plan::cycle(5).at(0).map(|(_, ends)| ends), Some(5_000));
        assert_eq!(Plan::steady(Work::Memory, 0).at(0), None);
    }

    #[test]
    fn bursts_differ_and_stay_within_their_bounds() {
        let all: Vec<_> = (0..200).filter_map(|n| Pace::Bursts.stretch(n)).collect();
        assert_eq!(all.len(), 200);
        for (work, rest) in &all {
            assert!((BURST_MS.0..=BURST_MS.1).contains(work));
            assert!((BURST_MS.0..=BURST_MS.1).contains(rest));
        }
        assert!(all.iter().any(|(work, _)| *work < 100) && all.iter().any(|(work, _)| *work > 300));
        assert_eq!(Pace::Full.stretch(3), None);
    }
}

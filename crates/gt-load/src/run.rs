//! The run: hands the GPU work with known answers, phase by phase, and
//! judges every answer. The first wrong answer and the first trouble with
//! the device end it; nothing is ever tried again, because Windows stops the
//! machine when its driver has to be reset too often in a minute.

pub mod compare;
mod memory;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::answer;
use crate::device::{Ask, Device, Found, Kernel, Trouble, GROUP_BYTES};
use crate::plan::{Pace, Phase, Plan, Work};
use crate::sizing::{Shape, Sizing, TARGET_MS};
use memory::Walk;

/// How long each group of the two arithmetic kinds works.
const ROUNDS: u32 = 1024;

/// The groups of a submission that establishes a float answer: few, so that
/// it is light.
const REFERENCE_GROUPS: u32 = 64;

/// The groups of a narrow submission: few enough that most of the GPU has
/// nothing to do.
const NARROW_GROUPS: u32 = 32;

/// How long the groups of a narrow submission work at most: a bound for a
/// GPU whose clock reads nonsense.
const MOST_ROUNDS: u32 = 1 << 24;

/// How many different pieces of float work take turns.
const FLOAT_SEEDS: u32 = 4;

/// The start of a stretch of work whose speed is measured, which is not
/// counted: the GPU's clock follows a change of the load, and the work finds
/// its size.
const UNCOUNTED_MS: u64 = 2_000;

/// How often the run says how far it is, in milliseconds.
const SAY_EVERY_MS: u64 = 1000;

/// The clock the run goes by, and its rests.
pub trait Clock {
    /// Milliseconds of a clock that never goes back.
    fn now_ms(&self) -> u64;
    /// Does nothing for `ms` milliseconds.
    fn rest(&self, ms: u64);
}

/// The first wrong answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Wrong {
    /// The kind of work.
    pub work: Work,
    /// How many answers of the submission were wrong; 0 when groups did not
    /// answer at all.
    pub count: u32,
    /// How many groups the submission had, and how many of them answered.
    pub groups: u32,
    /// See `groups`.
    pub answered: u32,
    /// Where the first one was: a group, or a byte offset in a buffer.
    pub place: u32,
    /// Memory: which buffer.
    pub buffer: usize,
    /// What the answer was.
    pub got: u32,
    /// What it should have been.
    pub should: u32,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Its time was up, or it was told that it is, and every answer was
    /// right.
    Clean,
    /// An answer was wrong.
    Wrong(Wrong),
    /// The GPU could not be used any longer.
    Trouble(Trouble),
    /// It was told to stop.
    Stopped,
}

/// What a kind of work has come to so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Tally {
    /// Submissions whose answers were judged.
    pub submissions: u64,
    /// Groups whose answers were judged.
    pub groups: u64,
    /// What those groups did: rounds of arithmetic, or bytes of memory.
    pub work: u64,
    /// How long the GPU worked on them, by its own clock.
    pub gpu_ms: f64,
}

impl Tally {
    /// Groups a second, by the GPU's clock; `None` before the first.
    pub fn per_second(&self) -> Option<f64> {
        (self.gpu_ms > 0.0).then(|| self.groups as f64 * 1000.0 / self.gpu_ms)
    }
}

/// Everything a run counts.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    /// Integer work.
    pub integers: Tally,
    /// Float work.
    pub floats: Tally,
    /// Float work on a few units.
    pub narrow: Tally,
    /// Memory written.
    pub memory_written: Tally,
    /// Memory read back and compared.
    pub memory_read: Tally,
    /// The longest submission by the GPU's clock.
    pub longest_ms: f64,
    /// How often the float answers changed for the whole GPU at once: the
    /// driver had compiled the shader anew. That is no error.
    pub answers_renewed: u32,
    /// How fast the memory was, written and read, in bytes a second, over the
    /// last phase that worked on nothing else without a gap and ran to its
    /// end. The last, because hot memory can be slower at the same clock.
    pub memory_bytes_per_s: Option<f64>,
}

impl Totals {
    fn of(&mut self, kernel: Kernel) -> &mut Tally {
        match kernel {
            Kernel::Integers => &mut self.integers,
            Kernel::Floats => &mut self.floats,
            Kernel::Narrow => &mut self.narrow,
            Kernel::MemoryWrite => &mut self.memory_written,
            Kernel::MemoryCheck => &mut self.memory_read,
        }
    }

    /// How many answers were checked: one for each group of arithmetic, and
    /// one for each group of memory read back.
    pub fn checks(&self) -> u64 {
        [self.integers, self.floats, self.narrow, self.memory_read].iter().map(|t| t.groups).sum()
    }

    /// Whether every kind of work of `plan` was checked at least once.
    pub fn covers(&self, plan: &Plan) -> bool {
        plan.phases.iter().all(|phase| match phase.work {
            Work::Integers => self.integers.groups > 0,
            Work::Floats => self.floats.groups > 0,
            Work::Narrow => self.narrow.groups > 0,
            Work::Memory => self.memory_read.groups > 0,
        })
    }
}

/// A tally as bytes a second, for the memory work.
pub fn bytes_per_second(tally: &Tally) -> Option<f64> {
    tally.per_second().map(|groups| groups * GROUP_BYTES as f64)
}

/// What was done of a kind of work, and how long the GPU worked on it.
type Done = (u64, f64);

/// The speed between two looks, a second; `None` when nothing was done.
fn speed((work_then, ms_then): Done, (work_now, ms_now): Done) -> Option<f64> {
    let ms = ms_now - ms_then;
    (ms > 0.0 && work_now > work_then).then(|| (work_now - work_then) as f64 * 1000.0 / ms)
}

/// Why the run ends before its time.
enum Halt {
    Wrong(Wrong),
    Trouble(Trouble),
}

impl From<Trouble> for Halt {
    fn from(trouble: Trouble) -> Self {
        Halt::Trouble(trouble)
    }
}

/// How far a run is, for whoever follows it.
#[derive(Debug, Clone, Copy)]
pub struct Progress<'a> {
    /// Milliseconds since the start.
    pub at_ms: u64,
    /// The phase under way.
    pub phase: &'a Phase,
    /// The counts so far.
    pub totals: &'a Totals,
}

/// A run under way.
pub struct Run<'a> {
    device: &'a mut dyn Device,
    clock: &'a dyn Clock,
    say: &'a mut dyn FnMut(Progress<'_>),
    stop: &'a AtomicBool,
    /// Raised when the time of a plan is up before its own end.
    enough: Option<&'a AtomicBool>,
    begun_ms: u64,
    said_ms: u64,
    under_way: VecDeque<Ask>,
    sizes: [Sizing; 5],
    /// How long the groups of the narrow work work: it is that which is
    /// fitted there, not the number of groups.
    narrow_rounds: u32,
    /// The float answers this GPU gave, by seed and rounds.
    references: HashMap<(u32, u32), u32>,
    walk: Walk,
    /// Submissions made, which seeds the next one.
    made: u32,
    /// Bursts made, so that each cycle has others.
    bursts: u32,
    totals: Totals,
}

fn work_of(kernel: Kernel) -> Work {
    match kernel {
        Kernel::Integers => Work::Integers,
        Kernel::Floats => Work::Floats,
        Kernel::Narrow => Work::Narrow,
        Kernel::MemoryWrite | Kernel::MemoryCheck => Work::Memory,
    }
}

fn wrong(ask: &Ask, found: &Found) -> Halt {
    Halt::Wrong(Wrong {
        work: work_of(ask.kernel),
        count: found.wrong,
        groups: ask.shape.groups(),
        answered: found.done,
        place: found.place,
        buffer: ask.buffer,
        got: found.got,
        should: found.should,
    })
}

impl<'a> Run<'a> {
    /// A run on `device` that has not begun. `say` is told once a second how
    /// far it is; `stop` ends it at the next submission.
    pub fn new(
        device: &'a mut dyn Device,
        clock: &'a dyn Clock,
        say: &'a mut dyn FnMut(Progress<'_>),
        stop: &'a AtomicBool,
    ) -> Self {
        let walk = Walk::new(device.buffers());
        let now = clock.now_ms();
        Self {
            device,
            clock,
            say,
            stop,
            enough: None,
            begun_ms: now,
            said_ms: now,
            under_way: VecDeque::new(),
            sizes: [Sizing::default(); 5],
            narrow_rounds: ROUNDS,
            references: HashMap::new(),
            walk,
            made: 0,
            bursts: 0,
            totals: Totals::default(),
        }
    }

    /// The same run, whose plan is over as soon as `enough` is raised.
    pub fn until(mut self, enough: &'a AtomicBool) -> Self {
        self.enough = Some(enough);
        self
    }

    /// Runs `plan` to its end, or to the first wrong answer or trouble.
    /// Memory work needs memory: a plan with it is for a device with at
    /// least one buffer.
    pub fn go(mut self, plan: &Plan) -> (Outcome, Totals) {
        let ended = self.phases(plan);
        let outcome = self.outcome(ended);
        (outcome, self.totals)
    }

    fn outcome(&self, ended: Result<(), Halt>) -> Outcome {
        match ended {
            Err(Halt::Wrong(wrong)) => Outcome::Wrong(wrong),
            Err(Halt::Trouble(trouble)) => Outcome::Trouble(trouble),
            Ok(()) if self.stopped() => Outcome::Stopped,
            Ok(()) => Outcome::Clean,
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Whether a plan ends here, for whichever reason.
    fn is_over(&self) -> bool {
        self.stopped() || self.enough.is_some_and(|enough| enough.load(Ordering::Relaxed))
    }

    fn phases(&mut self, plan: &Plan) -> Result<(), Halt> {
        while !self.is_over() {
            let Some((phase, ends)) = plan.at(self.clock.now_ms() - self.begun_ms) else { break };
            self.phase(&phase, self.begun_ms + ends)?;
        }
        self.drain()
    }

    /// One phase, until `ends`, with the speed of the memory where it works on
    /// nothing else.
    fn phase(&mut self, phase: &Phase, ends: u64) -> Result<(), Halt> {
        if phase.work != Work::Memory || phase.pace != Pace::Full {
            return self.stretches(phase, ends);
        }
        self.stretches(phase, ends.min(self.clock.now_ms() + UNCOUNTED_MS))?;
        let from = self.done(Work::Memory);
        self.stretches(phase, ends)?;
        if self.clock.now_ms() >= ends {
            let measured = speed(from, self.done(Work::Memory));
            self.totals.memory_bytes_per_s = measured.or(self.totals.memory_bytes_per_s);
        }
        Ok(())
    }

    fn stretches(&mut self, phase: &Phase, ends: u64) -> Result<(), Halt> {
        // With rests between the work, one submission at a time: what waits
        // behind it would run into the rest.
        let depth = if phase.pace == Pace::Full { self.device.depth() } else { 1 };
        loop {
            let now = self.clock.now_ms();
            if now >= ends || self.is_over() {
                return Ok(());
            }
            let stretch = phase.pace.stretch(self.bursts);
            self.bursts = self.bursts.wrapping_add(1);
            let until = stretch.map_or(ends, |(work, _)| ends.min(now + work));
            while self.clock.now_ms() < until && !self.is_over() {
                self.fill(phase.work, depth)?;
                self.settle()?;
                self.tell(phase);
            }
            if let Some((_, rest)) = stretch {
                self.drain()?;
                self.clock.rest(rest.min(ends.saturating_sub(self.clock.now_ms())));
                self.tell(phase);
            }
        }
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

    /// Hands the GPU work until `depth` submissions are under way.
    fn fill(&mut self, work: Work, depth: usize) -> Result<(), Halt> {
        while self.under_way.len() < depth {
            let ask = self.next(work)?;
            self.device.submit(&ask)?;
            self.under_way.push_back(ask);
        }
        Ok(())
    }

    fn tell(&mut self, phase: &Phase) {
        let now = self.clock.now_ms();
        if now - self.said_ms >= SAY_EVERY_MS {
            self.said_ms = now;
            (self.say)(Progress { at_ms: now - self.begun_ms, phase, totals: &self.totals });
        }
    }

    /// The next submission of a kind of work.
    fn next(&mut self, work: Work) -> Result<Ask, Halt> {
        self.made = self.made.wrapping_add(1);
        let size = |sizes: &[Sizing; 5], kernel: Kernel| sizes[kernel as usize].shape();
        Ok(match work {
            Work::Integers => {
                let seed = answer::mixed(self.made);
                self.arithmetic(
                    Kernel::Integers,
                    seed,
                    ROUNDS,
                    answer::integers(seed, ROUNDS),
                    size(&self.sizes, Kernel::Integers),
                )
            }
            Work::Floats => {
                let seed = answer::mixed(self.made % FLOAT_SEEDS + 1);
                let expected = self.reference(seed, ROUNDS)?;
                let shape = size(&self.sizes, Kernel::Floats);
                self.arithmetic(Kernel::Floats, seed, ROUNDS, expected, shape)
            }
            Work::Narrow => {
                let seed = answer::mixed(self.made % FLOAT_SEEDS + 1);
                let rounds = self.narrow_rounds;
                let expected = self.reference(seed, rounds)?;
                let shape = Shape::of_at_most(NARROW_GROUPS);
                self.arithmetic(Kernel::Narrow, seed, rounds, expected, shape)
            }
            Work::Memory => {
                let kernel = self.walk.kernel();
                self.walk.next(size(&self.sizes, kernel).groups())
            }
        })
    }

    fn arithmetic(
        &self,
        kernel: Kernel,
        seed: u32,
        rounds: u32,
        expected: u32,
        shape: Shape,
    ) -> Ask {
        Ask { kernel, seed, rounds, expected, shape, buffer: 0, first: 0, flip: 0 }
    }

    /// The answer this GPU gives to a piece of float work. The first time it
    /// is established: a light submission is asked with a made-up answer,
    /// and what its first group says has to be what every group says.
    fn reference(&mut self, seed: u32, rounds: u32) -> Result<u32, Halt> {
        if let Some(known) = self.references.get(&(seed, rounds)) {
            return Ok(*known);
        }
        self.drain()?;
        let shape = Shape::of_at_most(REFERENCE_GROUPS);
        let mut ask = self.arithmetic(Kernel::Floats, seed, rounds, 0, shape);
        self.device.submit(&ask)?;
        let first = self.device.collect()?;
        if first.wrong > 0 {
            ask.expected = first.got;
        }
        self.device.submit(&ask)?;
        let all = self.device.collect()?;
        if all.wrong > 0 || all.done != ask.shape.groups() {
            return Err(wrong(&ask, &all));
        }
        self.references.insert((seed, rounds), ask.expected);
        Ok(ask.expected)
    }

    /// Waits for the oldest submission and judges it.
    fn settle(&mut self) -> Result<(), Halt> {
        let Some(ask) = self.under_way.pop_front() else { return Ok(()) };
        let found = self.device.collect()?;
        let groups = ask.shape.groups();
        if found.done != groups {
            return Err(wrong(&ask, &found));
        }
        if found.wrong > 0 {
            // A driver may compile a shader anew while it runs, and then
            // round differently: every group gives another answer, the same
            // one. A fault of the GPU does not look like that.
            if matches!(ask.kernel, Kernel::Floats | Kernel::Narrow) && found.wrong == groups {
                return self.renew(&ask, &found);
            }
            return Err(wrong(&ask, &found));
        }
        self.totals.longest_ms = self.totals.longest_ms.max(found.took_ms);
        let tally = self.totals.of(ask.kernel);
        tally.submissions += 1;
        tally.groups += u64::from(groups);
        tally.work += u64::from(groups)
            * match ask.kernel {
                Kernel::MemoryWrite | Kernel::MemoryCheck => GROUP_BYTES,
                Kernel::Integers | Kernel::Floats | Kernel::Narrow => u64::from(ask.rounds),
            };
        tally.gpu_ms += found.took_ms;
        if ask.kernel == Kernel::Narrow {
            self.fit_narrow(ask.rounds, found.took_ms);
        } else {
            self.sizes[ask.kernel as usize].saw(groups, found.took_ms);
        }
        Ok(())
    }

    /// Doubles or halves the length of the narrow work until a submission
    /// takes about as long as the others. In steps of two, because each
    /// length needs answers of its own.
    fn fit_narrow(&mut self, rounds: u32, took_ms: f64) {
        // One made before the last change says nothing about it.
        if rounds != self.narrow_rounds {
            return;
        }
        if took_ms < TARGET_MS / 2.0 && rounds < MOST_ROUNDS {
            self.narrow_rounds = rounds * 2;
        } else if took_ms > TARGET_MS * 2.0 && rounds > ROUNDS {
            self.narrow_rounds = rounds / 2;
        }
    }

    /// Every group of a float submission gave another answer than before.
    /// The answers are established anew. When that gives the old one again,
    /// the shader is as it was and the answers were wrong.
    fn renew(&mut self, ask: &Ask, found: &Found) -> Result<(), Halt> {
        // What is under way was asked with the old answers.
        while let Some(other) = self.under_way.pop_front() {
            let its = self.device.collect()?;
            let whole = matches!(other.kernel, Kernel::Floats | Kernel::Narrow)
                && its.wrong == other.shape.groups();
            if its.done != other.shape.groups() || (its.wrong > 0 && !whole) {
                return Err(wrong(&other, &its));
            }
        }
        self.references.clear();
        if self.reference(ask.seed, ask.rounds)? == ask.expected {
            return Err(wrong(ask, found));
        }
        self.totals.answers_renewed += 1;
        Ok(())
    }

    /// Waits for everything under way.
    fn drain(&mut self) -> Result<(), Halt> {
        while !self.under_way.is_empty() {
            self.settle()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

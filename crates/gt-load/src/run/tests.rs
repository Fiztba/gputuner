//! The run against a GPU that exists only here: it answers rightly until it
//! is told to do otherwise.

use std::cell::Cell;
use std::rc::Rc;

use super::*;

/// The run's clock, moved by the fake GPU's work and by the rests.
#[derive(Clone, Default)]
struct FakeClock {
    ms: Rc<Cell<u64>>,
    rested: Rc<Cell<u64>>,
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.ms.get()
    }
    fn rest(&self, ms: u64) {
        self.ms.set(self.ms.get() + ms);
        self.rested.set(self.rested.get() + ms);
    }
}

/// What the fake does wrong, from the submission with this number on.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Some groups of one submission of this kernel answer wrongly.
    Wrong(Kernel, u32),
    /// Every group of one submission answers wrongly, alike.
    AllWrong(u32),
    /// The shader has been compiled anew: float answers are others now.
    Recompiled(u32),
    /// A group does not answer.
    Missing(u32),
    /// The device is gone.
    Lost(u32),
}

struct FakeGpu {
    clock: FakeClock,
    buffers: Vec<u32>,
    fault: Fault,
    asked: Vec<Ask>,
    under_way: VecDeque<(u32, Ask)>,
    most_under_way: usize,
    /// Groups it does in a millisecond.
    per_ms: f64,
}

impl FakeGpu {
    fn new(clock: &FakeClock, fault: Fault) -> Self {
        Self {
            clock: clock.clone(),
            buffers: vec![4096, 4096, 1000],
            fault,
            asked: Vec::new(),
            under_way: VecDeque::new(),
            most_under_way: 0,
            per_ms: 200.0,
        }
    }

    /// The float answer of this GPU at submission `number`.
    fn float(&self, number: u32, ask: &Ask) -> u32 {
        let own = ask.seed ^ ask.rounds.rotate_left(9);
        match self.fault {
            Fault::Recompiled(from) if number >= from => own ^ 0x00FF_00FF,
            _ => own ^ 0x5555_5555,
        }
    }
}

impl Device for FakeGpu {
    fn buffers(&self) -> &[u32] {
        &self.buffers
    }

    fn depth(&self) -> usize {
        3
    }

    fn submit(&mut self, ask: &Ask) -> Result<(), Trouble> {
        assert!(self.under_way.len() < 3);
        if matches!(ask.kernel, Kernel::MemoryWrite | Kernel::MemoryCheck) {
            assert!(ask.first + ask.shape.groups() <= self.buffers[ask.buffer], "{ask:?}");
        }
        self.under_way.push_back((self.asked.len() as u32, *ask));
        self.asked.push(*ask);
        self.most_under_way = self.most_under_way.max(self.under_way.len());
        Ok(())
    }

    fn collect(&mut self) -> Result<Found, Trouble> {
        let (number, ask) = self.under_way.pop_front().expect("something is under way");
        let groups = ask.shape.groups();
        // The narrow work takes as long as its groups work.
        let took_ms = match ask.kernel {
            Kernel::Narrow => f64::from(ask.rounds) / 5_000.0,
            _ => f64::from(groups) / self.per_ms,
        };
        self.clock.ms.set(self.clock.ms.get() + (took_ms.ceil() as u64).max(1));
        let right = match ask.kernel {
            Kernel::Integers => answer::integers(ask.seed, ask.rounds),
            Kernel::Floats | Kernel::Narrow => self.float(number, &ask),
            Kernel::MemoryWrite | Kernel::MemoryCheck => 0,
        };
        let mut found = Found { done: groups, took_ms, ..Found::default() };
        let arithmetic = matches!(ask.kernel, Kernel::Integers | Kernel::Floats | Kernel::Narrow);
        if arithmetic && ask.expected != right {
            found = Found { wrong: groups, got: right, should: ask.expected, ..found };
        }
        match self.fault {
            Fault::Wrong(kernel, from) if number >= from && ask.kernel == kernel => {
                found = Found { wrong: 3, place: 77, got: right ^ 1, should: right, ..found };
            }
            Fault::AllWrong(at) if number == at => {
                assert_eq!(ask.kernel, Kernel::Floats);
                found = Found { wrong: groups, got: right ^ 1, should: right, ..found };
            }
            Fault::Missing(from) if number >= from => found.done -= 1,
            Fault::Lost(from) if number >= from => {
                return Err(Trouble::Lost { reason: "device hung".into() })
            }
            _ => {}
        }
        Ok(found)
    }
}

struct Ran {
    outcome: Outcome,
    totals: Totals,
    gpu: FakeGpu,
    clock: FakeClock,
    said: Vec<(u64, &'static str)>,
}

fn ran(plan: &Plan, fault: Fault) -> Ran {
    ran_until(plan, fault, u64::MAX)
}

/// A run that is told to stop at its first word after `stop_ms`.
fn ran_until(plan: &Plan, fault: Fault, stop_ms: u64) -> Ran {
    let clock = FakeClock::default();
    let mut gpu = FakeGpu::new(&clock, fault);
    let stop = AtomicBool::new(false);
    let mut said = Vec::new();
    let mut say = |progress: Progress<'_>| {
        said.push((progress.at_ms, progress.phase.name));
        if progress.at_ms >= stop_ms {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let (outcome, totals) = Run::new(&mut gpu, &clock, &mut say, &stop).go(plan);
    Ran { outcome, totals, gpu, clock, said }
}

#[test]
fn a_whole_cycle_is_clean_and_checks_every_kind_of_work() {
    let plan = Plan::cycle(120);
    let run = ran(&plan, Fault::None);
    assert_eq!(run.outcome, Outcome::Clean);
    assert!(run.totals.covers(&plan));
    assert_eq!(run.totals.answers_renewed, 0);
    assert!(run.gpu.under_way.is_empty(), "nothing is left under way");
    assert!((120_000..121_000).contains(&run.clock.ms.get()), "{}", run.clock.ms.get());
    assert!(run.clock.rested.get() > 5_000, "the phases with rests rest");
    assert_eq!(run.gpu.most_under_way, 3);
    // Once a second, and every phase is named.
    assert!((100..=121).contains(&run.said.len()), "{}", run.said.len());
    for name in ["heavy", "memory", "middle", "integers", "narrow", "bursts"] {
        assert!(run.said.iter().any(|(_, phase)| *phase == name), "{name}");
    }
}

#[test]
fn submissions_grow_to_the_target_and_no_further() {
    let run = ran(&Plan::steady(Work::Integers, 10), Fault::None);
    let last = run.gpu.asked.last().expect("some").shape.groups();
    let took = f64::from(last) / run.gpu.per_ms;
    assert!((7.0..=16.0).contains(&took), "{took}");
    assert!(run.totals.longest_ms <= 31.0, "{}", run.totals.longest_ms);
    assert_eq!(run.gpu.asked[0].shape.groups(), 16);
}

#[test]
fn narrow_work_grows_longer_and_not_wider() {
    let run = ran(&Plan::steady(Work::Narrow, 10), Fault::None);
    assert_eq!(run.outcome, Outcome::Clean);
    let narrow: Vec<_> = run.gpu.asked.iter().filter(|ask| ask.kernel == Kernel::Narrow).collect();
    assert!(narrow.iter().all(|ask| ask.shape.groups() == NARROW_GROUPS));
    let took = f64::from(narrow.last().expect("some").rounds) / 5_000.0;
    assert!((TARGET_MS / 2.0..=TARGET_MS * 2.0).contains(&took), "{took}");
    // Each length and seed is established once: two submissions each.
    let establishing = run.gpu.asked.iter().filter(|ask| ask.kernel == Kernel::Floats).count();
    assert!(establishing <= 2 * FLOAT_SEEDS as usize * 8, "{establishing}");
}

#[test]
fn a_new_shader_during_narrow_work_is_no_error_either() {
    let run = ran(&Plan::steady(Work::Narrow, 20), Fault::Recompiled(200));
    assert_eq!((run.outcome, run.totals.answers_renewed), (Outcome::Clean, 1));
}

#[test]
fn the_first_wrong_answer_ends_the_run() {
    for (kernel, work) in [
        (Kernel::Integers, Work::Integers),
        (Kernel::Floats, Work::Floats),
        (Kernel::Narrow, Work::Narrow),
        (Kernel::MemoryCheck, Work::Memory),
    ] {
        let run = ran(&Plan::cycle(120), Fault::Wrong(kernel, 40));
        let Outcome::Wrong(wrong) = &run.outcome else { panic!("{work:?}: {:?}", run.outcome) };
        assert_eq!((wrong.work, wrong.count, wrong.place), (work, 3, 77));
        assert_ne!(wrong.got, wrong.should);
        assert!(run.clock.ms.get() < 60_000, "{work:?}");
    }
}

#[test]
fn an_answer_that_changes_for_the_whole_gpu_is_a_new_shader_and_no_error() {
    let run = ran(&Plan::steady(Work::Floats, 20), Fault::Recompiled(200));
    assert_eq!(run.outcome, Outcome::Clean);
    assert_eq!(run.totals.answers_renewed, 1);
}

#[test]
fn a_submission_that_is_wrong_as_a_whole_once_is_an_error() {
    // The answers are established anew and come out as before: so it was
    // not the shader.
    let run = ran(&Plan::steady(Work::Floats, 20), Fault::AllWrong(200));
    let Outcome::Wrong(wrong) = &run.outcome else { panic!("{:?}", run.outcome) };
    assert_eq!((wrong.work, wrong.count), (Work::Floats, wrong.groups));
}

#[test]
fn groups_that_disagree_from_the_start_are_an_error() {
    let run = ran(&Plan::steady(Work::Floats, 20), Fault::Wrong(Kernel::Floats, 0));
    assert!(matches!(run.outcome, Outcome::Wrong(_)), "{:?}", run.outcome);
    assert_eq!(run.gpu.asked.len(), 2, "one that asks, one that confirms");
}

#[test]
fn a_group_that_does_not_answer_is_an_error() {
    let run = ran(&Plan::steady(Work::Integers, 20), Fault::Missing(30));
    let Outcome::Wrong(wrong) = &run.outcome else { panic!("{:?}", run.outcome) };
    assert_eq!((wrong.count, wrong.answered), (0, wrong.groups - 1));
}

#[test]
fn a_lost_device_ends_the_run_and_nothing_is_tried_again() {
    let run = ran(&Plan::cycle(120), Fault::Lost(50));
    assert_eq!(run.outcome, Outcome::Trouble(Trouble::Lost { reason: "device hung".into() }));
    assert!(run.gpu.asked.len() <= 50 + 3, "{}", run.gpu.asked.len());
}

#[test]
fn a_run_that_is_stopped_is_neither_clean_nor_wrong() {
    let run = ran_until(&Plan::cycle(600), Fault::None, 5_000);
    assert_eq!(run.outcome, Outcome::Stopped);
    assert!(run.clock.ms.get() < 7_000);
    assert!(run.gpu.under_way.is_empty());
}

#[test]
fn a_run_too_short_for_a_kind_of_work_does_not_cover_it() {
    let plan = Plan::cycle(5);
    let run = ran(&plan, Fault::None);
    assert_eq!(run.outcome, Outcome::Clean);
    assert!(!run.totals.covers(&plan));
}

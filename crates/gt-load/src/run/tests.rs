//! The run against a GPU that exists only here: it answers rightly until it
//! is told to do otherwise.

use std::cell::Cell;
use std::rc::Rc;

use std::sync::atomic::AtomicU32;

use super::compare::{Compared, Side, Speeds, Word, ORDER};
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
    /// Whether its memory is slower by a tenth from the third minute on, as
    /// when it got hot.
    memory_heats: bool,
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
            memory_heats: false,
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
            Kernel::MemoryWrite | Kernel::MemoryCheck
                if self.memory_heats && self.clock.ms.get() >= 120_000 =>
            {
                f64::from(groups) / self.per_ms / 0.9
            }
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
fn the_speed_of_the_memory_is_that_of_the_last_whole_stretch_of_it() {
    // 200 groups in a millisecond.
    let own = 200_000.0 * GROUP_BYTES as f64;
    let speed = |plan: &Plan, heats: bool, enough_at_ms: u64| {
        let clock = FakeClock::default();
        let mut gpu = FakeGpu::new(&clock, Fault::None);
        gpu.memory_heats = heats;
        let (stop, enough) = (AtomicBool::new(false), AtomicBool::new(false));
        let mut say = |progress: Progress<'_>| {
            enough.fetch_or(progress.at_ms >= enough_at_ms, Ordering::Relaxed);
        };
        let run = Run::new(&mut gpu, &clock, &mut say, &stop).until(&enough);
        let (outcome, totals) = run.go(plan);
        assert_eq!(outcome, Outcome::Clean);
        totals.memory_bytes_per_s
    };
    let near = |speed: Option<f64>, share: f64| {
        let part = speed.expect("it was measured") / own;
        assert!((part / share - 1.0).abs() < 0.001, "{part}");
    };
    near(speed(&Plan::memory(60), false, u64::MAX), 1.0);
    // Hot in the end, whatever it was before.
    near(speed(&Plan::memory(240), true, u64::MAX), 0.9);
    // One that was cut short does not count: the minute before does.
    near(speed(&Plan::memory(240), true, 140_000), 1.0);
    assert_eq!(speed(&Plan::steady(Work::Floats, 20), false, u64::MAX), None);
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
fn a_run_that_has_had_enough_ends_at_once_and_clean() {
    let clock = FakeClock::default();
    let mut gpu = FakeGpu::new(&clock, Fault::None);
    let (stop, enough) = (AtomicBool::new(false), AtomicBool::new(false));
    let mut last_ms = 0;
    let mut say = |progress: Progress<'_>| {
        last_ms = progress.at_ms;
        enough.store(progress.at_ms >= 90_000, Ordering::Relaxed);
    };
    let run = Run::new(&mut gpu, &clock, &mut say, &stop).until(&enough);
    let (outcome, totals) = run.go(&Plan::cycle(1_200));
    assert_eq!(outcome, Outcome::Clean);
    assert!((90_000..92_000).contains(&last_ms), "{last_ms}");
    assert!(totals.covers(&Plan::cycle(1_200)));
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

/// A comparison on a GPU that does `faster` times its usual work while the
/// tune is in force and slows down by heat as `heat` says at a moment.
fn compared(
    faster: f64,
    heat: fn(u64) -> f64,
    fault: Fault,
    answers: bool,
) -> (Outcome, Compared, Vec<Word>, u64) {
    /// The fake GPU, whose speed follows the settings and the heat.
    struct Warm {
        gpu: FakeGpu,
        side: Rc<Cell<Side>>,
        faster: f64,
        heat: fn(u64) -> f64,
    }
    impl Device for Warm {
        fn buffers(&self) -> &[u32] {
            self.gpu.buffers()
        }
        fn depth(&self) -> usize {
            self.gpu.depth()
        }
        fn submit(&mut self, ask: &Ask) -> Result<(), Trouble> {
            self.gpu.submit(ask)
        }
        fn collect(&mut self) -> Result<Found, Trouble> {
            let tuned = if self.side.get() == Side::Tune { self.faster } else { 1.0 };
            self.gpu.per_ms = 200.0 * tuned * (self.heat)(self.gpu.clock.now_ms());
            self.gpu.collect()
        }
    }
    let clock = FakeClock::default();
    let side = Rc::new(Cell::new(Side::Tune));
    let gpu = FakeGpu::new(&clock, fault);
    let mut gpu = Warm { gpu, side: Rc::clone(&side), faster, heat };
    let (stop, go) = (AtomicBool::new(false), AtomicU32::new(0));
    // Without an answer it goes on with the full load until it is stopped.
    let mut say = |progress: Progress<'_>| {
        if !answers && progress.at_ms > 400_000 {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let mut words = Vec::new();
    let mut word = |word: Word| {
        words.push(word);
        if let (true, Word::Asks { side: next, .. }) = (answers, word) {
            side.set(next);
            go.fetch_add(1, Ordering::Release);
        }
    };
    let (outcome, _, compared) =
        Run::new(&mut gpu, &clock, &mut say, &stop).compare(&go, &mut word);
    (outcome, compared, words, clock.now_ms())
}

/// The tune's speed against the GPU's own, by the means of their pieces.
fn found(compared: &Compared, of: fn(&Speeds) -> u64) -> f64 {
    let mean = |side: Side| {
        let all: Vec<f64> = compared
            .pieces
            .iter()
            .filter(|piece| piece.side == side)
            .map(|piece| of(&piece.speeds) as f64)
            .collect();
        assert_eq!(all.len(), 4);
        all.iter().sum::<f64>() / 4.0
    };
    mean(Side::Tune) / mean(Side::Own)
}

#[test]
fn a_comparison_finds_a_small_difference_and_says_what_it_needs() {
    let (outcome, compared, words, took_ms) = compared(1.02, |_| 1.0, Fault::None, true);
    assert_eq!(outcome, Outcome::Clean);
    // A GPU that does not warm up is ready after two stretches.
    assert!(compared.settled);
    assert!((60_000..61_000).contains(&compared.warm_up_ms), "{}", compared.warm_up_ms);
    assert!((204_000..206_000).contains(&took_ms), "{took_ms}");
    assert_eq!(compared.pieces.iter().map(|piece| piece.side).collect::<Vec<_>>(), ORDER);
    for of in [|s: &Speeds| s.full, |s: &Speeds| s.memory] {
        let ratio = found(&compared, of);
        assert!((ratio - 1.02).abs() < 0.001, "{ratio}");
    }
    assert!(compared.pieces.iter().all(|piece| piece.speeds.narrow > 0));
    // It asks, and then says what it measured, eight times.
    assert_eq!(words.len(), 16);
    for (pair, side) in words.chunks(2).zip(ORDER) {
        assert!(matches!(pair[0], Word::Asks { side: asked, .. } if asked == side));
        assert!(matches!(pair[1], Word::Measured { side: ran, .. } if ran == side));
    }
}

#[test]
fn the_heat_of_a_gpu_that_warms_up_is_not_taken_for_the_tune() {
    // 12 % faster while it is cold, as the laptop was, levelling off.
    let heat = |ms: u64| 1.0 + 0.12 * (-(ms as f64) / 45_000.0).exp();
    let (outcome, compared, ..) = compared(1.0, heat, Fault::None, true);
    assert_eq!(outcome, Outcome::Clean);
    assert!(compared.settled && compared.warm_up_ms > 90_000, "{}", compared.warm_up_ms);
    let ratio = found(&compared, |s| s.full);
    assert!((ratio - 1.0).abs() < 0.0005, "{ratio}");
}

#[test]
fn a_gpu_that_never_settles_is_measured_after_five_minutes_and_that_is_said() {
    let (outcome, compared, ..) = compared(1.0, |ms| 1.5 - ms as f64 / 2e6, Fault::None, true);
    assert_eq!(outcome, Outcome::Clean);
    assert!(!compared.settled);
    assert!((300_000..301_000).contains(&compared.warm_up_ms), "{}", compared.warm_up_ms);
    let ratio = found(&compared, |s| s.full);
    assert!((ratio - 1.0).abs() < 0.0005, "an even drift falls on both alike: {ratio}");
}

#[test]
fn a_comparison_waits_at_full_load_until_the_setting_is_in_force() {
    let (outcome, compared, words, _) = compared(1.0, |_| 1.0, Fault::None, false);
    assert_eq!(outcome, Outcome::Stopped);
    assert_eq!(words, [Word::Asks { number: 1, side: Side::Own }]);
    assert!(compared.pieces.is_empty());
}

#[test]
fn a_wrong_answer_ends_a_comparison_too() {
    let (outcome, compared, ..) = compared(1.0, |_| 1.0, Fault::Wrong(Kernel::MemoryCheck, 0), true);
    assert!(matches!(outcome, Outcome::Wrong(Wrong { work: Work::Memory, .. })), "{outcome:?}");
    assert!(compared.pieces.is_empty());
}

//! The shaders and the Direct3D part, on Windows' own adapter in software
//! (WARP). It computes on the CPU: **no test here touches a GPU.**
//!
//! The tests take turns ([`One`]). WARP crashes inside itself when several
//! threads of a process use it at once (seen 2026-12-21, Windows build
//! 26340); one at a time it never did. The program opens one device and uses
//! it from one thread.

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::*;
use crate::answer;
use crate::sizing::Shape;

/// Two megabytes: enough for two buffers' worth of steps, quick in software.
const MEMORY: u64 = 2 << 20;

/// The software adapter opened, and the turn to use it. The device is let go
/// of before the turn is: fields are dropped in this order.
struct One {
    gpu: Gpu,
    _turn: MutexGuard<'static, ()>,
}

impl Deref for One {
    type Target = Gpu;
    fn deref(&self) -> &Gpu {
        &self.gpu
    }
}

impl DerefMut for One {
    fn deref_mut(&mut self) -> &mut Gpu {
        &mut self.gpu
    }
}

fn gpu_with(memory: u64) -> One {
    static TURN: Mutex<()> = Mutex::new(());
    // A test that failed in its turn does not take the others down.
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let adapter = software().expect("Windows has its adapter in software");
    One { gpu: Gpu::open(&adapter, memory).expect("it opens"), _turn: turn }
}

fn gpu() -> One {
    gpu_with(MEMORY)
}

fn ask(kernel: Kernel, seed: u32, expected: u32, groups: u32) -> Ask {
    Ask {
        kernel,
        seed,
        rounds: 64,
        expected,
        shape: Shape::of_at_most(groups),
        buffer: 0,
        first: 0,
        flip: 0,
    }
}

fn answered(gpu: &mut Gpu, ask: &Ask) -> Found {
    gpu.submit(ask).expect("it takes the submission");
    gpu.collect().expect("it answers")
}

#[test]
fn the_integer_shader_comes_to_what_the_cpu_works_out() {
    let mut gpu = gpu();
    for seed in [0, 1, 0xDEAD_BEEF, u32::MAX] {
        let found = answered(&mut gpu, &ask(Kernel::Integers, seed, answer::integers(seed, 64), 40));
        assert_eq!((found.wrong, found.done), (0, 40), "{seed:#x}");
    }
}

#[test]
fn a_wrong_integer_answer_is_counted_and_shown() {
    let right = answer::integers(5, 64);
    let mut gpu = gpu();
    let found = answered(&mut gpu, &ask(Kernel::Integers, 5, right ^ 0x10, 40));
    assert_eq!((found.wrong, found.done), (40, 40));
    assert_eq!((found.got, found.should), (right, right ^ 0x10));
    assert!(found.place < 40);
    // The next submission starts from zero again.
    let found = answered(&mut gpu, &ask(Kernel::Integers, 5, right, 8));
    assert_eq!((found.wrong, found.done), (0, 8));
}

#[test]
fn every_group_gives_the_same_float_answer_and_seeds_differ() {
    let mut gpu = gpu();
    let mut answers = Vec::new();
    for seed in [1, 2, 3, 4] {
        let first = answered(&mut gpu, &ask(Kernel::Floats, seed, 0, 32));
        assert_eq!((first.wrong, first.done), (32, 32));
        let again = answered(&mut gpu, &ask(Kernel::Floats, seed, first.got, 2048));
        assert_eq!((again.wrong, again.done), (0, 2048));
        answers.push(first.got);
    }
    answers.sort_unstable();
    answers.dedup();
    assert_eq!(answers.len(), 4);
}

/// The float work must never settle on one value or leave its range: a
/// longer run gives another answer.
#[test]
fn the_float_work_keeps_changing() {
    let mut gpu = gpu();
    let mut answers = Vec::new();
    for rounds in [1023, 1024, 1025, 4096] {
        let asked = Ask { rounds, ..ask(Kernel::Floats, 9, 0, 1) };
        answers.push(answered(&mut gpu, &asked).got);
    }
    answers.sort_unstable();
    answers.dedup();
    assert_eq!(answers.len(), 4);
}

#[test]
fn memory_holds_what_was_written_and_another_pattern_is_noticed() {
    let mut gpu = gpu();
    let all = gpu.buffers()[0];
    assert_eq!((gpu.buffers().len(), all), (1, 128));
    for flip in [0, u32::MAX] {
        let write = Ask { flip, ..ask(Kernel::MemoryWrite, 11, 0, all) };
        assert_eq!(answered(&mut gpu, &write).done, all);
        let check = Ask { kernel: Kernel::MemoryCheck, ..write };
        let found = answered(&mut gpu, &check);
        assert_eq!((found.wrong, found.done), (0, all));
        // The opposite pattern differs in every word: 4,096 to a group.
        let found = answered(&mut gpu, &Ask { flip: !flip, ..check });
        assert_eq!((found.wrong, found.done), (all * 4096, all));
        assert_eq!(found.got, !found.should);
        assert_eq!(found.place % 4, 0);
        assert!(u64::from(found.place) < gpu.memory_bytes());
    }
}

/// One group written with another pattern is found, and only that one.
#[test]
fn the_place_of_a_wrong_word_is_where_it_is() {
    let mut gpu = gpu();
    let all = gpu.buffers()[0];
    let write = ask(Kernel::MemoryWrite, 3, 0, all);
    answered(&mut gpu, &write);
    answered(&mut gpu, &Ask { flip: u32::MAX, first: 100, shape: Shape::of_at_most(1), ..write });
    let found = answered(&mut gpu, &Ask { kernel: Kernel::MemoryCheck, ..write });
    assert_eq!((found.wrong, found.done), (4096, all));
    assert_eq!(u64::from(found.place) / GROUP_BYTES, 100);
}

#[test]
fn submissions_under_way_together_answer_in_order() {
    let mut gpu = gpu();
    for _ in 0..3 {
        for seed in 1..=DEPTH as u32 {
            // Every group of the submission is told the wrong answer, so
            // that the right one comes back.
            gpu.submit(&ask(Kernel::Integers, seed, 0, 10 * seed)).expect("taken");
        }
        for seed in 1..=DEPTH as u32 {
            let found = gpu.collect().expect("answered");
            assert_eq!((found.done, found.got), (10 * seed, answer::integers(seed, 64)));
        }
    }
}

#[test]
fn a_gpu_let_go_of_with_work_under_way_waits_for_it() {
    let mut gpu = gpu();
    gpu.submit(&ask(Kernel::Floats, 1, 0, 512)).expect("taken");
    drop(gpu);
}

#[test]
fn the_list_holds_no_adapter_in_software() {
    let own = software().expect("there is one");
    let all = list().expect("a list");
    // By name as well: Windows lists the same driver under another number.
    assert!(all.iter().all(|adapter| adapter.luid != own.luid && adapter.name != own.name));
    assert!(with_luid(own.luid).expect("a list").is_none());
}

/// The run as the program makes it, over a buffer larger than one row of
/// groups.
#[test]
fn the_whole_run_is_clean_in_software() {
    use crate::plan::{Plan, Work};
    use crate::run::{Clock, Outcome, Progress, Run};
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    struct Now(Instant);
    impl Clock for Now {
        fn now_ms(&self) -> u64 {
            self.0.elapsed().as_millis() as u64
        }
        fn rest(&self, ms: u64) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
    let mut one = gpu_with(64 << 20);
    let (clock, stop) = (Now(Instant::now()), AtomicBool::new(false));
    let mut say = |_: Progress<'_>| {};
    let plan = Plan::steady(Work::Memory, 2);
    let (outcome, totals) = Run::new(&mut one.gpu, &clock, &mut say, &stop).go(&plan);
    assert_eq!(outcome, Outcome::Clean);
    assert!(totals.memory_read.groups >= 4096, "every group was read back");
}

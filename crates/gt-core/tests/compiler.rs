//! Correct code that compilers this project met have compiled wrongly
//! (`docs/ARCHITECTURE.md`, "Compilers that get it wrong"). A failure here is
//! not a fault of the project's code: this compiler, or the options it was
//! given, must not build a program that writes to a GPU.
//!
//! The faults are the optimiser's, so the tests say something only in an
//! optimised build: `cargo test --release`.

use std::cmp::Ordering;
use std::hint::black_box;

/// A row of at most 1024, and how many whole rows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rows {
    across: u32,
    down: u32,
}

fn rows(count: u32) -> Rows {
    if count < 1024 {
        Rows { across: count.max(1), down: 1 }
    } else {
        Rows { across: 1024, down: count / 1024 }
    }
}

#[inline(never)]
fn rows_of_what_is_left(count: u32, left: u32) -> Rows {
    let first = rows(count);
    rows((first.across * first.down).min(left))
}

/// rust-lang/rust#163728, fixed in 1.100.0: a clamp loses its upper bound.
#[test]
fn a_clamp_behind_a_branch_keeps_both_its_bounds() {
    for (count, left, across, down) in [
        (500, 4096, 500, 1),
        (3000, 4096, 1024, 2),
        (4096, 4096, 1024, 4),
        (9000, 4096, 1024, 4),
        (9000, 100, 100, 1),
    ] {
        let got = rows_of_what_is_left(black_box(count), black_box(left));
        assert_eq!(got, Rows { across, down }, "{count} of {left}");
    }
}

/// A band of values that holds its upper end, or does not. All four are
/// needed for the fault to show.
#[allow(dead_code)]
enum Band {
    Closed(u8, u8),
    Open(u8, u8),
    ClosedToo(u8, u8),
    OpenToo(u8, u8),
}

impl Band {
    fn low(&self) -> u8 {
        match self {
            Band::Closed(low, _)
            | Band::Open(low, _)
            | Band::ClosedToo(low, _)
            | Band::OpenToo(low, _) => *low,
        }
    }

    fn high(&self) -> (u8, bool) {
        match self {
            Band::Closed(_, high) | Band::ClosedToo(_, high) => (*high, true),
            Band::Open(_, high) | Band::OpenToo(_, high) => (*high, false),
        }
    }

    /// `Equal` when the two bands share a value.
    fn against(&self, other: &Band) -> Ordering {
        let ((own, holds_own), (its, holds_its)) = (self.high(), other.high());
        match (self.low().cmp(&its), own.cmp(&other.low())) {
            (Ordering::Less, Ordering::Equal) if holds_own => Ordering::Equal,
            (Ordering::Less, Ordering::Equal) => Ordering::Less,
            (Ordering::Less, _) => Ordering::Less,
            (Ordering::Equal, _) if holds_its => Ordering::Equal,
            (Ordering::Equal, _) => Ordering::Greater,
            (Ordering::Greater, _) => Ordering::Greater,
        }
    }
}

#[inline(never)]
fn found(bands: &[Band], key: &Band) -> bool {
    for band in bands {
        match key.against(band) {
            Ordering::Greater => {}
            Ordering::Equal => return true,
            Ordering::Less => return false,
        }
    }
    false
}

/// rust-lang/rust#165528, since LLVM 23 (Rust 1.99): a comparison in a loop
/// takes another arm. `.cargo/config.toml` switches the optimisation off.
#[test]
fn a_comparison_in_a_loop_takes_its_own_arm() {
    // The key ends before 2 and the band begins with it: nothing is shared.
    let bands = [Band::Closed(2, 2)];
    assert!(!found(black_box(&bands), black_box(&Band::Open(1, 2))));
    assert!(found(black_box(&bands), black_box(&Band::Closed(1, 2))));
}

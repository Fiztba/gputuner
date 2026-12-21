//! How much work one submission holds.
//!
//! Windows resets the graphics driver when the GPU does not answer for two
//! seconds, so a submission has to be far shorter than that on every GPU,
//! and short enough that the desktop is drawn in between. Its size is found
//! by measuring: it starts small and grows step by step to
//! [`TARGET_MS`].

/// How long a submission is meant to take, in milliseconds.
pub const TARGET_MS: f64 = 15.0;

/// How many groups the first submission of a kind of work has.
const FIRST_GROUPS: u32 = 16;

/// How wide a submission is, from this many groups on.
const ACROSS: u32 = 1024;

/// The most groups Direct3D takes in one direction.
const MOST_DOWN: u32 = 65_535;

/// The groups of one submission, as Direct3D takes them: so many across, so
/// many down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// Groups across.
    pub across: u32,
    /// Groups down.
    pub down: u32,
}

impl Shape {
    /// The largest shape of at most `groups` groups (at least one): one row
    /// up to [`ACROSS`] groups, whole rows from there on.
    ///
    /// Two clamps, and no branch around them: Rust before 1.100 compiles
    /// such a branch wrongly when it optimises (rust-lang/rust#163728).
    pub fn of_at_most(groups: u32) -> Shape {
        Shape { across: groups.clamp(1, ACROSS), down: (groups / ACROSS).clamp(1, MOST_DOWN) }
    }

    /// How many groups it has.
    pub fn groups(self) -> u32 {
        self.across * self.down
    }
}

/// The size of the submissions of one kind of work.
#[derive(Debug, Clone, Copy)]
pub struct Sizing {
    groups: f64,
}

impl Default for Sizing {
    fn default() -> Self {
        Self { groups: f64::from(FIRST_GROUPS) }
    }
}

impl Sizing {
    /// The next submission's shape.
    pub fn shape(&self) -> Shape {
        Shape::of_at_most(self.groups as u32)
    }

    /// Learns from a submission of `groups` groups that took `took_ms`. The
    /// size at most doubles and at most halves in one step, so that one odd
    /// measurement cannot make a submission that looks like a hang.
    pub fn saw(&mut self, groups: u32, took_ms: f64) {
        if groups == 0 || !took_ms.is_finite() {
            return;
        }
        let factor = (TARGET_MS / took_ms.max(0.001)).clamp(0.5, 2.0);
        let most = f64::from(ACROSS) * f64::from(MOST_DOWN);
        self.groups = (f64::from(groups) * factor).clamp(1.0, most);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_never_has_more_groups_than_asked_and_always_one() {
        for groups in [0, 1, 16, 1023, 1024, 1025, 5000, 1_000_000, u32::MAX] {
            let shape = Shape::of_at_most(groups);
            assert!(shape.groups() >= 1);
            assert!(shape.groups() <= groups.max(1), "{groups}");
            assert!(shape.across <= MOST_DOWN && shape.down <= MOST_DOWN);
        }
    }

    /// The case Rust 1.97 compiled wrongly: a size cut to what is left of a
    /// buffer. It only showed in an optimised build.
    #[test]
    fn a_size_cut_to_what_is_left_stays_within_a_row() {
        use std::hint::black_box;
        for (size, left, across, down) in
            [(3000, 4096, 1024, 2), (9000, 4096, 1024, 4), (9000, 100, 100, 1), (0, 5, 1, 1)]
        {
            let first = Shape::of_at_most(black_box(size)).groups();
            let shape = Shape::of_at_most(first.min(black_box(left)));
            assert_eq!(shape, Shape { across, down }, "{size} {left}");
        }
    }

    /// Sizes for a GPU that does `per_ms` groups in a millisecond.
    fn settle(per_ms: f64, steps: usize) -> (Sizing, f64) {
        let mut sizing = Sizing::default();
        let mut longest: f64 = 0.0;
        for _ in 0..steps {
            let groups = sizing.shape().groups();
            let took = f64::from(groups) / per_ms;
            longest = longest.max(took);
            sizing.saw(groups, took);
        }
        (sizing, longest)
    }

    #[test]
    fn the_size_settles_near_the_target_on_fast_and_slow_gpus() {
        for per_ms in [2.0, 50.0, 1_000.0, 100_000.0] {
            let (sizing, longest) = settle(per_ms, 40);
            let took = f64::from(sizing.shape().groups()) / per_ms;
            assert!((7.0..=TARGET_MS + 0.5).contains(&took), "{per_ms}: {took}");
            assert!(longest <= 2.0 * TARGET_MS, "{per_ms}: {longest}");
        }
    }

    #[test]
    fn one_step_never_more_than_doubles() {
        let mut sizing = Sizing::default();
        sizing.saw(1000, 0.0);
        assert!(sizing.shape().groups() <= 2000);
        sizing.saw(1000, 10_000.0);
        assert_eq!(sizing.shape().groups(), 500);
        sizing.saw(1000, f64::NAN);
        assert_eq!(sizing.shape().groups(), 500);
    }
}

//! The order the memory under test is gone through: every buffer is written,
//! then every buffer is read back; then the same with the opposite pattern;
//! then with a new one. What was written stays where it is while other work
//! runs, so the memory also has to hold it.

use crate::answer::mixed;
use crate::device::{Ask, Kernel};
use crate::sizing::Shape;

pub(super) struct Walk {
    /// The groups of each buffer.
    buffers: Vec<u32>,
    buffer: usize,
    first: u32,
    checking: bool,
    flip: u32,
    /// How many patterns there have been.
    pattern: u32,
}

impl Walk {
    pub(super) fn new(buffers: &[u32]) -> Walk {
        Walk { buffers: buffers.to_vec(), buffer: 0, first: 0, checking: false, flip: 0, pattern: 1 }
    }

    /// What the next step does.
    pub(super) fn kernel(&self) -> Kernel {
        if self.checking {
            Kernel::MemoryCheck
        } else {
            Kernel::MemoryWrite
        }
    }

    /// The next step, of at most `groups` groups.
    pub(super) fn next(&mut self, groups: u32) -> Ask {
        let left = self.buffers[self.buffer] - self.first;
        let shape = Shape::of_at_most(groups.min(left));
        let ask = Ask {
            kernel: self.kernel(),
            seed: mixed(self.pattern.wrapping_add((self.buffer as u32) << 24)),
            rounds: 0,
            expected: 0,
            shape,
            buffer: self.buffer,
            first: self.first,
            flip: self.flip,
        };
        self.first += shape.groups();
        if self.first == self.buffers[self.buffer] {
            self.first = 0;
            self.buffer += 1;
        }
        if self.buffer == self.buffers.len() {
            self.buffer = 0;
            if self.checking {
                self.flip = !self.flip;
                if self.flip == 0 {
                    self.pattern = self.pattern.wrapping_add(1);
                }
            }
            self.checking = !self.checking;
        }
        ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_is_written_before_it_is_checked_with_the_same_pattern() {
        let buffers = [5000, 1500, 7];
        let mut walk = Walk::new(&buffers);
        let mut held: Vec<Vec<Option<(u32, u32)>>> =
            buffers.iter().map(|groups| vec![None; *groups as usize]).collect();
        let (mut checked, mut flips) = (0u32, std::collections::BTreeSet::new());
        for step in 0..60 {
            let ask = walk.next(700 + step * 97);
            let from = ask.first as usize;
            let place = &mut held[ask.buffer][from..from + ask.shape.groups() as usize];
            if ask.kernel == Kernel::MemoryWrite {
                place.fill(Some((ask.seed, ask.flip)));
            } else {
                assert!(place.iter().all(|has| *has == Some((ask.seed, ask.flip))));
                checked += ask.shape.groups();
                flips.insert(ask.flip);
            }
        }
        assert!(checked > buffers.iter().sum::<u32>(), "more than one round");
        assert_eq!(flips.into_iter().collect::<Vec<_>>(), [0, u32::MAX]);
    }
}

//! What the integer work has to come to, worked out by the CPU. The steps are
//! those of `shaders/common.hlsl` and `shaders/integers.hlsl`; the two have
//! to stay the same.

/// How many threads a group of every shader has.
const THREADS: u32 = 64;

/// Mixes the bits of a number, as `mixed` in the shaders does.
pub fn mixed(mut x: u32) -> u32 {
    x ^= x >> 15;
    x = x.wrapping_mul(0x9E37_79B9);
    x ^= x >> 13;
    x = x.wrapping_mul(0x6A09_E667);
    x ^= x >> 16;
    x
}

/// The number every group of the integer work has to come to.
pub fn integers(seed: u32, rounds: u32) -> u32 {
    (0..THREADS).fold(0, |folded, thread| {
        let start = mixed(seed ^ (thread + 1));
        let end = (0..rounds).fold(start, |x, i| mixed(x.wrapping_add(i)));
        folded ^ mixed(end.wrapping_add(thread))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_keeps_different_numbers_apart() {
        let mut seen: Vec<u32> = (0..10_000).map(mixed).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 10_000);
    }

    #[test]
    fn the_answer_depends_on_the_seed_and_on_the_length() {
        assert_ne!(integers(1, 8), integers(2, 8));
        assert_ne!(integers(1, 8), integers(1, 9));
        assert_eq!(integers(7, 100), integers(7, 100));
    }

    #[test]
    fn one_wrong_bit_in_one_thread_changes_the_answer() {
        // The fold takes each thread's end through the mixing step, so a
        // flipped bit cannot leave the answer as it was.
        for bit in 0..32 {
            assert_ne!(mixed(0x1234_5678), mixed(0x1234_5678 ^ (1 << bit)));
        }
    }
}

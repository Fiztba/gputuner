//! For how long a client has said nothing. Pure.
//!
//! Only time in which the service was looking counts. While a graphics
//! driver is being reset, a call into it can hold the service for a quarter
//! of a minute; what the client said meanwhile has then not been heard yet,
//! and says nothing against it.

use super::run::Moment;

/// How much of the time between two looks counts at most. The service looks
/// several times a second.
const A_LOOK_COUNTS_MS: u64 = 2_000;

/// The silence of a client since its last word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Silence {
    looked: Moment,
    counted_ms: u64,
}

impl Silence {
    /// It says something at `now`.
    pub(crate) fn broken(now: Moment) -> Self {
        Self { looked: now, counted_ms: 0 }
    }

    /// One look at `now`: for how long it has been silent, in milliseconds.
    pub(crate) fn look(&mut self, now: Moment) -> u64 {
        let since = now.awake_ms.saturating_sub(self.looked.awake_ms);
        self.counted_ms = self.counted_ms.saturating_add(since.min(A_LOOK_COUNTS_MS));
        self.looked = now;
        self.counted_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Moment {
        Moment { awake_ms: ms, slept_ms: 0 }
    }

    #[test]
    fn the_time_between_looks_adds_up_and_a_word_ends_it() {
        let mut silence = Silence::broken(at(1_000));
        assert_eq!(silence.look(at(1_250)), 250);
        assert_eq!(silence.look(at(2_250)), 1_250);
        silence = Silence::broken(at(2_300));
        assert_eq!(silence.look(at(2_500)), 200);
    }

    #[test]
    fn a_service_that_was_held_up_does_not_count_that_as_silence() {
        let mut silence = Silence::broken(at(0));
        assert_eq!(silence.look(at(18_000)), 2_000);
        assert_eq!(silence.look(at(18_250)), 2_250);
    }
}

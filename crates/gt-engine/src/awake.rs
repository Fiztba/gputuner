//! A clock that stands still while the machine sleeps.
//!
//! The sampler's watchdog asks how long ago the last pass completed. Measured
//! with `std::time::Instant` that would include the hours a laptop spent
//! asleep, and the first look after waking would read as a stalled sampler.
//! The unbiased interrupt time does not advance during sleep or hibernation.
//!
//! Reference (Microsoft Learn): `QueryUnbiasedInterruptTime` "gets the
//! current unbiased interrupt-time count, in units of 100 nanoseconds. The
//! unbiased interrupt-time count does not include time the system spends in
//! sleep or hibernation."
//! <https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-queryunbiasedinterrupttime>

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;

/// A moment on the clock that only runs while the machine is awake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct AwakeInstant {
    /// Units of 100 nanoseconds.
    ticks: u64,
}

/// What the clock reads when Windows will not answer: the time since the
/// first such reading, sleep included. Windows documents no failure of the
/// call for a valid pointer, so this is a formality.
fn fallback_ticks() -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    let nanos = FIRST.get_or_init(Instant::now).elapsed().as_nanos();
    u64::try_from(nanos / 100).unwrap_or(u64::MAX)
}

impl AwakeInstant {
    /// The current moment. Read-only.
    pub(crate) fn now() -> Self {
        let mut ticks = 0u64;
        // SAFETY: `ticks` is a writable u64 that outlives the call, which
        // writes the count into it and touches nothing else.
        let answered = unsafe { QueryUnbiasedInterruptTime(&mut ticks) }.as_bool();
        Self { ticks: if answered { ticks } else { fallback_ticks() } }
    }

    /// How long the machine has been awake since this moment.
    pub(crate) fn elapsed(&self) -> Duration {
        Self::now().since(*self)
    }

    /// Awake time from `earlier` to this moment; zero when `earlier` is not
    /// earlier. Pure.
    pub(crate) fn since(&self, earlier: Self) -> Duration {
        Duration::from_nanos(self.ticks.saturating_sub(earlier.ticks).saturating_mul(100))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_advances_and_never_reads_backwards() {
        let first = AwakeInstant::now();
        std::thread::sleep(Duration::from_millis(30));
        let second = AwakeInstant::now();
        assert!(second >= first);
        let waited = second.since(first);
        assert!(waited >= Duration::from_millis(10), "{waited:?}");
        assert!(waited < Duration::from_secs(30), "{waited:?}");
        assert!(first.elapsed() >= waited);
        // The wrong way round is zero, not a wrap-around.
        assert_eq!(first.since(second), Duration::ZERO);
    }

    #[test]
    fn differences_are_in_units_of_100_nanoseconds() {
        let (a, b) = (AwakeInstant { ticks: 10_000_000 }, AwakeInstant { ticks: 25_000_000 });
        assert_eq!(b.since(a), Duration::from_millis(1_500));
        assert_eq!(AwakeInstant { ticks: u64::MAX }.since(AwakeInstant { ticks: 0 }).as_nanos(), u64::MAX as u128);
    }
}

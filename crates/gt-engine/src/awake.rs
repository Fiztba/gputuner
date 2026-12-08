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

use windows::Win32::System::WindowsProgramming::{QueryInterruptTime, QueryUnbiasedInterruptTime};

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

/// How long the machine has spent asleep or hibernating since Windows
/// started, in units of 100 nanoseconds: the interrupt time, which runs on
/// across a sleep, less the unbiased interrupt time, which does not. It
/// grows by the time suspended at every waking, and only then (the two are
/// read one after the other, so it can jitter by a few units). Read-only.
///
/// Reference (Microsoft Learn): `QueryInterruptTime` "gets the current
/// interrupt-time count", which includes time in sleep or hibernation;
/// `QueryUnbiasedInterruptTime` (above) does not.
pub(crate) fn suspended_ticks() -> u64 {
    let mut unbiased = 0u64;
    // SAFETY: as in `AwakeInstant::now`.
    let answered = unsafe { QueryUnbiasedInterruptTime(&mut unbiased) }.as_bool();
    // SAFETY: the call takes no argument and only returns the count.
    let biased = unsafe { QueryInterruptTime() };
    if !answered {
        return 0;
    }
    biased.saturating_sub(unbiased)
}

/// A moment on the clock that only runs while the machine is awake, for the
/// crates that run this engine: the service counts on it the waits after
/// which something is deleted, closed as failed, restarted or put back, so
/// that a sleep in the middle does not end them (brief P48-V). The same
/// clock as the sampler's ([`crate::Engine::last_pass_age`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct AwakeMoment(AwakeInstant);

impl AwakeMoment {
    /// The current moment. Read-only.
    pub fn now() -> Self {
        Self(AwakeInstant::now())
    }

    /// How long the machine has been awake since this moment.
    pub fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }

    /// Awake time from `earlier` to this moment; zero when `earlier` is not
    /// earlier. Pure.
    pub fn since(&self, earlier: Self) -> Duration {
        self.0.since(earlier.0)
    }

    /// The moment `awake` of awake time after this one (to the clock's
    /// 100 ns, saturating at its end). Pure: the clock a test moves by hand.
    pub fn after(&self, awake: Duration) -> Self {
        let ticks = u64::try_from(awake.as_nanos() / 100).unwrap_or(u64::MAX);
        Self(AwakeInstant { ticks: self.0.ticks.saturating_add(ticks) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_for_other_crates_reads_the_same_clock_and_can_be_moved_by_hand() {
        let first = AwakeMoment::now();
        let inner = AwakeInstant::now();
        assert!(inner >= first.0, "the same clock");
        let later = first.after(Duration::from_secs(2));
        assert_eq!(later.since(first), Duration::from_secs(2));
        assert_eq!(first.since(later), Duration::ZERO);
        assert!(later > first);
        assert_eq!(first.after(Duration::from_nanos(150)).since(first), Duration::from_nanos(100), "100 ns units");
        assert_eq!(first.after(Duration::MAX).0.ticks, u64::MAX);
        assert!(first.elapsed() < Duration::from_secs(30));
    }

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
    fn the_time_suspended_is_read_and_does_not_grow_while_awake() {
        // Read-only calls of Windows; nobody sleeps the machine in a test.
        let first = suspended_ticks();
        std::thread::sleep(Duration::from_millis(20));
        let second = suspended_ticks();
        // A few units of jitter between the two reads, no more than a
        // tenth of a second either way.
        assert!(second.abs_diff(first) < 1_000_000, "{first} then {second}");
    }

    #[test]
    fn differences_are_in_units_of_100_nanoseconds() {
        let (a, b) = (AwakeInstant { ticks: 10_000_000 }, AwakeInstant { ticks: 25_000_000 });
        assert_eq!(b.since(a), Duration::from_millis(1_500));
        assert_eq!(AwakeInstant { ticks: u64::MAX }.since(AwakeInstant { ticks: 0 }).as_nanos(), u64::MAX as u128);
    }
}

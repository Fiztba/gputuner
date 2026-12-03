//! The watch over the sampler of the engine in use.
//!
//! The sampler catches a pass that panics and tries the next one at its
//! usual time; a pass stuck in a driver call never returns. Either way no
//! pass completes any more. The watchdog notices from the accept loop's
//! tick, logs it, and makes the service stop with exit code 5, so that
//! Windows restarts it ("Watchdog" in `docs/ARCHITECTURE.md`).
//!
//! The watchdog judges the sampler only against time in which the watchdog
//! itself was running (brief P48-V, finding 2). Both are measured on the
//! clock that stands still while the machine sleeps ([`AwakeMoment`]), but
//! under Modern Standby the process can be held off for long stretches
//! while that clock, possibly, runs on: the sampler, held off just as long,
//! has had no chance to make its next pass. So when the watchdog's own last
//! look is older than [`HELD_OFF_AFTER`], it was held off too: the
//! sampler's allowance starts again from that tick, and nothing is judged
//! in it.

use std::sync::Arc;
use std::time::Duration;

use gt_engine::{AwakeMoment, Engine};

use crate::exit::ServiceExit;
use crate::log;
use crate::slot::EngineSlot;
use crate::stop::Stop;

/// The sampler counts as stalled after this long without a completed pass,
/// or after ten intervals when that is longer.
pub const STALL_FLOOR: Duration = Duration::from_secs(30);
/// How often the watchdog looks at the sampler.
const WATCH_EVERY: Duration = Duration::from_secs(1);
/// How old the watchdog's own last look may be, on the awake clock, before
/// the watchdog counts as held off itself: five of its ticks. A machine so
/// busy that the accept loop's thread is late by a second or two is still
/// judged as before; a stretch long enough to make a sampler that was fine
/// look stalled (most of the 30 s) is far beyond it.
pub const HELD_OFF_AFTER: Duration = Duration::from_secs(5);

/// How long the sampler may go without completing a pass before it counts
/// as stalled: `floor` (30 s in the service), or ten sampling intervals when
/// that is longer. Pure.
pub fn stall_limit(interval_ms: u64, floor: Duration) -> Duration {
    floor.max(Duration::from_millis(interval_ms.saturating_mul(10)))
}

/// Whether a sampler whose last pass completed `age` ago has stalled. Pure.
pub fn is_stalled(age: Duration, interval_ms: u64, floor: Duration) -> bool {
    age > stall_limit(interval_ms, floor)
}

/// Watches the sampler of the engine in use from the accept loop's tick.
pub struct Watchdog {
    /// The shortest time without a completed pass that counts as a stall.
    floor: Duration,
    /// When the sampler was last looked at, on the awake clock.
    checked: AwakeMoment,
    /// The tick after the watchdog's newest stretch of being held off: the
    /// sampler is not judged by time before it.
    allowance_from: Option<AwakeMoment>,
    /// The engine last looked at, as its address: a streak belongs to one.
    engine: usize,
    /// Whether the sampler's newest passes panicked.
    in_streak: bool,
}

impl Watchdog {
    /// A watchdog that has seen nothing yet. `floor` is the shortest time
    /// without a completed pass that counts as a stall; the service uses
    /// [`STALL_FLOOR`].
    pub fn new(floor: Duration) -> Self {
        Self { floor, checked: AwakeMoment::now(), allowance_from: None, engine: 0, in_streak: false }
    }

    /// Looks at the sampler, at most once a second. Logs once when its
    /// passes begin to panic and once when they complete again. When no
    /// pass has completed for too long ([`stall_limit`]) the service is
    /// told to stop with exit code 5. Never blocks on a backend: it only
    /// reads what the sampler last noted.
    pub fn check(&mut self, slot: &EngineSlot, stop: &Stop) {
        self.check_at(AwakeMoment::now(), slot, stop, Engine::last_pass_age);
    }

    /// [`Watchdog::check`] at the moment `now` of the awake clock, with the
    /// age of the sampler's last pass read by `pass_age` (the engine's own
    /// in the service; a test's on a clock it moves).
    fn check_at(
        &mut self,
        now: AwakeMoment,
        slot: &EngineSlot,
        stop: &Stop,
        pass_age: impl Fn(&Engine) -> Option<Duration>,
    ) {
        let since_last = now.since(self.checked);
        if since_last < WATCH_EVERY {
            return;
        }
        self.checked = now;
        // Held off itself: the sampler's allowance starts again from now.
        let held_off = (since_last > HELD_OFF_AFTER).then_some(since_last);
        if held_off.is_some() {
            self.allowance_from = Some(now);
        }
        let Some(engine) = slot.get() else { return };
        let address = Arc::as_ptr(&engine) as usize;
        if address != self.engine {
            self.engine = address;
            self.in_streak = false;
        }
        let panics = engine.sampler_panics();
        let panicking = panics.consecutive > 0;
        if panicking && !self.in_streak {
            log::line(&format!(
                "a sampling pass panicked ({}); the next pass runs at its usual time",
                panics.newest.as_deref().unwrap_or("no message")
            ));
        } else if !panicking && self.in_streak {
            log::line(&format!(
                "sampling passes complete again; {} have panicked since the engine started",
                panics.total
            ));
        }
        self.in_streak = panicking;
        if stop.is_set() {
            return;
        }
        let interval_ms = engine.sampler_config().interval_ms();
        let limit = stall_limit(interval_ms, self.floor);
        if let Some(gap) = held_off {
            // Once per stretch: the next tick is a second later.
            log::line(&format!(
                "the watchdog had not run for {} s, so the sampler's allowance of {} s starts \
                 again from now",
                gap.as_secs(),
                limit.as_secs()
            ));
            return;
        }
        let age = pass_age(&engine).map(|age| self.allowed_age(now, age));
        if let Some(age) = age.filter(|age| is_stalled(*age, interval_ms, self.floor)) {
            stop.fail(
                ServiceExit::SamplerStalled,
                format!(
                    "sampler stalled: no sampling pass has completed for {} s (the limit is {} s)",
                    age.as_secs(),
                    limit.as_secs()
                ),
            );
        }
    }

    /// The age the sampler is judged by at `now`, when its last pass
    /// completed `age` ago: no more than the time since its allowance began
    /// again, after the watchdog was held off itself. Pure.
    fn allowed_age(&self, now: AwakeMoment, age: Duration) -> Duration {
        self.allowance_from.map_or(age, |from| age.min(now.since(from)))
    }
}

#[cfg(test)]
mod tests;

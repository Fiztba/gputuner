//! The watch over the sampler of the engine in use.
//!
//! The sampler catches a pass that panics and tries the next one at its
//! usual time; a pass stuck in a driver call never returns. Either way no
//! pass completes any more. The watchdog notices from the accept loop's
//! tick, logs it, and makes the service stop with exit code 5, so that
//! Windows restarts it ("Watchdog" in `docs/ARCHITECTURE.md`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::exit::ServiceExit;
use crate::log;
use crate::slot::EngineSlot;
use crate::stop::Stop;

/// The sampler counts as stalled after this long without a completed pass,
/// or after ten intervals when that is longer.
pub const STALL_FLOOR: Duration = Duration::from_secs(30);
/// How often the watchdog looks at the sampler.
const WATCH_EVERY: Duration = Duration::from_secs(1);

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
    /// When the sampler was last looked at.
    checked: Instant,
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
        Self { floor, checked: Instant::now(), engine: 0, in_streak: false }
    }

    /// Looks at the sampler, at most once a second. Logs once when its
    /// passes begin to panic and once when they complete again. When no
    /// pass has completed for too long ([`stall_limit`]) the service is
    /// told to stop with exit code 5. Never blocks on a backend: it only
    /// reads what the sampler last noted.
    pub fn check(&mut self, slot: &EngineSlot, stop: &Stop) {
        if self.checked.elapsed() < WATCH_EVERY {
            return;
        }
        self.checked = Instant::now();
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
        let stalled = |age: &Duration| is_stalled(*age, interval_ms, self.floor);
        if let Some(age) = engine.last_pass_age().filter(stalled) {
            stop.fail(
                ServiceExit::SamplerStalled,
                format!(
                    "sampler stalled: no sampling pass has completed for {} s (the limit is {} s)",
                    age.as_secs(),
                    stall_limit(interval_ms, self.floor).as_secs()
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests;

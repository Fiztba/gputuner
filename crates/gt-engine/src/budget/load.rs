//! The load a calibration makes: every logical processor kept busy, by
//! threads in the service's own process at the lowest priority Windows has
//! (`docs/ARCHITECTURE.md`, "The calibration", choice 1).
//!
//! It is reached through a seam, [`CalibrationLoad`], so that tests give a
//! fake that only counts. The real one, [`ThreadLoad`], is given to an
//! engine only by the installed service; no test starts it.

use std::hint::black_box;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::kernel::LoadWork;

/// How long a start waits for each thread to say that its priority is
/// lowered, and a stop for the threads to end, before it gives up on them.
const THREAD_WAIT: Duration = Duration::from_secs(2);

/// How many rounds of the kernel a thread runs between two looks at its
/// stop flag: well under a millisecond of work.
const KERNEL_ROUNDS: u32 = 2_000;

/// The name the load's threads carry.
pub const LOAD_THREAD_NAME: &str = "gt-calibration-load";

/// Whether a load started at `started_ms` and told to stop by itself after
/// `limit_ms` has ended at `now_ms`, all in milliseconds of a clock that
/// never goes back. Pure: what each thread of [`ThreadLoad`] asks between
/// two rounds of its work, and what a calibration asks of the load it
/// started ([`super::run::Run`]), so that both decide alike.
pub fn load_over(started_ms: u64, limit_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(started_ms) >= limit_ms
}

/// A load on every logical processor, started and stopped by a calibration.
pub trait CalibrationLoad: Send + Sync {
    /// **Keeps every logical processor busy** from now until
    /// [`CalibrationLoad::stop`], or until `limit` has passed since this
    /// start by the clock that never goes back ([`Instant`]), whichever
    /// comes first: the load's own end, which holds even while nothing
    /// watches the calibration. A load that runs already goes on, with the
    /// end it was given. `Err` is a sentence that says why it could not be
    /// started; nothing then runs.
    fn start(&self, limit: Duration) -> Result<(), String>;

    /// Stops the load; nothing when none runs.
    fn stop(&self);
}

/// The threads of a load that runs.
struct Spun {
    halt: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Spun {
    /// Whether every thread has ended: by its own deadline, or told to.
    fn ended(&self) -> bool {
        self.threads.iter().all(JoinHandle::is_finished)
    }

    /// Tells every thread to end, and waits for them a little; a thread
    /// that has not ended by then is let go of, and ends when it is next
    /// given a processor.
    fn halt(self) {
        self.halt.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + THREAD_WAIT;
        while Instant::now() < deadline && !self.threads.iter().all(JoinHandle::is_finished) {
            thread::sleep(Duration::from_millis(5));
        }
        for thread in self.threads.into_iter().filter(JoinHandle::is_finished) {
            // It has ended, so this returns at once.
            let _ = thread.join();
        }
    }
}

/// The real load: one thread per logical processor, each at the lowest
/// thread priority Windows has and exempted from power throttling (so that
/// Windows runs it on every kind of core), running the load's work
/// ([`LoadWork`]) until it is told to stop.
/// **It keeps every core busy** while it runs: only the installed service's
/// engine is given it.
#[derive(Default)]
pub struct ThreadLoad {
    running: Mutex<Option<Spun>>,
}

impl ThreadLoad {
    /// A load that does not run yet.
    pub fn new() -> Self {
        Self::default()
    }
}

/// What one thread of the load does: lower its own priority, say that
/// Windows is not to throttle it (without that, Windows may keep a
/// service's busy threads on the efficient cores only), say how that went,
/// and then run the work until `halt` is set or `limit_ms` has passed since
/// `started` ([`load_over`]), whichever comes first. A thread whose priority
/// could not be lowered, or that could not be exempted, makes no load.
fn spin(
    seed: u64,
    halt: &AtomicBool,
    started: Instant,
    limit_ms: u64,
    ready: &mpsc::Sender<Result<(), String>>,
) {
    let lowered = gt_platform::thread_priority::set_current_thread_lowest()
        .and_then(|()| gt_platform::thread_priority::set_current_thread_not_throttled());
    let ok = lowered.is_ok();
    let _ = ready.send(lowered);
    if !ok {
        return;
    }
    let mut work = LoadWork::new(seed);
    let mut sum = 0u64;
    // The deadline is looked at between two rounds of the work (well under
    // a millisecond), as the stop flag is: one look at the clock each.
    let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    while !halt.load(Ordering::Relaxed) && !load_over(0, limit_ms, elapsed_ms()) {
        sum ^= work.run(KERNEL_ROUNDS);
    }
    // The work is used: its sum goes where the compiler cannot see it end.
    black_box(sum);
}

impl CalibrationLoad for ThreadLoad {
    fn start(&self, limit: Duration) -> Result<(), String> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        match running.as_ref() {
            Some(spun) if !spun.ended() => return Ok(()),
            // A load that ended by its own deadline is let go of, and a new
            // one is started.
            Some(_) => {
                if let Some(spun) = running.take() {
                    spun.halt();
                }
            }
            None => {}
        }
        let count = thread::available_parallelism().map_or(1, NonZeroUsize::get);
        let halt = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let mut spun = Spun { halt: Arc::clone(&halt), threads: Vec::with_capacity(count) };
        // One start for every thread: they all end at the same moment.
        let begun = Instant::now();
        let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        for index in 0..count {
            let (halt, ready) = (Arc::clone(&halt), ready_tx.clone());
            let seed = index as u64;
            let started = thread::Builder::new()
                .name(LOAD_THREAD_NAME.into())
                .spawn(move || spin(seed, &halt, begun, limit_ms, &ready));
            match started {
                Ok(thread) => spun.threads.push(thread),
                Err(error) => {
                    spun.halt();
                    return Err(format!("a thread of the load could not be started: {error}"));
                }
            }
        }
        drop(ready_tx);
        for _ in 0..count {
            let failed = match ready_rx.recv_timeout(THREAD_WAIT) {
                Ok(Ok(())) => None,
                Ok(Err(why)) => Some(why),
                Err(_) => Some("a thread of the load did not begin in time".to_owned()),
            };
            if let Some(why) = failed {
                spun.halt();
                return Err(why);
            }
        }
        *running = Some(spun);
        Ok(())
    }

    fn stop(&self) {
        let spun = self.running.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(spun) = spun {
            spun.halt();
        }
    }
}

impl Drop for ThreadLoad {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::load_over;

    #[test]
    fn a_load_has_ended_once_its_limit_has_passed_since_its_start() {
        // Started at 5 s of the clock, told 252 s.
        let (started, limit) = (5_000, 252_000);
        assert!(!load_over(started, limit, started));
        assert!(!load_over(started, limit, started + limit - 1));
        assert!(load_over(started, limit, started + limit));
        // A clock that jumped far forward (a sleep it counted) ends it.
        assert!(load_over(started, limit, u64::MAX));
        // A "now" before the start (never, by this clock) is no time at all.
        assert!(!load_over(started, limit, 0));
        // A limit of nothing has ended at once.
        assert!(load_over(started, 0, started));
    }
}

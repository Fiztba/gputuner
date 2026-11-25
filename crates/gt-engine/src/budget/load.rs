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

use super::kernel::{Kernel, Lanes};

/// How long a start waits for each thread to say that its priority is
/// lowered, and a stop for the threads to end, before it gives up on them.
const THREAD_WAIT: Duration = Duration::from_secs(2);

/// How many rounds of the kernel a thread runs between two looks at its
/// stop flag: well under a millisecond of work.
const KERNEL_ROUNDS: u32 = 200;

/// The name the load's threads carry.
pub const LOAD_THREAD_NAME: &str = "gt-calibration-load";

/// A load on every logical processor, started and stopped by a calibration.
pub trait CalibrationLoad: Send + Sync {
    /// **Keeps every logical processor busy** from now until
    /// [`CalibrationLoad::stop`]. A load that runs already goes on. `Err` is
    /// a sentence that says why it could not be started; nothing then runs.
    fn start(&self) -> Result<(), String>;

    /// Stops the load; nothing when none runs.
    fn stop(&self);
}

/// The threads of a load that runs.
struct Spun {
    halt: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Spun {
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
/// Windows runs it on every kind of core), running the widest kernel the
/// processor offers ([`Kernel`]) until it is told to stop.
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
/// and then run `kernel` until `halt` is set. A thread whose priority could
/// not be lowered, or that could not be exempted, makes no load.
fn spin(seed: u64, kernel: Kernel, halt: &AtomicBool, ready: &mpsc::Sender<Result<(), String>>) {
    let lowered = gt_platform::thread_priority::set_current_thread_lowest()
        .and_then(|()| gt_platform::thread_priority::set_current_thread_not_throttled());
    let ok = lowered.is_ok();
    let _ = ready.send(lowered);
    if !ok {
        return;
    }
    let mut lanes = Lanes::new(seed);
    let mut sum = 0.0;
    while !halt.load(Ordering::Relaxed) {
        sum += kernel.run(&mut lanes, KERNEL_ROUNDS);
    }
    // The work is used: its sum goes where the compiler cannot see it end.
    black_box(sum);
}

impl CalibrationLoad for ThreadLoad {
    fn start(&self) -> Result<(), String> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if running.is_some() {
            return Ok(());
        }
        let count = thread::available_parallelism().map_or(1, NonZeroUsize::get);
        let halt = Arc::new(AtomicBool::new(false));
        let kernel = Kernel::widest();
        let (ready_tx, ready_rx) = mpsc::channel();
        let mut spun = Spun { halt: Arc::clone(&halt), threads: Vec::with_capacity(count) };
        for index in 0..count {
            let (halt, ready) = (Arc::clone(&halt), ready_tx.clone());
            let seed = index as u64;
            let started = thread::Builder::new()
                .name(LOAD_THREAD_NAME.into())
                .spawn(move || spin(seed, kernel, &halt, &ready));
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

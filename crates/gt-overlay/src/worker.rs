//! The thread that talks to the service, so that the window never waits
//! for it. The window says which program it is about; the thread leaves the
//! newest readings where the window finds them.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use gt_platform::processor_busy::ProcessorBusy;

use crate::follow::{Ask, Follow, Now, Refusal};
use crate::view::{Layout, Readings};

/// How often the service is asked.
const EVERY: Duration = Duration::from_millis(250);
/// How long it is left alone after the connection failed.
const AGAIN_AFTER: Duration = Duration::from_secs(2);
/// How long the readings of a program are kept that nobody asks about.
const KEPT_FOR: Duration = Duration::from_secs(10);
/// Readings older than this are not shown as if they were now.
const STALE: Duration = Duration::from_secs(4);

/// What the window wants to know about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    /// The program.
    pub pid: u32,
    /// What is shown of it.
    pub layout: Layout,
}

/// What the thread found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The program it is about.
    pub pid: u32,
    /// When.
    at: Instant,
    /// The readings.
    pub readings: Readings,
    /// Why there are no frame times.
    pub no_frames: Option<String>,
    /// The service answers.
    pub connected: bool,
}

#[cfg(test)]
impl Found {
    /// Just found, by a service that answers.
    pub fn of(pid: u32, readings: Readings) -> Self {
        Self { pid, at: Instant::now(), readings, no_frames: None, connected: true }
    }
}

#[derive(Default)]
struct Shared {
    want: Mutex<Option<Want>>,
    changed: Condvar,
    found: Mutex<Option<Found>>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing is left half done under these locks.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The thread, from the window's side.
pub struct Worker {
    shared: Arc<Shared>,
}

impl Worker {
    /// Starts it. `connect` opens a connection to the service, or not. The
    /// thread ends with the program.
    pub fn start<S: Ask>(connect: impl FnMut() -> Option<S> + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        std::thread::spawn(move || work(&theirs, connect));
        Self { shared }
    }

    /// Says what is wanted from now on.
    pub fn want(&self, want: Option<Want>) {
        let mut held = held(&self.shared.want);
        if *held != want {
            *held = want;
            self.shared.changed.notify_one();
        }
    }

    /// The newest readings of program `pid`. Old ones say that the service
    /// does not answer.
    pub fn found(&self, pid: u32) -> Option<Found> {
        let mut found = held(&self.shared.found).clone().filter(|found| found.pid == pid)?;
        if found.at.elapsed() > STALE {
            (found.readings, found.connected) = (Readings::default(), false);
        }
        Some(found)
    }
}

fn work<S: Ask>(shared: &Shared, mut connect: impl FnMut() -> Option<S>) {
    let mut service: Option<S> = None;
    let mut follow: Option<Follow> = None;
    let mut cpu: Option<ProcessorBusy> = None;
    let mut wait = Duration::ZERO;
    loop {
        // Waits for the next look, or for another program at once.
        let want = {
            let held = held(&shared.want);
            let before = *held;
            let kept = if before.is_some() { wait } else { KEPT_FOR };
            let changed = |want: &mut Option<Want>| *want == before;
            let (mut held, _) = shared
                .changed
                .wait_timeout_while(held, kept, changed)
                .unwrap_or_else(PoisonError::into_inner);
            if held.is_none() && before.is_none() {
                // Nobody has asked for a while: the connection is given
                // back, and nothing is done until somebody does.
                (service, follow, cpu) = (None, None, None);
                while held.is_none() {
                    held = shared.changed.wait(held).unwrap_or_else(PoisonError::into_inner);
                }
            }
            *held
        };
        let Some(want) = want else { continue };
        let follow = match &mut follow {
            Some(known) if known.pid == want.pid => known,
            other => other.insert(Follow::new(want.pid)),
        };
        if service.is_none() {
            service = connect();
        }
        if cpu.is_none() {
            // The first reading only says where the second begins.
            cpu = ProcessorBusy::open().ok();
            let _ = cpu.as_mut().map(ProcessorBusy::busy_percent);
        }
        let found = look(service.as_mut(), follow, want, cpu.as_mut());
        (service, wait) = match found.connected {
            true => (service, EVERY),
            false => (None, AGAIN_AFTER),
        };
        *held(&shared.found) = Some(found);
    }
}

fn look<S: Ask>(
    service: Option<&mut S>,
    follow: &mut Follow,
    want: Want,
    cpu: Option<&mut ProcessorBusy>,
) -> Found {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let unix_ms = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
    let now = Now { at: Instant::now(), unix_ms };
    let busy = || cpu.and_then(ProcessorBusy::busy_percent).map(|busy| busy.round() as u32);
    let readings = match service {
        Some(service) => follow.look(service, want.layout, now, busy),
        None => Err(Refusal::Gone),
    };
    Found {
        pid: want.pid,
        at: Instant::now(),
        connected: readings.is_ok(),
        no_frames: follow.no_frames().map(str::to_owned),
        readings: readings.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_ipc::{ErrorCode, Method};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Knows frame times and nothing else.
    struct Frames;
    impl Ask for Frames {
        fn ask(&mut self, method: Method, params: Value) -> Result<Value, Refusal> {
            match method {
                Method::GetFrames if params["pid"] == json!(13) => Err(Refusal::Gone),
                Method::GetFrames => Ok(json!({
                    "series": 1, "next": 1, "frames_us": [10_000, 10_000], "lost": 0,
                })),
                _ => Err(Refusal::Said(ErrorCode::Starting, "not yet".into())),
            }
        }
    }

    fn until<T>(mut ready: impl FnMut() -> Option<T>) -> T {
        for _ in 0..500 {
            if let Some(it) = ready() {
                return it;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("nothing after five seconds");
    }

    #[test]
    fn the_window_finds_the_readings_of_the_program_it_asked_about() {
        let connected = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&connected);
        let worker = Worker::start(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Some(Frames)
        });
        assert_eq!(worker.found(7), None);
        assert_eq!(connected.load(Ordering::SeqCst), 0, "no connection before it is needed");
        let want = |pid| Some(Want { pid, layout: Layout::Standard });
        worker.want(want(7));
        let found = until(|| worker.found(7));
        assert!(found.connected);
        assert_eq!(found.readings.fps.map(f64::round), Some(100.0));
        // Another one, at once and without a second connection.
        worker.want(want(8));
        until(|| worker.found(8));
        assert_eq!(worker.found(7), None);
        assert_eq!(connected.load(Ordering::SeqCst), 1);
        worker.want(None);
    }

    #[test]
    fn a_service_that_goes_away_is_said_so() {
        let worker = Worker::start(|| Some(Frames));
        worker.want(Some(Want { pid: 13, layout: Layout::Minimal }));
        let found = until(|| worker.found(13));
        assert!(!found.connected);
        assert_eq!(found.readings, Readings::default());

        let worker = Worker::start(|| None::<Frames>);
        worker.want(Some(Want { pid: 7, layout: Layout::Minimal }));
        assert!(!until(|| worker.found(7)).connected);
    }
}

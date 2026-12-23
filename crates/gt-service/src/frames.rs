//! Frame times of programs, for the clients that ask ("Milestone 5: the
//! overlay" in `docs/ARCHITECTURE.md`).
//!
//! Windows' event tracing runs only while somebody asks: the first question
//! starts a thread that keeps the trace, and the trace ends a few seconds
//! after the last. Each connection has one program at a time. Nothing of a
//! program nobody asked about is kept, and nothing is written anywhere.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use gt_core::frames::{NewFrames, Present, PresentLog};
use gt_platform::present_trace::{self, PresentTrace};

use crate::log;

/// How often what Windows holds back is asked for, and the clients that
/// left are looked for.
const EVERY: Duration = Duration::from_millis(250);
/// A client that has not asked for this long is not waited for.
const LEASE: Duration = Duration::from_secs(5);
/// How long after a trace that could not be started the next is tried.
const AGAIN: Duration = Duration::from_secs(30);

/// A trace that runs until it is dropped.
pub trait Running: Send {
    /// Has what was seen so far delivered.
    fn flush(&self);
    /// How many events were lost, or `None` when the trace has ended by
    /// itself.
    fn lost(&self) -> Option<u64>;
}

/// Takes every present.
pub type Sink = Box<dyn Fn(Present) + Send + Sync>;

/// Where presents come from: Windows, or a test.
pub trait Source: Send + Sync {
    /// Starts a trace. An error is the reason, in a sentence.
    fn start(&self, sink: Sink) -> Result<Box<dyn Running>, String>;
}

/// Windows' event tracing.
pub struct Windows;

impl Running for PresentTrace {
    fn flush(&self) {
        PresentTrace::flush(self);
    }

    fn lost(&self) -> Option<u64> {
        PresentTrace::lost(self)
    }
}

impl Source for Windows {
    fn start(&self, sink: Sink) -> Result<Box<dyn Running>, String> {
        match PresentTrace::start(present_trace::SESSION_NAME, sink) {
            Ok(trace) => Ok(Box::new(trace)),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Ends the trace of a service that did not come to end it itself. At the
/// start of the service.
pub fn end_left_behind() {
    if present_trace::end_left_behind(present_trace::SESSION_NAME) {
        log::line("frames: a trace left behind by an earlier run was ended");
    }
}

/// One connection's program.
struct Watch {
    client: u64,
    pid: u32,
    log: PresentLog,
    asked: Instant,
}

#[derive(Default)]
struct State {
    watches: Vec<Watch>,
    /// Whether the thread that keeps the trace lives.
    kept: bool,
    /// Why there is no trace, when it could not be started.
    failed: Option<String>,
    lost: u64,
    stopping: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    source: Box<dyn Source>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self, present: Present) {
        let mut state = self.state();
        for watch in state.watches.iter_mut().filter(|watch| watch.pid == present.pid) {
            watch.log.add(present.from, present.picture, present.at);
        }
    }

    /// Waits, and forgets the clients that stopped asking. Whether anybody
    /// is left.
    fn wait(&self, limit: Duration) -> bool {
        let state = self.state();
        let waited = self.wake.wait_timeout_while(state, limit, |state| {
            !state.stopping && !state.watches.is_empty()
        });
        let (mut state, _) = waited.unwrap_or_else(PoisonError::into_inner);
        state.watches.retain(|watch| watch.asked.elapsed() < LEASE);
        !state.stopping && !state.watches.is_empty()
    }
}

/// The life of the thread that keeps the trace.
fn keep(shared: &Arc<Shared>) {
    loop {
        let sink = Arc::clone(shared);
        match shared.source.start(Box::new(move |present| sink.take(present))) {
            Ok(trace) => {
                {
                    let mut state = shared.state();
                    (state.failed, state.lost) = (None, 0);
                }
                loop {
                    let wanted = shared.wait(EVERY);
                    trace.flush();
                    let Some(lost) = trace.lost() else { break };
                    shared.state().lost = lost;
                    if !wanted {
                        break;
                    }
                }
                // Ends it, before another can be started.
                drop(trace);
            }
            Err(why) => {
                static FAILED: log::Throttle = log::Throttle::new();
                FAILED.line(|| format!("frames: they cannot be measured: {why}"));
                shared.state().failed = Some(why);
                let since = Instant::now();
                while since.elapsed() < AGAIN && shared.wait(EVERY) {}
            }
        }
        let mut state = shared.state();
        if state.stopping || state.watches.is_empty() {
            state.kept = false;
            shared.wake.notify_all();
            return;
        }
    }
}

/// The frame times of every program a client asks about.
pub struct Frames(Arc<Shared>);

impl Frames {
    /// Nothing is measured until somebody asks.
    pub fn new(source: impl Source + 'static) -> Arc<Self> {
        let source = Box::new(source);
        let shared = Shared { state: Mutex::default(), wake: Condvar::new(), source };
        Arc::new(Self(Arc::new(shared)))
    }

    /// The frames of program `pid` since `after` of `series`, for the
    /// connection `client`, with the count of lost events. An error is the
    /// reason, in a sentence. The first question starts the measuring and
    /// so has no frames yet.
    pub fn ask(
        &self,
        client: u64,
        pid: u32,
        series: u32,
        after: u64,
    ) -> Result<(NewFrames, u64), String> {
        let mut state = self.0.state();
        if state.stopping {
            return Err("the service is stopping".to_owned());
        }
        let asked = Instant::now();
        let index = match state.watches.iter().position(|watch| watch.client == client) {
            Some(index) => index,
            None => {
                state.watches.push(Watch { client, pid, log: PresentLog::default(), asked });
                state.watches.len() - 1
            }
        };
        let watch = &mut state.watches[index];
        watch.asked = asked;
        if watch.pid != pid {
            (watch.pid, watch.log) = (pid, PresentLog::default());
        }
        let new = watch.log.since(series, after);
        if !state.kept {
            let shared = Arc::clone(&self.0);
            let thread = thread::Builder::new().name("gt-frames".into());
            thread.spawn(move || keep(&shared)).map_err(|e| format!("no thread for it: {e}"))?;
            state.kept = true;
        }
        match &state.failed {
            Some(why) => Err(why.clone()),
            None => Ok((new, state.lost)),
        }
    }

    /// The connection `client` has ended.
    pub fn leave(&self, client: u64) {
        let mut state = self.0.state();
        state.watches.retain(|watch| watch.client != client);
        if state.watches.is_empty() {
            self.0.wake.notify_all();
        }
    }

    /// Ends the trace for good and waits for it, at most `limit`.
    pub fn stop(&self, limit: Duration) {
        let mut state = self.0.state();
        state.stopping = true;
        self.0.wake.notify_all();
        let _ = self.0.wake.wait_timeout_while(state, limit, |state| state.kept);
    }
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;

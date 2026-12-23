//! Presents that a test makes by hand ([`HandFrames`]). Nothing is traced.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gt_core::frames::{Present, PresentFrom};

use crate::frames::{Running, Sink, Source};

/// The trace of a test: it gives what the test hands it, and counts how
/// often it was started and ended.
#[derive(Default)]
pub struct HandFrames {
    sink: Mutex<Option<Sink>>,
    /// Said instead of starting, when set.
    pub refuse: Mutex<Option<String>>,
    pub started: AtomicU32,
    pub ended: AtomicU32,
    pub lost: AtomicU64,
    /// Set by the test: another program ends the trace once.
    pub cut: AtomicU32,
}

impl HandFrames {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Whether a trace runs.
    pub fn runs(&self) -> bool {
        self.sink.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    /// `count` presents of `pid`, `every_us` apart, from `from_us` on.
    pub fn present(&self, pid: u32, from_us: u64, every_us: u64, count: u64) {
        let sink = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
        let sink = sink.as_ref().expect("no trace runs");
        for i in 0..count {
            let at = (from_us + i * every_us) * 10;
            sink(Present { pid, from: PresentFrom::Kernel, picture: 1, at });
        }
    }
}

struct Hand(Arc<HandFrames>);

impl Running for Hand {
    fn flush(&self) {}

    fn lost(&self) -> Option<u64> {
        let cut = self.0.cut.swap(0, Ordering::SeqCst) > 0;
        (!cut).then(|| self.0.lost.load(Ordering::SeqCst))
    }
}

impl Drop for Hand {
    fn drop(&mut self) {
        *self.0.sink.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.0.ended.fetch_add(1, Ordering::SeqCst);
    }
}

impl Source for Arc<HandFrames> {
    fn start(&self, sink: Sink) -> Result<Box<dyn Running>, String> {
        if let Some(why) = self.refuse.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            return Err(why);
        }
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink);
        self.started.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Hand(Arc::clone(self))))
    }
}

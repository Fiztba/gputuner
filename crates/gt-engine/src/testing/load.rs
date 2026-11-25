//! A calibration's load that makes none: it only says whether it runs and
//! counts its starts and stops. Nothing here keeps a core busy.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::budget::CalibrationLoad;

/// A load whose starts a test can make fail, and that it can look at:
/// whether it "runs", and every start and stop in order. Clones share one
/// state, so a test keeps one to look at.
#[derive(Clone, Default)]
pub struct FakeLoad {
    state: Arc<Mutex<LoadState>>,
}

#[derive(Default)]
struct LoadState {
    running: bool,
    refuse: Option<String>,
    starts: u32,
    stops: u32,
}

impl FakeLoad {
    /// A load that starts whenever it is asked.
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, LoadState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes later starts fail for `reason`, or succeed with `None`.
    pub fn refuse(&self, reason: Option<&str>) {
        self.state().refuse = reason.map(str::to_owned);
    }

    /// Whether it "runs" now.
    pub fn running(&self) -> bool {
        self.state().running
    }

    /// How many starts succeeded.
    pub fn starts(&self) -> u32 {
        self.state().starts
    }

    /// How many stops were asked for.
    pub fn stops(&self) -> u32 {
        self.state().stops
    }
}

impl CalibrationLoad for FakeLoad {
    fn start(&self) -> Result<(), String> {
        let mut state = self.state();
        if let Some(reason) = &state.refuse {
            return Err(reason.clone());
        }
        state.running = true;
        state.starts += 1;
        Ok(())
    }

    fn stop(&self) {
        let mut state = self.state();
        state.running = false;
        state.stops += 1;
    }
}

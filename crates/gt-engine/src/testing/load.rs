//! A calibration's load that makes none: it only says whether it runs and
//! counts its starts and stops. Nothing here keeps a core busy.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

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
    limit: Option<Duration>,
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

    /// The end the newest successful start was told: how long after it the
    /// load would stop by itself. `None` before any. It counts nothing down
    /// itself.
    pub fn limit(&self) -> Option<Duration> {
        self.state().limit
    }
}

impl CalibrationLoad for FakeLoad {
    fn start(&self, limit: Duration) -> Result<(), String> {
        let mut state = self.state();
        if let Some(reason) = &state.refuse {
            return Err(reason.clone());
        }
        state.running = true;
        state.starts += 1;
        state.limit = Some(limit);
        Ok(())
    }

    fn stop(&self) {
        let mut state = self.state();
        state.running = false;
        state.stops += 1;
    }
}

/// A meter of how busy the processors are whose readings a test chooses
/// and can change while a calibration runs, or that cannot be opened. Every
/// meter a [`super::FakeSystem`] opens with it reads what it says at that
/// moment (the first reading after opening too). Reads nothing real.
#[derive(Clone, Default)]
pub struct FakeBusy {
    state: Arc<Mutex<BusyState>>,
}

#[derive(Default)]
struct BusyState {
    percent: Option<f64>,
    open_error: Option<String>,
    opens: u32,
}

impl FakeBusy {
    /// A meter that reads `percent` (`None`: every reading fails).
    pub fn reading(percent: Option<f64>) -> Self {
        let busy = Self::default();
        busy.set(percent);
        busy
    }

    /// A meter that cannot be opened, for `reason`.
    pub fn unopenable(reason: &str) -> Self {
        let busy = Self::default();
        busy.state().open_error = Some(reason.to_owned());
        busy
    }

    fn state(&self) -> MutexGuard<'_, BusyState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what later readings give.
    pub fn set(&self, percent: Option<f64>) {
        self.state().percent = percent;
    }

    /// How many meters were opened.
    pub fn opens(&self) -> u32 {
        self.state().opens
    }

    pub(crate) fn open(&self) -> Result<Box<dyn crate::budget::BusyMeter>, String> {
        let mut state = self.state();
        if let Some(reason) = &state.open_error {
            return Err(reason.clone());
        }
        state.opens += 1;
        Ok(Box::new(OpenFakeBusy(self.clone())))
    }
}

struct OpenFakeBusy(FakeBusy);

impl crate::budget::BusyMeter for OpenFakeBusy {
    fn busy_percent(&mut self) -> Option<f64> {
        self.0.state().percent
    }
}

//! A reader of the battery's voltage for [`super::FakeSystem`]. Nothing here
//! touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::sampler::VoltageMeter;

/// A reader of the battery's voltage whose readings a test chooses and can
/// change while the sampler runs. It counts its openings.
#[derive(Clone, Default)]
pub struct FakeVoltageMeter {
    state: Arc<Mutex<FakeVoltageState>>,
}

#[derive(Default)]
struct FakeVoltageState {
    reading: Option<u32>,
    open_error: Option<String>,
    opens: u32,
}

impl FakeVoltageMeter {
    /// A reader that opens and reads `mv` (`None`: every reading fails).
    pub fn reading(mv: Option<u32>) -> Self {
        let meter = Self::default();
        meter.set_reading(mv);
        meter
    }

    /// A reader that cannot be opened, for `reason`.
    pub fn unopenable(reason: &str) -> Self {
        let meter = Self::default();
        meter.set_open_error(Some(reason));
        meter
    }

    fn state(&self) -> MutexGuard<'_, FakeVoltageState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what later readings give.
    pub fn set_reading(&self, mv: Option<u32>) {
        self.state().reading = mv;
    }

    /// Makes later openings fail for `reason`, or succeed with `None`.
    pub fn set_open_error(&self, reason: Option<&str>) {
        self.state().open_error = reason.map(str::to_owned);
    }

    /// How many times a reader was opened (failed attempts not counted).
    pub fn opens(&self) -> u32 {
        self.state().opens
    }

    pub(super) fn open(&self) -> Result<Box<dyn VoltageMeter>, String> {
        let mut state = self.state();
        if let Some(reason) = &state.open_error {
            return Err(reason.clone());
        }
        state.opens += 1;
        Ok(Box::new(OpenFakeVoltage(self.clone())))
    }
}

struct OpenFakeVoltage(FakeVoltageMeter);

impl VoltageMeter for OpenFakeVoltage {
    fn voltage_mv(&mut self) -> Option<u32> {
        self.0.state().reading
    }
}

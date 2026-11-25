//! A meter of the CPU package's draw for [`super::FakeSystem`]. Nothing
//! here touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::sampler::CpuMeter;

/// A meter of the CPU package's draw whose readings a test chooses and can
/// change while the sampler runs. Every meter a [`FakeSystem`] opens with it
/// reads what it says at that moment. It counts its openings and readings.
#[derive(Clone, Default)]
pub struct FakeCpuMeter {
    state: Arc<Mutex<FakeCpuState>>,
}

#[derive(Default)]
struct FakeCpuState {
    reading: Option<u32>,
    open_error: Option<String>,
    opens: u32,
    reads: u32,
}

impl FakeCpuMeter {
    /// A meter that opens and reads `mw` (`None`: every reading fails).
    pub fn reading(mw: Option<u32>) -> Self {
        let meter = Self::default();
        meter.set_reading(mw);
        meter
    }

    /// A meter that cannot be opened, for `reason`.
    pub fn unopenable(reason: &str) -> Self {
        let meter = Self::default();
        meter.set_open_error(Some(reason));
        meter
    }

    fn state(&self) -> MutexGuard<'_, FakeCpuState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what later readings give.
    pub fn set_reading(&self, mw: Option<u32>) {
        self.state().reading = mw;
    }

    /// Makes later openings fail for `reason`, or succeed with `None`.
    pub fn set_open_error(&self, reason: Option<&str>) {
        self.state().open_error = reason.map(str::to_owned);
    }

    /// How many times a meter was opened (failed attempts not counted).
    pub fn opens(&self) -> u32 {
        self.state().opens
    }

    /// How many readings were asked of an open meter.
    pub fn reads(&self) -> u32 {
        self.state().reads
    }

    pub(super) fn open(&self) -> Result<Box<dyn CpuMeter>, String> {
        let mut state = self.state();
        if let Some(reason) = &state.open_error {
            return Err(reason.clone());
        }
        state.opens += 1;
        Ok(Box::new(OpenFakeCpuMeter(self.clone())))
    }
}

struct OpenFakeCpuMeter(FakeCpuMeter);

impl CpuMeter for OpenFakeCpuMeter {
    fn package_power_mw(&mut self) -> Option<u32> {
        let mut state = self.0.state();
        state.reads += 1;
        state.reading
    }
}

//! The engine's calls for the adapter power budget's numbers and their
//! calibration: the state, start, cancel, the reserve a user enters, the
//! sampler's passes, the tick and the stop.
//!
//! These are thin: each hands the engine's data folder, cap, load, meter,
//! clock and Safe Mode to [`crate::budget`], where the rules are. A
//! calibration **keeps every core busy** only through the load the engine
//! was given ([`Engine::use_calibration_load`]), and **writes the power
//! plan** only through the cap's own control and the plan the engine was
//! given ([`Engine::use_power_plan`]).

use std::sync::Arc;

use gt_core::budget::{BudgetState, CalibrationStep};

use super::Engine;
use crate::budget::{self, BudgetChange, BudgetError, CalibrationLoad};
use crate::sampler::SampleEvent;

impl Engine {
    /// Gives the engine the load a calibration makes. Until it is given
    /// one, every calibration is refused and no core is kept busy. The
    /// installed service gives its engines [`crate::ThreadLoad`], which
    /// **keeps every core busy** while a calibration needs it; tests give a
    /// fake.
    pub fn use_calibration_load(&mut self, load: Arc<dyn CalibrationLoad>) {
        self.calibration_load = Some(load);
    }

    /// Gives the engine the clock a calibration counts its seconds by, in
    /// milliseconds since 1970, in place of the machine's. For tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn use_calibration_clock(&mut self, clock: Arc<dyn Fn() -> u64 + Send + Sync>) {
        self.calibration_clock = clock;
    }

    fn budget_ctx(&self) -> budget::Ctx<'_> {
        budget::Ctx {
            cap: self.cap_ctx(),
            caps: &self.tuning.cpu_cap,
            load: self.calibration_load.as_ref(),
            system: self.system_source.as_ref(),
            meter: self.sampler.cpu_power(),
            now_ms: (self.calibration_clock)(),
            rating_mw: self.settings().adapter_rating_mw,
            gpu_count: self.gpus.len(),
        }
    }

    /// The adapter power budget's numbers as clients see them: the adapter
    /// rating from the machine's settings, the system reserve and the CPU
    /// minimum from the numbers' file, the calibration under way and how
    /// the newest one ended. From memory: reads nothing.
    pub fn budget_state(&self) -> BudgetState {
        self.tuning.budget.state(&self.budget_ctx())
    }

    /// Whether a calibration is under way. From memory.
    pub fn calibration_under_way(&self) -> bool {
        self.tuning.budget.under_way()
    }

    /// Starts a calibration of `step` for the client `who`.
    ///
    /// Refused, with nothing changed and a sentence that says what to do:
    /// while one is under way ([`BudgetError::Underway`]); in Safe Mode, for
    /// an engine with no data folder it writes or no load, with a numbers'
    /// file that cannot be read, and with no meter of the CPU package's
    /// draw ([`BudgetError::NotAvailable`]); before the first sample, and in
    /// the wrong power state: the CPU minimum off mains, the reserve off
    /// battery, with a battery whose rate cannot be read or shows no
    /// discharge, or that holds less than 30 % ([`BudgetError::WrongState`]);
    /// for the CPU minimum also with the cap unavailable
    /// ([`BudgetError::NotAvailable`]) and with a cap of this app's applied
    /// by hand ([`BudgetError::CapApplied`]).
    ///
    /// The CPU minimum **keeps every core busy** from now on; after five
    /// seconds the sampler's passes have the cap set to its floor, which
    /// **writes the power plan**. The reserve begins idle. Published as
    /// [`crate::EngineEvent::Budget`].
    pub fn start_calibration(
        &self,
        step: CalibrationStep,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.start(&self.budget_ctx(), step, who)
    }

    /// Cancels the calibration under way, for the client `who`: the load is
    /// stopped, a cap it set is taken away (**which writes the power
    /// plan**), and the outcome says it was cancelled; nothing is stored.
    /// With none under way it changes nothing and answers the state.
    pub fn cancel_calibration(&self, who: &str) -> BudgetChange {
        self.tuning.budget.cancel(&self.budget_ctx(), who)
    }

    /// Stores a system reserve the user enters, in milliwatts, with the
    /// origin `entered` (a measured one's two figures are kept beside it),
    /// or forgets the reserve with `None`, for the client `who`. Writes the
    /// numbers' file and nothing else. Refused while a calibration runs
    /// ([`BudgetError::Underway`]), outside the bounds
    /// ([`BudgetError::OutOfRange`]), and for an engine with no data folder
    /// it writes ([`BudgetError::NotAvailable`]).
    pub fn set_system_reserve(
        &self,
        mw: Option<u32>,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.set_reserve(&self.budget_ctx(), mw, who)
    }

    /// Hands a calibration one of the sampler's samples, in the order the
    /// sampler published them: each GPU's draw is noted, and each system
    /// sample makes, with them, one second's readings. A calibration under
    /// way may then set the cap (**which writes the power plan**), **start
    /// the load**, or end. Returns the lines for the log; with no
    /// calibration under way it only notes the sample.
    pub fn calibration_sample(&self, event: &SampleEvent) -> Vec<String> {
        match event {
            SampleEvent::Gpu { sample, .. } => {
                self.tuning.budget.gpu_sample(sample.power_mw);
                Vec::new()
            }
            // With none under way the sample is only noted, without asking
            // anything of the engine's parts.
            SampleEvent::System { sample } if !self.calibration_under_way() => {
                self.tuning.budget.note_system(sample);
                Vec::new()
            }
            SampleEvent::System { sample } => {
                self.tuning.budget.system_sample(&self.budget_ctx(), sample)
            }
        }
    }

    /// One look at a calibration under way without a sample: it ends when
    /// the readings it needs have been missing for ten seconds (no sample
    /// came at all), or when the cap it set is no longer its own. Either
    /// stops the load and may **write the power plan**. Returns the lines
    /// for the log; with none under way it reads nothing.
    pub fn calibration_tick(&self) -> Vec<String> {
        if !self.calibration_under_way() {
            return Vec::new();
        }
        self.tuning.budget.tick(&self.budget_ctx())
    }

    /// Ends the calibration under way for a stop of the service or a
    /// shutdown of Windows; `why` says which, in the words of the log ("for
    /// a stop of the service"). The load is stopped and a cap it set taken
    /// away (**which writes the power plan**) before anything else is put
    /// back. Returns the lines for the log.
    pub fn end_calibration(&self, why: &str) -> Vec<String> {
        self.tuning.budget.end_for_stop(&self.budget_ctx(), why)
    }
}

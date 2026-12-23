//! The engine's calls for the auto-tuner's search. Thin: the rules are in
//! [`crate::search`]. **Its steps write to hardware**: the value to try, and
//! at the end what was found, or what was applied before.

use gt_core::search::{SearchGoal, SearchState, SearchStep};
use gt_core::{GpuId, TelemetrySample};

use super::{Engine, EngineGpu};
use crate::search::{Around, Asked, SearchChange, SearchError};

/// From which use on another program disturbs a search, in percent.
const BUSY_PERCENT: u64 = 20;

/// How many of the newest samples say how busy the GPU is.
const BUSY_SAMPLES: usize = 10;

/// From how many samples on it is known that none of them says so.
const ENOUGH_SAMPLES: usize = 5;

impl Engine {
    /// The search under way, one that was cut short, and how the last one
    /// ended. From memory.
    pub fn search_state(&self) -> SearchState {
        self.tuning.search_state()
    }

    /// Whether a search is under way. From memory.
    pub fn search_under_way(&self) -> bool {
        self.tuning.search.under_way()
    }

    fn around(&self) -> Around {
        Around { boot_session: (self.boot_session)(), on_battery: self.on_battery() }
    }

    /// Begins a search on `gpu`, or with `resume` goes on with the one the
    /// machine went down under. Writes the search's record and nothing else:
    /// the client then asks for the first step
    /// ([`Engine::next_search_step`]), which writes to hardware.
    ///
    /// Refused, with a sentence that says what to do: as a test is
    /// ([`Engine::start_test`]), and where the curve cannot be written, while
    /// another program keeps the GPU busy, and while a limit above the
    /// factory maximum is applied.
    pub fn start_search(
        &self,
        gpu: &GpuId,
        goal: SearchGoal,
        load_version: &str,
        resume: bool,
    ) -> Result<(u64, SearchChange), SearchError> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu);
        let found = found.ok_or_else(|| SearchError::UnknownGpu(gpu.clone()))?;
        let around = self.around();
        let why_not = if self.is_closed() {
            Some(crate::ADAPTER_RESTARTING.to_owned())
        } else if around.on_battery {
            Some("a search needs the power adapter: plug it in and start again".to_owned())
        } else if self.calibration_under_way() {
            Some("a calibration of the adapter budget is under way; start the search after it".to_owned())
        } else if goal == SearchGoal::Quieter && self.power_is_not_read(gpu) {
            Some("how much power this GPU draws cannot be read, and that is what it would save".to_owned())
        } else {
            None
        };
        let disturbed = self.busy_with_something_else(gpu);
        let boot_session = around.boot_session;
        let asked = Asked { goal, load_version, resume, boot_session, why_not, disturbed };
        self.tuning.start_search(&self.tuning_home(), &self.tuning_target(found), &asked)
    }

    /// The newest samples of `gpu` from while it was read. One that is left
    /// alone has samples without a reading, which say nothing of what can be
    /// read.
    fn newest_read(&self, gpu: &GpuId) -> Vec<TelemetrySample> {
        let mut samples = self.history(gpu, None, BUSY_SAMPLES);
        samples.retain(|sample| sample.state.may_be_asked());
        samples
    }

    /// Whether it is known that the power `gpu` draws cannot be read. Of one
    /// that has been left alone it is not: the first comparison tells.
    fn power_is_not_read(&self, gpu: &GpuId) -> bool {
        let samples = self.newest_read(gpu);
        samples.len() >= ENOUGH_SAMPLES && samples.iter().all(|sample| sample.power_mw.is_none())
    }

    /// Why the use of `gpu` stands in the way of a search; `None` when it
    /// does not. From the newest samples.
    fn busy_with_something_else(&self, gpu: &GpuId) -> Option<String> {
        // One that is left alone does nothing.
        if !self.gpu_state(gpu).may_be_asked() {
            return None;
        }
        let samples = self.newest_read(gpu);
        let known: Vec<u64> =
            samples.iter().filter_map(|sample| sample.gpu_util_percent.map(u64::from)).collect();
        if known.is_empty() {
            return (samples.len() >= ENOUGH_SAMPLES).then(|| {
                "how busy this GPU is cannot be read, and a search needs to know".to_owned()
            });
        }
        let percent = known.iter().sum::<u64>() / known.len() as u64;
        (percent > BUSY_PERCENT).then(|| {
            format!(
                "something else keeps this GPU {percent} % busy, which would make every \
                 measurement wrong; close it and start again"
            )
        })
    }

    /// The GPU the search under way is on.
    fn searched(&self) -> Option<&EngineGpu> {
        let gpu = self.tuning.search.gpu()?;
        self.gpus.iter().find(|found| found.identity.id == gpu).filter(|_| !self.is_closed())
    }

    /// What the client that runs the search `id` does next: run a test whose
    /// values are in force from now on, wait, or nothing more. **Writes to
    /// hardware.** While the graphics driver does not answer, and while this
    /// engine is closed, it is to wait and ask again.
    pub fn next_search_step(&self, id: u64) -> Result<(SearchStep, SearchChange), SearchError> {
        let (home, around) = (self.tuning_home(), self.around());
        let found = self.searched();
        let target_of = found.map(|found| move || self.tuning_target(found));
        let target_of = target_of.as_ref().map(|make| make as &dyn Fn() -> _);
        let (step, mut change) = self.tuning.next_search_step(&home, target_of, id, around)?;
        change.lines.extend(self.tuning.search_lines());
        Ok((step, change))
    }

    /// Has the search under way stopped, for the client `who`: at once
    /// between two steps, else when its load has ended. What was applied
    /// before is applied again, **which writes to hardware**.
    pub fn cancel_search(&self, who: &str) -> Result<SearchChange, SearchError> {
        let mut change = self.tuning.cancel_search(&self.tuning_home(), who)?;
        change.lines.extend(self.settle_search());
        change.state = self.search_state();
        Ok(change)
    }

    /// Forgets a search the machine went down under, and how the last one
    /// ended. Files only.
    pub fn discard_search(&self) -> Result<SearchChange, SearchError> {
        self.tuning.discard_search(&self.tuning_home())
    }

    /// Whether the vendor's libraries are to be opened anew at once, because
    /// a search saw a reset of the graphics driver. From memory.
    pub fn search_wants_driver_anew(&self) -> bool {
        !self.is_closed() && self.tuning.search.wants_driver_anew()
    }

    /// Whether a search is under way that waits for no driver: its client
    /// says within seconds how a step ended, and must not lose the service
    /// meanwhile. From memory.
    pub fn search_needs_driver_as_it_is(&self) -> bool {
        self.tuning.search.needs_driver_as_it_is()
    }

    /// Ends the search when something has ended it. **Writes to hardware**
    /// then. Returns the lines for the log.
    pub(super) fn settle_search(&self) -> Vec<String> {
        let (mut lines, home) = (self.tuning.search_lines(), self.tuning_home());
        lines.extend(match self.searched() {
            Some(found) => {
                let target_of = || self.tuning_target(found);
                self.tuning.settle_search(&home, &target_of, self.around())
            }
            None => self.tuning.settle_search_without_gpu(&home),
        });
        lines
    }
}

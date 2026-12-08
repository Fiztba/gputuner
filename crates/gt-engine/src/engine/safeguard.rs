//! The engine's calls for the safeguard ([`crate::tuning::safeguard`]): the
//! limiter reasons of each sample, and whether a raised limit is applied.
//!
//! These are thin: the counting and the deciding are in the tuning module.
//! Only [`Engine::brake_sample`] writes to hardware, and only to put back a
//! limit above the factory maximum.

use gt_core::{GpuBackend, GpuId, LimiterReasons, OverrideStatus, TelemetrySample};

use super::Engine;
use crate::tuning::FanStep;
use crate::ceiling::state;
use crate::sampler::SampleEvent;

impl Engine {
    /// Hands the engine the limiter reasons of one sample of `gpu` (`None`:
    /// the sample could not read them), for the safeguard's count. While a
    /// limit above its control's factory maximum is applied to the GPU,
    /// [`crate::tuning::BRAKE_SAMPLES`] samples in a row whose reasons
    /// include the hardware power brake or the hardware thermal slowdown set
    /// it aside: **it is put back, which writes to hardware** (the platform
    /// controller's GPU target first), the profile it came from becomes
    /// `suspect` and loses its start mark, and the incident `set_aside` is
    /// recorded. A sample without them, or one whose reasons could not be
    /// read, starts the count again; without a raised limit applied nothing
    /// is counted. Returns the lines for the service log; none while nothing
    /// was done.
    ///
    /// To be called by the service for every sample, where it already reads
    /// them. With nothing raised applied it costs one look at memory.
    pub fn brake_sample(&self, gpu: &GpuId, reasons: Option<&LimiterReasons>) -> Vec<String> {
        // A closed engine counts nothing: the count stays where it was.
        if self.is_closed() {
            return Vec::new();
        }
        self.tuning.brake_sample(&self.tuning_home(), &self.tuning_targets(), gpu, reasons)
    }

    /// [`Engine::brake_sample`] for one event of the sampler: a GPU's sample
    /// is counted; a system sample is not. Returns the lines for the log.
    pub fn brake_event(&self, event: &SampleEvent) -> Vec<String> {
        match event {
            SampleEvent::Gpu { gpu, sample } => self.brake_sample(gpu, sample.limiter.as_ref()),
            SampleEvent::System { .. } => Vec::new(),
        }
    }

    /// Hands the fan loop one sample of `gpu` (brief P61-B): while a fan
    /// setting of this app's (`fixed`, `curve`, `target`) is applied to the
    /// GPU, the loop and its guard take the speed wanted from the sample's
    /// temperature and, **when it changes, write it to the driver**, after
    /// checking that the fans still hold what the loop last commanded.
    /// Three samples in a row without a temperature, or three writes in a
    /// row that fail, let the loop go: the fans are handed to the driver. A
    /// kept fan setting found gone after the machine woke or an adapter
    /// restarted is applied again, once. Returns what to log: the states of
    /// the GPUs whose values were found gone and dropped (logged as the
    /// watch's drops are), and every other line; nothing while the loop
    /// works.
    ///
    /// To be called by the service for every sample, on the thread that
    /// already hands the engine every sample. A closed engine does nothing;
    /// while an apply or a revert runs the step is skipped; with no loop on
    /// the GPU it costs one look at memory.
    pub fn fan_sample(&self, gpu: &GpuId, sample: &TelemetrySample) -> FanStep {
        if self.is_closed() {
            return FanStep::default();
        }
        self.tuning.fan_sample(&self.tuning_home(), &self.tuning_targets(), gpu, sample)
    }

    /// Tries once more to hand to the driver the fans of every GPU whose
    /// hand-back failed when the fan loop let go of them (the watch tries
    /// at every look): **writes to the driver**. For the service's stop.
    /// Returns a line for each that worked and each that failed again. A
    /// closed engine tries nothing.
    pub fn hand_back_owed_fans(&self) -> Vec<String> {
        if self.is_closed() {
            return Vec::new();
        }
        self.tuning.hand_back_owed(&self.tuning_targets(), true)
    }

    /// [`Engine::fan_sample`] for one event of the sampler: a GPU's sample
    /// is stepped; a system sample is not.
    pub fn fan_event(&self, event: &SampleEvent) -> FanStep {
        match event {
            SampleEvent::Gpu { gpu, sample } => self.fan_sample(gpu, sample),
            SampleEvent::System { .. } => FanStep::default(),
        }
    }

    /// The battery's part of the safeguard: sets every limit above its
    /// control's factory maximum that is applied aside, because the drain
    /// guard saw `seen` (a proof that the battery helps on mains, with the
    /// CPU's cap at its floor already). **It is put back, which writes to
    /// hardware**; the profile it came from becomes `suspect` and loses its
    /// start mark, and the incident `set_aside` is recorded. `again` and
    /// `said` are those of the note that it is owed
    /// ([`crate::tuning::Tuning::battery_aside`] says what they do). `None`
    /// on a closed engine, which tries nothing and leaves the note owed.
    pub(super) fn battery_aside(
        &self,
        seen: &str,
        again: bool,
        said: &[String],
    ) -> Option<crate::tuning::safeguard::BatteryPass> {
        if self.is_closed() {
            return None;
        }
        Some(self.tuning.battery_aside(&self.tuning_home(), &self.tuning_targets(), seen, again, said))
    }

    /// Whether a power ceiling of this app's is `on_trial` or `kept` on
    /// `gpu` at this moment, judged as [`Engine::override_state`] judges the
    /// status (from the override journal, the GPU's driver key and the run
    /// of Windows), without building a map. `Err` says why not, as the end
    /// of a sentence. Read-only.
    pub(super) fn ceiling_in_force_now(&self, gpu: &GpuId) -> Result<(), String> {
        let found = self.ceiling_gpu(gpu).map_err(|error| error.to_string())?;
        let journal = self.override_journal(gpu);
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let key = backend.read_override_values(gpu).map_err(|error| error.to_string());
        let judged = state::judge(&journal, &key, (self.boot_session)());
        let proof = journal.as_ref().ok().and_then(Option::as_ref).is_some_and(|j| j.proof);
        match judged.status {
            OverrideStatus::OnTrial | OverrideStatus::Kept if !proof => Ok(()),
            OverrideStatus::OnTrial | OverrideStatus::Kept => {
                Err("the override in force on this GPU is the proof, which raises nothing".into())
            }
            status => {
                let name = serde_json::to_value(status).ok();
                let name = name.as_ref().and_then(|name| name.as_str()).unwrap_or("not known");
                let mut why = format!("the override on this GPU is `{name}`");
                if let Some(unknown) = judged.unknown {
                    why.push_str(&format!(" ({unknown})"));
                }
                Err(why)
            }
        }
    }

    /// Whether what is applied to `gpu` holds a limit above its control's
    /// factory maximum, as the apply recorded it in the journal. From
    /// memory: no file and no hardware is read. False when nothing is
    /// applied, or what is applied is not known.
    pub fn holds_raised_limit(&self, gpu: &GpuId) -> bool {
        !self.tuning.raised_now(gpu).is_empty()
    }
}

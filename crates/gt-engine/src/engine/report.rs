//! The compatibility report: what the engine found on this machine, from
//! fresh read-only queries.

use gt_core::{
    BackendDescription, CapabilityScope, CompatibilityReport, GpuBackend, GpuError, GpuReport,
    GpuState, ItemError, TelemetrySample,
};

use super::close::restarting_read;
use super::{unix_now, Engine, EngineGpu};

/// How many samples of each GPU the report carries. The engine holds half
/// an hour, so that is about one every thirty seconds.
const REPORT_SAMPLES: usize = 60;

impl Engine {
    /// The compatibility report: [`Engine::overview`], and for each GPU the
    /// controls as clients are offered them, its newest incident and its
    /// readings of the last half hour, thinned; and the newest reading of
    /// the machine as a whole. A report made after a game so shows the GPU
    /// under load.
    ///
    /// On a closed engine no control is read (it would ask the backend);
    /// the rest comes from memory and is there.
    pub fn report(&self, app_version: &str) -> CompatibilityReport {
        let mut report = self.overview(app_version);
        report.system_sample = self.latest_system();
        for gpu in &mut report.gpus {
            let id = gpu.identity.id.clone();
            if !self.is_closed() {
                match self.controls(&id) {
                    Ok(controls) => gpu.controls = controls,
                    Err(e) => gpu.errors.push(ItemError::new("controls", GpuError::other(e.to_string()))),
                }
            }
            gpu.last_incident = self.tuning_state(&id).last_incident.map(|mut incident| {
                incident.detail = crate::profiles::without_names(&incident.detail);
                incident
            });
            gpu.samples = thinned(self.history(&id, None, usize::MAX), REPORT_SAMPLES);
        }
        report
    }

    /// What the machine and its GPUs are and what was detected on them,
    /// from fresh read-only queries: the report without the controls, the
    /// incidents and the readings.
    ///
    /// On an engine that has been asked to close its hardware
    /// ([`Engine::close_hardware`]) no backend is asked anything: each GPU
    /// is reported with the identity last read, its backend's name read at
    /// start and its baseline, nothing read from the hardware, and an error
    /// that says the graphics adapter is restarting; each backend is
    /// described as unavailable for that reason.
    pub fn overview(&self, app_version: &str) -> CompatibilityReport {
        let mut report = CompatibilityReport::new(
            app_version,
            unix_now(),
            self.system.machine.clone(),
            self.system.cpu.clone(),
        );
        report.system_capabilities = self.system_capabilities();
        for gpu in &self.gpus {
            let closed = self.is_closed();
            let description = match closed {
                true => closed_description(gpu),
                false => gpu.backend.describe(),
            };
            let gpu_report = match closed {
                true => self.closed_gpu_report(gpu, &description),
                false => self.gpu_report(gpu, &description),
            };
            report.gpus.push(gpu_report);
            if !report.backends.contains(&description) {
                report.backends.push(description);
            }
        }
        report
    }

    fn gpu_report(&self, gpu: &EngineGpu, description: &BackendDescription) -> GpuReport {
        let id = &gpu.identity.id;
        let current = self.identity(id).unwrap_or_else(|| gpu.identity.clone());
        let mut out = GpuReport::new(current);
        out.backend = Some(description.name.clone());
        out.errors.extend(gpu.identity_errors.iter().cloned());
        if let Some(reason) = &gpu.fallback_reason {
            out.errors.push(ItemError::new("vendor_backend", reason.clone()));
        }
        let capabilities = gpu.backend.capabilities(id);
        out.capabilities = capabilities.value;
        // System-scoped ids never appear under a GPU, whatever a backend says.
        out.capabilities.retain_scope(CapabilityScope::Gpu);
        out.errors.extend(capabilities.errors);
        let limits = gpu.backend.read_limits(id);
        out.limits = limits.value;
        out.errors.extend(limits.errors);
        // The power policies as this machine numbers and describes them: it
        // is how an untested machine's table can be compared with tested ones.
        let power = gpu.backend.read_power(id);
        out.power = power.value;
        out.errors.extend(power.errors);
        if let Some(baseline) = self.baseline(id) {
            out.apply_baseline(&baseline);
        }
        // The app's own override values are not somebody else's.
        let journal = self.override_journal(id).ok().flatten();
        let backend: &dyn gt_core::GpuBackend = gpu.backend.as_ref();
        let found = crate::ceiling::state::without_own(
            backend.detect_modifications(id),
            journal.as_ref(),
            || backend.read_override_values(id),
        );
        out.errors.extend(found.errors);
        for modification in found.value {
            out.add_modification(modification);
        }
        out
    }

    /// [`Engine::gpu_report`] on a closed engine: nothing from a backend.
    /// The identity is the one last read (a closed engine reads it no
    /// more), and the baseline is the one held.
    fn closed_gpu_report(&self, gpu: &EngineGpu, description: &BackendDescription) -> GpuReport {
        let id = &gpu.identity.id;
        let current = self.identity(id).unwrap_or_else(|| gpu.identity.clone());
        let mut out = GpuReport::new(current);
        out.backend = Some(description.name.clone());
        out.errors.extend(gpu.identity_errors.iter().cloned());
        if let Some(reason) = &gpu.fallback_reason {
            out.errors.push(ItemError::new("vendor_backend", reason.clone()));
        }
        out.errors.push(ItemError::new("hardware", restarting_read()));
        if let Some(baseline) = self.baseline(id) {
            out.apply_baseline(&baseline);
        }
        out
    }
}

/// At most `max` of `samples`, spread evenly and in their order, with the
/// newest always the last. A sample taken while the GPU was left alone holds
/// no readings, so only the newest may be one of those.
fn thinned(mut samples: Vec<TelemetrySample>, max: usize) -> Vec<TelemetrySample> {
    let Some(newest) = samples.pop() else {
        return samples;
    };
    samples.retain(|sample| sample.state == GpuState::Awake);
    let (len, room) = (samples.len(), max.saturating_sub(1));
    let mut kept: Vec<TelemetrySample> = match len > room {
        true => (0..room).map(|n| samples[n * len / room].clone()).collect(),
        false => samples,
    };
    kept.push(newest);
    kept
}

/// A backend of a closed engine as the report describes it, without asking
/// it: the name read at start, and unavailable because the graphics adapter
/// is restarting.
fn closed_description(gpu: &EngineGpu) -> BackendDescription {
    BackendDescription {
        name: gpu.backend_name.clone(),
        vendor: gpu.identity.vendor,
        library_version: None,
        unavailable: Some(restarting_read()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(states: &[GpuState]) -> Vec<TelemetrySample> {
        let sample = |(at, state): (usize, &GpuState)| TelemetrySample {
            state: *state,
            ..TelemetrySample::empty(at as u64)
        };
        states.iter().enumerate().map(sample).collect()
    }

    fn stamps(samples: &[TelemetrySample]) -> Vec<u64> {
        samples.iter().map(|sample| sample.timestamp_ms).collect()
    }

    #[test]
    fn the_samples_are_spread_evenly_and_end_with_the_newest() {
        let awake = |count| samples(&vec![GpuState::Awake; count]);
        assert!(thinned(awake(0), 60).is_empty());
        assert_eq!(stamps(&thinned(awake(1), 60)), [0]);
        assert_eq!(stamps(&thinned(awake(60), 60)), (0..60).collect::<Vec<u64>>());
        assert_eq!(stamps(&thinned(awake(9), 5)), [0, 2, 4, 6, 8]);

        // Half an hour of one a second.
        let kept = stamps(&thinned(awake(1_800), REPORT_SAMPLES));
        assert_eq!(kept.len(), REPORT_SAMPLES);
        assert_eq!((kept[0], kept[59]), (0, 1_799));
        assert!(kept.windows(2).all(|pair| (30..=31).contains(&(pair[1] - pair[0])) || pair[1] == 1_799));
    }

    #[test]
    fn samples_without_readings_are_left_out_but_for_the_newest() {
        use GpuState::{Awake, PoweredDown, Resting};
        let mixed = [PoweredDown, Awake, Awake, Resting, PoweredDown];
        assert_eq!(stamps(&thinned(samples(&mixed), 60)), [1, 2, 4]);
        assert_eq!(stamps(&thinned(samples(&[PoweredDown; 200]), 60)), [199]);
    }
}

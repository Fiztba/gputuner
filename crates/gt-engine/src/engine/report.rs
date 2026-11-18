//! The compatibility report: what the engine found on this machine, from
//! fresh read-only queries.

use gt_core::{
    BackendDescription, CapabilityScope, CompatibilityReport, GpuBackend, GpuReport, ItemError,
};

use super::{unix_now, Engine, EngineGpu};

impl Engine {
    /// Builds the compatibility report from fresh read-only queries.
    pub fn report(&self, app_version: &str) -> CompatibilityReport {
        let mut report = CompatibilityReport::new(
            app_version,
            unix_now(),
            self.system.machine.clone(),
            self.system.cpu.clone(),
        );
        report.system_capabilities = self.system_capabilities();
        for gpu in &self.gpus {
            let description = gpu.backend.describe();
            report.gpus.push(self.gpu_report(gpu, &description));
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
}

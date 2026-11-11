//! Finds the machine's GPUs and picks one backend for each.
//!
//! NVIDIA adapters get the NVIDIA backend; if that backend cannot start, the
//! adapter falls back to the generic backend and the reason is kept. Every
//! other vendor uses the generic backend. Each chosen backend is wrapped in
//! [`Guarded`], so a panic inside a backend call comes back as an error.

use std::panic::{catch_unwind, AssertUnwindSafe};

use gt_core::{
    BackendDescription, CapabilitySet, ExternalModification, GpuBackend, GpuError, GpuId,
    GpuIdentity, GpuLimits, GpuVendor, ItemError, Partial, PowerPolicyEntry, SystemInfo,
    TelemetrySample, VfCurve,
};
use gt_gpu_generic::GenericBackend;
use gt_gpu_nvidia::NvidiaBackend;

/// Turns a panic payload into a short message.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// Runs `call`; a panic becomes a [`GpuError`] naming the call.
fn guard<T>(what: &str, call: impl FnOnce() -> T) -> Result<T, GpuError> {
    // AssertUnwindSafe: after a panic the result is discarded and backends
    // recover their own poisoned locks, so no broken state is observed here.
    catch_unwind(AssertUnwindSafe(call)).map_err(|payload| {
        GpuError::other(format!("backend panicked in {what}: {}", panic_message(&*payload)))
    })
}

/// A backend wrapper that contains panics.
pub struct Guarded {
    inner: Box<dyn GpuBackend>,
}

impl Guarded {
    pub fn new(inner: Box<dyn GpuBackend>) -> Self {
        Self { inner }
    }

    fn partial<T: Default>(&self, what: &str, call: impl FnOnce() -> Partial<T>) -> Partial<T> {
        guard(what, call).unwrap_or_else(|error| Partial::failed(what, error))
    }
}

impl GpuBackend for Guarded {
    fn describe(&self) -> BackendDescription {
        guard("describe", || self.inner.describe()).unwrap_or_else(|error| BackendDescription {
            name: "unknown".into(),
            vendor: GpuVendor::Other,
            library_version: None,
            unavailable: Some(error),
        })
    }

    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
        self.partial("capabilities", || self.inner.capabilities(gpu))
    }

    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        guard("sample", || self.inner.sample(gpu, timestamp_ms)).unwrap_or_else(|error| {
            let errors = vec![ItemError::new("sample", error)];
            Partial::with_errors(TelemetrySample::empty(timestamp_ms), errors)
        })
    }

    fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
        self.partial("limits", || self.inner.read_limits(gpu))
    }

    fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
        self.partial("curve", || self.inner.read_curve(gpu))
    }

    fn read_power_policies(&self, gpu: &GpuId) -> Partial<Vec<PowerPolicyEntry>> {
        self.partial("power_policies", || self.inner.read_power_policies(gpu))
    }

    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        self.partial("modifications", || self.inner.detect_modifications(gpu))
    }

    fn current_identity(&self, gpu: &GpuId) -> Option<gt_core::GpuIdentity> {
        guard("identity", || self.inner.current_identity(gpu)).ok().flatten()
    }
}

/// One backend offered for one adapter, before a choice is made.
pub struct Candidate {
    /// The identity it reports, or why it could not start.
    pub identity: Result<Partial<GpuIdentity>, GpuError>,
    pub backend: Box<dyn GpuBackend>,
}

impl Candidate {
    /// Asks the backend whether it is usable; a panic counts as "not usable".
    pub fn probe(
        backend: Box<dyn GpuBackend>,
        identity: Result<Partial<GpuIdentity>, GpuError>,
    ) -> Self {
        let started = match guard("describe", || backend.describe()) {
            Ok(description) => description.unavailable.map_or(Ok(()), Err),
            Err(error) => Err(error),
        };
        let identity = started.and(identity);
        Self { identity, backend }
    }
}

/// A GPU with the backend chosen for it.
pub struct DiscoveredGpu {
    pub identity: GpuIdentity,
    pub backend: Guarded,
    /// Set when an NVIDIA adapter runs on the generic backend: why the
    /// NVIDIA backend was not used.
    pub fallback_reason: Option<GpuError>,
    /// Identity fields that could not be read.
    pub identity_errors: Vec<ItemError>,
}

impl DiscoveredGpu {
    fn from_parts(identity: Partial<GpuIdentity>, backend: Box<dyn GpuBackend>) -> Self {
        Self {
            identity: identity.value,
            backend: Guarded::new(backend),
            fallback_reason: None,
            identity_errors: identity.errors,
        }
    }
}

/// Chooses one backend per adapter. `generic` lists every adapter; `nvidia`
/// lists the NVIDIA backend's adapters in the same relative order.
pub fn assemble(generic: Vec<Candidate>, nvidia: Vec<Candidate>) -> Vec<DiscoveredGpu> {
    let mut nvidia = nvidia.into_iter();
    let mut gpus = Vec::new();
    for candidate in generic {
        // A generic candidate that cannot even identify itself is not a GPU we can show.
        let Ok(identity) = candidate.identity else { continue };
        if identity.value.vendor != GpuVendor::Nvidia {
            gpus.push(DiscoveredGpu::from_parts(identity, candidate.backend));
            continue;
        }
        let reason = match nvidia.next() {
            Some(Candidate { identity: Ok(mut nv_identity), backend }) => {
                if nv_identity.value.pci.is_none() {
                    nv_identity.value.pci = identity.value.pci;
                }
                gpus.push(DiscoveredGpu::from_parts(nv_identity, backend));
                continue;
            }
            Some(Candidate { identity: Err(error), .. }) => error,
            None => GpuError::DeviceNotFound,
        };
        let mut gpu = DiscoveredGpu::from_parts(identity, candidate.backend);
        gpu.fallback_reason = Some(reason);
        gpus.push(gpu);
    }
    // NVIDIA GPUs the generic enumeration did not list (or it failed entirely).
    for candidate in nvidia {
        if let Ok(identity) = candidate.identity {
            gpus.push(DiscoveredGpu::from_parts(identity, candidate.backend));
        }
    }
    gpus
}

/// Everything found at start.
pub struct Discovery {
    pub system: SystemInfo,
    pub gpus: Vec<DiscoveredGpu>,
    /// Problems that affected discovery as a whole.
    pub errors: Vec<ItemError>,
}

/// Reads machine facts and opens the backends. Read-only.
pub fn discover() -> Discovery {
    let mut errors = Vec::new();
    let generic = match guard("generic open", GenericBackend::open_all) {
        Ok(Ok(backends)) => backends,
        Ok(Err(error)) => {
            errors.push(ItemError::new("generic_backend", error.into()));
            Vec::new()
        }
        Err(error) => {
            errors.push(ItemError::new("generic_backend", error));
            Vec::new()
        }
    };
    let generic = generic.into_iter().map(|backend| {
        let identity = backend.identity();
        Candidate::probe(Box::new(backend), Ok(Partial::complete(identity)))
    });
    let nvidia = guard("nvidia open", NvidiaBackend::open_all).unwrap_or_else(|error| {
        errors.push(ItemError::new("nvidia_backend", error));
        Vec::new()
    });
    let nvidia = nvidia.into_iter().map(|backend| {
        let identity = guard("identity", || backend.identity());
        Candidate::probe(Box::new(backend), identity)
    });
    let gpus = assemble(generic.collect(), nvidia.collect());
    let system = SystemInfo {
        machine: gt_platform::machine::machine_info(),
        cpu: gt_platform::machine::cpu_info(),
        power_source: gt_platform::power::power_source(),
        gpus: gpus.iter().map(|g| g.identity.clone()).collect(),
    };
    Discovery { system, gpus, errors }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{identity, Fake};

    const NV: u16 = 0x10de;
    const INTEL: u16 = 0x8086;

    fn candidate(name: &'static str, id: &str, vendor: u16, fail: Option<GpuError>) -> Candidate {
        let fake = Fake { name, unavailable: fail, ..Fake::default() };
        Candidate::probe(Box::new(fake), Ok(Partial::complete(identity(id, vendor, "1"))))
    }

    #[test]
    fn nvidia_adapter_uses_nvidia_backend_and_others_use_generic() {
        let generic =
            vec![candidate("generic", "g0", INTEL, None), candidate("generic", "g1", NV, None)];
        let gpus = assemble(generic, vec![candidate("nvidia", "n0", NV, None)]);
        let names: Vec<String> = gpus.iter().map(|g| g.backend.describe().name).collect();
        assert_eq!(names, ["generic", "nvidia"]);
        assert_eq!(gpus[1].identity.id, GpuId::new("n0"));
        assert!(gpus.iter().all(|g| g.fallback_reason.is_none()));
    }

    #[test]
    fn nvidia_start_failure_falls_back_with_the_reason() {
        let reason = GpuError::LibraryUnavailable { library: "nvml".into() };
        let nvidia = vec![candidate("nvidia", "n0", NV, Some(reason.clone()))];
        let gpus = assemble(vec![candidate("generic", "g0", NV, None)], nvidia);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].backend.describe().name, "generic");
        assert_eq!(gpus[0].fallback_reason, Some(reason));
        // No NVIDIA backend at all is also a recorded fallback.
        let gpus = assemble(vec![candidate("generic", "g0", NV, None)], Vec::new());
        assert_eq!(gpus[0].fallback_reason, Some(GpuError::DeviceNotFound));
    }

    #[test]
    fn nvidia_gpu_missing_from_generic_list_is_still_found() {
        let gpus = assemble(Vec::new(), vec![candidate("nvidia", "n0", NV, None)]);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].backend.describe().name, "nvidia");
    }

    #[test]
    fn a_panicking_backend_call_becomes_an_error() {
        let guarded = Guarded::new(Box::new(Fake { panics: true, ..Fake::default() }));
        let gpu = GpuId::new("g0");
        let limits = guarded.read_limits(&gpu);
        assert_eq!(limits.value, GpuLimits::default());
        let message = limits.error_for("limits").expect("error recorded").to_string();
        assert!(message.contains("panicked") && message.contains("exploded"), "{message}");
        assert!(!guarded.sample(&gpu, 7).is_complete());
        assert!(!guarded.capabilities(&gpu).is_complete());
        assert!(!guarded.read_curve(&gpu).is_complete());
        assert!(!guarded.read_power_policies(&gpu).is_complete());
        assert!(!guarded.detect_modifications(&gpu).is_complete());
    }

    #[test]
    fn a_healthy_backend_passes_through_unchanged() {
        let guarded = Guarded::new(Box::new(Fake::default()));
        let limits = guarded.read_limits(&GpuId::new("g0"));
        assert!(limits.is_complete());
        assert_eq!(limits.value.power.and_then(|p| p.default_power_mw), Some(2_000));
    }
}

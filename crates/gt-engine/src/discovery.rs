//! Finds the machine's GPUs and picks one backend for each.
//!
//! NVIDIA adapters get the NVIDIA backend; if that backend cannot start, the
//! adapter falls back to the generic backend and the reason is kept. Intel's
//! and AMD's get their own, which stand on the generic one and read through
//! it alone where the vendor's library does not run: that is no fallback,
//! and no reason to discover again. Every other vendor uses the generic
//! backend. Each chosen backend is wrapped in [`Guarded`], so a panic inside
//! a backend call comes back as an error.

use std::panic::{catch_unwind, AssertUnwindSafe};

use gt_core::{
    BackendDescription, BackendHealth, CapabilitySet, ControlReading, ExternalModification,
    FansReading, GpuBackend, GpuError, GpuId, GpuIdentity, GpuLimits, GpuVendor, ItemError, MapError,
    OverrideValue, Partial, PowerMap, PowerReading, SystemInfo, TelemetrySample, TuningValues,
    VfCurve,
};
use gt_gpu_generic::GenericBackend;
use gt_gpu_nvidia::NvidiaBackend;

/// Turns a panic payload into a short message.
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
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
    /// Wraps `inner`.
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

    fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading> {
        self.partial("power", || self.inner.read_power(gpu))
    }

    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        self.partial("modifications", || self.inner.detect_modifications(gpu))
    }

    /// A panic while the key is read comes back as a key that could not be
    /// read: no value is reported in its place.
    fn read_override_values(&self, gpu: &GpuId) -> Result<Vec<OverrideValue>, GpuError> {
        guard("override values", || self.inner.read_override_values(gpu)).and_then(|result| result)
    }

    /// A panic while the map is built comes back as "nothing was compared"
    /// ([`MapError::CannotRead`]): there is no map, and nothing is concluded
    /// about the image either way.
    fn build_power_map(&self, gpu: &GpuId, image: &[u8]) -> Result<PowerMap, MapError> {
        guard("power map", || self.inner.build_power_map(gpu, image))
            .unwrap_or_else(|error| Err(MapError::CannotRead(error.to_string())))
    }

    /// A panic while values are encoded comes back as a refusal: no value
    /// is planned in their place.
    fn encode_override_values(
        &self,
        gpu: &GpuId,
        map: &PowerMap,
        changes: &[(u32, u32)],
    ) -> Result<Vec<OverrideValue>, GpuError> {
        guard("override encoding", || self.inner.encode_override_values(gpu, map, changes))
            .and_then(|result| result)
    }

    /// **Writes the registry**, through the backend. A panic inside the
    /// write comes back as a failed write: the engine then reads the key
    /// back and deletes what it meant to write.
    fn write_override_values(&self, gpu: &GpuId, values: &[OverrideValue]) -> Result<(), GpuError> {
        guard("override write", || self.inner.write_override_values(gpu, values))
            .and_then(|result| result)
    }

    /// **Writes the registry**, through the backend. A panic inside the
    /// deletion comes back as a failed deletion: the engine then reads the
    /// key back to see what is there.
    fn delete_override_values(&self, gpu: &GpuId, names: &[String]) -> Result<(), GpuError> {
        guard("override deletion", || self.inner.delete_override_values(gpu, names))
            .and_then(|result| result)
    }

    /// **Writes to the platform controller**, through the backend. A panic
    /// inside the write comes back as a failed write: the engine then reads
    /// the target back and puts back what was there.
    fn write_platform_target(&self, gpu: &GpuId, target_mw: u32) -> Result<(), GpuError> {
        guard("platform target write", || self.inner.write_platform_target(gpu, target_mw))
            .and_then(|result| result)
    }

    /// A panic while the backend looks its read up comes back as "cannot
    /// read": the read is then not offered.
    fn can_read_firmware_image(&self, gpu: &GpuId) -> Result<(), GpuError> {
        guard("firmware image lookup", || self.inner.can_read_firmware_image(gpu))
            .and_then(|result| result)
    }

    /// A panic while the image is read comes back as a failed read: nothing
    /// is kept.
    fn read_firmware_image(&self, gpu: &GpuId) -> Result<Vec<u8>, GpuError> {
        guard("firmware image read", || self.inner.read_firmware_image(gpu))
            .and_then(|result| result)
    }

    fn current_identity(&self, gpu: &GpuId) -> Option<gt_core::GpuIdentity> {
        guard("identity", || self.inner.current_identity(gpu)).ok().flatten()
    }

    fn health(&self) -> BackendHealth {
        guard("health", || self.inner.health())
            .unwrap_or_else(|error| BackendHealth::Degraded(error.to_string()))
    }

    /// A panic while the backend closes comes back as a backend that did
    /// not close: nothing is taken to be safe that the backend did not say
    /// is.
    fn close_within(&self, limit: std::time::Duration) -> bool {
        guard("close", || self.inner.close_within(limit)).unwrap_or(false)
    }

    fn read_controls(&self, gpu: &GpuId) -> Partial<Vec<ControlReading>> {
        self.partial("controls", || self.inner.read_controls(gpu))
    }

    /// A panic while the fans are read comes back as fans that could not be
    /// read: nothing is concluded about them, so they cannot be applied.
    fn read_fans(&self, gpu: &GpuId) -> Result<FansReading, GpuError> {
        guard("fans", || self.inner.read_fans(gpu)).and_then(|result| result)
    }

    /// **Writes to the driver**, through the backend: the fan loop's one
    /// speed for every fan. A panic inside the write comes back as a failed
    /// write: the loop then reads the fans back and counts it as one.
    fn set_fan_speed(&self, gpu: &GpuId, percent: u32) -> Result<(), GpuError> {
        guard("fan speed write", || self.inner.set_fan_speed(gpu, percent)).and_then(|result| result)
    }

    /// A panic inside the write comes back as a failed write: the engine
    /// then reads the control back and puts back what was there.
    fn write_control(&self, gpu: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        guard("write_control", || self.inner.write_control(gpu, values)).and_then(|result| result)
    }
}

/// One backend offered for one adapter, before a choice is made.
pub struct Candidate {
    /// The identity it reports, or why it could not start.
    pub identity: Result<Partial<GpuIdentity>, GpuError>,
    /// The backend that would read the adapter.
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
    /// What the chosen backend reports about the GPU.
    pub identity: GpuIdentity,
    /// The chosen backend, with panics contained.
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

/// Item name of a problem with the generic backend as a whole.
pub const GENERIC_BACKEND_ITEM: &str = "generic_backend";
/// Item name of a problem with the Intel backend as a whole.
pub const INTEL_BACKEND_ITEM: &str = "intel_backend";
/// Item name of a problem with the AMD backend as a whole.
pub const AMD_BACKEND_ITEM: &str = "amd_backend";
/// Item name of a problem with the NVIDIA backend as a whole.
pub const NVIDIA_BACKEND_ITEM: &str = "nvidia_backend";

/// Chooses one backend per adapter. `generic` lists every adapter, each with
/// the backend that reads it without NVIDIA's libraries; `nvidia` lists the
/// NVIDIA backend's adapters in the same relative order.
///
/// A candidate that is dropped is never dropped silently: the reason goes
/// into `errors`, so that a machine whose NVIDIA GPU did not come up reads
/// as a discovery that should be repeated and not as a machine without one.
pub fn assemble(
    generic: Vec<Candidate>,
    nvidia: Vec<Candidate>,
    errors: &mut Vec<ItemError>,
) -> Vec<DiscoveredGpu> {
    let mut nvidia = nvidia.into_iter();
    let mut gpus = Vec::new();
    for candidate in generic {
        // A generic candidate that cannot even identify itself is not a GPU we can show.
        let identity = match candidate.identity {
            Ok(identity) => identity,
            Err(error) => {
                errors.push(ItemError::new(GENERIC_BACKEND_ITEM, error));
                continue;
            }
        };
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
        match candidate.identity {
            Ok(identity) => gpus.push(DiscoveredGpu::from_parts(identity, candidate.backend)),
            // Windows listed no adapter to fall back to and the vendor
            // backend did not start: there is nothing to show for this GPU,
            // and the reason must not be lost with it.
            Err(error) => errors.push(ItemError::new(NVIDIA_BACKEND_ITEM, error)),
        }
    }
    gpus
}

/// Everything found at start.
pub struct Discovery {
    /// Machine facts and the identities of the GPUs found.
    pub system: SystemInfo,
    /// The GPUs, each with the backend chosen for it.
    pub gpus: Vec<DiscoveredGpu>,
    /// Problems that affected discovery as a whole.
    pub errors: Vec<ItemError>,
}

/// Takes over the generic backends of one vendor's GPUs, all at once because
/// they share one library, and gives a candidate for each, in their order.
type Open = fn(Vec<GenericBackend>) -> Vec<Candidate>;

/// A candidate for each of `backends`, with the identity it gives.
fn probed<B: GpuBackend + 'static>(
    backends: Vec<B>,
    identity: fn(&B) -> Partial<GpuIdentity>,
) -> Vec<Candidate> {
    let probe = |backend: B| {
        let identity = guard("identity", || identity(&backend));
        Candidate::probe(Box::new(backend), identity)
    };
    backends.into_iter().map(probe).collect()
}

/// The vendors whose backend stands on the generic one.
const ON_THE_GENERIC: [(GpuVendor, &str, Open); 2] = [
    (GpuVendor::Intel, INTEL_BACKEND_ITEM, |generic| {
        probed(gt_gpu_intel::open_all(generic), gt_gpu_intel::IntelBackend::identity)
    }),
    (GpuVendor::Amd, AMD_BACKEND_ITEM, |generic| {
        probed(gt_gpu_amd::open_all(generic), gt_gpu_amd::AmdBackend::identity)
    }),
];

/// The candidates of the adapters Windows lists, in its order, each with the
/// backend of its vendor among `vendors`, or the generic one. A panic while
/// a vendor's backends open is recorded, and its GPUs are then missing until
/// the next discovery.
fn with_vendors(
    mut generic: Vec<GenericBackend>,
    vendors: &[(GpuVendor, &str, Open)],
    errors: &mut Vec<ItemError>,
) -> Vec<Candidate> {
    let vendor_of = |backend: &GenericBackend| backend.adapter().vendor();
    let order: Vec<GpuVendor> = generic.iter().map(vendor_of).collect();
    let mut opened = Vec::new();
    for (vendor, item, open) in vendors {
        let (theirs, others) = generic.into_iter().partition(|backend| vendor_of(backend) == *vendor);
        generic = others;
        let theirs = guard("vendor open", || open(theirs)).unwrap_or_else(|error| {
            errors.push(ItemError::new(*item, error));
            Vec::new()
        });
        opened.push((*vendor, theirs.into_iter()));
    }
    let mut others = generic.into_iter();
    let candidate = |vendor: GpuVendor| {
        if let Some((_, theirs)) = opened.iter_mut().find(|(one, _)| *one == vendor) {
            return theirs.next();
        }
        let backend = others.next()?;
        let identity = Ok(Partial::complete(backend.identity()));
        Some(Candidate::probe(Box::new(backend), identity))
    };
    order.into_iter().filter_map(candidate).collect()
}

/// Reads machine facts and opens the backends. Read-only.
pub fn discover() -> Discovery {
    let mut errors = Vec::new();
    let generic = match guard("generic open", GenericBackend::open_all) {
        Ok(Ok(backends)) => backends,
        Ok(Err(error)) => {
            errors.push(ItemError::new(GENERIC_BACKEND_ITEM, error.into()));
            Vec::new()
        }
        Err(error) => {
            errors.push(ItemError::new(GENERIC_BACKEND_ITEM, error));
            Vec::new()
        }
    };
    let generic = with_vendors(generic, &ON_THE_GENERIC, &mut errors);
    let nvidia = guard("nvidia open", NvidiaBackend::open_all).unwrap_or_else(|error| {
        errors.push(ItemError::new(NVIDIA_BACKEND_ITEM, error));
        Vec::new()
    });
    let nvidia = nvidia.into_iter().map(|backend| {
        let identity = guard("identity", || backend.identity());
        Candidate::probe(Box::new(backend), identity)
    });
    let gpus = assemble(generic, nvidia.collect(), &mut errors);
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
        let mut errors = Vec::new();
        let gpus = assemble(generic, vec![candidate("nvidia", "n0", NV, None)], &mut errors);
        let names: Vec<String> = gpus.iter().map(|g| g.backend.describe().name).collect();
        assert_eq!(names, ["generic", "nvidia"]);
        assert_eq!(gpus[1].identity.id, GpuId::new("n0"));
        assert!(gpus.iter().all(|g| g.fallback_reason.is_none()));
        assert!(errors.is_empty());
    }

    #[test]
    fn nvidia_start_failure_falls_back_with_the_reason() {
        let reason = GpuError::LibraryUnavailable { library: "nvml".into() };
        let nvidia = vec![candidate("nvidia", "n0", NV, Some(reason.clone()))];
        let mut errors = Vec::new();
        let gpus = assemble(vec![candidate("generic", "g0", NV, None)], nvidia, &mut errors);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].backend.describe().name, "generic");
        assert_eq!(gpus[0].fallback_reason, Some(reason));
        // No NVIDIA backend at all is also a recorded fallback.
        let gpus = assemble(vec![candidate("generic", "g0", NV, None)], Vec::new(), &mut errors);
        assert_eq!(gpus[0].fallback_reason, Some(GpuError::DeviceNotFound));
        // The GPU is shown with its reason, so nothing else needs recording.
        assert!(errors.is_empty());
    }

    #[test]
    fn a_dropped_candidate_leaves_its_reason_behind() {
        // Windows lists no adapter yet and the vendor libraries did not
        // start: no GPU can be shown, and the reason must survive.
        let reason = GpuError::LibraryUnavailable { library: "nvml.dll".into() };
        let nvidia = vec![candidate("nvidia", "n0", NV, Some(reason.clone()))];
        let mut errors = Vec::new();
        assert!(assemble(Vec::new(), nvidia, &mut errors).is_empty());
        assert_eq!(errors, [ItemError::new(NVIDIA_BACKEND_ITEM, reason.clone())]);
        // With another GPU present the dropped one is still recorded.
        let generic = vec![candidate("generic", "g0", INTEL, None)];
        let nvidia = vec![candidate("nvidia", "n0", NV, Some(reason.clone()))];
        let mut errors = Vec::new();
        let gpus = assemble(generic, nvidia, &mut errors);
        assert_eq!(gpus.len(), 1);
        assert_eq!(errors, [ItemError::new(NVIDIA_BACKEND_ITEM, reason)]);
        // A generic candidate that cannot start is recorded the same way.
        let broken = GpuError::other("no adapter description");
        let generic = vec![candidate("generic", "g0", INTEL, Some(broken.clone()))];
        let mut errors = Vec::new();
        assert!(assemble(generic, Vec::new(), &mut errors).is_empty());
        assert_eq!(errors, [ItemError::new(GENERIC_BACKEND_ITEM, broken)]);
    }

    #[test]
    fn the_wrapper_passes_health_on_and_survives_a_panic_in_it() {
        struct Sick;
        impl GpuBackend for Sick {
            fn describe(&self) -> BackendDescription {
                Fake::default().describe()
            }
            fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
                Fake::default().capabilities(gpu)
            }
            fn sample(&self, gpu: &GpuId, at: u64) -> Partial<TelemetrySample> {
                Fake::default().sample(gpu, at)
            }
            fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
                Fake::default().read_limits(gpu)
            }
            fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
                Fake::default().read_curve(gpu)
            }
            fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading> {
                Fake::default().read_power(gpu)
            }
            fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
                Fake::default().detect_modifications(gpu)
            }
            fn health(&self) -> BackendHealth {
                panic!("health exploded")
            }
        }
        assert_eq!(Guarded::new(Box::new(Fake::default())).health(), BackendHealth::Ready);
        let degraded = BackendHealth::Degraded("nvml.dll did not load".into());
        let fake = Fake { health: degraded.clone(), ..Fake::default() };
        assert_eq!(Guarded::new(Box::new(fake)).health(), degraded);
        let reason = Guarded::new(Box::new(Sick)).health();
        assert!(reason.degraded_reason().is_some_and(|r| r.contains("health exploded")), "{reason:?}");
    }

    /// Adapters no machine has, in this order, by vendor.
    fn listed(vendors: &[u16]) -> Vec<GenericBackend> {
        let adapter = |(index, vendor_id): (usize, &u16)| {
            let info = gt_gpu_generic::AdapterInfo {
                description: format!("adapter {index}"),
                vendor_id: *vendor_id,
                device_id: 0x1234,
                subsystem_vendor_id: 0,
                subsystem_device_id: 0,
                revision: 0,
                luid: gt_gpu_generic::Luid { high: 0x7FFF_FFFF, low: 0xFFFF_FF00 + index as u32 },
                dedicated_video_memory_bytes: 0,
            };
            GenericBackend::new(index, info)
        };
        vendors.iter().enumerate().map(adapter).collect()
    }

    #[test]
    fn each_vendors_adapters_get_its_backend_and_every_adapter_keeps_its_place() {
        const AMD: u16 = 0x1002;
        const OTHER: u16 = 0x1414;
        let mut errors = Vec::new();
        // No vendor's library lists any of these, so all of it is read
        // through Windows; the backend is the vendor's all the same, and no
        // fallback.
        let found = with_vendors(listed(&[AMD, INTEL, OTHER, AMD, NV]), &ON_THE_GENERIC, &mut errors);
        let gpus = assemble(found, Vec::new(), &mut errors);
        let seen: Vec<(String, String)> = gpus
            .iter()
            .map(|gpu| (gpu.identity.name.clone().unwrap(), gpu.backend.describe().name))
            .collect();
        let expected = [
            ("adapter 0", "amd"),
            ("adapter 1", "intel"),
            ("adapter 2", "generic"),
            ("adapter 3", "amd"),
            ("adapter 4", "generic"),
        ];
        assert_eq!(seen, expected.map(|(name, backend)| (name.to_owned(), backend.to_owned())));
        // Only the NVIDIA adapter lacks its own backend.
        assert_eq!(gpus.iter().filter(|gpu| gpu.fallback_reason.is_some()).count(), 1);
        assert_eq!(gpus[0].identity.id, GpuId::new("generic:1002:1234:0"));
        assert_eq!(gpus[1].identity.id, GpuId::new("generic:8086:1234:1"));
        assert!(gpus[..4].iter().all(|gpu| gpu.backend.health().is_ready()));
        assert!(errors.is_empty());
    }

    #[test]
    fn a_panic_while_a_vendors_library_opens_leaves_the_other_gpus() {
        const AMD: u16 = 0x1002;
        let [intel, (amd, item, _)] = ON_THE_GENERIC;
        let vendors = [intel, (amd, item, (|_| panic!("the library exploded")) as Open)];
        let mut errors = Vec::new();
        let found = with_vendors(listed(&[AMD, INTEL, NV]), &vendors, &mut errors);
        let names: Vec<_> =
            found.iter().map(|candidate| candidate.backend.describe().name).collect();
        assert_eq!(names, ["intel", "generic"]);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].item, AMD_BACKEND_ITEM);
        assert!(errors[0].error.to_string().contains("the library exploded"));
    }

    #[test]
    fn nvidia_gpu_missing_from_generic_list_is_still_found() {
        let gpus = assemble(Vec::new(), vec![candidate("nvidia", "n0", NV, None)], &mut Vec::new());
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
        assert!(!guarded.read_power(&gpu).is_complete());
        assert!(!guarded.detect_modifications(&gpu).is_complete());
    }

    #[test]
    fn the_wrapper_passes_the_platform_target_write_on_and_contains_a_panic_in_it() {
        use crate::testing::FakePlatform;
        let gpu = GpuId::new("g0");
        let platform = FakePlatform::new(175_000, 305_000);
        let fake = Fake { platform: Some(platform.clone()), ..Fake::default() };
        // Without this the engine would only ever reach the trait's default,
        // which refuses.
        Guarded::new(Box::new(fake)).write_platform_target(&gpu, 180_000).unwrap();
        assert_eq!((platform.writes(), platform.target()), (vec![180_000], Some(180_000)));
        let plain = Guarded::new(Box::new(Fake::default()));
        let refused = plain.write_platform_target(&gpu, 180_000).unwrap_err();
        assert!(matches!(refused, GpuError::NotSupported { .. }), "{refused:?}");
        let broken = Guarded::new(Box::new(Fake { panics: true, ..Fake::default() }));
        let error = broken.write_platform_target(&gpu, 180_000).unwrap_err();
        assert!(error.to_string().contains("panicked in platform target write"), "{error}");
    }

    #[test]
    fn the_wrapper_passes_the_fans_read_on_and_contains_a_panic_in_it() {
        use crate::testing::FakeFans;
        let gpu = GpuId::new("g0");
        let fake = Fake { fans: Some(FakeFans::new(2)), ..Fake::default() };
        // Without this the engine would only ever reach the trait's default,
        // which says there are no fans to control.
        let reading = Guarded::new(Box::new(fake)).read_fans(&gpu).unwrap();
        assert_eq!((reading.min_percent, reading.max_percent, reading.fans.len()), (30, 100, 2));
        let broken = Guarded::new(Box::new(Fake { panics: true, ..Fake::default() }));
        let error = broken.read_fans(&gpu).unwrap_err();
        assert!(error.to_string().contains("panicked in fans"), "{error}");
    }

    #[test]
    fn the_wrapper_passes_the_fan_loops_write_on_and_contains_a_panic_in_it() {
        use crate::testing::FakeFans;
        let gpu = GpuId::new("g0");
        let fans = FakeFans::new(2);
        let fake = Fake { fans: Some(fans.clone()), ..Fake::default() };
        // Without this the loop would only ever reach the trait's default,
        // which refuses: every real card's loop would fail its writes.
        Guarded::new(Box::new(fake)).set_fan_speed(&gpu, 55).unwrap();
        assert_eq!(fans.now(), [(1, 55), (1, 55)]);
        assert_eq!(fans.calls(), [(0, Some(55)), (1, Some(55))]);
        // A backend without fans answers as the trait does.
        let plain = Guarded::new(Box::new(Fake::default()));
        assert!(matches!(plain.set_fan_speed(&gpu, 55), Err(GpuError::NotSupported { .. })));
        let broken = Guarded::new(Box::new(Fake { panics: true, ..Fake::default() }));
        let error = broken.set_fan_speed(&gpu, 55).unwrap_err();
        assert!(error.to_string().contains("panicked in fan speed write"), "{error}");
    }

    #[test]
    fn the_wrapper_passes_the_override_calls_on_and_contains_a_panic_in_them() {
        use crate::testing::{fake_key_value, fake_map, FakeCeiling};
        let ceiling = FakeCeiling::new();
        ceiling.set_key_values(vec![fake_key_value("romOverride00", 0x100A, 250_000)]);
        ceiling.set_map(b"image", Ok(fake_map()));
        let fake = Fake { ceiling: Some(ceiling.clone()), ..Fake::default() };
        let guarded = Guarded::new(Box::new(fake));
        let gpu = GpuId::new("g0");
        // Without these two the engine would only ever reach the trait's
        // defaults, which refuse.
        let values = guarded.read_override_values(&gpu).unwrap();
        assert_eq!(values, [fake_key_value("romOverride00", 0x100A, 250_000)]);
        assert_eq!(guarded.build_power_map(&gpu, b"image"), Ok(fake_map()));
        // The backend's own refusal comes through as it is.
        let refused = guarded.build_power_map(&gpu, b"other").unwrap_err();
        assert!(refused.refuses_image(), "{refused:?}");
        assert_eq!(ceiling.handed(), [b"image".to_vec(), b"other".to_vec()]);
        // A backend that has neither answers as the trait does.
        let plain = Guarded::new(Box::new(Fake::default()));
        assert!(matches!(plain.read_override_values(&gpu), Err(GpuError::NotSupported { .. })));
        assert!(matches!(plain.build_power_map(&gpu, b"image"), Err(MapError::NotSupported(_))));
        // A panic is a key that could not be read, and a map for which
        // nothing was compared: never a verdict on the image.
        let broken = Guarded::new(Box::new(Fake { panics: true, ..Fake::default() }));
        let error = broken.read_override_values(&gpu).unwrap_err();
        assert!(error.to_string().contains("panicked in override values"), "{error}");
        let error = broken.build_power_map(&gpu, b"image").unwrap_err();
        assert!(matches!(&error, MapError::CannotRead(why) if why.contains("panicked in power map")));
        assert!(!error.refuses_image());
    }

    #[test]
    fn the_wrapper_passes_the_encoding_on_and_contains_a_panic_in_it() {
        use crate::testing::{fake_map, FakeCeiling};
        let ceiling = FakeCeiling::new();
        let fake = Fake { ceiling: Some(ceiling.clone()), ..Fake::default() };
        let guarded = Guarded::new(Box::new(fake));
        let gpu = GpuId::new("g0");
        let values = guarded.encode_override_values(&gpu, &fake_map(), &[(0x100A, 200_000)]).unwrap();
        // Version 1.0, offset 0x100A, length 4, 200 W.
        assert_eq!(values[0].name, "romOverride00");
        assert_eq!(values[0].data_hex, "01000000000a10000004400d0300");
        assert_eq!(ceiling.encoded(), [vec![(0x100A, 200_000)]]);
        let plain = Guarded::new(Box::new(Fake::default()));
        let refused = plain.encode_override_values(&gpu, &fake_map(), &[(1, 1)]).unwrap_err();
        assert!(matches!(refused, GpuError::NotSupported { .. }), "{refused}");
        let broken = Guarded::new(Box::new(Fake { panics: true, ..Fake::default() }));
        let error = broken.encode_override_values(&gpu, &fake_map(), &[(1, 1)]).unwrap_err();
        assert!(error.to_string().contains("panicked in override encoding"), "{error}");
    }

    #[test]
    fn a_healthy_backend_passes_through_unchanged() {
        let guarded = Guarded::new(Box::new(Fake::default()));
        let limits = guarded.read_limits(&GpuId::new("g0"));
        assert!(limits.is_complete());
        assert_eq!(limits.value.power.and_then(|p| p.default_power_mw), Some(2_000));
    }
}

//! [`GpuBackend`] for NVIDIA GPUs, built on the NVML and NVAPI wrappers.
//!
//! Every call made here is a get or query call, with one exception:
//! [`GpuBackend::write_control`] sets the GPU temperature limit (see
//! [`crate::nvapi::tuning`]), the power limit through the
//! `total_board_power` policy's own limit and the three current limits each
//! through its own policy's limit (see [`crate::nvapi::power::write`]),
//! and the platform power budget through the envelope of the platform power
//! controller's packet (see [`crate::nvapi::platform`]); the `controls`
//! submodule holds all three. [`GpuBackend::write_platform_target`] sets the
//! platform controller's GPU target through the same packet (the `target`
//! submodule): only the engine calls it, for an apply of the power limit
//! above the factory maximum, its put-back and the hold, and no test or
//! example does. Nothing else is written to the driver or the hardware. The registry is written in one place only: the power-ceiling
//! override's values in this GPU's driver key, through
//! [`GpuBackend::write_override_values`] and
//! [`GpuBackend::delete_override_values`] (see [`ceiling`]). The power side ([`power`],
//! [`policies`]) only reads: the
//! driver's power policies, and the platform power controller's packet
//! through a client that is opened when the libraries are loaded and closed
//! when they are dropped. Of the power-ceiling override ([`ceiling`]) this
//! reads the values in the GPU's driver key and builds the map of a
//! firmware image the caller hands in; it encodes the values a plan would
//! write, and writes and deletes them only when the engine asks.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::backend::{BackendDescription, BackendHealth, GpuBackend, ItemError, Partial};
use gt_core::baseline::{ExternalModification, ModificationKind};
use gt_core::capability::{CapabilityId, CapabilitySet};
use gt_core::ceiling::{MapError, OverrideValue, PowerMap};
use gt_core::control::{ControlReading, TuningValues};
use gt_core::curve::VfCurve;
use gt_core::error::GpuError;
use gt_core::identity::{BusLocation, DriverInfo, GpuId, GpuIdentity, GpuVendor, PciIds};
use gt_core::limits::GpuLimits;
use gt_core::power_policy::PowerReading;
use gt_core::telemetry::TelemetrySample;
use gt_platform::adapter_registry::binary_values_with_prefix;
use gt_platform::devices::{enumerate_display_adapters, DisplayAdapter};

use crate::nvapi::platform::PlatformClient;
use crate::nvapi::{format_driver_version, Nvapi, NvapiError, PhysicalGpu};
use crate::nvml::{Device, Nvml, NvmlError};

mod capabilities;
pub mod ceiling;
mod controls;
mod currents;
mod errors;
mod lever;
mod limiter;
pub mod policies;
pub mod power;
mod readings;
mod target;

pub use ceiling::{override_deletions, override_values, override_writes, power_map, MapInputs};
pub use limiter::decode_limiter_mask;
pub use power::{PlatformUnavailable, OVERRIDE_NOT_BUILT};

/// PCI vendor id of NVIDIA.
const NVIDIA_VENDOR_ID: u16 = 0x10DE;
/// Reason given for fans when the driver exposes none.
pub const FANS_BY_LAPTOP: &str = "fans are controlled by the laptop";
/// Prefix of the registry values that mark a power-ceiling override.
pub const ROM_OVERRIDE_PREFIX: &str = "romOverride";

/// The two vendor libraries, each loaded once and shared by every backend,
/// and the platform controller's client that was opened through NVAPI.
struct Libs {
    /// The platform controller's client, or why there is none. It is opened
    /// once, when the libraries are loaded, and only on a machine with
    /// exactly one NVIDIA GPU. Dropping it closes it, once. It is the first
    /// field, so it is closed before anything else here goes.
    platform: Result<PlatformClient, PlatformUnavailable>,
    nvml: Result<Nvml, NvmlError>,
    nvapi: Result<Nvapi, NvapiError>,
}

/// Whether both vendor libraries are up. Each argument is the reason a
/// library failed to load or start, if it did. Pure.
fn library_health(nvml: Option<&NvmlError>, nvapi: Option<&NvapiError>) -> BackendHealth {
    let mut failed = Vec::new();
    if let Some(reason) = nvml {
        failed.push(format!("nvml.dll did not load or start ({reason})"));
    }
    if let Some(reason) = nvapi {
        failed.push(format!("nvapi64.dll did not load or start ({reason})"));
    }
    if failed.is_empty() {
        BackendHealth::Ready
    } else {
        BackendHealth::Degraded(format!("the NVIDIA backend is incomplete: {}", failed.join("; ")))
    }
}

// SAFETY: `Libs` holds a module handle (NVML), resolved function pointers
// (NVAPI's query entry point, and those the platform controller's client
// keeps), and through that client one use of the library's
// platform-controller mode, which the client's `Drop` gives back. The handle
// and the pointers are process-wide and not tied to the loading thread, and
// NVML and NVAPI accept calls from any thread. The client is likewise the
// library's and not the opening thread's: on the development laptop (driver
// 621.14) a client opened on one thread was read on a second and closed on
// a third. That is how it is used: opened on the thread that loads the
// libraries, read on whichever thread samples, written on whichever thread
// applies, closed on whichever thread drops the last backend. The set call
// has not been seen from another thread than the opening one (no write had
// been made when this was written); it is given the same one pointer to a
// packet as the read, and nothing that belongs to a thread. `Libs` is only
// reachable through a `Mutex`, so calls are additionally serialised, and
// the platform controller's calls are serialised across every `Libs` of the
// process as well (see `nvapi::platform`).
unsafe impl Send for Libs {}

/// Runs `f` on a handle, or reports why the handle could not be obtained.
fn via<H, T, E: Into<GpuError>>(
    handle: &Result<H, GpuError>,
    f: impl FnOnce(&H) -> Result<T, E>,
) -> Result<T, GpuError> {
    match handle {
        Ok(h) => f(h).map_err(Into::into),
        Err(e) => Err(e.clone()),
    }
}

/// Position of the one GPU on PCI bus `bus`. NVAPI exposes the bus number
/// only, so a bus that is unreadable for every GPU, or shared by two, gives
/// no answer rather than a guess.
fn pick_by_bus(buses: impl Iterator<Item = Option<u32>>, bus: u32) -> Option<usize> {
    let mut hits = buses.enumerate().filter(|(_, b)| *b == Some(bus)).map(|(i, _)| i);
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

/// Keeps a successful read, or records the failure under `item`.
fn keep<T>(errors: &mut Vec<ItemError>, item: CapabilityId, r: Result<T, GpuError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            errors.push(ItemError::new(item.as_str(), e));
            None
        }
    }
}

/// Backend for one NVIDIA GPU. It reads, and writes to the driver and the
/// hardware through [`GpuBackend::write_control`] alone: the GPU
/// temperature limit, the power limit in the `total_board_power` policy,
/// the current limits in their own policies, and the platform power budget
/// in the platform controller's packet; and through
/// [`GpuBackend::write_platform_target`], the platform controller's GPU
/// target. To the registry it writes the override values in its own GPU's
/// driver key alone, through the trait's two override writes.
pub struct NvidiaBackend {
    libs: Arc<Mutex<Libs>>,
    id: GpuId,
    /// Position among the NVIDIA adapters; used when no bus location matches.
    index: u32,
    /// The adapter as Windows describes it, when it could be enumerated.
    adapter: Option<DisplayAdapter>,
}

impl NvidiaBackend {
    /// One backend per NVIDIA display adapter present. Empty when there is
    /// none. Missing vendor libraries do not fail this call: each read then
    /// reports the library as unavailable.
    ///
    /// On a machine with exactly one NVIDIA GPU this also opens the platform
    /// power controller's client. Opening it sets nothing; it is closed when
    /// the last backend is dropped.
    pub fn open_all() -> Vec<Self> {
        let nvml = Nvml::load();
        let nvapi = Nvapi::load();
        let mut adapters: Vec<Option<DisplayAdapter>> = enumerate_display_adapters()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.pci.is_some_and(|p| p.vendor_id == NVIDIA_VENDOR_ID))
            .map(Some)
            .collect();
        if adapters.is_empty() {
            // Windows listed nothing: fall back to what NVAPI enumerates.
            let count = match &nvapi {
                Ok(api) => api.physical_gpus().map(|g| g.len()).unwrap_or(0),
                Err(_) => 0,
            };
            adapters = vec![None; count];
        }
        if adapters.is_empty() {
            // No GPU to serve, so nothing is opened for one.
            return Vec::new();
        }
        let platform = power::open_platform(&nvapi, adapters.len());
        let libs = Arc::new(Mutex::new(Libs { platform, nvml, nvapi }));
        let backends = adapters.into_iter().enumerate();
        backends.map(|(i, a)| Self::new(Arc::clone(&libs), i as u32, a)).collect()
    }

    fn new(libs: Arc<Mutex<Libs>>, index: u32, adapter: Option<DisplayAdapter>) -> Self {
        let device_id = adapter.as_ref().and_then(|a| a.pci).map_or(0, |p| p.device_id);
        let id = GpuId::new(format!("nvidia:{device_id:04x}:{index}"));
        Self { libs, id, index, adapter }
    }

    /// Stable id of this GPU.
    pub fn id(&self) -> &GpuId {
        &self.id
    }

    fn bus(&self) -> Option<BusLocation> {
        self.adapter.as_ref().and_then(|a| a.bus)
    }

    fn lock(&self) -> MutexGuard<'_, Libs> {
        self.libs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check(&self, gpu: &GpuId) -> Result<(), GpuError> {
        if *gpu == self.id {
            Ok(())
        } else {
            Err(GpuError::DeviceNotFound)
        }
    }
}

impl NvidiaBackend {
    fn nvml_device<'a>(&self, libs: &'a Libs) -> Result<Device<'a>, GpuError> {
        let nvml = libs.nvml.as_ref().map_err(|e| GpuError::from(e.clone()))?;
        Ok(nvml.device(self.bus().as_ref(), self.index)?)
    }

    fn nvapi_gpu<'a>(&self, libs: &'a Libs) -> Result<PhysicalGpu<'a>, GpuError> {
        let api = libs.nvapi.as_ref().map_err(|e| GpuError::from(e.clone()))?;
        let gpus = api.physical_gpus()?;
        // With a known bus location the index is never used: enumeration
        // order of Windows and NVAPI need not agree on a multi-GPU machine.
        let pick = match self.bus() {
            Some(bus) => pick_by_bus(gpus.iter().map(|g| g.bus_id().ok()), u32::from(bus.bus)),
            None => Some(self.index as usize),
        };
        pick.and_then(|i| gpus.get(i)).copied().ok_or(GpuError::DeviceNotFound)
    }

    /// Identity of this GPU. NVAPI is asked first; NVML and then the Windows
    /// adapter record fill whatever NVAPI could not give. An error is
    /// recorded only for a field that no source could provide.
    pub fn identity(&self) -> Partial<GpuIdentity> {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        let dev = self.nvml_device(&libs);
        let adapter = self.adapter.as_ref();
        let mut errors = Vec::new();
        let mut field = |item: &str, r: Result<String, GpuError>| match r {
            Ok(v) if !v.is_empty() => Some(v),
            Ok(_) => None,
            Err(e) => {
                errors.push(ItemError::new(item, e));
                None
            }
        };

        let name = via(&gpu, |g| g.full_name()).or_else(|_| via(&dev, |d| d.name()));
        let name = field("name", name).or_else(|| adapter.and_then(|a| a.description.clone()));
        let vbios = via(&gpu, |g| g.vbios_version()).or_else(|_| via(&dev, |d| d.vbios_version()));
        let vbios_version = field("vbios_version", vbios);

        let pci = adapter.and_then(|a| a.pci).or_else(|| {
            let p = via(&gpu, |g| g.pci_identifiers()).ok()?;
            Some(PciIds {
                vendor_id: p.device_id as u16,
                device_id: (p.device_id >> 16) as u16,
                subsystem_vendor_id: Some(p.subsystem_id as u16),
                subsystem_device_id: Some((p.subsystem_id >> 16) as u16),
                revision_id: Some(p.revision_id as u8),
            })
        });

        let driver = match &libs.nvapi {
            Ok(api) => api.driver_version().map_err(GpuError::from),
            Err(e) => Err(GpuError::from(e.clone())),
        };
        let (version, branch) = match driver {
            Ok(d) => (Some(format_driver_version(d.packed)), Some(d.branch)),
            Err(e) => {
                let windows = adapter.and_then(|a| a.driver_version.clone());
                if windows.is_none() {
                    errors.push(ItemError::new("driver_version", e));
                }
                (windows, None)
            }
        };
        let memory = via(&dev, |d| d.memory_info()).map(|m| m.total_bytes);
        let memory_total_bytes = match memory {
            Ok(v) => Some(v),
            Err(e) => {
                errors.push(ItemError::new("memory_total_bytes", e));
                None
            }
        };

        let identity = GpuIdentity {
            id: self.id.clone(),
            vendor: GpuVendor::Nvidia,
            name,
            pci,
            bus: self.bus(),
            vbios_version,
            driver: DriverInfo {
                version,
                branch: branch.filter(|b| !b.is_empty()),
                date: adapter.and_then(|a| a.driver_date.clone()),
            },
            memory_total_bytes,
            is_mobile: None,
        };
        Partial::with_errors(identity, errors)
    }
}

/// Turns "the driver answered, but with nothing plausible" into an error.
fn plausible<T>(r: Result<Option<T>, GpuError>, what: &str) -> Result<T, GpuError> {
    r?.ok_or_else(|| GpuError::other(format!("no plausible {what} value was returned")))
}

/// Describes `romOverride*` values as one modification. The evidence holds
/// the value names and their count only, never the value data.
pub fn rom_override_modification(names: &[String]) -> Option<ExternalModification> {
    if names.is_empty() {
        return None;
    }
    Some(ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Another tool has stored power-ceiling override values in this GPU's \
                      driver key, so the limits the driver reports are not factory values."
            .into(),
        evidence: format!("{} value(s): {}", names.len(), names.join(", ")),
    })
}

impl NvidiaBackend {
    fn read_vf_curve(&self) -> Result<VfCurve, GpuError> {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        via(&gpu, |g| g.vf_curve())
    }

    fn read_modifications(&self) -> Partial<Vec<ExternalModification>> {
        let item = CapabilityId::ExternalModifications.as_str();
        let Some(adapter) = self.adapter.as_ref() else {
            return Partial::failed(item, GpuError::other("the display adapter was not found"));
        };
        // Opens the driver key for query only and lists matching binary values.
        match binary_values_with_prefix(&adapter.instance_id, ROM_OVERRIDE_PREFIX) {
            Ok(values) => {
                let names: Vec<String> = values.into_iter().map(|v| v.name).collect();
                Partial::complete(rom_override_modification(&names).into_iter().collect())
            }
            Err(e) => Partial::failed(item, GpuError::other(e.to_string())),
        }
    }
}

impl GpuBackend for NvidiaBackend {
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        self.check(gpu).ok()?;
        Some(self.identity().value)
    }

    fn describe(&self) -> BackendDescription {
        let libs = self.lock();
        let version = libs.nvapi.as_ref().ok().and_then(|api| api.driver_version().ok());
        // The backend is usable when at least one of the two libraries loaded.
        let unavailable = match (&libs.nvml, &libs.nvapi) {
            (Err(e), Err(_)) => Some(GpuError::from(e.clone())),
            _ => None,
        };
        BackendDescription {
            name: "nvidia".into(),
            vendor: GpuVendor::Nvidia,
            library_version: version.map(|d| format_driver_version(d.packed)),
            unavailable,
        }
    }

    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
        match self.check(gpu) {
            Ok(()) => Partial::complete(self.read_capabilities()),
            Err(e) => Partial::failed("capabilities", e),
        }
    }

    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        match self.check(gpu) {
            Ok(()) => self.read_sample(timestamp_ms),
            Err(e) => {
                let mut p = Partial::complete(TelemetrySample::empty(timestamp_ms));
                p.push_error("sample", e);
                p
            }
        }
    }

    fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
        match self.check(gpu) {
            Ok(()) => self.read_all_limits(),
            Err(e) => Partial::failed("limits", e),
        }
    }

    fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
        match self.check(gpu).and_then(|()| self.read_vf_curve()) {
            Ok(curve) => Partial::complete(Some(curve)),
            Err(e) => Partial::failed(CapabilityId::VfCurve.as_str(), e),
        }
    }

    /// The driver's power policies with their roles and limits, the
    /// platform controller's values, the power limit in force with its
    /// source, and the enforced limit. Read-only; it reads megabytes, so it
    /// is not for the sampling loop.
    fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading> {
        match self.check(gpu) {
            Ok(()) => self.read_power_reading(),
            Err(e) => Partial::failed("power", e),
        }
    }

    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        match self.check(gpu) {
            Ok(()) => self.read_modifications(),
            Err(e) => Partial::failed(CapabilityId::ExternalModifications.as_str(), e),
        }
    }

    /// The power-ceiling override values in this GPU's driver key, each as
    /// stored and as decoded, sorted by name. The key is opened for query
    /// alone.
    fn read_override_values(&self, gpu: &GpuId) -> Result<Vec<OverrideValue>, GpuError> {
        self.check(gpu)?;
        self.read_key_values()
    }

    /// Builds the map of the firmware image file `image` against a fresh
    /// read of this GPU's identity, its power policies and the values in
    /// its driver key ([`ceiling::power_map`]). Read-only, and nothing is
    /// kept.
    fn build_power_map(&self, gpu: &GpuId, image: &[u8]) -> Result<PowerMap, MapError> {
        match self.check(gpu) {
            Ok(()) => self.build_map(image),
            Err(error) => Err(MapError::CannotRead(error.to_string())),
        }
    }

    /// The override values that would put `changes` in force on the
    /// firmware version of `map` ([`ceiling::override_values`]). Pure:
    /// nothing is read or written, and no vendor library is needed.
    fn encode_override_values(
        &self,
        gpu: &GpuId,
        map: &PowerMap,
        changes: &[(u32, u32)],
    ) -> Result<Vec<OverrideValue>, GpuError> {
        self.check(gpu)?;
        override_values(map, changes)
    }

    /// Writes `values` to this GPU's driver key. **Writes the registry.**
    /// Another GPU's id is refused, then whatever [`override_writes`]
    /// refuses, and only then is anything written (see [`ceiling`]).
    fn write_override_values(
        &self,
        gpu: &GpuId,
        values: &[OverrideValue],
    ) -> Result<(), GpuError> {
        self.check(gpu)?;
        self.write_key_values(values)
    }

    /// Deletes the values named in `names` from this GPU's driver key.
    /// **Writes the registry.** Another GPU's id is refused, then whatever
    /// [`override_deletions`] refuses, and only then is anything deleted; a
    /// value that is not there is not an error (see [`ceiling`]).
    fn delete_override_values(&self, gpu: &GpuId, names: &[String]) -> Result<(), GpuError> {
        self.check(gpu)?;
        self.delete_key_values(names)
    }

    /// Degraded when either vendor library failed to load or start. The
    /// backend can still be usable through the other one (see `describe`),
    /// but every reading that needs the missing library fails until the
    /// backend is opened again.
    fn health(&self) -> BackendHealth {
        let libs = self.lock();
        library_health(libs.nvml.as_ref().err(), libs.nvapi.as_ref().err())
    }

    /// One reading for each control this GPU has, in the order they are
    /// written in: the GPU temperature limit, the power limit, each current
    /// limit whose policy the driver reports, and the platform power budget
    /// on a machine whose platform controller answers (see the `controls`
    /// submodule). Read-only.
    fn read_controls(&self, gpu: &GpuId) -> Partial<Vec<ControlReading>> {
        match self.check(gpu) {
            Ok(()) => self.read_control_readings(),
            Err(e) => Partial::failed("controls", e),
        }
    }

    /// Sets what `values` names: the GPU temperature limit, the power limit
    /// through the `total_board_power` policy, the current limits through
    /// their own policies, and the platform power budget through the
    /// platform controller's envelope.
    /// **Writes to the driver and to the platform controller.** Only the
    /// engine's apply calls this, after it has validated the values and
    /// written its journal.
    fn write_control(&self, gpu: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        self.check(gpu)?;
        self.write_controls(values)
    }

    /// Sets the platform controller's GPU target, in milliwatts.
    /// **Writes to the platform controller.** Only the engine calls this:
    /// for an apply of the power limit above the factory maximum, for the
    /// put-back of one, and for the hold. Another GPU's id is refused; then,
    /// with get calls only, a client that is not open or does not offer the
    /// set call, and a target above the maximum the `total_board_power`
    /// policy reports now (or no such policy, or no such maximum); and only
    /// then is the packet read again and the target written (see the
    /// `target` submodule). Nothing is read back here.
    fn write_platform_target(&self, gpu: &GpuId, target_mw: u32) -> Result<(), GpuError> {
        self.check(gpu)?;
        self.write_target(target_mw)
    }
}

#[cfg(test)]
mod tests;

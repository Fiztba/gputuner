//! [`GpuBackend`] for NVIDIA GPUs, built on the NVML and NVAPI wrappers.
//!
//! Milestone 1: every call made here is a get or query call. Nothing is
//! written to the driver, the hardware or the registry.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::backend::{BackendDescription, GpuBackend, ItemError, Partial};
use gt_core::baseline::{ExternalModification, ModificationKind};
use gt_core::capability::{CapabilityId, CapabilitySet, CapabilityState};
use gt_core::curve::VfCurve;
use gt_core::error::GpuError;
use gt_core::identity::{BusLocation, DriverInfo, GpuId, GpuIdentity, GpuVendor, PciIds};
use gt_core::limiter::{LimiterReason, LimiterReasons};
use gt_core::limits::{FanRange, GpuLimits, PowerLimits, ThermalLimits};
use gt_core::power_policy::PowerPolicyEntry;
use gt_core::telemetry::{FanReading, TelemetrySample};
use gt_platform::adapter_registry::binary_values_with_prefix;
use gt_platform::devices::{enumerate_display_adapters, DisplayAdapter};

use crate::nvapi::{format_driver_version, Nvapi, NvapiError, PhysicalGpu};
use crate::nvml::{Device, Nvml, NvmlError};

/// PCI vendor id of NVIDIA.
const NVIDIA_VENDOR_ID: u16 = 0x10DE;
/// Reason given for the platform power budget capability.
pub const NEEDS_POWER_BUDGET_MODULE: &str =
    "needs the laptop power-budget module (later milestone)";
/// Reason given for fans when the driver exposes none.
pub const FANS_BY_LAPTOP: &str = "fans are controlled by the laptop";
/// Prefix of the registry values that mark a power-ceiling override.
pub const ROM_OVERRIDE_PREFIX: &str = "romOverride";

impl From<NvmlError> for GpuError {
    fn from(e: NvmlError) -> Self {
        match e {
            NvmlError::LibraryUnavailable => {
                GpuError::LibraryUnavailable { library: "nvml.dll".into() }
            }
            NvmlError::FunctionUnavailable(f) => GpuError::not_supported(f),
            NvmlError::NotSupported => GpuError::not_supported("NVML query"),
            NvmlError::NoPermission => GpuError::AccessDenied { what: "NVML query".into() },
            NvmlError::DeviceNotFound | NvmlError::GpuLost => GpuError::DeviceNotFound,
            NvmlError::MalformedData => GpuError::other("NVML returned malformed data"),
            NvmlError::Other(code) => GpuError::vendor_call("NVML", i64::from(code)),
        }
    }
}

impl From<NvapiError> for GpuError {
    fn from(e: NvapiError) -> Self {
        match e {
            NvapiError::LibraryUnavailable => {
                GpuError::LibraryUnavailable { library: "nvapi64.dll".into() }
            }
            NvapiError::FunctionUnavailable(f) => GpuError::not_supported(f),
            NvapiError::NotSupported => GpuError::not_supported("NVAPI query"),
            NvapiError::NoPermission => GpuError::AccessDenied { what: "NVAPI query".into() },
            NvapiError::DeviceNotFound => GpuError::DeviceNotFound,
            NvapiError::MalformedData => GpuError::other("NVAPI returned malformed data"),
            NvapiError::Other(status) => GpuError::vendor_call("NVAPI", i64::from(status)),
        }
    }
}

/// Decodes the NVML clocks-event-reasons mask, using the bit meanings NVIDIA
/// publishes in the NVML API reference. Bits without a published meaning are
/// reported as [`LimiterReason::Other`]; the raw mask is always kept.
///
/// The values are the `nvmlClocksEventReason*` definitions in NVIDIA's
/// published `nvml.h` (as shipped in NVIDIA's go-nvml repository), which
/// includes the two newer reasons: `nvmlClocksEventReasonBoardLimit` = 0x200
/// ("board limit policy is limiting clocks") and
/// `nvmlClocksEventReasonReliability` = 0x400 ("reliability policy is
/// limiting clocks"). 0x400 was also checked on an RTX 4090 Laptop GPU
/// (driver 621.14): `nvidia-smi` reported `clocks_event_reasons.reliability`
/// active, and nothing else, for an active mask of exactly 0x400.
///
/// Hardware slowdown (0x008) is an umbrella: `nvidia-smi` lists hardware
/// thermal slowdown (0x040) and hardware power-brake slowdown (0x080) beneath
/// it. When one of those names the cause, the umbrella adds nothing; on its
/// own it has no more specific neutral meaning and is reported as `Other`.
pub fn decode_limiter_mask(mask: u64) -> LimiterReasons {
    const HW_SLOWDOWN: u64 = 0x008;
    const HW_SLOWDOWN_CAUSES: u64 = 0x040 | 0x080;
    const PUBLISHED: [(u64, LimiterReason); 10] = [
        (0x001, LimiterReason::Idle),             // GPU idle
        (0x002, LimiterReason::LockedClocks),     // applications clocks setting
        (0x004, LimiterReason::Power),            // software power cap
        (0x010, LimiterReason::Sync),             // sync boost
        (0x020, LimiterReason::Thermal),          // software thermal slowdown
        (0x040, LimiterReason::ThermalHardware),  // hardware thermal slowdown
        (0x080, LimiterReason::PowerBrake),       // hardware power-brake slowdown
        (0x100, LimiterReason::DisplayClock),     // display clock setting
        (0x200, LimiterReason::BoardLimit),       // board limit policy
        (0x400, LimiterReason::VoltageReliability), // reliability policy
    ];
    let mut reasons = Vec::new();
    let mut known = HW_SLOWDOWN;
    for (bit, reason) in PUBLISHED {
        known |= bit;
        if mask & bit != 0 {
            reasons.push(reason);
        }
    }
    if mask & HW_SLOWDOWN != 0 && mask & HW_SLOWDOWN_CAUSES == 0 {
        reasons.push(LimiterReason::Other);
    }
    if mask & !known != 0 {
        reasons.push(LimiterReason::Other);
    }
    if reasons.is_empty() {
        reasons.push(LimiterReason::None);
    }
    LimiterReasons::new(reasons, mask)
}

/// The two vendor libraries, each loaded once and shared by every backend.
struct Libs {
    nvml: Result<Nvml, NvmlError>,
    nvapi: Result<Nvapi, NvapiError>,
}

// SAFETY: `Libs` holds a module handle and resolved function pointers. Both
// are process-wide and not tied to the loading thread, and NVML and NVAPI
// accept calls from any thread. `Libs` is only reachable through a `Mutex`,
// so calls are additionally serialised.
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

/// Read-only backend for one NVIDIA GPU.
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
    pub fn open_all() -> Vec<Self> {
        let libs = Arc::new(Mutex::new(Libs { nvml: Nvml::load(), nvapi: Nvapi::load() }));
        let mut adapters: Vec<Option<DisplayAdapter>> = enumerate_display_adapters()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.pci.is_some_and(|p| p.vendor_id == NVIDIA_VENDOR_ID))
            .map(Some)
            .collect();
        if adapters.is_empty() {
            // Windows listed nothing: fall back to what NVAPI enumerates.
            let guard = libs.lock().unwrap_or_else(PoisonError::into_inner);
            let count = match &guard.nvapi {
                Ok(api) => api.physical_gpus().map(|g| g.len()).unwrap_or(0),
                Err(_) => 0,
            };
            adapters = vec![None; count];
        }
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

impl NvidiaBackend {
    fn read_sample(&self, timestamp_ms: u64) -> Partial<TelemetrySample> {
        use CapabilityId as C;
        let libs = self.lock();
        let dev = self.nvml_device(&libs);
        let gpu = self.nvapi_gpu(&libs);
        let mut s = TelemetrySample::empty(timestamp_ms);
        let mut errors = Vec::new();
        let e = &mut errors;

        s.power_mw = keep(e, C::PowerDraw, via(&dev, |d| d.power_usage_mw()));
        s.power_limit_mw = keep(e, C::PowerLimit, via(&dev, |d| d.power_limit_mw()));
        s.temp_limit_mc = keep(e, C::ThermalLimit, via(&gpu, |g| g.thermal_policy_limit_mc()));
        let core = via(&gpu, |g| g.core_temperature_mc()).or_else(|_| {
            via(&dev, |d| d.temperature_c()).map(|c| c.min(1000) as i32 * 1000)
        });
        s.core_temp_mc = keep(e, C::TempCore, core);
        let hotspot = plausible(via(&gpu, |g| g.hotspot_mc()), "hotspot temperature");
        s.hotspot_temp_mc = keep(e, C::TempHotspot, hotspot);
        if let Some(clocks) = keep(e, C::Clocks, via(&gpu, |g| g.clock_frequencies())) {
            s.core_clock_khz = clocks.graphics_khz;
            s.memory_clock_khz = clocks.memory_khz;
        }
        let voltage = plausible(via(&gpu, |g| g.core_voltage_uv()), "core voltage");
        s.core_voltage_uv = keep(e, C::Voltage, voltage);
        if let Some(u) = keep(e, C::Utilisation, via(&dev, |d| d.utilization())) {
            s.gpu_util_percent = Some(u.gpu_percent);
            s.memory_util_percent = Some(u.memory_percent);
        }
        if let Some(m) = keep(e, C::MemoryUse, via(&dev, |d| d.memory_info())) {
            s.memory_used_bytes = Some(m.used_bytes);
            s.memory_total_bytes = Some(m.total_bytes);
        }
        // Zero fans is a valid answer (the laptop drives them), not an error.
        let count = keep(e, C::Fans, via(&dev, |d| d.fan_count())).unwrap_or(0);
        for index in 0..count.min(16) {
            let duty = keep(e, C::Fans, via(&dev, |d| d.fan_speed_percent(index)));
            s.fans.push(FanReading { index, speed_rpm: None, duty_percent: duty });
        }
        let mask = keep(e, C::LimiterReasons, via(&dev, |d| d.clocks_event_reasons()));
        s.limiter = mask.map(decode_limiter_mask);
        Partial::with_errors(s, errors)
    }

    fn read_all_limits(&self) -> Partial<GpuLimits> {
        use CapabilityId as C;
        let libs = self.lock();
        let dev = self.nvml_device(&libs);
        let gpu = self.nvapi_gpu(&libs);
        let mut errors = Vec::new();
        let e = &mut errors;

        let range = keep(e, C::PowerLimit, via(&dev, |d| d.power_limit_constraints_mw()));
        let power = PowerLimits {
            min_power_mw: range.map(|r| r.0),
            default_power_mw: keep(e, C::PowerLimit, via(&dev, |d| d.power_limit_default_mw())),
            max_power_mw: range.map(|r| r.1),
            current_power_mw: keep(e, C::PowerLimit, via(&dev, |d| d.power_limit_mw())),
        };
        let info = keep(e, C::ThermalLimit, via(&gpu, |g| g.thermal_policy_info()));
        let current = keep(e, C::ThermalLimit, via(&gpu, |g| g.thermal_policy_limit_mc()));
        let thermal = ThermalLimits {
            min_temp_mc: info.map(|i| i.min_mc),
            default_temp_mc: info.map(|i| i.default_mc),
            max_temp_mc: info.map(|i| i.max_mc),
            current_temp_mc: current,
        };
        let mut limits = GpuLimits {
            power: (power != PowerLimits::default()).then_some(power),
            thermal: (thermal != ThermalLimits::default()).then_some(thermal),
            ..GpuLimits::default()
        };
        // Only Ok(0) means "no fans". A failed count is recorded under Fans,
        // so an empty list with a Fans error reads as unknown, not as none.
        let fan_count: Option<u32> = keep(e, C::Fans, via(&dev, |d| d.fan_count()));
        if let Some(fan_count) = fan_count.filter(|n| *n > 0) {
            let range = keep(e, C::Fans, via(&dev, |d| d.fan_speed_range_percent()));
            limits.fans.extend((0..fan_count.min(16)).map(|index| FanRange {
                index,
                min_percent: range.map(|r| r.0),
                max_percent: range.map(|r| r.1),
                min_rpm: None,
                max_rpm: None,
            }));
        }
        Partial::with_errors(limits, errors)
    }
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

    fn read_capabilities(&self) -> CapabilitySet {
        use CapabilityId as C;
        let read_only_if = |ok: bool, reason: String| {
            if ok {
                CapabilityState::ReadOnly
            } else {
                CapabilityState::unavailable(reason)
            }
        };
        let mut set = CapabilitySet::new();
        let identity = self.identity().value;
        let known = identity.name.is_some() || identity.vbios_version.is_some();
        set.set(C::Identity, read_only_if(known, "neither NVAPI nor NVML answered".into()));

        let sample = self.read_sample(0);
        let limits = self.read_all_limits();
        for id in [C::PowerDraw, C::TempCore, C::TempHotspot, C::Clocks, C::Voltage] {
            let err = sample.error_for(id.as_str());
            set.set(id, read_only_if(err.is_none(), err.map(ToString::to_string).unwrap_or_default()));
        }
        for id in [C::Utilisation, C::MemoryUse, C::LimiterReasons] {
            let err = sample.error_for(id.as_str());
            set.set(id, read_only_if(err.is_none(), err.map(ToString::to_string).unwrap_or_default()));
        }
        // A limit counts as readable only when the whole range could be read.
        for id in [C::PowerLimit, C::ThermalLimit] {
            let err = sample.error_for(id.as_str()).or(limits.error_for(id.as_str()));
            set.set(id, read_only_if(err.is_none(), err.map(ToString::to_string).unwrap_or_default()));
        }
        let fans = match sample.error_for(C::Fans.as_str()) {
            Some(e) => CapabilityState::unavailable(e.to_string()),
            None if sample.value.fans.is_empty() => CapabilityState::unavailable(FANS_BY_LAPTOP),
            None => CapabilityState::ReadOnly,
        };
        set.set(C::Fans, fans);
        set.set(C::TempMemory, CapabilityState::unavailable("no memory temperature query is used"));
        set.set(C::PlatformPowerBudget, CapabilityState::unavailable(NEEDS_POWER_BUDGET_MODULE));
        let curve = match self.read_vf_curve() {
            Ok(c) if c.is_empty() => {
                CapabilityState::unavailable("the driver returned no usable curve points")
            }
            Ok(_) => CapabilityState::ReadOnly,
            Err(e) => CapabilityState::unavailable(e.to_string()),
        };
        set.set(C::VfCurve, curve);
        let mods = self.read_modifications();
        let reason = mods.errors.first().map(|e| e.error.to_string()).unwrap_or_default();
        set.set(C::ExternalModifications, read_only_if(mods.is_complete(), reason));
        set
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

    fn read_power_policies(&self, gpu: &GpuId) -> Partial<Vec<PowerPolicyEntry>> {
        let reason = self.check(gpu).err();
        let reason = reason.unwrap_or_else(|| GpuError::not_supported(NEEDS_POWER_BUDGET_MODULE));
        Partial::failed(CapabilityId::PlatformPowerBudget.as_str(), reason)
    }

    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        match self.check(gpu) {
            Ok(()) => self.read_modifications(),
            Err(e) => Partial::failed(CapabilityId::ExternalModifications.as_str(), e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_mask_uses_published_bits_and_keeps_raw() {
        let none = decode_limiter_mask(0);
        assert_eq!(none.reasons(), &[LimiterReason::None]);
        assert!(!none.is_limiting());
        let r = decode_limiter_mask(0x4 | 0x20 | 0x80);
        assert!(r.contains(LimiterReason::Power));
        assert!(r.contains(LimiterReason::Thermal));
        assert!(r.contains(LimiterReason::PowerBrake));
        assert_eq!(r.raw_mask(), 0xA4);
        assert!(decode_limiter_mask(0x1).contains(LimiterReason::Idle));
        assert!(decode_limiter_mask(0x40).contains(LimiterReason::ThermalHardware));
        let unknown = decode_limiter_mask(1 << 40);
        assert_eq!(unknown.reasons(), &[LimiterReason::Other]);
        assert_eq!(unknown.raw_mask(), 1 << 40);
    }

    #[test]
    fn limiter_mask_decodes_reliability_and_board_limit() {
        // What this machine reports while boosting at full voltage.
        let reliability = decode_limiter_mask(0x400);
        assert_eq!(reliability.reasons(), &[LimiterReason::VoltageReliability]);
        assert_eq!(reliability.raw_mask(), 0x400);
        assert!(reliability.is_limiting());

        let board = decode_limiter_mask(0x200);
        assert_eq!(board.reasons(), &[LimiterReason::BoardLimit]);
        assert_eq!(board.raw_mask(), 0x200);

        let both = decode_limiter_mask(0x200 | 0x400 | 0x4);
        assert_eq!(
            both.reasons(),
            &[LimiterReason::Power, LimiterReason::VoltageReliability, LimiterReason::BoardLimit]
        );
        assert_eq!(both.raw_mask(), 0x604);
        assert!(!both.contains(LimiterReason::Other));
    }

    #[test]
    fn limiter_mask_reports_unknown_higher_bits_as_other() {
        // The first bit above everything this build has a name for.
        let next = decode_limiter_mask(0x800);
        assert_eq!(next.reasons(), &[LimiterReason::Other]);
        assert_eq!(next.raw_mask(), 0x800);
        // An unknown bit beside known ones keeps both, and the raw mask.
        let mixed = decode_limiter_mask(0x800 | 0x400);
        assert_eq!(mixed.reasons(), &[LimiterReason::VoltageReliability, LimiterReason::Other]);
        assert_eq!(mixed.raw_mask(), 0xC00);
    }

    #[test]
    fn hardware_slowdown_umbrella_defers_to_its_named_cause() {
        // Umbrella plus hardware thermal slowdown: only the cause is reported.
        let thermal = decode_limiter_mask(0x008 | 0x040);
        assert_eq!(thermal.reasons(), &[LimiterReason::ThermalHardware]);
        assert_eq!(thermal.raw_mask(), 0x048);
        // Umbrella plus power brake.
        let brake = decode_limiter_mask(0x008 | 0x080);
        assert_eq!(brake.reasons(), &[LimiterReason::PowerBrake]);
        // The umbrella alone names no cause, so it is still reported, as Other.
        let alone = decode_limiter_mask(0x008);
        assert_eq!(alone.reasons(), &[LimiterReason::Other]);
        assert!(alone.is_limiting());
        assert_eq!(alone.raw_mask(), 0x008);
    }

    #[test]
    fn bus_match_never_guesses() {
        let buses = |v: &[Option<u32>]| v.to_vec().into_iter();
        assert_eq!(pick_by_bus(buses(&[Some(1), Some(2)]), 2), Some(1));
        assert_eq!(pick_by_bus(buses(&[Some(1), Some(2)]), 3), None);
        assert_eq!(pick_by_bus(buses(&[None, None]), 0), None);
        assert_eq!(pick_by_bus(buses(&[Some(1), Some(1)]), 1), None);
        assert_eq!(pick_by_bus(buses(&[]), 1), None);
    }

    #[test]
    fn failed_fan_count_is_recorded_not_zero() {
        let mut errors = Vec::new();
        let dev: Result<(), GpuError> = Err(GpuError::DeviceNotFound);
        let n: Option<u32> =
            keep(&mut errors, CapabilityId::Fans, via(&dev, |_| Ok::<u32, GpuError>(0)));
        assert_eq!(n, None);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn rom_override_evidence_is_names_and_count_only() {
        assert!(rom_override_modification(&[]).is_none());
        let names = vec!["romOverrideA".to_string(), "romOverrideB".to_string()];
        let m = rom_override_modification(&names).unwrap();
        assert_eq!(m.kind, ModificationKind::RomOverridePresent);
        assert_eq!(m.evidence, "2 value(s): romOverrideA, romOverrideB");
    }

    #[test]
    fn errors_map_to_core_errors() {
        assert_eq!(GpuError::from(NvmlError::GpuLost), GpuError::DeviceNotFound);
        assert_eq!(GpuError::from(NvapiError::Other(-9)), GpuError::vendor_call("NVAPI", -9));
        let r: Result<u32, GpuError> = via(&Err::<u8, _>(GpuError::DeviceNotFound), |_| Ok::<u32, NvmlError>(1));
        assert_eq!(r, Err(GpuError::DeviceNotFound));
        assert!(plausible::<u32>(Ok(None), "x").is_err());
    }

    #[test]
    fn a_foreign_gpu_id_is_refused() {
        for b in NvidiaBackend::open_all() {
            let other = GpuId::new("someone-else");
            assert_eq!(b.read_limits(&other).error_for("limits"), Some(&GpuError::DeviceNotFound));
            assert!(b.read_curve(&other).value.is_none());
        }
    }
}

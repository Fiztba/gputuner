//! [`GpuBackend`] for one Intel GPU: the generic backend, with what Intel's
//! control library adds.
//!
//! The library is optional. Without it the GPU is read through Windows, as
//! any other, and every item that is missing says why. That is no reason to
//! repeat the discovery ([`GpuBackend::health`] is ready): the library is
//! started again from here, a few times, at a sampling pass
//! ([`gt_core::library`]).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gt_core::closing::{Close, Closing};
use gt_core::fans::NO_FANS_OF_ITS_OWN;
use gt_core::library::{Library, RETRY_AFTER};
use gt_core::{
    BackendDescription, BackendHealth, CapabilityId, CapabilitySet, CapabilityState, DriverInfo,
    ExternalModification, GpuBackend, GpuError, GpuId, GpuIdentity, GpuLimits, GpuVendor, ItemError,
    Partial, PowerReading, TelemetrySample, VfCurve,
};
use gt_gpu_generic::backend::NVIDIA_ONLY;
use gt_gpu_generic::{device_of, AdapterInfo, GenericBackend};
use gt_platform::devices::DisplayAdapter;

use crate::igcl::{start_as_needed, Adapter, ControlLibrary, Igcl, IgclError};
use crate::readings::{is_same_moment, rates, Counters, Rates, Readings};

/// The item under which a fault of the library is reported.
pub const LIBRARY_ITEM: &str = "intel_library";
/// Why an item the library has no value for is missing.
pub const NOT_REPORTED: &str = "Intel's driver does not report it for this GPU";
/// Why integrated graphics have no power reading.
pub const PACKAGE_POWER: &str =
    "Intel's driver reports the whole processor's power here, not the GPU's";
/// Why nothing can be set yet.
pub const NOT_BUILT: &str = "not built for Intel GPUs yet";

type Shared = Library<Box<dyn ControlLibrary>, IgclError>;

/// The adapter `info` in the library's list, with its position there.
fn listed(library: &dyn ControlLibrary, info: &AdapterInfo) -> Result<(usize, Adapter), IgclError> {
    let mut listed = library.adapters().iter().copied().enumerate();
    listed.find(|(_, adapter)| adapter.luid == info.luid).ok_or(IgclError::NotListed)
}

/// One reading of the adapter `info`, with the adapter.
fn read(library: &dyn ControlLibrary, info: &AdapterInfo) -> Result<(Adapter, Readings), IgclError> {
    let (position, adapter) = listed(library, info)?;
    let raw = library.telemetry(position)?;
    Ok((adapter, Readings::of(&raw)))
}

/// The last counters read, and what they and those before them said.
#[derive(Default)]
struct Counted {
    last: Option<Counters>,
    rates: Rates,
}

impl Counted {
    /// Takes `now` in and returns the rates up to it.
    fn take(&mut self, now: Option<Counters>) -> Rates {
        match (self.last, now) {
            (Some(last), Some(now)) if is_same_moment(&last, &now) => {}
            (Some(last), Some(now)) => {
                *self = Self { last: Some(now), rates: rates(&last, &now) };
            }
            (_, now) => *self = Self { last: now, rates: Rates::default() },
        }
        self.rates
    }
}

/// Read-only backend for one Intel GPU.
pub struct IntelBackend {
    generic: GenericBackend,
    shared: Arc<Closing<Shared>>,
    /// Windows' record of the device: its bus address and driver.
    device: Option<DisplayAdapter>,
    counted: Mutex<Counted>,
}

/// Takes over the generic backends of Intel's GPUs. The library is started
/// once for all of them, and not at all when there are none; that it does not
/// start is no error here.
pub fn open_all(generic: Vec<GenericBackend>) -> Vec<IntelBackend> {
    if generic.is_empty() {
        return Vec::new();
    }
    let start = || start_as_needed(Igcl::start).map(|started| Box::new(started) as Box<_>);
    let shared = Arc::new(Closing::new(Shared::new(Box::new(start), RETRY_AFTER)));
    let present = gt_platform::devices::enumerate_display_adapters().unwrap_or_default();
    let open = |generic| IntelBackend::new(generic, Arc::clone(&shared), &present);
    generic.into_iter().map(open).collect()
}

impl IntelBackend {
    fn new(
        generic: GenericBackend,
        shared: Arc<Closing<Shared>>,
        present: &[DisplayAdapter],
    ) -> Self {
        let device = device_of(generic.adapter(), present);
        Self { generic, shared, device, counted: Mutex::default() }
    }

    /// The GPU's id: the generic backend's, whether or not the library runs.
    pub fn id(&self) -> &GpuId {
        self.generic.id()
    }

    /// What Windows says about the GPU, with its bus address and its driver.
    /// A fault of the library is reported beside it.
    pub fn identity(&self) -> Partial<GpuIdentity> {
        let mut identity = self.generic.identity();
        if let Some(device) = &self.device {
            identity.bus = device.bus;
            identity.driver = DriverInfo {
                version: device.driver_version.clone(),
                branch: None,
                date: device.driver_date.clone(),
            };
        }
        let mut out = Partial::complete(identity);
        let shared = self.shared.lock();
        let listed = shared.get().and_then(|library| listed(library.as_ref(), self.generic.adapter()));
        if let Err(error) = listed {
            if !error.is_not_offered() {
                out.push_error(LIBRARY_ITEM, error.into());
            }
        }
        out
    }

    fn check(&self, gpu: &GpuId) -> Result<(), GpuError> {
        if gpu == self.id() {
            Ok(())
        } else {
            Err(GpuError::DeviceNotFound)
        }
    }

    /// Puts what the library read into `sample`. What it has no value for
    /// keeps what Windows said.
    fn fill(&self, sample: &mut TelemetrySample, adapter: &Adapter, read: Readings) {
        let mut counted = self.counted.lock().unwrap_or_else(PoisonError::into_inner);
        let rates = counted.take(read.counters);
        sample.gpu_util_percent = rates.busy_percent.or(sample.gpu_util_percent);
        sample.core_temp_mc = read.temperature_mc.or(sample.core_temp_mc);
        sample.memory_temp_mc = read.memory_temperature_mc;
        sample.core_clock_khz = read.clock_khz;
        sample.memory_clock_khz = read.memory_clock_khz;
        sample.core_voltage_uv = read.voltage_uv;
        sample.fans = read.fans;
        if !adapter.integrated {
            sample.power_mw = rates.power_mw;
            sample.limiter = Some(read.limiter);
        }
    }
}

/// What the library adds to the capabilities: each item it has a value for
/// can be read. Pure.
fn capabilities_of(set: &mut CapabilitySet, read: Result<(Adapter, Readings), IgclError>) {
    use CapabilityId as C;
    let missing =
        [C::PowerDraw, C::TempHotspot, C::TempMemory, C::Clocks, C::Voltage, C::Fans, C::LimiterReasons];
    let (adapter, read) = match read {
        Ok(read) => read,
        Err(why) => {
            for id in missing {
                set.set(id, CapabilityState::unavailable(why.to_string()));
            }
            return;
        }
    };
    let state = |there: bool, why: &str| {
        if there {
            CapabilityState::ReadOnly
        } else {
            CapabilityState::unavailable(why)
        }
    };
    let energy = read.counters.is_some_and(|counters| counters.has_energy());
    let power = match adapter.integrated {
        true => CapabilityState::unavailable(PACKAGE_POWER),
        false => state(energy, NOT_REPORTED),
    };
    set.set(C::PowerDraw, power);
    set.set(C::TempHotspot, state(false, NOT_REPORTED));
    set.set(C::TempMemory, state(read.memory_temperature_mc.is_some(), NOT_REPORTED));
    set.set(C::Clocks, state(read.clock_khz.is_some(), NOT_REPORTED));
    set.set(C::Voltage, state(read.voltage_uv.is_some(), NOT_REPORTED));
    set.set(C::Fans, state(!read.fans.is_empty(), NO_FANS_OF_ITS_OWN));
    set.set(C::LimiterReasons, state(!adapter.integrated, NOT_REPORTED));
    if read.temperature_mc.is_some() {
        set.set(C::TempCore, CapabilityState::ReadOnly);
    } else if !set.state(C::TempCore).is_some_and(CapabilityState::is_readable) {
        set.set(C::TempCore, state(false, NOT_REPORTED));
    }
}

impl GpuBackend for IntelBackend {
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        self.check(gpu).ok()?;
        Some(self.identity().value)
    }

    fn describe(&self) -> BackendDescription {
        let shared = self.shared.lock();
        BackendDescription {
            name: "intel".into(),
            vendor: GpuVendor::Intel,
            library_version: shared.get().ok().map(|library| library.version()),
            unavailable: shared.is_closed().then(|| IgclError::Closed.into()),
        }
    }

    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
        let mut out = self.generic.capabilities(gpu);
        if !out.is_complete() {
            return out;
        }
        use CapabilityId as C;
        for id in [C::PowerLimit, C::ThermalLimit, C::VfCurve, C::ExternalModifications] {
            out.value.set(id, CapabilityState::unavailable(NOT_BUILT));
        }
        for id in [C::PlatformPowerBudget, C::PowerPolicies, C::PowerCeilingOverride] {
            out.value.set(id, CapabilityState::unavailable(NVIDIA_ONLY));
        }
        let shared = self.shared.lock();
        let read = shared.get().and_then(|library| read(library.as_ref(), self.generic.adapter()));
        capabilities_of(&mut out.value, read);
        out
    }

    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        let read = match self.check(gpu) {
            Ok(()) => {
                let info = self.generic.adapter();
                self.shared.lock().pass(|library| read(library.as_ref(), info))
            }
            Err(error) => {
                let errors = vec![ItemError::new("sample", error)];
                return Partial::with_errors(TelemetrySample::empty(timestamp_ms), errors);
            }
        };
        if read == Err(IgclError::Closed) {
            let errors = vec![ItemError::new("sample", IgclError::Closed.into())];
            return Partial::with_errors(TelemetrySample::empty(timestamp_ms), errors);
        }
        let mut out = self.generic.sample(gpu, timestamp_ms);
        match read {
            Ok((adapter, read)) => self.fill(&mut out.value, &adapter, read),
            Err(error) if error.is_not_offered() => {}
            Err(error) => out.push_error(LIBRARY_ITEM, error.into()),
        }
        out
    }

    fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
        self.generic.read_limits(gpu)
    }

    fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
        self.generic.read_curve(gpu)
    }

    fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading> {
        self.generic.read_power(gpu)
    }

    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        self.generic.detect_modifications(gpu)
    }

    /// Ready without the library as well (see the module's documentation);
    /// degraded once it was closed for the adapter.
    fn health(&self) -> BackendHealth {
        if self.shared.lock().is_closed() {
            BackendHealth::Degraded(IgclError::Closed.to_string())
        } else {
            BackendHealth::Ready
        }
    }

    /// Closes the library for every GPU of this discovery.
    fn close_within(&self, limit: Duration) -> bool {
        self.shared.close_within(limit)
    }
}

#[cfg(test)]
mod tests;

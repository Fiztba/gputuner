//! [`GpuBackend`] for one AMD GPU: the generic backend, with what AMD's ADLX
//! library adds.
//!
//! The library is optional, as Intel's is: without it the GPU is read
//! through Windows, every item that is missing says why, and that is no
//! reason to repeat the discovery ([`GpuBackend::health`] is ready). It is
//! started again from here ([`gt_core::library`]); in a service that is also
//! when somebody has signed in.

use std::sync::Arc;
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

use crate::adlx::{Adapter, AdlxError, Metric, MetricsLibrary, Shared as Adlx};
use crate::readings::Readings;

/// The item under which a fault of the library is reported.
pub const LIBRARY_ITEM: &str = "amd_library";
/// Why an item the library does not support is missing.
pub const NOT_REPORTED: &str = "AMD's driver does not report it for this GPU";
/// Why a processor's own graphics have no power reading.
pub const WHOSE_POWER: &str =
    "AMD's driver does not say whether its figure is the GPU's or the whole processor's";
/// Why there is no word on what holds the clock down.
pub const NO_LIMITER: &str = "AMD's driver does not say what holds the clock down";
/// Why nothing can be set yet.
pub const NOT_BUILT: &str = "not built for AMD GPUs yet";

type Shared = Library<Box<dyn MetricsLibrary>, AdlxError>;

/// The adapter `info` in the library's list, with its position there.
fn listed(library: &dyn MetricsLibrary, info: &AdapterInfo) -> Result<(usize, Adapter), AdlxError> {
    let mut listed = library.adapters().iter().copied().enumerate();
    listed.find(|(_, adapter)| adapter.luid == info.luid).ok_or(AdlxError::NotListed)
}

/// One reading of the adapter `info`, with the adapter.
fn read(library: &dyn MetricsLibrary, info: &AdapterInfo) -> Result<(Adapter, Readings), AdlxError> {
    let (position, adapter) = listed(library, info)?;
    let raw = library.metrics(position)?;
    Ok((adapter, Readings::of(&raw)))
}

/// Read-only backend for one AMD GPU.
pub struct AmdBackend {
    generic: GenericBackend,
    shared: Arc<Closing<Shared>>,
    /// Windows' record of the device: its bus address and driver.
    device: Option<DisplayAdapter>,
}

/// Takes over the generic backends of AMD's GPUs. The library is started
/// once for all of them, and not at all when there are none; that it does not
/// start is no error here.
pub fn open_all(generic: Vec<GenericBackend>) -> Vec<AmdBackend> {
    if generic.is_empty() {
        return Vec::new();
    }
    let start = || Adlx::start().map(|started| Box::new(started) as Box<_>);
    let shared = Arc::new(Closing::new(Shared::new(Box::new(start), RETRY_AFTER)));
    let present = gt_platform::devices::enumerate_display_adapters().unwrap_or_default();
    let open = |generic| AmdBackend::new(generic, Arc::clone(&shared), &present);
    generic.into_iter().map(open).collect()
}

impl AmdBackend {
    fn new(
        generic: GenericBackend,
        shared: Arc<Closing<Shared>>,
        present: &[DisplayAdapter],
    ) -> Self {
        let device = device_of(generic.adapter(), present);
        Self { generic, shared, device }
    }

    /// The GPU's id: the generic backend's, whether or not the library runs.
    pub fn id(&self) -> &GpuId {
        self.generic.id()
    }

    /// What the library lists for this GPU, or why it lists nothing.
    fn listed(&self) -> Result<Adapter, AdlxError> {
        let shared = self.shared.lock();
        let found = shared.get().and_then(|library| listed(library.as_ref(), self.generic.adapter()));
        found.map(|(_, adapter)| adapter)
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
        if let Err(error) = self.listed() {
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
}

/// Puts what the library read into `sample`. What it has no value for keeps
/// what Windows said. Pure.
fn fill(sample: &mut TelemetrySample, adapter: &Adapter, read: Readings) {
    sample.gpu_util_percent = read.busy_percent.or(sample.gpu_util_percent);
    sample.core_temp_mc = read.temperature_mc.or(sample.core_temp_mc);
    sample.hotspot_temp_mc = read.hotspot_mc;
    sample.memory_temp_mc = read.memory_temperature_mc;
    sample.core_clock_khz = read.clock_khz;
    sample.memory_clock_khz = read.memory_clock_khz;
    sample.core_voltage_uv = read.voltage_uv;
    sample.fans = read.fans;
    if adapter.card {
        sample.power_mw = read.power_mw;
    }
}

/// What the library adds to the capabilities: what it says it supports can
/// be read. Pure.
fn capabilities_of(set: &mut CapabilitySet, listed: Result<Adapter, AdlxError>) {
    use CapabilityId as C;
    set.set(C::LimiterReasons, CapabilityState::unavailable(NO_LIMITER));
    let adapter = match listed {
        Ok(adapter) => adapter,
        Err(why) => {
            for id in [C::PowerDraw, C::TempHotspot, C::TempMemory, C::Clocks, C::Voltage, C::Fans] {
                set.set(id, CapabilityState::unavailable(why.to_string()));
            }
            return;
        }
    };
    let state = |metrics: &[Metric], why: &str| {
        if metrics.iter().any(|metric| adapter.supported.has(*metric)) {
            CapabilityState::ReadOnly
        } else {
            CapabilityState::unavailable(why)
        }
    };
    let power = match adapter.card {
        true => state(&[Metric::BoardPower, Metric::ChipPower], NOT_REPORTED),
        false => CapabilityState::unavailable(WHOSE_POWER),
    };
    set.set(C::PowerDraw, power);
    set.set(C::TempHotspot, state(&[Metric::Hotspot], NOT_REPORTED));
    set.set(C::TempMemory, state(&[Metric::MemoryTemperature], NOT_REPORTED));
    set.set(C::Clocks, state(&[Metric::Clock], NOT_REPORTED));
    set.set(C::Voltage, state(&[Metric::Voltage], NOT_REPORTED));
    set.set(C::Fans, state(&[Metric::FanSpeed, Metric::FanDuty], NO_FANS_OF_ITS_OWN));
    if !set.state(C::TempCore).is_some_and(CapabilityState::is_readable) {
        set.set(C::TempCore, state(&[Metric::Temperature], NOT_REPORTED));
    }
}

impl GpuBackend for AmdBackend {
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        self.check(gpu).ok()?;
        Some(self.identity().value)
    }

    fn describe(&self) -> BackendDescription {
        let shared = self.shared.lock();
        let version = shared.get().ok().map(|library| library.version());
        BackendDescription {
            name: "amd".into(),
            vendor: GpuVendor::Amd,
            library_version: version.filter(|version| !version.is_empty()),
            unavailable: shared.is_closed().then(|| AdlxError::Closed.into()),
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
        capabilities_of(&mut out.value, self.listed());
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
        if read == Err(AdlxError::Closed) {
            let errors = vec![ItemError::new("sample", AdlxError::Closed.into())];
            return Partial::with_errors(TelemetrySample::empty(timestamp_ms), errors);
        }
        let mut out = self.generic.sample(gpu, timestamp_ms);
        match read {
            Ok((adapter, read)) => fill(&mut out.value, &adapter, read),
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
            BackendHealth::Degraded(AdlxError::Closed.to_string())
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

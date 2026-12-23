//! Fake backends shared by the unit tests. Nothing here touches hardware.
//!
//! [`Fake`] is a GPU backend whose answers a test chooses. With a
//! [`FakeLimit`] it has one control, a GPU temperature limit that lives in
//! memory: it can be read, written, made to fail, made to read back a
//! different value, and changed behind the engine's back. With
//! [`FakeControls`] it has several such controls at once (the temperature
//! limit, the power limit, the three current limits, the platform power
//! budget), one record of every
//! write across them, and on request the real platform controller's floor
//! under the budget. With a [`FakeCeiling`] it
//! has a driver key, held in memory, whose override values a test chooses
//! and which the backend's two writing calls change (with faults on
//! request), builds the map a test chose for each firmware image, and
//! encodes override values in the driver's form (or refuses to, when told).
//! With a [`FakeCurve`] it has a V/F curve, whose driver takes, refuses,
//! rounds, ignores or strays from a set as a test chooses.
//! With a [`FakePlatform`] it has a laptop's platform power controller,
//! whose GPU target `write_platform_target` changes, clearing the board
//! power policy's own limit as the real controller does.
//! A [`CeilingRegistry`] is a display class key over that driver key, for
//! the offline removal and the removal in Safe Mode. A ceiling of this
//! app's in force can be made up in memory ([`fake_ceiling_on_trial`]):
//! together with a power limit whose reported maximum is raised above the
//! factory maximum of the map, it gives a control with a ceiling. A
//! [`FakePowerPlan`] is the machine's power plans, in memory, for the cap
//! on the processor's frequency.

use std::sync::{Arc, Mutex, PoisonError};

use gt_core::identity::DriverInfo;
use gt_core::limits::PowerLimits;
use gt_core::{
    BackendDescription, BackendHealth, CapabilitySet, ControlId, ControlReading,
    ExternalModification, GpuBackend, GpuError, GpuId, GpuIdentity, GpuLimits, GpuVendor,
    LimiterReason, LimiterReasons, MapError, OverrideValue, Partial, PciIds, PowerMap,
    PowerReading, SystemSample, TelemetrySample, TuningValues, VfCurve,
};

use crate::sampler::{CpuMeter, SystemSource};

mod ceiling;
mod controls;
mod cpu;
mod curve;
mod fans;
mod idle;
mod limit;
mod load;
mod offline;
mod platform;
mod power_plan;
mod raised;
mod voltage;

pub use raised::{fake_ceiling_on_trial, fake_key_of, fake_raised_value};
pub use ceiling::{
    fake_current_map, fake_key_value, fake_map, fake_policies, fake_version_bytes, DeleteFault,
    FakeCeiling, KeyCheck, WriteFault, UNKNOWN_IMAGE,
};
pub use controls::{FakeControls, NO_MEMORY_RAIL_POLICY};
pub use cpu::FakeCpuMeter;
pub use curve::{laptop_frequency_khz, laptop_voltage_uv, CurveDriver, FakeCurve};
pub use fans::{FakeFans, FanDriver};
pub use idle::{discrete, switched_off, FakeAsked, FakeWindows};
pub use voltage::FakeVoltageMeter;
pub use limit::FakeLimit;
pub use load::{FakeBusy, FakeLoad};
pub use offline::{CeilingRegistry, FAKE_SUBKEY};
pub use platform::{FakePlatform, FakeWrite};
pub use power_plan::{
    group, laptop_groups, three_groups, FakePlanWrite, FakePowerPlan, BALANCED, HIGH_PERFORMANCE,
    POWER_SAVER,
};

/// A system source whose answer the test chooses and can change while the
/// sampler runs. The default is a machine with no battery, on mains power,
/// and with no meter of the CPU package's draw; [`FakeSystem::with_cpu_meter`]
/// gives it one. It reads how busy the processors are only when
/// [`FakeSystem::with_busy`] gives it a meter for that.
pub struct FakeSystem {
    answer: std::sync::Mutex<Result<SystemSample, String>>,
    cpu: Option<FakeCpuMeter>,
    busy: Option<FakeBusy>,
    voltage: Option<FakeVoltageMeter>,
}

impl Default for FakeSystem {
    fn default() -> Self {
        let sample = SystemSample {
            on_ac: Some(true),
            battery_present: Some(false),
            ..SystemSample::empty(0)
        };
        Self::answering(Ok(sample))
    }
}

impl FakeSystem {
    pub fn answering(answer: Result<SystemSample, String>) -> Self {
        Self { answer: std::sync::Mutex::new(answer), cpu: None, busy: None, voltage: None }
    }

    /// The same source with `busy` as its meter of how busy the processors
    /// are.
    pub fn with_busy(self, busy: &FakeBusy) -> Self {
        Self { busy: Some(busy.clone()), ..self }
    }

    /// The same source with `meter` as its reader of the battery's voltage.
    pub fn with_voltage_meter(self, meter: &FakeVoltageMeter) -> Self {
        Self { voltage: Some(meter.clone()), ..self }
    }

    /// The same source with `meter` as its meter of the CPU package's draw.
    pub fn with_cpu_meter(self, meter: &FakeCpuMeter) -> Self {
        Self { cpu: Some(meter.clone()), ..self }
    }

    /// A laptop on mains power whose battery is discharging anyway.
    pub fn on_ac_discharging() -> Self {
        Self::answering(Ok(SystemSample {
            timestamp_ms: 0,
            on_ac: Some(true),
            battery_present: Some(true),
            charging: Some(false),
            discharging: Some(true),
            battery_rate_mw: Some(-18_250),
            battery_percent: Some(74),
            // Deliberately stale: the sampler derives the flag itself.
            battery_assist: None,
            cpu_package_power_mw: None,
            battery_voltage_mv: None,
            cpu_class_mhz: None,
        }))
    }

    /// A machine that will not answer at all.
    pub fn failing(reason: &str) -> Self {
        Self::answering(Err(reason.to_string()))
    }

    /// Changes what later reads return.
    pub fn set(&self, answer: Result<SystemSample, String>) {
        *self.answer.lock().unwrap() = answer;
    }

    /// The sample this source currently returns; panics when it is failing.
    pub fn sample(&self) -> SystemSample {
        self.answer.lock().unwrap().clone().expect("the fake is answering")
    }
}

impl SystemSource for FakeSystem {
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
        let mut answer = self.answer.lock().unwrap().clone()?;
        answer.timestamp_ms = timestamp_ms;
        Ok(answer)
    }

    fn open_cpu_meter(&self) -> Result<Box<dyn CpuMeter>, String> {
        match &self.cpu {
            Some(meter) => meter.open(),
            None => Err(crate::sampler::NO_CPU_METER.to_owned()),
        }
    }

    fn open_busy_meter(&self) -> Result<Box<dyn crate::budget::BusyMeter>, String> {
        match &self.busy {
            Some(busy) => busy.open(),
            None => Err(crate::sampler::NO_BUSY_METER.to_owned()),
        }
    }

    fn open_voltage_meter(&self) -> Result<Box<dyn crate::sampler::VoltageMeter>, String> {
        match &self.voltage {
            Some(meter) => meter.open(),
            None => Err(crate::sampler::NO_VOLTAGE_METER.to_owned()),
        }
    }
}

#[derive(Default)]
pub struct Fake {
    pub name: &'static str,
    pub unavailable: Option<GpuError>,
    pub panics: bool,
    pub modifications: Vec<ExternalModification>,
    /// When set, what the check for modifications finds now, in place of
    /// `modifications`. Tests change it to let a modification come and go
    /// while an engine runs.
    pub modifications_now: Option<Arc<Mutex<Vec<ExternalModification>>>>,
    pub modification_error: Option<GpuError>,
    /// What the backend claims it can do; tests use it to claim too much.
    pub capabilities: CapabilitySet,
    /// The driver version a re-read of the identity reports, when set.
    pub driver_now: Option<std::sync::Arc<std::sync::Mutex<String>>>,
    /// An error every read of the limits reports next to its values.
    pub limits_error: Option<GpuError>,
    /// While the flag is set, reading the limits also fails the way it does
    /// when a vendor library is not up yet. Tests clear it to let a later
    /// read succeed.
    pub limits_not_ready: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// How busy each sample says the GPU is, in percent, when set.
    pub busy: Option<u32>,
    /// What the backend says about its own health.
    pub health: BackendHealth,
    /// The GPU temperature limit this backend reads and writes; `None` is a
    /// backend with no controls and no write path, unless `controls` gives
    /// it some.
    pub limit: Option<FakeLimit>,
    /// Further controls this backend reads and writes, each holding one
    /// number: see [`FakeControls`]. A control of the kind `limit` already
    /// is must not be among them.
    pub controls: Option<FakeControls>,
    /// The fans this backend reads and writes, and the temperature its
    /// samples carry: see [`FakeFans`]. `None` is a backend that says
    /// nothing about fans.
    pub fans: Option<FakeFans>,
    /// The V/F curve this backend reads and writes: see [`FakeCurve`].
    /// `None` is a backend that reads no curve and has no such control.
    pub curve: Option<FakeCurve>,
    /// What a read of the power side returns; `None` is a backend with no
    /// power policies, no platform controller and no limit to report.
    pub power: Option<Partial<PowerReading>>,
    /// The values in the GPU's driver key and the map each firmware image
    /// gets; `None` is a backend that has no such key and builds no map, as
    /// every backend but NVIDIA's is.
    pub ceiling: Option<FakeCeiling>,
    /// The laptop's platform power controller: its GPU target and envelope,
    /// put into every read of the power side, and the target that
    /// `write_platform_target` changes. `None` is a machine without one,
    /// whose `write_platform_target` refuses as the trait's default does.
    pub platform: Option<FakePlatform>,
    /// The limiter reasons every sample carries, which a test changes while
    /// the sampler runs; `None` is a backend whose samples carry none, as
    /// one that cannot read them.
    pub limiter: Option<FakeLimiter>,
    /// Whether its samples carry a power and a utilisation now, which a test
    /// changes while the sampler runs; `None` is a backend whose samples
    /// carry neither.
    pub reads: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// What `close_within` answers, and a record of every call; `None` is a
    /// backend with nothing to close, as the trait's default.
    pub close: Option<FakeClose>,
    /// A count of the samples and identity re-reads asked of it; `None`
    /// counts nothing.
    pub asked: Option<FakeAsked>,
}

/// The closing of a [`Fake`]: every limit it was given, and whether it
/// answers that it closed. Shared with the test. Nothing here touches
/// hardware.
#[derive(Debug, Clone, Default)]
pub struct FakeClose {
    state: Arc<Mutex<(Vec<std::time::Duration>, bool)>>,
}

impl FakeClose {
    /// A backend that closes when asked.
    pub fn closing() -> Self {
        Self::default()
    }

    /// A backend whose call in flight does not end in time: it answers that
    /// it did not close.
    pub fn refusing() -> Self {
        let close = Self::default();
        close.refuse(true);
        close
    }

    /// Whether later calls answer that the backend did not close.
    pub fn refuse(&self, refuse: bool) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).1 = refuse;
    }

    /// The limit of every call so far, oldest first.
    pub fn calls(&self) -> Vec<std::time::Duration> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).0.clone()
    }

    fn close(&self, limit: std::time::Duration) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.0.push(limit);
        !state.1
    }
}

/// The limiter reasons a [`Fake`]'s samples carry, shared with the test
/// that changes them. Nothing here touches hardware.
#[derive(Debug, Clone, Default)]
pub struct FakeLimiter {
    reasons: Arc<Mutex<Option<LimiterReasons>>>,
}

impl FakeLimiter {
    /// Samples that carry `reasons` from now on; `None` is a sample whose
    /// reasons could not be read.
    pub fn set(&self, reasons: Option<&[LimiterReason]>) {
        let reasons = reasons.map(|reasons| LimiterReasons::new(reasons.iter().copied(), 0));
        *self.reasons.lock().unwrap_or_else(PoisonError::into_inner) = reasons;
    }

    /// What a sample carries now.
    pub fn now(&self) -> Option<LimiterReasons> {
        self.reasons.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Fake {
    fn trip(&self) {
        assert!(!self.panics, "fake backend exploded");
    }

    /// The control `id` of this backend, wherever it is held.
    fn control(&self, id: ControlId) -> Option<FakeLimit> {
        let own = self.limit.as_ref().filter(|limit| limit.id() == id).cloned();
        own.or_else(|| self.controls.as_ref()?.get(id))
    }
}

pub fn identity(id: &str, vendor_id: u16, driver: &str) -> GpuIdentity {
    GpuIdentity {
        id: GpuId::new(id),
        vendor: GpuVendor::from_pci_vendor_id(vendor_id),
        name: Some(id.to_string()),
        pci: Some(PciIds {
            vendor_id,
            device_id: 0x1234,
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
        }),
        bus: None,
        vbios_version: Some("1.0".into()),
        driver: DriverInfo {
            version: Some(driver.into()),
            // The branch follows the version, as a real driver's does.
            branch: Some(format!("r{driver}")),
            date: None,
        },
        memory_total_bytes: None,
        is_mobile: None,
    }
}

impl GpuBackend for Fake {
    fn describe(&self) -> BackendDescription {
        BackendDescription {
            name: self.name.into(),
            vendor: GpuVendor::Other,
            library_version: None,
            unavailable: self.unavailable.clone(),
        }
    }
    fn capabilities(&self, _: &GpuId) -> Partial<CapabilitySet> {
        self.trip();
        Partial::complete(self.capabilities.clone())
    }
    fn sample(&self, _: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        self.trip();
        if let Some(asked) = &self.asked {
            asked.sample();
        }
        let mut sample = TelemetrySample::empty(timestamp_ms);
        sample.limiter = self.limiter.as_ref().and_then(FakeLimiter::now);
        if self.reads.as_ref().is_some_and(|reads| reads.load(std::sync::atomic::Ordering::SeqCst)) {
            (sample.power_mw, sample.gpu_util_percent) = (Some(20_000), Some(3));
        }
        sample.gpu_util_percent = self.busy.or(sample.gpu_util_percent);
        if let Some(fans) = &self.fans {
            (sample.core_temp_mc, sample.temp_limit_mc) = fans.temps();
            sample.fans = fans.sample_fans();
        }
        Partial::complete(sample)
    }
    fn read_limits(&self, _: &GpuId) -> Partial<GpuLimits> {
        self.trip();
        // The limits this backend controls are also among the limits it
        // reports, so that a baseline records them.
        let power_control = self.control(ControlId::PowerLimit);
        let power = power_control.map_or(
            PowerLimits {
                min_power_mw: Some(1_000),
                default_power_mw: Some(2_000),
                max_power_mw: Some(3_000),
                current_power_mw: Some(2_500),
            },
            |limit| limit.power_limits(),
        );
        let thermal = self.control(ControlId::GpuTempLimit).map(|limit| limit.thermal_limits());
        let mut limits =
            Partial::complete(GpuLimits { power: Some(power), thermal, ..GpuLimits::default() });
        if let Some(error) = &self.limits_error {
            limits.push_error("limits", error.clone());
        }
        let not_ready = self.limits_not_ready.as_ref();
        if not_ready.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
            let library = "nvml.dll".to_string();
            limits.push_error("power_limit", GpuError::LibraryUnavailable { library });
        }
        limits
    }
    fn read_curve(&self, _: &GpuId) -> Partial<Option<VfCurve>> {
        self.trip();
        self.curve.as_ref().map_or_else(|| Partial::complete(None), FakeCurve::read_curve)
    }
    fn read_power(&self, _: &GpuId) -> Partial<PowerReading> {
        self.trip();
        let from_ceiling = || self.ceiling.as_ref()?.power();
        let mut reading = self.power.clone().or_else(from_ceiling).unwrap_or_default();
        if let Some(platform) = &self.platform {
            platform.overlay(&mut reading);
        }
        reading
    }
    fn write_platform_target(&self, _: &GpuId, target_mw: u32) -> Result<(), GpuError> {
        self.trip();
        match &self.platform {
            Some(platform) => platform.write(target_mw),
            None => Err(GpuError::not_supported("this machine has no platform power controller")),
        }
    }
    fn detect_modifications(&self, _: &GpuId) -> Partial<Vec<ExternalModification>> {
        self.trip();
        let now = self.modifications_now.as_ref();
        let found = now.map(|now| now.lock().unwrap_or_else(PoisonError::into_inner).clone());
        let mut found = Partial::complete(found.unwrap_or_else(|| self.modifications.clone()));
        if let Some(error) = &self.modification_error {
            found.push_error("modifications", error.clone());
        }
        found
    }
    fn read_override_values(&self, _: &GpuId) -> Result<Vec<OverrideValue>, GpuError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.read_key(),
            None => Err(GpuError::not_supported("the power-ceiling override")),
        }
    }
    fn write_override_values(&self, _: &GpuId, values: &[OverrideValue]) -> Result<(), GpuError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.write(values),
            None => Err(GpuError::not_supported("the power-ceiling override")),
        }
    }
    fn delete_override_values(&self, _: &GpuId, names: &[String]) -> Result<(), GpuError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.delete(names),
            None => Err(GpuError::not_supported("the power-ceiling override")),
        }
    }
    fn build_power_map(&self, _: &GpuId, image: &[u8]) -> Result<PowerMap, MapError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.build_map(image),
            None => Err(MapError::NotSupported(
                "the power-ceiling override exists for NVIDIA GPUs only".into(),
            )),
        }
    }
    fn can_read_firmware_image(&self, _: &GpuId) -> Result<(), GpuError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.can_read_image(),
            None => Err(GpuError::not_supported(gt_core::backend::IMAGE_READ_NOT_SUPPORTED)),
        }
    }
    fn read_firmware_image(&self, _: &GpuId) -> Result<Vec<u8>, GpuError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.read_image(),
            None => Err(GpuError::not_supported(gt_core::backend::IMAGE_READ_NOT_SUPPORTED)),
        }
    }
    fn encode_override_values(
        &self,
        gpu: &GpuId,
        map: &PowerMap,
        changes: &[(u32, u32)],
    ) -> Result<Vec<OverrideValue>, GpuError> {
        self.trip();
        let _ = gpu;
        match &self.ceiling {
            Some(ceiling) => ceiling.encode(map, changes),
            None => Err(GpuError::not_supported("the power-ceiling override")),
        }
    }
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        if let Some(asked) = &self.asked {
            asked.identity();
        }
        let driver = self.driver_now.as_ref()?.lock().ok()?.clone();
        Some(identity(gpu.as_str(), 0x10de, &driver))
    }
    fn health(&self) -> BackendHealth {
        self.health.clone()
    }
    fn close_within(&self, limit: std::time::Duration) -> bool {
        self.close.as_ref().is_none_or(|close| close.close(limit))
    }
    fn read_controls(&self, _: &GpuId) -> Partial<Vec<ControlReading>> {
        self.trip();
        let mut read =
            self.limit.as_ref().map_or_else(|| Partial::complete(Vec::new()), FakeLimit::read);
        if let Some(controls) = &self.controls {
            let more = controls.read();
            read.value.extend(more.value);
            read.errors.extend(more.errors);
        }
        if let Some(fans) = &self.fans {
            let more = fans.read_control();
            read.value.extend(more.value);
            read.errors.extend(more.errors);
        }
        if let Some(curve) = &self.curve {
            let more = curve.read_control();
            read.value.extend(more.value);
            read.errors.extend(more.errors);
        }
        read
    }
    fn read_fans(&self, _: &GpuId) -> Result<gt_core::FansReading, GpuError> {
        self.trip();
        match &self.fans {
            Some(fans) => fans.read(),
            None => Err(GpuError::not_supported("fan control")),
        }
    }
    fn set_fan_speed(&self, _: &GpuId, percent: u32) -> Result<(), GpuError> {
        self.trip();
        match &self.fans {
            Some(fans) => fans.set_speed(percent),
            None => Err(GpuError::not_supported("fan control")),
        }
    }
    fn write_control(&self, _: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        self.trip();
        // In the fixed order, stopping at the first that fails, as the
        // trait asks. The engine names one control per call.
        for id in values.controls() {
            if let Some(setting) = values.fans.filter(|_| id == ControlId::Fans) {
                let written = self.fans.as_ref().map(|fans| fans.write(setting));
                written.unwrap_or_else(|| Err(GpuError::not_supported("writing the fans")))?;
                continue;
            }
            if let Some(offsets) = values.vf_curve.filter(|_| id == ControlId::VfCurve) {
                let written = self.curve.as_ref().map(|curve| curve.write(offsets));
                written.unwrap_or_else(|| Err(GpuError::not_supported("writing the V/F curve")))?;
                continue;
            }
            let Some(value) = values.value(id) else { continue };
            let own = self.limit.as_ref().filter(|limit| limit.id() == id);
            let written = match (own, &self.controls) {
                (Some(limit), _) => Some(limit.write(value)),
                (None, Some(controls)) => controls.write(id, value),
                (None, None) => None,
            };
            written.unwrap_or_else(|| Err(GpuError::not_supported("writing controls")))?;
        }
        Ok(())
    }
}

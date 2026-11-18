//! Fake backends shared by the unit tests. Nothing here touches hardware.
//!
//! [`Fake`] is a GPU backend whose answers a test chooses. With a
//! [`FakeLimit`] it has one control, a GPU temperature limit that lives in
//! memory: it can be read, written, made to fail, made to read back a
//! different value, and changed behind the engine's back. With a
//! [`FakeCeiling`] it has a driver key whose override values a test
//! chooses, and builds the map a test chose for each firmware image.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::identity::DriverInfo;
use gt_core::limits::{PowerLimits, ThermalLimits};
use gt_core::{
    BackendDescription, BackendHealth, CapabilitySet, ControlId, ControlReading,
    ExternalModification, GpuBackend, GpuError, GpuId, GpuIdentity, GpuLimits, GpuVendor,
    MapError, OverrideValue, Partial, PciIds, PowerMap, PowerReading, SystemSample,
    TelemetrySample, TuningValues, VfCurve,
};

use crate::sampler::SystemSource;

mod ceiling;

pub use ceiling::{fake_key_value, fake_map, FakeCeiling, UNKNOWN_IMAGE};

/// What a test wants to happen when the fake limit is written.
type WriteHook = Box<dyn FnMut(i64) + Send>;

struct LimitState {
    min: Option<i64>,
    default: Option<i64>,
    max: Option<i64>,
    current: Option<i64>,
    writable: bool,
    read_error: Option<GpuError>,
    failing_writes: Option<(usize, GpuError)>,
    ignored_writes: usize,
    next_write_lands_on: Option<i64>,
    hook: Option<WriteHook>,
    after_hook: Option<WriteHook>,
    reads: usize,
    writes: Vec<i64>,
}

/// A GPU temperature limit that lives in memory, for a [`Fake`] backend.
/// All values are milli-degrees C. Clones share one limit, so a test keeps
/// a handle to the limit of a backend it has handed to an engine.
#[derive(Clone)]
pub struct FakeLimit {
    state: Arc<Mutex<LimitState>>,
}

impl FakeLimit {
    /// A writable limit the driver reports as `min_mc..=max_mc` with the
    /// default `default_mc`, which is also what it holds now.
    pub fn new(min_mc: i64, default_mc: i64, max_mc: i64) -> Self {
        let state = LimitState {
            min: Some(min_mc),
            default: Some(default_mc),
            max: Some(max_mc),
            current: Some(default_mc),
            writable: true,
            read_error: None,
            failing_writes: None,
            ignored_writes: 0,
            next_write_lands_on: None,
            hook: None,
            after_hook: None,
            reads: 0,
            writes: Vec::new(),
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    /// The limit of the development laptop: 75 to 87 C, at its default 87 C.
    pub fn laptop() -> Self {
        Self::new(75_000, 87_000, 87_000)
    }

    fn lock(&self) -> MutexGuard<'_, LimitState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the value the hardware holds, as the driver or another
    /// program would: behind the engine's back.
    pub fn set_current(&self, mc: i64) {
        self.lock().current = Some(mc);
    }

    /// The value the hardware holds now.
    pub fn current(&self) -> Option<i64> {
        self.lock().current
    }

    /// Changes what the driver reports as range and default; `None` is a
    /// value it does not report.
    pub fn set_range(&self, min_mc: Option<i64>, default_mc: Option<i64>, max_mc: Option<i64>) {
        let mut state = self.lock();
        (state.min, state.default, state.max) = (min_mc, default_mc, max_mc);
    }

    /// Whether the backend claims a way to write the limit.
    pub fn set_writable(&self, writable: bool) {
        self.lock().writable = writable;
    }

    /// Makes every read of the control fail with `error`, until `None`.
    pub fn fail_reads(&self, error: Option<GpuError>) {
        self.lock().read_error = error;
    }

    /// Makes the next `count` writes fail with `error` and change nothing.
    pub fn fail_next_writes(&self, count: usize, error: GpuError) {
        self.lock().failing_writes = Some((count, error));
    }

    /// Makes the next `count` writes report success and change nothing, so
    /// that the value reads back as it was.
    pub fn ignore_next_writes(&self, count: usize) {
        self.lock().ignored_writes = count;
    }

    /// Makes the next write report success and leave `mc` in place instead
    /// of the value asked for, so that it reads back as something else.
    pub fn next_write_lands_on(&self, mc: i64) {
        self.lock().next_write_lands_on = Some(mc);
    }

    /// Runs `hook` at the start of every write, with the value asked for,
    /// before the write takes effect. For checks of what is on disk at
    /// that moment.
    pub fn on_write(&self, hook: impl FnMut(i64) + Send + 'static) {
        self.lock().hook = Some(Box::new(hook));
    }

    /// Runs `hook` at the end of every write that took effect, with the
    /// value the hardware now holds. For looks at the moment between a
    /// write and what the engine does next.
    pub fn after_write(&self, hook: impl FnMut(i64) + Send + 'static) {
        self.lock().after_hook = Some(Box::new(hook));
    }

    /// How often the control has been read.
    pub fn reads(&self) -> usize {
        self.lock().reads
    }

    /// Every value a write was called with, in order, whatever came of it.
    pub fn writes(&self) -> Vec<i64> {
        self.lock().writes.clone()
    }

    fn read(&self) -> Partial<Vec<ControlReading>> {
        let mut state = self.lock();
        state.reads += 1;
        let id = ControlId::GpuTempLimit;
        if let Some(error) = &state.read_error {
            let unread = ControlReading {
                id,
                min: None,
                default: None,
                max: None,
                current: None,
                writable: state.writable,
            };
            let mut read = Partial::complete(vec![unread]);
            read.push_error(id.as_str(), error.clone());
            return read;
        }
        Partial::complete(vec![ControlReading {
            id,
            min: state.min,
            default: state.default,
            max: state.max,
            current: state.current,
            writable: state.writable,
        }])
    }

    fn write(&self, mc: i64) -> Result<(), GpuError> {
        // The hook runs without the lock, so it may look at the limit.
        let hook = self.lock().hook.take();
        if let Some(mut hook) = hook {
            hook(mc);
            self.lock().hook.get_or_insert(hook);
        }
        let mut state = self.lock();
        state.writes.push(mc);
        if let Some((left, error)) = state.failing_writes.take() {
            if left > 1 {
                state.failing_writes = Some((left - 1, error.clone()));
            }
            if left > 0 {
                return Err(error);
            }
        }
        if state.ignored_writes > 0 {
            state.ignored_writes -= 1;
            return Ok(());
        }
        let landed = state.next_write_lands_on.take().unwrap_or(mc);
        state.current = Some(landed);
        let after = state.after_hook.take();
        drop(state);
        if let Some(mut after) = after {
            after(landed);
            self.lock().after_hook.get_or_insert(after);
        }
        Ok(())
    }

    fn thermal_limits(&self) -> ThermalLimits {
        let state = self.lock();
        let mc = |value: Option<i64>| value.and_then(|v| i32::try_from(v).ok());
        ThermalLimits {
            min_temp_mc: mc(state.min),
            default_temp_mc: mc(state.default),
            max_temp_mc: mc(state.max),
            current_temp_mc: mc(state.current),
        }
    }
}

/// A system source whose answer the test chooses and can change while the
/// sampler runs. The default is a machine with no battery, on mains power.
pub struct FakeSystem {
    answer: std::sync::Mutex<Result<SystemSample, String>>,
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
        Self { answer: std::sync::Mutex::new(answer) }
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
    /// What the backend says about its own health.
    pub health: BackendHealth,
    /// The GPU temperature limit this backend reads and writes; `None` is a
    /// backend with no controls and no write path.
    pub limit: Option<FakeLimit>,
    /// What a read of the power side returns; `None` is a backend with no
    /// power policies, no platform controller and no limit to report.
    pub power: Option<Partial<PowerReading>>,
    /// The values in the GPU's driver key and the map each firmware image
    /// gets; `None` is a backend that has no such key and builds no map, as
    /// every backend but NVIDIA's is.
    pub ceiling: Option<FakeCeiling>,
}

impl Fake {
    fn trip(&self) {
        assert!(!self.panics, "fake backend exploded");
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
        Partial::complete(TelemetrySample::empty(timestamp_ms))
    }
    fn read_limits(&self, _: &GpuId) -> Partial<GpuLimits> {
        self.trip();
        let power = PowerLimits {
            min_power_mw: Some(1_000),
            default_power_mw: Some(2_000),
            max_power_mw: Some(3_000),
            current_power_mw: Some(2_500),
        };
        // The limit this backend controls is also among the limits it
        // reports, so that a baseline records it.
        let thermal = self.limit.as_ref().map(FakeLimit::thermal_limits);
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
        Partial::complete(None)
    }
    fn read_power(&self, _: &GpuId) -> Partial<PowerReading> {
        self.trip();
        self.power.clone().unwrap_or_default()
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
    fn build_power_map(&self, _: &GpuId, image: &[u8]) -> Result<PowerMap, MapError> {
        self.trip();
        match &self.ceiling {
            Some(ceiling) => ceiling.build_map(image),
            None => Err(MapError::NotSupported(
                "the power-ceiling override exists for NVIDIA GPUs only".into(),
            )),
        }
    }
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        let driver = self.driver_now.as_ref()?.lock().ok()?.clone();
        Some(identity(gpu.as_str(), 0x10de, &driver))
    }
    fn health(&self) -> BackendHealth {
        self.health.clone()
    }
    fn read_controls(&self, _: &GpuId) -> Partial<Vec<ControlReading>> {
        self.trip();
        self.limit.as_ref().map_or_else(|| Partial::complete(Vec::new()), FakeLimit::read)
    }
    fn write_control(&self, _: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        self.trip();
        match (&self.limit, values.gpu_temp_limit_mc) {
            (_, None) => Ok(()),
            (Some(limit), Some(mc)) => limit.write(i64::from(mc)),
            (None, Some(_)) => Err(GpuError::not_supported("writing controls")),
        }
    }
}

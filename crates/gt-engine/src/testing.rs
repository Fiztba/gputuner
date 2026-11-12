//! A fake backend shared by the unit tests.

use gt_core::identity::DriverInfo;
use gt_core::limits::PowerLimits;
use gt_core::{
    BackendDescription, BackendHealth, CapabilitySet, ExternalModification, GpuBackend, GpuError,
    GpuId, GpuIdentity, GpuLimits, GpuVendor, Partial, PciIds, PowerPolicyEntry, SystemSample,
    TelemetrySample, VfCurve,
};

use crate::sampler::SystemSource;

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
        driver: DriverInfo { version: Some(driver.into()), branch: None, date: None },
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
        let mut limits =
            Partial::complete(GpuLimits { power: Some(power), ..GpuLimits::default() });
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
    fn read_power_policies(&self, _: &GpuId) -> Partial<Vec<PowerPolicyEntry>> {
        self.trip();
        Partial::complete(Vec::new())
    }
    fn detect_modifications(&self, _: &GpuId) -> Partial<Vec<ExternalModification>> {
        self.trip();
        let mut found = Partial::complete(self.modifications.clone());
        if let Some(error) = &self.modification_error {
            found.push_error("modifications", error.clone());
        }
        found
    }
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        let driver = self.driver_now.as_ref()?.lock().ok()?.clone();
        Some(identity(gpu.as_str(), 0x10de, &driver))
    }
    fn health(&self) -> BackendHealth {
        self.health.clone()
    }
}

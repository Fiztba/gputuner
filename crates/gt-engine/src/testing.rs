//! A fake backend shared by the unit tests.

use gt_core::identity::DriverInfo;
use gt_core::limits::PowerLimits;
use gt_core::{
    BackendDescription, CapabilitySet, ExternalModification, GpuBackend, GpuError, GpuId,
    GpuIdentity, GpuLimits, GpuVendor, Partial, PciIds, PowerPolicyEntry, TelemetrySample, VfCurve,
};

#[derive(Default)]
pub struct Fake {
    pub name: &'static str,
    pub unavailable: Option<GpuError>,
    pub panics: bool,
    pub modifications: Vec<ExternalModification>,
    pub modification_error: Option<GpuError>,
    /// The driver version a re-read of the identity reports, when set.
    pub driver_now: Option<std::sync::Arc<std::sync::Mutex<String>>>,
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
        Partial::complete(CapabilitySet::default())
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
        Partial::complete(GpuLimits { power: Some(power), ..GpuLimits::default() })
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
}

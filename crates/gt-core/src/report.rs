//! The exportable compatibility report.
//!
//! A report describes hardware and what was detected on it, so an untested
//! machine can be compared with tested ones. It holds no personal data: no
//! user name, computer name, serial number, network address or file path
//! under a user profile. Callers must keep free-text fields to that rule.

use serde::{Deserialize, Serialize};

use crate::backend::{BackendDescription, ItemError};
use crate::baseline::{Baseline, ExternalModification};
use crate::capability::CapabilitySet;
use crate::identity::{CpuInfo, GpuIdentity, MachineInfo};
use crate::limits::GpuLimits;
use crate::power_policy::PowerReading;

/// Version of the report JSON layout. Raised on any breaking change.
pub const REPORT_FORMAT_VERSION: u32 = 1;

/// Everything reported about one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuReport {
    /// Which GPU this is.
    pub identity: GpuIdentity,
    /// Name of the backend that produced the data, when one matched.
    pub backend: Option<String>,
    /// What the GPU can do on this machine.
    pub capabilities: CapabilitySet,
    /// Limits and ranges the hardware reported.
    pub limits: GpuLimits,
    /// What decides the GPU's power limit: the driver's power policies, the
    /// platform controller's values and the limit in force. Empty in reports
    /// written before it existed.
    #[serde(default)]
    pub power: PowerReading,
    /// Whether the recorded baseline is trusted; `None` when none is recorded.
    pub baseline_trusted: Option<bool>,
    /// Findings showing the machine is not at factory state.
    pub modifications: Vec<ExternalModification>,
    /// Pieces that could not be read while building this report.
    pub errors: Vec<ItemError>,
}

impl GpuReport {
    /// Starts a report for `identity` with nothing detected yet.
    pub fn new(identity: GpuIdentity) -> Self {
        Self {
            identity,
            backend: None,
            capabilities: CapabilitySet::new(),
            limits: GpuLimits::default(),
            power: PowerReading::default(),
            baseline_trusted: None,
            modifications: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// Copies trust and findings from a recorded baseline. Findings already
    /// present are not duplicated.
    pub fn apply_baseline(&mut self, baseline: &Baseline) {
        self.baseline_trusted = Some(baseline.is_trusted());
        for m in &baseline.modifications {
            self.add_modification(m.clone());
        }
    }

    /// Adds a finding (once) and marks any recorded baseline untrusted.
    pub fn add_modification(&mut self, modification: ExternalModification) {
        if !self.modifications.contains(&modification) {
            self.modifications.push(modification);
        }
        if self.baseline_trusted.is_some() {
            self.baseline_trusted = Some(false);
        }
    }

    /// True when any sign of modification was found.
    pub fn is_modified(&self) -> bool {
        !self.modifications.is_empty()
    }
}

/// The whole compatibility report for one machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatibilityReport {
    /// Layout version; see [`REPORT_FORMAT_VERSION`].
    pub format_version: u32,
    /// Version of the program that wrote the report.
    pub app_version: String,
    /// When the report was written, in seconds since the Unix epoch.
    pub generated_at_unix_s: u64,
    /// Machine model and firmware (no serial number, no computer name).
    pub machine: MachineInfo,
    /// Processor model.
    pub cpu: CpuInfo,
    /// Backends that were tried and whether each was usable.
    pub backends: Vec<BackendDescription>,
    /// One entry per GPU found.
    pub gpus: Vec<GpuReport>,
    /// What the machine as a whole can do (battery and adapter). Holds
    /// system-scoped ids only; empty in reports written before these existed.
    #[serde(default)]
    pub system_capabilities: CapabilitySet,
}

impl CompatibilityReport {
    /// Starts an empty report in the current format.
    pub fn new(
        app_version: impl Into<String>,
        generated_at_unix_s: u64,
        machine: MachineInfo,
        cpu: CpuInfo,
    ) -> Self {
        Self {
            format_version: REPORT_FORMAT_VERSION,
            app_version: app_version.into(),
            generated_at_unix_s,
            machine,
            cpu,
            backends: Vec::new(),
            gpus: Vec::new(),
            system_capabilities: CapabilitySet::new(),
        }
    }

    /// True when this build can read the report's layout.
    pub fn is_supported_format(&self) -> bool {
        self.format_version == REPORT_FORMAT_VERSION
    }

    /// True when any GPU shows signs of modification.
    pub fn any_modified(&self) -> bool {
        self.gpus.iter().any(GpuReport::is_modified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline::{BaselineKey, ModificationKind};
    use crate::identity::{DriverInfo, GpuId, GpuVendor};
    use std::collections::BTreeMap;

    fn identity() -> GpuIdentity {
        let driver = DriverInfo::default();
        GpuIdentity {
            id: GpuId::new("gpu0"),
            vendor: GpuVendor::Nvidia,
            name: None,
            pci: None,
            bus: None,
            vbios_version: None,
            driver,
            memory_total_bytes: None,
            is_mobile: None,
        }
    }

    fn finding() -> ExternalModification {
        ExternalModification {
            kind: ModificationKind::RomOverridePresent,
            description: "ROM override present".into(),
            evidence: "romOverride".into(),
        }
    }

    #[test]
    fn baseline_findings_make_the_report_untrusted() {
        let id = identity();
        let mut gpu = GpuReport::new(id.clone());
        assert_eq!(gpu.baseline_trusted, None);
        let mut baseline = Baseline::new(BaselineKey::from_identity(&id), BTreeMap::new(), vec![], 1);
        gpu.apply_baseline(&baseline);
        assert_eq!(gpu.baseline_trusted, Some(true));
        baseline.add_modification(finding());
        gpu.apply_baseline(&baseline);
        gpu.apply_baseline(&baseline);
        assert_eq!(gpu.baseline_trusted, Some(false));
        assert_eq!(gpu.modifications.len(), 1);
    }

    #[test]
    fn report_round_trips_as_snake_case_json() {
        let cpu: CpuInfo = serde_json::from_value(serde_json::json!({
            "vendor": null, "name": null, "physical_cores": null, "logical_processors": null
        }))
        .unwrap();
        let mut report = CompatibilityReport::new("0.1.0", 10, MachineInfo::default(), cpu);
        let mut gpu = GpuReport::new(identity());
        gpu.add_modification(finding());
        report.gpus.push(gpu);
        assert!(report.is_supported_format() && report.any_modified());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["format_version"], REPORT_FORMAT_VERSION);
        assert_eq!(json["gpus"][0]["baseline_trusted"], serde_json::Value::Null);
        assert_eq!(json["gpus"][0]["modifications"][0]["kind"], "rom_override_present");
        let back: CompatibilityReport = serde_json::from_value(json).unwrap();
        assert_eq!(back, report);
    }

    #[test]
    fn system_capabilities_are_reported_apart_from_gpus() {
        use crate::capability::{CapabilityId, CapabilityScope, CapabilityState};
        let cpu: CpuInfo = serde_json::from_value(serde_json::json!({
            "vendor": null, "name": null, "physical_cores": null, "logical_processors": null
        }))
        .unwrap();
        let mut report = CompatibilityReport::new("0.1.0", 10, MachineInfo::default(), cpu);
        assert!(report.system_capabilities.is_empty());
        report.system_capabilities.set(CapabilityId::BatteryTelemetry, CapabilityState::ReadOnly);
        report.system_capabilities.fill_missing_system("no adapter rating entered");
        let mut gpu = GpuReport::new(identity());
        gpu.capabilities.fill_missing("not reported");
        report.gpus.push(gpu);
        assert!(report.system_capabilities.is_scoped_to(CapabilityScope::System));
        assert!(report.gpus[0].capabilities.is_scoped_to(CapabilityScope::Gpu));
        let mut json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["system_capabilities"][0]["id"], "battery_telemetry");
        assert_eq!(json["system_capabilities"][1]["state"], "unavailable");
        assert_eq!(serde_json::from_value::<CompatibilityReport>(json.clone()).unwrap(), report);
        // A report written before the field existed still reads.
        json.as_object_mut().unwrap().remove("system_capabilities");
        let old: CompatibilityReport = serde_json::from_value(json).unwrap();
        assert!(old.system_capabilities.is_empty());
    }
}

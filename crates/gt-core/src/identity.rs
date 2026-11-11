//! Identity of the machine, its CPU, its power source and its GPUs.
//!
//! Everything here is read from the machine. Anything the machine does not
//! report is `None`, never a guessed or built-in value.

use serde::{Deserialize, Serialize};

/// PCI vendor id of NVIDIA.
const PCI_VENDOR_NVIDIA: u16 = 0x10DE;
/// PCI vendor id of AMD (ATI).
const PCI_VENDOR_AMD: u16 = 0x1002;
/// PCI vendor id of Intel.
const PCI_VENDOR_INTEL: u16 = 0x8086;

/// Stable identifier of one GPU, unique on this machine and stable across
/// reboots. Serialised as a plain JSON string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GpuId(String);

impl GpuId {
    /// Wraps an identifier string produced by a backend.
    pub fn new(id: impl Into<String>) -> Self {
        GpuId(id.into())
    }

    /// The identifier as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for GpuId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// GPU vendor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    /// NVIDIA.
    Nvidia,
    /// AMD.
    Amd,
    /// Intel.
    Intel,
    /// Any other vendor.
    Other,
}

impl GpuVendor {
    /// Maps a PCI vendor id to a vendor.
    pub fn from_pci_vendor_id(vendor_id: u16) -> Self {
        match vendor_id {
            PCI_VENDOR_NVIDIA => GpuVendor::Nvidia,
            PCI_VENDOR_AMD => GpuVendor::Amd,
            PCI_VENDOR_INTEL => GpuVendor::Intel,
            _ => GpuVendor::Other,
        }
    }
}

/// CPU vendor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuVendor {
    /// Intel.
    Intel,
    /// AMD.
    Amd,
    /// Any other vendor.
    Other,
}

/// PCI identifiers of a device, as numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PciIds {
    /// PCI vendor id.
    pub vendor_id: u16,
    /// PCI device id.
    pub device_id: u16,
    /// Subsystem vendor id (the board or laptop maker), if reported.
    pub subsystem_vendor_id: Option<u16>,
    /// Subsystem device id, if reported.
    pub subsystem_device_id: Option<u16>,
    /// Revision id, if reported.
    pub revision_id: Option<u8>,
}

impl PciIds {
    /// The vendor these ids belong to.
    pub fn vendor(&self) -> GpuVendor {
        GpuVendor::from_pci_vendor_id(self.vendor_id)
    }
}

/// PCI bus location of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BusLocation {
    /// PCI segment (domain).
    pub domain: u32,
    /// Bus number.
    pub bus: u8,
    /// Device number.
    pub device: u8,
    /// Function number.
    pub function: u8,
}

impl std::fmt::Display for BusLocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { domain, bus, device, function } = self;
        write!(f, "{domain:04x}:{bus:02x}:{device:02x}.{function:x}")
    }
}

/// Driver that serves a GPU.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverInfo {
    /// Driver version string as the driver reports it.
    pub version: Option<String>,
    /// Driver branch or release channel string, if reported.
    pub branch: Option<String>,
    /// Driver date string, if reported.
    pub date: Option<String>,
}

/// Identity of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuIdentity {
    /// Stable identifier used in every other call.
    pub id: GpuId,
    /// Vendor.
    pub vendor: GpuVendor,
    /// Marketing name as the driver reports it.
    pub name: Option<String>,
    /// PCI identifiers.
    pub pci: Option<PciIds>,
    /// PCI bus location.
    pub bus: Option<BusLocation>,
    /// VBIOS version string.
    pub vbios_version: Option<String>,
    /// Driver details.
    pub driver: DriverInfo,
    /// Total dedicated memory in bytes.
    pub memory_total_bytes: Option<u64>,
    /// True for a mobile (laptop) GPU, when the machine says so.
    pub is_mobile: Option<bool>,
}

/// Identity of the machine (from firmware tables).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    /// System manufacturer.
    pub manufacturer: Option<String>,
    /// System product name (model).
    pub model: Option<String>,
    /// System SKU or family string.
    pub sku: Option<String>,
    /// Firmware (BIOS) version string.
    pub bios_version: Option<String>,
    /// Operating system description string.
    pub os_version: Option<String>,
}

/// Identity of the CPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuInfo {
    /// Vendor, if recognised.
    pub vendor: Option<CpuVendor>,
    /// Brand string as the CPU reports it.
    pub name: Option<String>,
    /// Physical core count.
    pub physical_cores: Option<u32>,
    /// Logical processor count.
    pub logical_processors: Option<u32>,
}

/// What the machine is running on. Internally tagged on `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PowerSource {
    /// Mains power.
    Ac {
        /// Rated adapter power in milliwatts, if the machine reports it.
        adapter_power_mw: Option<u32>,
    },
    /// Battery power.
    Battery {
        /// Remaining charge in percent, if reported.
        charge_percent: Option<u8>,
    },
    /// The machine did not say.
    Unknown,
}

impl PowerSource {
    /// True on mains power; `None` when unknown.
    pub fn is_ac(&self) -> Option<bool> {
        match self {
            PowerSource::Ac { .. } => Some(true),
            PowerSource::Battery { .. } => Some(false),
            PowerSource::Unknown => None,
        }
    }
}

/// Everything known about the system the GPUs live in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInfo {
    /// The machine.
    pub machine: MachineInfo,
    /// The CPU.
    pub cpu: CpuInfo,
    /// The current power source.
    pub power_source: PowerSource,
    /// Every GPU found, in a stable order.
    pub gpus: Vec<GpuIdentity>,
}

impl SystemInfo {
    /// Finds a GPU by id.
    pub fn gpu(&self, id: &GpuId) -> Option<&GpuIdentity> {
        self.gpus.iter().find(|g| &g.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_from_pci_id() {
        assert_eq!(GpuVendor::from_pci_vendor_id(0x10DE), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_vendor_id(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_vendor_id(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci_vendor_id(0x1234), GpuVendor::Other);
        assert_eq!(serde_json::to_string(&GpuVendor::Other).unwrap(), "\"other\"");
    }

    #[test]
    fn gpu_id_is_a_plain_string() {
        let id = GpuId::new("pci-0000:01:00.0");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"pci-0000:01:00.0\"");
        assert_eq!(id.to_string(), id.as_str());
    }

    #[test]
    fn bus_location_display() {
        let b = BusLocation { domain: 0, bus: 1, device: 0x1f, function: 3 };
        assert_eq!(b.to_string(), "0000:01:1f.3");
    }

    #[test]
    fn power_source_wire_shape() {
        let ac = PowerSource::Ac { adapter_power_mw: None };
        assert_eq!(serde_json::to_string(&ac).unwrap(), r#"{"kind":"ac","adapter_power_mw":null}"#);
        assert_eq!(serde_json::to_string(&PowerSource::Unknown).unwrap(), r#"{"kind":"unknown"}"#);
        assert_eq!(PowerSource::Battery { charge_percent: Some(80) }.is_ac(), Some(false));
        assert_eq!(PowerSource::Unknown.is_ac(), None);
    }

    #[test]
    fn missing_values_are_null() {
        let json = serde_json::to_string(&DriverInfo::default()).unwrap();
        assert_eq!(json, r#"{"version":null,"branch":null,"date":null}"#);
    }
}

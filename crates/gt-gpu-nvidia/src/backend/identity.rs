//! Who the GPU is: its identity, from NVAPI first and NVML and the Windows
//! adapter record after it, and the handles both libraries give for it.
//! Read-only.

use gt_core::backend::{ItemError, Partial};
use gt_core::error::GpuError;
use gt_core::identity::{DriverInfo, GpuIdentity, GpuVendor, PciIds};

use super::{pick_by_bus, via, Libs, NvidiaBackend};
use crate::nvapi::{format_driver_version, PhysicalGpu};
use crate::nvml::Device;

impl NvidiaBackend {
    /// NVML's handle of this GPU, or why there is none.
    pub(super) fn nvml_device<'a>(&self, libs: &'a Libs) -> Result<Device<'a>, GpuError> {
        let nvml = libs.nvml.as_ref().map_err(|e| GpuError::from(e.clone()))?;
        Ok(nvml.device(self.bus().as_ref(), self.index)?)
    }

    /// NVAPI's handle of this GPU, or why there is none.
    pub(super) fn nvapi_gpu<'a>(&self, libs: &'a Libs) -> Result<PhysicalGpu<'a>, GpuError> {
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

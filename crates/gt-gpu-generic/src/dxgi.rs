//! Hardware adapter enumeration through DXGI.

use gt_core::GpuVendor;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
};

use crate::GenericError;

/// Locally unique adapter id, as Windows assigns it for this boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Luid {
    pub high: i32,
    pub low: u32,
}

/// One hardware display adapter as DXGI describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    pub description: String,
    pub vendor_id: u16,
    pub device_id: u16,
    /// Low word of the DXGI subsystem id.
    pub subsystem_vendor_id: u16,
    /// High word of the DXGI subsystem id.
    pub subsystem_device_id: u16,
    pub revision: u8,
    pub luid: Luid,
    pub dedicated_video_memory_bytes: u64,
}

impl AdapterInfo {
    pub fn vendor(&self) -> GpuVendor {
        GpuVendor::from_pci_vendor_id(self.vendor_id)
    }
}

/// Microsoft Basic Render Driver ids; excluded even if the flag is missing.
const BASIC_RENDER: (u32, u32) = (0x1414, 0x008C);

fn dxgi_err(call: &'static str, e: &windows::core::Error) -> GenericError {
    GenericError::Dxgi { call, hresult: e.code().0 as u32 }
}

/// Lists every hardware adapter, skipping software rasterisers.
pub fn enumerate_adapters() -> Result<Vec<AdapterInfo>, GenericError> {
    // SAFETY: CreateDXGIFactory1 has no preconditions; the returned COM
    // pointer is owned by the `windows` wrapper and released on drop.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| dxgi_err("CreateDXGIFactory1", &e))?;
    let mut out = Vec::new();
    for index in 0u32.. {
        // SAFETY: `factory` is a valid IDXGIFactory1; any index is allowed
        // and an out-of-range one yields DXGI_ERROR_NOT_FOUND.
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(dxgi_err("IDXGIFactory1::EnumAdapters1", &e)),
        };
        // SAFETY: `adapter` is a valid IDXGIAdapter1 returned just above.
        let desc = unsafe { adapter.GetDesc1() }
            .map_err(|e| dxgi_err("IDXGIAdapter1::GetDesc1", &e))?;
        let software = desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
        if software || (desc.VendorId, desc.DeviceId) == BASIC_RENDER {
            continue;
        }
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        out.push(AdapterInfo {
            description: String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned(),
            vendor_id: desc.VendorId as u16,
            device_id: desc.DeviceId as u16,
            subsystem_vendor_id: desc.SubSysId as u16,
            subsystem_device_id: (desc.SubSysId >> 16) as u16,
            revision: desc.Revision as u8,
            luid: Luid { high: desc.AdapterLuid.HighPart, low: desc.AdapterLuid.LowPart },
            dedicated_video_memory_bytes: desc.DedicatedVideoMemory as u64,
        });
    }
    Ok(out)
}

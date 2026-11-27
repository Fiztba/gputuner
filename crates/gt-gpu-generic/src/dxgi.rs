//! Hardware adapter enumeration through DXGI, and the count of each
//! adapter's outputs (the displays attached to it).

use gt_core::GpuVendor;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_ERROR_NOT_FOUND,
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
    let adapters = walk(&|_| false)?;
    Ok(adapters.into_iter().map(|(info, _)| info).collect())
}

/// Lists every hardware adapter as [`enumerate_adapters`] does, each with
/// how many outputs (displays attached) DXGI enumerates on it, for the
/// adapters `count_outputs` names. The count is `None` for an adapter it
/// does not name, and where DXGI cannot tell: outputs are not available in
/// session 0, where a service runs, and an enumeration that fails part way
/// says nothing. Read-only.
pub fn enumerate_adapters_with_outputs(
    count_outputs: &dyn Fn(&AdapterInfo) -> bool,
) -> Result<Vec<(AdapterInfo, Option<u32>)>, GenericError> {
    walk(count_outputs)
}

/// How many outputs `adapter` has; `None` when DXGI does not say.
fn output_count(adapter: &IDXGIAdapter1) -> Option<u32> {
    let mut count = 0u32;
    loop {
        // SAFETY: `adapter` is a valid IDXGIAdapter1; any index is allowed
        // and one past the last output yields DXGI_ERROR_NOT_FOUND. The
        // output returned is released on drop.
        match unsafe { adapter.EnumOutputs(count) } {
            Ok(_output) => count = count.checked_add(1)?,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => return Some(count),
            Err(_) => return None,
        }
    }
}

fn walk(
    count_outputs: &dyn Fn(&AdapterInfo) -> bool,
) -> Result<Vec<(AdapterInfo, Option<u32>)>, GenericError> {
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
        let info = AdapterInfo {
            description: String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned(),
            vendor_id: desc.VendorId as u16,
            device_id: desc.DeviceId as u16,
            subsystem_vendor_id: desc.SubSysId as u16,
            subsystem_device_id: (desc.SubSysId >> 16) as u16,
            revision: desc.Revision as u8,
            luid: Luid { high: desc.AdapterLuid.HighPart, low: desc.AdapterLuid.LowPart },
            dedicated_video_memory_bytes: desc.DedicatedVideoMemory as u64,
        };
        let outputs = if count_outputs(&info) { output_count(&adapter) } else { None };
        out.push((info, outputs));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enumerates this machine's own adapters and their outputs: read-only.
    #[test]
    fn this_machines_adapters_and_outputs_can_be_listed() {
        let Ok(plain) = enumerate_adapters() else { return };
        let counted = enumerate_adapters_with_outputs(&|_| true).unwrap();
        assert_eq!(counted.iter().map(|(info, _)| info.clone()).collect::<Vec<_>>(), plain);
        for (info, outputs) in &counted {
            println!("{} {:?}: {outputs:?} output(s)", info.description, info.luid);
        }
        // Not asked, not counted.
        let none = enumerate_adapters_with_outputs(&|_| false).unwrap();
        assert!(none.iter().all(|(_, outputs)| outputs.is_none()));
    }
}

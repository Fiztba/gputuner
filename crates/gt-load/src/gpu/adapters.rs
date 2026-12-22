//! The GPUs Windows knows, and its software adapter.

use crate::args::Ids;
use windows::core::{Error, Interface};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory4, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_NOT_FOUND, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO,
};

/// Microsoft's basic display driver, by vendor and device: it computes on
/// the CPU, and Windows lists it without the flag for software.
const BASIC_DRIVER: (u32, u32) = (0x1414, 0x008C);

/// One GPU as DXGI describes it.
#[derive(Clone)]
pub struct Adapter {
    dxgi: IDXGIAdapter1,
    /// Its name.
    pub name: String,
    /// The number Windows gave it for this run of Windows.
    pub luid: u64,
    /// Its PCI ids.
    pub ids: Ids,
}

fn luid_number(luid: LUID) -> u64 {
    (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart)
}

impl Adapter {
    /// The adapter, and whether it is software.
    fn new(dxgi: IDXGIAdapter1) -> Result<(Adapter, bool), Error> {
        // SAFETY: a plain query on a live adapter.
        let description = unsafe { dxgi.GetDesc1() }?;
        let end = description.Description.iter().position(|c| *c == 0);
        let name =
            String::from_utf16_lossy(&description.Description[..end.unwrap_or(128)]).trim().to_owned();
        let software = description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (description.VendorId, description.DeviceId) == BASIC_DRIVER;
        // Windows gives each as 32 bits; a PCI id has 16. The board's two
        // are one number: the device above the vendor.
        let ids = Ids {
            vendor: description.VendorId as u16,
            device: description.DeviceId as u16,
            board: Some((description.SubSysId as u16, (description.SubSysId >> 16) as u16)),
        };
        Ok((Adapter { dxgi, name, luid: luid_number(description.AdapterLuid), ids }, software))
    }

    pub(super) fn dxgi(&self) -> &IDXGIAdapter1 {
        &self.dxgi
    }

    /// How many more bytes of the GPU's own memory Windows lets this program
    /// use now; `None` when it does not say.
    pub fn granted_bytes(&self) -> Option<u64> {
        let adapter: IDXGIAdapter3 = self.dxgi.cast().ok()?;
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: a query on a live adapter into a live structure.
        unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
        Some(info.Budget.saturating_sub(info.CurrentUsage))
    }
}

fn factory() -> Result<IDXGIFactory4, Error> {
    // SAFETY: a plain creation.
    unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
}

/// Every GPU that is hardware.
pub fn list() -> Result<Vec<Adapter>, Error> {
    let factory = factory()?;
    let mut found = Vec::new();
    for index in 0.. {
        // SAFETY: a plain query on a live factory.
        match unsafe { factory.EnumAdapters1(index) } {
            Ok(dxgi) => {
                let (adapter, software) = Adapter::new(dxgi)?;
                if !software {
                    found.push(adapter);
                }
            }
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

/// Every GPU with the PCI ids `ids`.
pub fn with_ids(ids: &Ids) -> Result<Vec<Adapter>, Error> {
    Ok(list()?.into_iter().filter(|adapter| ids.name(&adapter.ids)).collect())
}

/// The GPU with the number `luid`; `None` when there is none.
pub fn with_luid(luid: u64) -> Result<Option<Adapter>, Error> {
    Ok(list()?.into_iter().find(|adapter| adapter.luid == luid))
}

/// Windows' own adapter in software (WARP), which computes on the CPU. For
/// tests: it needs no GPU.
pub fn software() -> Result<Adapter, Error> {
    // SAFETY: a plain query on a live factory.
    let dxgi: IDXGIAdapter1 = unsafe { factory()?.EnumWarpAdapter() }?;
    Adapter::new(dxgi).map(|(adapter, _)| adapter)
}

//! What the documented D3DKMT queries say of one adapter (d3dkmthk.h): its
//! temperature (`KMTQAITYPE_ADAPTERPERFDATA`) and its place on the bus
//! (`KMTQAITYPE_ADAPTERADDRESS`).
//!
//! Read-only: the adapter is opened by LUID, queried, and closed. The
//! driver reports `Temperature` in tenths of a degree Celsius; zero means
//! the driver does not report one.

use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, D3DKMT_ADAPTERADDRESS,
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID,
    D3DKMT_QUERYADAPTERINFO, KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA,
    KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::LUID;

use crate::dxgi::Luid;
use crate::GenericError;

fn check(call: &'static str, status: windows::Win32::Foundation::NTSTATUS) -> Result<(), GenericError> {
    if status.0 >= 0 {
        Ok(())
    } else {
        Err(GenericError::Kmt { call, status: status.0 as u32 })
    }
}

/// Converts the driver's deci-Celsius value to milli-Celsius.
/// Zero ("not reported") and implausible values (above 200 C) give `None`.
pub fn deci_celsius_to_mc(raw: u32) -> Option<i32> {
    if raw == 0 || raw > 2000 {
        None
    } else {
        Some(raw as i32 * 100)
    }
}

/// Opens the adapter, asks it the question `kind`, and closes it.
///
/// # Safety
/// `T` is the structure d3dkmthk.h names for `kind`.
unsafe fn query<T: Default>(luid: Luid, kind: KMTQUERYADAPTERINFOTYPE) -> Result<T, GenericError> {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: LUID { LowPart: luid.low, HighPart: luid.high },
        hAdapter: 0,
    };
    // SAFETY: `open` is a valid, initialised structure that outlives the call.
    check("D3DKMTOpenAdapterFromLuid", unsafe { D3DKMTOpenAdapterFromLuid(&mut open) })?;

    let mut data = T::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: open.hAdapter,
        Type: kind,
        pPrivateDriverData: (&mut data as *mut T).cast(),
        PrivateDriverDataSize: std::mem::size_of::<T>() as u32,
    };
    // SAFETY: `query` points at `data`, which is live, correctly sized for
    // this query type (the caller's promise) and not otherwise borrowed
    // during the call.
    let queried = check("D3DKMTQueryAdapterInfo", unsafe { D3DKMTQueryAdapterInfo(&mut query) });

    let close = D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter };
    // SAFETY: `close` holds the handle opened above; it is closed exactly once.
    let _ = unsafe { D3DKMTCloseAdapter(&close) };

    queried.map(|()| data)
}

/// Reads the adapter temperature in milli-Celsius.
///
/// `Ok(None)` means the call worked but the driver reports no temperature.
pub fn adapter_temperature_mc(luid: Luid) -> Result<Option<i32>, GenericError> {
    // SAFETY: this is the structure of that query.
    let data: D3DKMT_ADAPTER_PERFDATA = unsafe { query(luid, KMTQAITYPE_ADAPTERPERFDATA) }?;
    Ok(deci_celsius_to_mc(data.Temperature))
}

/// The adapter's PCI bus, device and function.
pub fn adapter_place(luid: Luid) -> Result<(u32, u32, u32), GenericError> {
    // SAFETY: this is the structure of that query.
    let place: D3DKMT_ADAPTERADDRESS = unsafe { query(luid, KMTQAITYPE_ADAPTERADDRESS) }?;
    Ok((place.BusNumber, place.DeviceNumber, place.FunctionNumber))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_and_rejects() {
        assert_eq!(deci_celsius_to_mc(0), None);
        assert_eq!(deci_celsius_to_mc(455), Some(45_500));
        assert_eq!(deci_celsius_to_mc(2001), None);
    }
}

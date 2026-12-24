//! Any-vendor GPU backend built on Windows itself (DXGI, D3DKMT, PDH).
//!
//! Read-only: adapter enumeration through DXGI and utilisation / memory
//! telemetry through the Windows performance counters.

pub mod backend;
pub mod device;
pub mod dxgi;
pub mod kmt;
pub mod pdh;

pub use backend::GenericBackend;
pub use device::device_of;

pub use dxgi::{enumerate_adapters, enumerate_adapters_with_outputs, AdapterInfo, Luid};
pub use pdh::{EngineUse, GpuCounters, GpuUsage};

/// Errors of the generic backend.
#[derive(Debug, thiserror::Error)]
pub enum GenericError {
    /// A DXGI call failed with the given HRESULT.
    #[error("{call} failed with HRESULT {hresult:#010X}")]
    Dxgi { call: &'static str, hresult: u32 },
    /// A PDH call failed with the given PDH status code.
    #[error("{call} failed with PDH status {status:#010X}")]
    Pdh { call: &'static str, status: u32 },
    /// A D3DKMT call failed with the given NTSTATUS.
    #[error("{call} failed with NTSTATUS {status:#010X}")]
    Kmt { call: &'static str, status: u32 },
}

impl From<GenericError> for gt_core::GpuError {
    fn from(e: GenericError) -> Self {
        match e {
            GenericError::Dxgi { call, hresult } => {
                gt_core::GpuError::vendor_call(call, i64::from(hresult))
            }
            GenericError::Pdh { call, status } | GenericError::Kmt { call, status } => {
                gt_core::GpuError::vendor_call(call, i64::from(status))
            }
        }
    }
}

//! Any-vendor GPU backend built on Windows itself (DXGI, D3DKMT, PDH).
//!
//! Stub for now. It will implement [`gt_core::GpuBackend`] for every GPU the
//! machine has, whatever the vendor.

pub use gt_core as core;

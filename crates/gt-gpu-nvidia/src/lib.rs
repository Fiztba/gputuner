//! NVIDIA backend (NVML and NVAPI, loaded at runtime).
//!
//! [`NvidiaBackend`] implements [`gt_core::GpuBackend`]. It makes get and
//! query calls, reads the driver's power policies and the platform power
//! controller's values, and detects an existing power-ceiling override
//! without touching it. Its one write is the GPU temperature limit
//! ([`nvapi::tuning`]), reached only through
//! [`gt_core::GpuBackend::write_control`].

pub use gt_core as core;

pub mod backend;
pub mod nvapi;
pub mod nvml;
pub mod vf_curve;

pub use backend::NvidiaBackend;

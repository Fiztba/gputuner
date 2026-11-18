//! NVIDIA backend (NVML and NVAPI, loaded at runtime).
//!
//! [`NvidiaBackend`] implements [`gt_core::GpuBackend`]. It makes get and
//! query calls, reads the driver's power policies and the platform power
//! controller's values, and reads the power-ceiling override values in the
//! GPU's driver key without touching them. Its one write is the GPU
//! temperature limit ([`nvapi::tuning`]), reached only through
//! [`gt_core::GpuBackend::write_control`].
//!
//! [`firmware`] walks a firmware image file the caller hands in, and
//! [`firmware_map`] reconciles it with what the driver reports and with the
//! values in the key into a map of the factory values. Both are pure: they
//! read the bytes they are given and write nothing.

pub use gt_core as core;

pub mod backend;
pub mod firmware;
pub mod firmware_map;
pub mod nvapi;
pub mod nvml;
pub mod vf_curve;

pub use backend::NvidiaBackend;

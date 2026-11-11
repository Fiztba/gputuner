//! NVIDIA backend (NVML and NVAPI, loaded at runtime).
//!
//! [`NvidiaBackend`] implements [`gt_core::GpuBackend`]. Milestone 1 is
//! read-only: it only makes get and query calls, and detects an existing
//! power-ceiling override without touching it.

pub use gt_core as core;

pub mod backend;
pub mod nvapi;
pub mod nvml;
pub mod vf_curve;

pub use backend::NvidiaBackend;

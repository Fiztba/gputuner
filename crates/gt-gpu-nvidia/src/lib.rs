//! NVIDIA backend (NVML and NVAPI, loaded at runtime).
//!
//! Stub for now. It will implement [`gt_core::GpuBackend`]; milestone 1 is
//! read-only and only detects an existing power-ceiling override.

pub use gt_core as core;

pub mod nvapi;
pub mod nvml;
pub mod vf_curve;

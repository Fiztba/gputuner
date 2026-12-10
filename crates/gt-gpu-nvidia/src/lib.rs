//! NVIDIA backend (NVML and NVAPI, loaded at runtime).
//!
//! [`NvidiaBackend`] implements [`gt_core::GpuBackend`]. It makes get and
//! query calls, reads the driver's power policies and the platform power
//! controller's values, and reads the power-ceiling override values in the
//! GPU's driver key. It has six writes to the driver and the hardware,
//! all reached only through [`gt_core::GpuBackend::write_control`]: the GPU
//! temperature limit ([`nvapi::tuning`]), the offsets of the V/F curve
//! through the V/F table's set call ([`nvapi::vf_write`]), the power limit
//! and the current limits as their power policies' own limits
//! ([`nvapi::power::write`]), the platform power budget as the envelope of
//! the platform power controller's packet ([`nvapi::platform`]), the memory
//! clock offset through NVML's clock offsets' set call, and the fans through
//! NVML's two fan set calls (both in [`nvml::write`]; the fan speed is also
//! set for the engine's fan loop through
//! [`gt_core::GpuBackend::set_fan_speed`]); and a seventh, the platform
//! controller's GPU target, reached only through
//! [`gt_core::GpuBackend::write_platform_target`]. It has two writes to the
//! registry, reached
//! only through [`gt_core::GpuBackend::write_override_values`] and
//! [`gt_core::GpuBackend::delete_override_values`]: the override values
//! `romOverride00` to `romOverride09` in its own GPU's driver key, created
//! and deleted through `gt_platform::adapter_registry` (see
//! [`backend::ceiling`]).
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

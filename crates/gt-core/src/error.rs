//! Typed errors shared by every GPU backend.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Why a backend could not produce a value.
///
/// Backends report these per item (see [`crate::backend::Partial`]) so that one
/// failed reading never fails a whole call.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GpuError {
    /// The vendor library is not installed or could not be loaded.
    #[error("vendor library not available: {library}")]
    LibraryUnavailable {
        /// Library name, for example `nvml.dll`.
        library: String,
    },
    /// The device is gone (removed, driver restarted, or never matched).
    #[error("GPU not found")]
    DeviceNotFound,
    /// The hardware or driver does not support this reading at all.
    #[error("not supported on this hardware: {what}")]
    NotSupported {
        /// What was asked for.
        what: String,
    },
    /// The caller lacks the rights needed for this reading.
    #[error("access denied: {what}")]
    AccessDenied {
        /// What was asked for.
        what: String,
    },
    /// Reading this needs the optional privileged module, which is not present.
    #[error("needs the privileged module: {what}")]
    NeedsPrivilegedModule {
        /// What was asked for.
        what: String,
    },
    /// A vendor call returned a failure status.
    #[error("{call} failed with vendor status {status}")]
    VendorCall {
        /// Name of the vendor function.
        call: String,
        /// Raw status code it returned.
        status: i64,
    },
    /// A driver buffer was shorter than the fields being read from it.
    #[error("buffer too short: need {needed} bytes, have {available}")]
    BufferTooShort {
        /// Bytes needed.
        needed: usize,
        /// Bytes actually available.
        available: usize,
    },
    /// A driver buffer carried a version this build does not understand.
    #[error("unexpected structure version {found:#010x}, expected {expected:#010x}")]
    UnexpectedVersion {
        /// Version the decoder understands.
        expected: u32,
        /// Version found in the buffer.
        found: u32,
    },
    /// A value was read but is outside what can physically be true, so it is
    /// treated as missing rather than shown.
    #[error("implausible value for {what}: {value}")]
    Implausible {
        /// What was read.
        what: String,
        /// The raw value, kept for the compatibility report.
        value: i64,
    },
    /// The reading did not finish in time.
    #[error("timed out: {what}")]
    Timeout {
        /// What was asked for.
        what: String,
    },
    /// The request itself was wrong (for example an unknown GPU id).
    #[error("invalid argument: {what}")]
    InvalidArgument {
        /// What was wrong.
        what: String,
    },
    /// Anything else, with a short description.
    #[error("{message}")]
    Other {
        /// Human-readable description.
        message: String,
    },
}

impl GpuError {
    /// Shorthand for [`GpuError::NotSupported`].
    pub fn not_supported(what: impl Into<String>) -> Self {
        Self::NotSupported { what: what.into() }
    }

    /// Shorthand for [`GpuError::Other`].
    pub fn other(message: impl Into<String>) -> Self {
        Self::Other {
            message: message.into(),
        }
    }

    /// Shorthand for [`GpuError::VendorCall`].
    pub fn vendor_call(call: impl Into<String>, status: i64) -> Self {
        Self::VendorCall {
            call: call.into(),
            status,
        }
    }

    /// True when retrying later could succeed (the device or library may come
    /// back). False when the hardware simply does not offer the reading.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::DeviceNotFound | Self::Timeout { .. } | Self::VendorCall { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_human_readable() {
        let e = GpuError::BufferTooShort {
            needed: 16,
            available: 8,
        };
        assert_eq!(e.to_string(), "buffer too short: need 16 bytes, have 8");
        let e = GpuError::UnexpectedVersion {
            expected: 0x0002_0068,
            found: 1,
        };
        assert_eq!(
            e.to_string(),
            "unexpected structure version 0x00000001, expected 0x00020068"
        );
        assert_eq!(
            GpuError::vendor_call("nvmlDeviceGetPowerUsage", 3).to_string(),
            "nvmlDeviceGetPowerUsage failed with vendor status 3"
        );
    }

    #[test]
    fn serialises_with_snake_case_kind_tag() {
        let e = GpuError::NeedsPrivilegedModule {
            what: "cpu temperature limit".into(),
        };
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "needs_privileged_module", "what": "cpu temperature limit"})
        );
        let back: GpuError = serde_json::from_value(json).unwrap();
        assert_eq!(back, e);
        assert_eq!(
            serde_json::to_value(GpuError::DeviceNotFound).unwrap(),
            serde_json::json!({"kind": "device_not_found"})
        );
    }

    #[test]
    fn transient_errors_are_the_retryable_ones() {
        assert!(GpuError::DeviceNotFound.is_transient());
        assert!(GpuError::Timeout { what: "x".into() }.is_transient());
        assert!(GpuError::vendor_call("f", 1).is_transient());
        assert!(!GpuError::not_supported("fans").is_transient());
        assert!(!GpuError::other("x").is_transient());
        assert!(!GpuError::AccessDenied { what: "x".into() }.is_transient());
    }
}

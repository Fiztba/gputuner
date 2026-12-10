//! How the errors of the two vendor libraries are reported to the rest of
//! the app.

use gt_core::error::GpuError;

use crate::nvapi::platform::PacketRefusal;
use crate::nvapi::power::PolicyLimitRefusal;
use crate::nvapi::NvapiError;
use crate::nvapi::vf_write::VfTableRefusal;
use crate::nvml::NvmlError;

impl From<NvmlError> for GpuError {
    fn from(e: NvmlError) -> Self {
        match e {
            NvmlError::LibraryUnavailable => {
                GpuError::LibraryUnavailable { library: "nvml.dll".into() }
            }
            NvmlError::FunctionUnavailable(f) => GpuError::not_supported(f),
            NvmlError::NotSupported => GpuError::not_supported("NVML query"),
            NvmlError::InvalidArgument => GpuError::InvalidArgument {
                what: "the graphics driver refused an argument of an NVML call".into(),
            },
            // An answer, not a failure: it will be the same every time.
            NvmlError::VersionNotAccepted => GpuError::not_supported(
                "the graphics driver does not accept this app's version of an NVML call",
            ),
            NvmlError::NoPermission => GpuError::AccessDenied { what: "NVML query".into() },
            NvmlError::DeviceNotFound | NvmlError::GpuLost => GpuError::DeviceNotFound,
            NvmlError::MalformedData => GpuError::other("NVML returned malformed data"),
            NvmlError::AdapterRestarting => super::restarting(),
            NvmlError::Other(code) => GpuError::vendor_call("NVML", i64::from(code)),
        }
    }
}

impl From<NvapiError> for GpuError {
    fn from(e: NvapiError) -> Self {
        match e {
            NvapiError::LibraryUnavailable => {
                GpuError::LibraryUnavailable { library: "nvapi64.dll".into() }
            }
            NvapiError::FunctionUnavailable(f) => GpuError::not_supported(f),
            NvapiError::NotSupported => GpuError::not_supported("NVAPI query"),
            NvapiError::NoPermission => GpuError::AccessDenied { what: "NVAPI query".into() },
            NvapiError::DeviceNotFound => GpuError::DeviceNotFound,
            NvapiError::MalformedData => GpuError::other("NVAPI returned malformed data"),
            // An answer, not a failure: this driver has the buffer in another
            // version, and will say so again every time it is asked.
            NvapiError::VersionRefused(buffer) => GpuError::not_supported(format!(
                "{buffer} (this driver refused the buffer version this build knows)"
            )),
            e @ NvapiError::UnencodableTemperature(_) => {
                GpuError::InvalidArgument { what: e.to_string() }
            }
            // Nothing was sent. A controller that reports no value is not
            // the caller's mistake; a value that cannot be set is.
            NvapiError::PacketRefused(refusal) => match refusal {
                PacketRefusal::StateUnknown => GpuError::other(refusal.to_string()),
                PacketRefusal::Zero
                | PacketRefusal::EnvelopeBelowTarget { .. }
                | PacketRefusal::TargetZero
                | PacketRefusal::TargetAboveEnvelope { .. } => {
                    GpuError::InvalidArgument { what: refusal.to_string() }
                }
            },
            // Nothing was sent. A value or a place that cannot be set is the
            // caller's mistake; a buffer the driver filled otherwise than
            // this build expects is not.
            NvapiError::PolicyLimitRefused(refusal) => match refusal {
                PolicyLimitRefusal::Zero
                | PolicyLimitRefusal::NoLimit
                | PolicyLimitRefusal::NoSuchPlace(_) => {
                    GpuError::InvalidArgument { what: refusal.to_string() }
                }
                PolicyLimitRefusal::NotOnePolicy(_) | PolicyLimitRefusal::OtherType { .. } => {
                    GpuError::other(refusal.to_string())
                }
            },
            // Nothing was sent. A point that cannot be set is the caller's
            // mistake; a slot of another domain where the curve should be is
            // a table the driver filled otherwise than this build expects.
            NvapiError::VfTableRefused(refusal) => match refusal {
                VfTableRefusal::NoOffset(_)
                | VfTableRefusal::NotPresent(_)
                | VfTableRefusal::Twice(_) => GpuError::InvalidArgument { what: refusal.to_string() },
                VfTableRefusal::OtherDomain { .. } => GpuError::other(refusal.to_string()),
            },
            // Nothing of the image was used; the text says why.
            NvapiError::FirmwareImage(refusal) => GpuError::other(refusal.to_string()),
            NvapiError::AdapterRestarting => super::restarting(),
            NvapiError::Other(status) => GpuError::vendor_call("NVAPI", i64::from(status)),
        }
    }
}

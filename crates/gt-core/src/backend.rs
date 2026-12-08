//! The contract every GPU backend implements.
//!
//! A backend never fails a whole read because one reading failed. Each read
//! returns a [`Partial`]: whatever could be read, plus one [`ItemError`] per
//! piece that could not. The one call that changes hardware,
//! [`GpuBackend::write_control`], succeeds or fails as a whole.

use serde::{Deserialize, Serialize};

use crate::baseline::ExternalModification;
use crate::capability::CapabilitySet;
use crate::ceiling::{MapError, OverrideValue, PowerMap};
use crate::control::{ControlReading, TuningValues};
use crate::curve::VfCurve;
use crate::error::GpuError;
use crate::fans::FansReading;
use crate::identity::{GpuId, GpuVendor};
use crate::limits::GpuLimits;
use crate::power_policy::PowerReading;
use crate::telemetry::TelemetrySample;

/// What a backend without a read of the firmware image from the driver says
/// it cannot do (after "not supported on this hardware: ").
pub const IMAGE_READ_NOT_SUPPORTED: &str =
    "reading the firmware image from the driver is not built for this GPU's backend";

/// One piece of a call that could not be read, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemError {
    /// Stable snake_case name of the piece, for example `fan_speed`.
    pub item: String,
    /// Why it could not be read.
    pub error: GpuError,
}

impl ItemError {
    /// Builds an item error.
    pub fn new(item: impl Into<String>, error: GpuError) -> Self {
        Self { item: item.into(), error }
    }
}

impl std::fmt::Display for ItemError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.item, self.error)
    }
}

/// A value together with the errors for the pieces of it that failed.
///
/// Pieces that failed are left as `None` (or absent) inside `value`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partial<T> {
    /// Everything that could be read.
    pub value: T,
    /// One entry per piece that could not be read. Empty on full success.
    #[serde(default = "Vec::new")]
    pub errors: Vec<ItemError>,
}

impl<T> Partial<T> {
    /// A value with no errors.
    pub fn complete(value: T) -> Self {
        Self { value, errors: Vec::new() }
    }

    /// A value with the given errors.
    pub fn with_errors(value: T, errors: Vec<ItemError>) -> Self {
        Self { value, errors }
    }

    /// Records that `item` could not be read.
    pub fn push_error(&mut self, item: impl Into<String>, error: GpuError) {
        self.errors.push(ItemError::new(item, error));
    }

    /// True when nothing failed.
    pub fn is_complete(&self) -> bool {
        self.errors.is_empty()
    }

    /// The error recorded for `item`, if any.
    pub fn error_for(&self, item: &str) -> Option<&GpuError> {
        self.errors.iter().find(|e| e.item == item).map(|e| &e.error)
    }

    /// Transforms the value and keeps the errors.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Partial<U> {
        Partial { value: f(self.value), errors: self.errors }
    }
}

impl<T: Default> Partial<T> {
    /// Nothing could be read: a default value and a single error for `item`.
    pub fn failed(item: impl Into<String>, error: GpuError) -> Self {
        Self { value: T::default(), errors: vec![ItemError::new(item, error)] }
    }
}

/// What a backend is and whether it can be used on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendDescription {
    /// Short stable name, for example `nvml`.
    pub name: String,
    /// Vendor whose GPUs this backend serves.
    pub vendor: GpuVendor,
    /// Version of the vendor library in use, when it reports one.
    pub library_version: Option<String>,
    /// Why the backend cannot be used; `None` when it is usable.
    pub unavailable: Option<GpuError>,
}

impl BackendDescription {
    /// True when the backend loaded and can be asked for data.
    pub fn is_available(&self) -> bool {
        self.unavailable.is_none()
    }
}

/// Whether a backend is fully up. A backend can be usable (see
/// [`BackendDescription::unavailable`]) and still lack one of the vendor
/// libraries it reads through; every reading that needs that library then
/// fails until the backend is opened again.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BackendHealth {
    /// Everything the backend needs loaded and started.
    #[default]
    Ready,
    /// Part of the backend is missing. The text says which part and why, in
    /// plain words, for the service log.
    Degraded(String),
}

impl BackendHealth {
    /// True for [`BackendHealth::Ready`].
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }

    /// The reason of a degraded backend; `None` when it is ready.
    pub fn degraded_reason(&self) -> Option<&str> {
        match self {
            Self::Ready => None,
            Self::Degraded(reason) => Some(reason),
        }
    }
}

/// Access to the GPUs of one vendor.
///
/// Every reading method returns partial data instead of failing wholesale: a
/// piece that cannot be read is left empty and explained in
/// [`Partial::errors`]. Implementations must not panic. Only
/// [`GpuBackend::write_control`] may write to the hardware; every other
/// method only reads.
/// The trait is object-safe so the engine can hold `Box<dyn GpuBackend>`.
pub trait GpuBackend: Send + Sync {
    /// Describes the backend and whether it is usable.
    fn describe(&self) -> BackendDescription;

    /// Detects what `gpu` can do on this machine.
    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet>;

    /// Reads one telemetry sample, stamped with `timestamp_ms`.
    /// Sensors that fail or do not exist stay `None`.
    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample>;

    /// Reads the limits and ranges the hardware reports.
    fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits>;

    /// Reads the voltage/frequency curve; `None` when there is none to read.
    fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>>;

    /// Reads what decides the GPU's power limit: the driver's power policy
    /// table, the platform controller's values where the machine has one,
    /// the limit in force with its source, and the enforced limit. Whatever
    /// could not be read stays empty and is explained in the errors.
    fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading>;

    /// Looks for signs that the machine is not at factory state.
    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>>;

    /// Reads the power-ceiling override values in the GPU's driver key,
    /// exactly as stored, sorted by name. Read-only. The default is a
    /// backend that has no such key to read.
    fn read_override_values(&self, gpu: &GpuId) -> Result<Vec<OverrideValue>, GpuError> {
        let _ = gpu;
        Err(GpuError::not_supported("the power-ceiling override"))
    }

    /// Writes the platform controller's GPU target, in milliwatts. **Writes
    /// to the platform controller.** Only the engine calls this: for an
    /// apply of the power limit above the factory maximum, for the put-back
    /// of one, and for the hold. Nothing is read back here: that is the
    /// caller's job, from [`GpuBackend::read_power`]. On the one machine it
    /// has been seen on, the controller takes a target at or above the value
    /// beside it and ignores a lower one, and writing the target clears the
    /// board power policy's own limit, so the caller writes that limit
    /// afterwards. The default is a backend without such a controller.
    fn write_platform_target(&self, gpu: &GpuId, target_mw: u32) -> Result<(), GpuError> {
        let _ = (gpu, target_mw);
        Err(GpuError::not_supported("this machine has no platform power controller"))
    }

    /// Encodes the override values that would put `changes` in force on the
    /// firmware version `map` names. A change is an offset into the firmware
    /// image and the value to put there. There is one value per change, in
    /// the order given, named as the driver expects them in a key that holds
    /// none: numbered from the first name without gaps. Each names the exact
    /// firmware version, never "any version". Pure: nothing is read or
    /// written. The default is a backend without such a mechanism.
    fn encode_override_values(
        &self,
        gpu: &GpuId,
        map: &PowerMap,
        changes: &[(u32, u32)],
    ) -> Result<Vec<OverrideValue>, GpuError> {
        let _ = (gpu, map, changes);
        Err(GpuError::not_supported("the power-ceiling override"))
    }

    /// Writes override values to the GPU's driver key, each under its name
    /// with exactly its bytes. **Writes the registry.** Only the engine's
    /// override apply calls this, after it has written its journal. Nothing
    /// is read back here: that is the caller's job. A value whose name or
    /// bytes are not of the form the mechanism knows is refused, and then
    /// nothing at all is written. The default is a backend without such a
    /// mechanism.
    fn write_override_values(
        &self,
        gpu: &GpuId,
        values: &[OverrideValue],
    ) -> Result<(), GpuError> {
        let _ = (gpu, values);
        Err(GpuError::not_supported("the power-ceiling override"))
    }

    /// Deletes the override values with these names from the GPU's driver
    /// key. **Writes the registry.** Only the engine's override apply (to
    /// undo a write that did not read back) and its removal call this, and
    /// only for names the override journal says this app wrote. A name that
    /// is not there is not an error. A name that is not an override value's
    /// is refused, and then nothing at all is deleted. The default is a
    /// backend without such a mechanism.
    fn delete_override_values(&self, gpu: &GpuId, names: &[String]) -> Result<(), GpuError> {
        let _ = (gpu, names);
        Err(GpuError::not_supported("the power-ceiling override"))
    }

    /// Builds the map of a firmware image: where each power policy's
    /// minimum, default and maximum are in it, and the factory values it
    /// holds there. The image is compared with a fresh read of the driver's
    /// power policies and of the values in the key; there is a map only when
    /// they reconcile. Read-only: nothing is written anywhere. The default
    /// is a backend that knows no firmware format.
    fn build_power_map(&self, gpu: &GpuId, image: &[u8]) -> Result<PowerMap, MapError> {
        let _ = (gpu, image);
        Err(MapError::NotSupported("the power-ceiling override exists for NVIDIA GPUs only".into()))
    }

    /// Whether this backend can read the GPU's firmware image from the
    /// driver at all ([`GpuBackend::read_firmware_image`]): `Ok` when it
    /// can, otherwise why not in a sentence. **Calls nothing in the driver**
    /// and wakes nothing: at most it looks a function up in a vendor
    /// library. The default is a backend without such a read.
    fn can_read_firmware_image(&self, gpu: &GpuId) -> Result<(), GpuError> {
        let _ = gpu;
        Err(GpuError::not_supported(IMAGE_READ_NOT_SUPPORTED))
    }

    /// Reads the GPU's firmware image from the driver: the driver's own
    /// copy, with whatever override values it loaded applied. Sets nothing,
    /// but **wakes a sleeping GPU**, so only the engine calls it, and only
    /// when a client asks for it. The default is a backend without such a
    /// read.
    fn read_firmware_image(&self, gpu: &GpuId) -> Result<Vec<u8>, GpuError> {
        let _ = gpu;
        Err(GpuError::not_supported(IMAGE_READ_NOT_SUPPORTED))
    }

    /// Re-reads the identity of `gpu` (driver and VBIOS version included) as
    /// it is now. `None` when the backend cannot re-read it; the engine then
    /// keeps the identity it read at start.
    fn current_identity(&self, gpu: &GpuId) -> Option<crate::GpuIdentity> {
        let _ = gpu;
        None
    }

    /// Whether the backend is fully up. The default is
    /// [`BackendHealth::Ready`]; a backend that reads through vendor
    /// libraries reports [`BackendHealth::Degraded`] when one of them failed
    /// to load or start, so that discovery can be repeated later.
    fn health(&self) -> BackendHealth {
        BackendHealth::Ready
    }

    /// Stops using the hardware, for good: Windows is about to stop the
    /// display adapter, or the service is about to restart it. Waits at most
    /// `limit` for a call of this backend that is in flight. Returns true
    /// once **no call of this backend can reach a vendor library or the
    /// driver any more**: every library it held is closed, and every later
    /// call answers with an error or with nothing, in words that say the
    /// graphics adapter is restarting. A closed backend stays closed;
    /// discovery brings a new one. [`GpuBackend::health`] is then
    /// [`BackendHealth::Degraded`].
    ///
    /// Returns false when the call in flight did not end in time; the
    /// backend is then not closed yet. A close that was asked for stays
    /// owed: a backend must not let a call asked for after it reach a
    /// library (the NVIDIA backend closes at the next call that has its
    /// lock), and asking again answers true once that has happened. The
    /// default is for a backend that holds
    /// nothing a restart of the adapter could invalidate: it has nothing to
    /// close and answers true.
    fn close_within(&self, limit: std::time::Duration) -> bool {
        let _ = limit;
        true
    }

    /// Reads the controls of `gpu` as they are now: range, default and
    /// current value of each. Read-only. A control that could not be read
    /// is explained in the errors under its wire name (for example
    /// `gpu_temp_limit`). The default is an empty list: a backend with no
    /// controls.
    fn read_controls(&self, gpu: &GpuId) -> Partial<Vec<ControlReading>> {
        let _ = gpu;
        Partial::complete(Vec::new())
    }

    /// Reads the fans of `gpu` for the engine: the range a user can set and,
    /// for every fan, who controls it and the speed it is driven to. What
    /// [`ControlReading`] cannot hold, since the fans' setting is not one
    /// number: the engine reads it where it compares a fan setting with the
    /// hardware (the read-back, the watch, recovery, and what clients are
    /// shown). Read-only. `Err` when the fans cannot be read at all; a fan
    /// whose policy or speed could not be read says so in its own fields.
    /// The default is a backend without fan control.
    fn read_fans(&self, gpu: &GpuId) -> Result<FansReading, GpuError> {
        let _ = gpu;
        Err(GpuError::not_supported("fan control"))
    }

    /// Sets every fan of `gpu` to `percent` of its maximum, under manual
    /// control, without a journal entry of its own. **Writes to the
    /// driver.** The speed is checked against the range the fans report at
    /// that moment, and refused before any fan is touched when it lies
    /// outside; every fan is then tried, even after one fan's call failed,
    /// and the first failure is the answer. Nothing is read back here.
    ///
    /// Who may call it: the engine's fan loop, for a GPU whose journal
    /// holds a fan setting of this app's as applied (`fixed`, `curve` or
    /// `target`), to move the speed with the temperature or to send the
    /// fans to maximum for the guard; it reads the fans back itself. Nobody
    /// else. The default refuses: a backend without fan control.
    fn set_fan_speed(&self, gpu: &GpuId, percent: u32) -> Result<(), GpuError> {
        let _ = (gpu, percent);
        Err(GpuError::not_supported("fan control"))
    }

    /// Writes every control `values` names to the hardware, in the fixed
    /// order of [`crate::control::ControlId::ALL`], and stops at the first
    /// that fails. The only method that changes hardware, with
    /// [`GpuBackend::set_fan_speed`] for the fan loop and
    /// `write_platform_target` for the platform controller.
    ///
    /// It checks nothing beyond what encoding the value needs: the caller
    /// (the engine's apply) validates the values against ranges read just
    /// before, writes its journal first and reads the controls back
    /// afterwards. Nothing else may call it. The default refuses: a backend
    /// with no write path.
    fn write_control(&self, gpu: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        let _ = (gpu, values);
        Err(GpuError::not_supported("writing controls"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Missing;

    impl GpuBackend for Missing {
        fn describe(&self) -> BackendDescription {
            BackendDescription {
                name: "missing".into(),
                vendor: GpuVendor::Other,
                library_version: None,
                unavailable: Some(GpuError::DeviceNotFound),
            }
        }
        fn capabilities(&self, _: &GpuId) -> Partial<CapabilitySet> {
            Partial::failed("capabilities", GpuError::DeviceNotFound)
        }
        fn sample(&self, _: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
            let mut p = Partial::complete(TelemetrySample::empty(timestamp_ms));
            p.push_error("sample", GpuError::DeviceNotFound);
            p
        }
        fn read_limits(&self, _: &GpuId) -> Partial<GpuLimits> {
            Partial::failed("limits", GpuError::DeviceNotFound)
        }
        fn read_curve(&self, _: &GpuId) -> Partial<Option<VfCurve>> {
            Partial::failed("curve", GpuError::not_supported("vf curve"))
        }
        fn read_power(&self, _: &GpuId) -> Partial<PowerReading> {
            Partial::complete(PowerReading::default())
        }
        fn detect_modifications(&self, _: &GpuId) -> Partial<Vec<ExternalModification>> {
            Partial::complete(Vec::new())
        }
    }

    #[test]
    fn trait_is_object_safe_and_returns_partial_data() {
        let b: Box<dyn GpuBackend> = Box::new(Missing);
        let id = GpuId::new("gpu0");
        assert!(!b.describe().is_available());
        let limits = b.read_limits(&id);
        assert_eq!(limits.value, GpuLimits::default());
        assert_eq!(limits.error_for("limits"), Some(&GpuError::DeviceNotFound));
        assert!(b.read_curve(&id).value.is_none());
        assert!(b.read_power(&id).is_complete());
        assert!(b.read_power(&id).value.is_empty());
        assert!(!b.sample(&id, 5).is_complete());
    }

    #[test]
    fn a_backend_has_no_controls_and_no_write_path_unless_it_says_so() {
        let b: Box<dyn GpuBackend> = Box::new(Missing);
        let id = GpuId::new("gpu0");
        let controls = b.read_controls(&id);
        assert!(controls.is_complete() && controls.value.is_empty());
        let values = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
        assert_eq!(b.write_control(&id, &values), Err(GpuError::not_supported("writing controls")));
        assert!(b.write_control(&id, &TuningValues::default()).is_err());
    }

    #[test]
    fn a_backend_has_no_override_key_and_builds_no_map_unless_it_says_so() {
        let b: Box<dyn GpuBackend> = Box::new(Missing);
        let id = GpuId::new("gpu0");
        assert!(b.read_override_values(&id).is_err());
        // Nor a read of the firmware image from the driver, in a sentence.
        let none = GpuError::not_supported(IMAGE_READ_NOT_SUPPORTED);
        assert_eq!(b.can_read_firmware_image(&id), Err(none.clone()));
        assert_eq!(b.read_firmware_image(&id), Err(none.clone()));
        assert_eq!(
            none.to_string(),
            "not supported on this hardware: reading the firmware image from the driver is not \
             built for this GPU's backend"
        );
        let refused = b.build_power_map(&id, &[0x55, 0xAA]).unwrap_err();
        assert!(matches!(refused, MapError::NotSupported(_)), "{refused:?}");
        // Not the image's fault: an image is not thrown away for it.
        assert!(!refused.refuses_image());
    }

    #[test]
    fn health_defaults_to_ready_and_carries_a_reason_when_degraded() {
        let b: Box<dyn GpuBackend> = Box::new(Missing);
        // Not overridden: a backend with no vendor library has nothing to lose.
        assert_eq!(b.health(), BackendHealth::Ready);
        assert!(b.health().is_ready());
        assert_eq!(BackendHealth::default().degraded_reason(), None);
        let degraded = BackendHealth::Degraded("nvml.dll could not be loaded".into());
        assert!(!degraded.is_ready());
        assert_eq!(degraded.degraded_reason(), Some("nvml.dll could not be loaded"));
    }

    #[test]
    fn partial_json_shape() {
        let p = Partial::with_errors(3u32, vec![ItemError::new("fan_speed", GpuError::DeviceNotFound)]);
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"value": 3, "errors": [{"item": "fan_speed", "error": {"kind": "device_not_found"}}]})
        );
        assert_eq!(serde_json::from_value::<Partial<u32>>(json).unwrap(), p);
        let bare: Partial<u32> = serde_json::from_str(r#"{"value": 1}"#).unwrap();
        assert!(bare.is_complete());
        assert_eq!(p.map(|v| v + 1).value, 4);
    }
}

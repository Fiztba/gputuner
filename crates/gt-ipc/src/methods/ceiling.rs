//! The methods of the power-ceiling override (milestone 6), as far as they
//! are built: the override's state, the sending of a firmware image, the
//! service's own read of it from the driver, and the plan of a request.
//!
//! `get_override` and `plan_override` only read and need
//! [`Access::Read`](super::Access::Read). A plan says what a request would
//! write, with every warning and everything that stands in the way; making
//! one writes nothing.
//! `put_firmware_image` and `read_firmware_image` need
//! [`Access::Override`](super::Access::Override), an elevated administrator:
//! each is the first step towards a change beyond factory limits, though by
//! itself it writes nothing but the app's own file. `read_firmware_image`
//! asks the service to read the image from the driver itself, on request
//! only; the file stays the other way in.
//!
//! An image is sent in pieces, because a message carries at most 1 MiB. Each
//! request holds one piece of the file as hexadecimal text, the size of the
//! whole file and its SHA-256. Pieces come in order on one connection; a
//! piece that starts at 0 starts over. With the last piece the service
//! checks the size and the hash, takes the image, and answers with the
//! override's state.

use gt_core::{GpuId, KeyValue, MachineSettings, OverridePlan, OverrideRequest, OverrideState};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// The most of a firmware image file that one `put_firmware_image` request
/// may carry, in bytes of the file (256 KiB; twice that as hexadecimal
/// text).
pub const FIRMWARE_PIECE_MAX_BYTES: usize = 256 * 1024;

method_spec!(/** `get_override`. */ GetOverride, "get_override", GetOverrideParams, GetOverrideResult);
method_spec!(
    /** `put_firmware_image`. */
    PutFirmwareImage,
    "put_firmware_image",
    PutFirmwareImageParams,
    PutFirmwareImageResult
);

method_spec!(
    /** `plan_override`. */
    PlanOverride,
    "plan_override",
    PlanOverrideParams,
    PlanOverrideResult
);

/// Parameters of `plan_override`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanOverrideParams {
    /// The GPU.
    pub gpu: GpuId,
    /// What the override is asked to do.
    pub request: OverrideRequest,
}

/// Result of `plan_override`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanOverrideResult {
    /// What would be written, and what stands in the way.
    pub plan: OverridePlan,
}

method_spec!(
    /** `apply_override`. */
    ApplyOverride,
    "apply_override",
    ApplyOverrideParams,
    ApplyOverrideResult
);
method_spec!(
    /** `remove_override`. */
    RemoveOverride,
    "remove_override",
    RemoveOverrideParams,
    RemoveOverrideResult
);

/// Parameters of `apply_override`. Needs the `override` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyOverrideParams {
    /// The GPU.
    pub gpu: GpuId,
    /// What to write: the proof, or ceilings.
    pub request: OverrideRequest,
}

/// Result of `apply_override`: the override's state after the write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyOverrideResult {
    /// The state, as `get_override` gives it.
    pub state: OverrideState,
}

/// Parameters of `remove_override`. Needs the `override` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveOverrideParams {
    /// The GPU.
    pub gpu: GpuId,
}

/// Result of `remove_override`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveOverrideResult {
    /// The state after the removal, as `get_override` gives it.
    pub state: OverrideState,
    /// Values the journal names that were left alone because somebody else
    /// had changed them. Empty when everything this app wrote was deleted.
    pub left: Vec<KeyValue>,
}

method_spec!(
    /** `keep_override`. */
    KeepOverride,
    "keep_override",
    KeepOverrideParams,
    KeepOverrideResult
);
method_spec!(
    /** `set_allow_unvalidated_overrides`. */
    SetAllowUnvalidatedOverrides,
    "set_allow_unvalidated_overrides",
    SetAllowUnvalidatedOverridesParams,
    SetAllowUnvalidatedOverridesResult
);

method_spec!(
    /** `reload_driver`. */
    ReloadDriver,
    "reload_driver",
    ReloadDriverParams,
    ReloadDriverResult
);

/// Parameters of `reload_driver`. Needs the `override` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadDriverParams {
    /// The GPU whose display adapter is restarted.
    pub gpu: GpuId,
}

/// Result of `reload_driver`. It is answered as soon as Windows has
/// answered the restart, before the driver has loaded again: what comes of
/// the reload is in the override's state afterwards, and in the `override`
/// event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadDriverResult {
    /// The state as the reload was begun, with the time it began.
    pub state: OverrideState,
    /// What Windows answered.
    pub answer: gt_core::ceiling::ReloadAnswer,
}

/// Parameters of `keep_override`. Needs the `override` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepOverrideParams {
    /// The GPU.
    pub gpu: GpuId,
}

/// Result of `keep_override`: the override's state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepOverrideResult {
    /// The state, as `get_override` gives it.
    pub state: OverrideState,
}

/// Parameters of `set_allow_unvalidated_overrides`. Needs the `override`
/// level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAllowUnvalidatedOverridesParams {
    /// True to switch it on, false to switch it off.
    pub allow: bool,
}

/// Result of `set_allow_unvalidated_overrides`: the settings afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAllowUnvalidatedOverridesResult {
    /// The machine settings as they are stored now.
    pub settings: MachineSettings,
}

/// Name of the event sent to subscribed clients on every change of the
/// power-ceiling override's state on a GPU.
pub const OVERRIDE_EVENT: &str = "override";

/// `data` of the [`OVERRIDE_EVENT`] event: the new state on one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideEvent {
    /// The state after the change, as `get_override` gives it.
    pub state: OverrideState,
}

method_spec!(
    /** `remove_foreign_override`. */
    RemoveForeignOverride,
    "remove_foreign_override",
    RemoveForeignOverrideParams,
    RemoveForeignOverrideResult
);

/// Parameters of `remove_foreign_override`. Needs the `override` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveForeignOverrideParams {
    /// The GPU.
    pub gpu: GpuId,
}

/// Result of `remove_foreign_override`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveForeignOverrideResult {
    /// The state afterwards, as `get_override` gives it.
    pub state: OverrideState,
    /// The values that were deleted: those in the key this app did not
    /// write. Empty when there were none.
    pub removed: Vec<KeyValue>,
    /// The name of the file in the service's data folder they were saved to
    /// before anything was deleted. `None` when there was nothing to save.
    pub saved_as: Option<String>,
    /// True when the driver may still hold what it loaded from the deleted
    /// values: it lets go of it when it next loads. Where the state is
    /// `removal_pending`, `reload_driver` makes that load now; otherwise
    /// (an override of this app's is in the key beside them) a restart of
    /// Windows does. False from an older service.
    #[serde(default)]
    pub load_needed: bool,
}

/// Parameters of `get_override`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetOverrideParams {
    /// The GPU whose override state is wanted.
    pub gpu: GpuId,
}

/// Result of `get_override`: built from a fresh read, for this request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetOverrideResult {
    /// The override's state: what this app has done, the firmware image it
    /// holds, the map built from it now, and what is in the GPU's driver
    /// key.
    pub state: OverrideState,
}

/// Parameters of `put_firmware_image`: one piece of an image file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutFirmwareImageParams {
    /// The GPU the image is for.
    pub gpu: GpuId,
    /// Size of the whole image file, in bytes.
    pub total_bytes: u32,
    /// Where this piece starts in the file. A piece that starts at 0 starts
    /// a new image and drops whatever was sent before on this connection.
    pub offset: u32,
    /// The piece as hexadecimal text: at most
    /// [`FIRMWARE_PIECE_MAX_BYTES`] bytes of the file.
    pub data_hex: String,
    /// SHA-256 of the whole image file, as hexadecimal text.
    pub sha256: String,
}

method_spec!(
    /** `read_firmware_image`. */
    ReadFirmwareImage,
    "read_firmware_image",
    ReadFirmwareImageParams,
    ReadFirmwareImageResult
);

/// Parameters of `read_firmware_image`. Needs the `override` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFirmwareImageParams {
    /// The GPU whose firmware image the service reads from the driver.
    pub gpu: GpuId,
}

/// Result of `read_firmware_image`. Every refusal and every failure is an
/// error answer with the service's sentence instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFirmwareImageResult {
    /// True when an image was read from the driver and kept by this call;
    /// false when a usable image was already held and nothing was read.
    pub read: bool,
    /// The override's state afterwards, as `get_override` gives it.
    pub state: OverrideState,
}

/// Result of `put_firmware_image`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutFirmwareImageResult {
    /// How many bytes of the file the service holds now.
    pub received_bytes: u32,
    /// Size of the whole image file, as the request gave it.
    pub total_bytes: u32,
    /// The override's state once the last piece has arrived and the image
    /// was taken. `None` while pieces are still owed.
    pub state: Option<OverrideState>,
}

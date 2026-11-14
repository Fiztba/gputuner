//! The profile methods and the `profiles` event (milestone 2, slice 2).
//!
//! `list_profiles` only reads and needs [`Access::Read`](super::Access::Read).
//! `put_profile`, `delete_profile` and `keep` change what the service stores
//! about profiles and need [`Access::Tune`](super::Access::Tune). None of
//! them writes to hardware: a profile reaches the hardware through `apply`
//! with the profile's id. A refusal carries `not_found` (no profile with
//! that id), `invalid_params` (a name, a mark or a draft that breaks a
//! rule), `out_of_range` (a value outside what the GPU allows now),
//! `not_available` (profiles cannot be stored here, the profile is applied,
//! or there is nothing to keep) or `gpu_mismatch`.

use gt_core::{GpuId, Profile, ProfileDraft, TuningState};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients whenever a profile is
/// added, changed or removed, or the state of one changes. It carries the
/// whole list.
pub const PROFILES_EVENT: &str = "profiles";

method_spec!(/** `list_profiles`. */ ListProfiles, "list_profiles", ListProfilesParams, ListProfilesResult);
method_spec!(/** `put_profile`. */ PutProfile, "put_profile", PutProfileParams, PutProfileResult);
method_spec!(
    /** `delete_profile`. */
    DeleteProfile,
    "delete_profile",
    DeleteProfileParams,
    DeleteProfileResult
);
method_spec!(/** `keep`. */ Keep, "keep", KeepParams, KeepResult);

/// Parameters of `list_profiles` (none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListProfilesParams {}

/// Result of `list_profiles`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListProfilesResult {
    /// Every stored profile, of every GPU model, oldest first.
    pub profiles: Vec<Profile>,
}

/// Parameters of `put_profile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutProfileParams {
    /// The profile to create (no id) or the change to one (its id).
    pub profile: ProfileDraft,
}

/// Result of `put_profile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutProfileResult {
    /// The profile as it is stored now.
    pub profile: Profile,
}

/// Parameters of `delete_profile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteProfileParams {
    /// The id of the profile to delete.
    pub id: String,
}

/// Result of `delete_profile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteProfileResult {
    /// Always true in an answer: a profile that is not there, or cannot be
    /// deleted now, is a refusal.
    pub deleted: bool,
}

/// Parameters of `keep`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepParams {
    /// The GPU whose applied profile is kept.
    pub gpu: GpuId,
}

/// Result of `keep`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepResult {
    /// The profile that is applied to the GPU, now `kept`.
    pub profile: Profile,
    /// The tuning state of the GPU, which names that profile.
    pub state: TuningState,
}

/// `data` of the [`PROFILES_EVENT`] event: the whole list after a change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilesEvent {
    /// Every stored profile, of every GPU model, oldest first.
    pub profiles: Vec<Profile>,
}

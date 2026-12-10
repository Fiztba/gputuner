//! The rules for changing the list of profiles. Pure: a list goes in, the
//! changed list comes out, and nothing is read or written here. Whether the
//! values fit the GPU is asked of the caller, which reads the ranges.

use gt_core::identity::PciIds;
use gt_core::{
    same_profile_name, validate_profile_name, GpuId, Profile, ProfileDraft, ProfileEvent,
    ProfileState, TuningValues, VfSetting, VfShapeSetting, MAX_PROFILES,
};

use super::ProfileError;

/// The GPU a draft names, as the engine knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftGpu {
    /// Its id.
    pub id: GpuId,
    /// Its PCI ids, when they are known.
    pub pci: Option<PciIds>,
}

/// What storing a draft came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Put {
    /// The profile as it is in the list now.
    pub profile: Profile,
    /// Whether anything in the list changed. False when the draft says
    /// what the profile already says.
    pub changed: bool,
    /// Whether the values of a profile that was already there changed, so
    /// that what is applied from it, if anything, is no longer the profile.
    pub values_changed: bool,
}

/// Why a profile cannot be marked "apply at start".
const NOT_SAFE_AT_START: &str = "this profile cannot be applied when the service starts: only \
    values that cannot make the GPU unstable, such as a lower temperature limit, are applied at \
    start";

fn invalid(text: impl Into<String>) -> ProfileError {
    ProfileError::Invalid(text.into())
}

/// Stores `draft` in `list`: as a new profile when it names no id, as a
/// change to the profile it names otherwise.
///
/// - `gpu` is the GPU the draft names, when it names one. A new profile
///   needs it: the profile is for that GPU's model.
/// - `check_values` is asked whether values fit the GPU model, and only for
///   values that are new: those of a new profile, or changed ones.
/// - `new_id` gives an id for a new profile; it is asked again while the id
///   it gave is taken.
///
/// The rules: a name of 1 to 64 characters, unique among the profiles of
/// the model; at most [`MAX_PROFILES`] profiles; at least one value; "apply
/// at start" only on values that cannot make the GPU unstable, and on at
/// most one profile per model (marking one clears the mark on the others).
/// Changed values make the profile `untested` again; a new name or a new
/// mark does not. On a refusal the list is as it was.
pub(crate) fn put(
    list: &mut Vec<Profile>,
    draft: &ProfileDraft,
    gpu: Option<&DraftGpu>,
    check_values: impl FnOnce(&PciIds, &TuningValues) -> Result<(), ProfileError>,
    mut new_id: impl FnMut() -> String,
    now_unix_s: u64,
) -> Result<Put, ProfileError> {
    let existing = match &draft.id {
        Some(id) => {
            let found = list.iter().position(|profile| &profile.id == id);
            Some(found.ok_or_else(|| ProfileError::NotFound(id.clone()))?)
        }
        None => None,
    };
    let name = validate_profile_name(&draft.name).map_err(|refusal| invalid(refusal.to_string()))?;
    let model = match (existing, gpu) {
        (Some(index), Some(gpu)) if gpu.pci != Some(list[index].gpu_model) => {
            return Err(ProfileError::GpuMismatch(format!(
                "the profile `{}` was made for a different GPU model than GPU {}",
                list[index].name, gpu.id
            )));
        }
        (Some(index), _) => list[index].gpu_model,
        (None, None) => return Err(invalid("a new profile has to name the GPU it is for")),
        (None, Some(gpu)) => gpu.pci.ok_or_else(|| {
            ProfileError::NotAvailable(format!(
                "the PCI ids of GPU {} are not known, so a profile cannot be tied to its model",
                gpu.id
            ))
        })?,
    };
    if existing.is_none() && list.len() >= MAX_PROFILES {
        return Err(invalid(format!(
            "there are already {MAX_PROFILES} profiles, which is the most that are kept; delete \
             one first"
        )));
    }
    let taken = list.iter().enumerate().any(|(index, other)| {
        Some(index) != existing && other.gpu_model == model && same_profile_name(&other.name, name)
    });
    if taken {
        return Err(invalid(format!("this GPU model already has a profile named `{name}`")));
    }
    if draft.values.is_empty() {
        return Err(invalid("a profile has to set at least one value"));
    }
    if draft.apply_at_start && !draft.values.safe_for_start_up() {
        return Err(invalid(NOT_SAFE_AT_START));
    }
    let values_changed = existing.is_some_and(|index| list[index].values != draft.values);
    if existing.is_none() || values_changed {
        check_values(&model, &draft.values)?;
    }

    let (index, mut changed) = match existing {
        Some(index) => (index, false),
        None => {
            let mut id = new_id();
            while list.iter().any(|profile| profile.id == id) {
                id = new_id();
            }
            list.push(Profile {
                id,
                name: name.to_owned(),
                gpu_model: model,
                values: draft.values,
                apply_at_start: draft.apply_at_start,
                can_apply_at_start: false,
                state: ProfileState::Untested,
                state_detail: None,
                created_at_unix_s: now_unix_s,
                updated_at_unix_s: now_unix_s,
                last_applied_at_unix_s: None,
            });
            (list.len() - 1, true)
        }
    };
    let profile = &mut list[index];
    if profile.name != name {
        name.clone_into(&mut profile.name);
        changed = true;
    }
    if values_changed {
        profile.values = draft.values;
        // Untested again, whatever it was; a reason it carried goes with
        // the state it explained.
        profile.record(ProfileEvent::ValuesChanged, None, now_unix_s);
        profile.state_detail = None;
        changed = true;
    }
    if profile.apply_at_start != draft.apply_at_start {
        profile.apply_at_start = draft.apply_at_start;
        changed = true;
    }
    profile.refresh_computed();
    if changed {
        profile.updated_at_unix_s = now_unix_s;
    }
    if list[index].apply_at_start {
        // At most one profile per GPU model is applied at start.
        for (at, other) in list.iter_mut().enumerate() {
            if at != index && other.gpu_model == model && other.apply_at_start {
                other.apply_at_start = false;
                other.updated_at_unix_s = now_unix_s;
                changed = true;
            }
        }
    }
    Ok(Put { profile: list[index].clone(), changed, values_changed })
}

/// Takes the profile with the id `id` out of `list` and returns it.
pub(crate) fn remove(list: &mut Vec<Profile>, id: &str) -> Result<Profile, ProfileError> {
    let found = list.iter().position(|profile| profile.id == id);
    let index = found.ok_or_else(|| ProfileError::NotFound(id.to_owned()))?;
    Ok(list.remove(index))
}

/// The profile of `model` that is applied when the service starts: marked
/// "apply at start", `kept`, and holding only values that cannot make the
/// GPU unstable. `None` when the model has no such profile.
pub(crate) fn applied_at_start<'a>(list: &'a [Profile], model: &PciIds) -> Option<&'a Profile> {
    list.iter().find(|profile| {
        &profile.gpu_model == model
            && profile.apply_at_start
            && profile.state == ProfileState::Kept
            && profile.values.safe_for_start_up()
    })
}

/// Whether `applied` (the values a journal entry says are applied) still
/// holds every value `profile` names. False once the profile's values were
/// changed after it was applied: what is applied is then not that profile
/// any more.
///
/// The V/F curve is compared by shape where the offsets applied were made
/// from one, never by the offsets made from it, which a profile does not
/// hold: the profile's shape is carried when it is the shape as it was
/// asked (`asked`, the entry's) or the shape `applied` holds, its limit at
/// the voltage of the point it was taken at (so a profile that says 900 mV
/// is carried by an apply asked at 905 mV and taken at 900 mV). A profile
/// of points is carried by those points applied as points.
pub(crate) fn carries(
    applied: &TuningValues,
    asked: Option<VfShapeSetting>,
    profile: &Profile,
) -> bool {
    let holds = |values: TuningValues| {
        !profile.values.is_empty() && values.overlaid_with(&profile.values) == values
    };
    match applied.vf_curve.and_then(|curve| curve.shape()) {
        Some(made) => [asked.unwrap_or(made), made].into_iter().any(|shape| {
            holds(TuningValues { vf_curve: Some(VfSetting::of_shape(shape)), ..*applied })
        }),
        None => holds(*applied),
    }
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;

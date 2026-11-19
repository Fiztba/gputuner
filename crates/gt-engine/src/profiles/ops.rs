//! Storing, deleting and keeping a profile. None of them writes to
//! hardware; storing reads the ranges the GPU reports, to check the values.

use std::cell::Cell;
use std::hash::{BuildHasher, RandomState};
use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::identity::PciIds;
use gt_core::{
    profile_id_from, GpuId, Profile, ProfileDraft, ProfileEvent, ProfileState, TuningSource,
    TuningState, TuningValues,
};

use super::rules::{self, DraftGpu};
use super::ProfileError;
use crate::tuning::store::Phase;
use crate::tuning::{unix_now, AboveMax, Home, Target, Tuning, TuningError};

/// A new profile id: `p-` and 16 hexadecimal digits that do not repeat.
/// They need not be secret; the randomness is the operating system's,
/// through the keys std's `RandomState` is seeded with.
fn new_profile_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    profile_id_from(RandomState::new().hash_one((nanos, std::process::id())))
}

/// Why a profile that holds a value above its control's factory maximum
/// cannot be marked "apply at start" in this build.
pub(crate) fn not_at_start(above: &AboveMax) -> String {
    format!(
        "this profile cannot be applied when the service starts: it holds {}, and a limit above \
         the factory maximum is not applied at start until it comes with the safeguard that \
         switches it off when it may be causing trouble. Apply it by hand, as an elevated \
         administrator",
        above.words()
    )
}

/// The sentence for a `keep` that has nothing to keep.
fn nothing_to_keep(gpu: &GpuId, why: &str) -> TuningError {
    TuningError::NotAvailable(format!("there is no profile to keep on GPU {gpu}: {why}"))
}

impl Tuning {
    /// Stores `draft`: as a new profile when it names no id, as a change to
    /// the profile it names otherwise. Returns the profile as it is stored.
    ///
    /// `gpu` is the GPU the draft names, when it names one. `target_of`
    /// gives a GPU of a model that is present now, to read the ranges
    /// from; it is asked only when the values are new, and that read is the
    /// only time hardware is touched. Nothing is written to it.
    ///
    /// The rules are those of [`rules::put`]; the values are checked against
    /// the ranges the way an apply checks them. When the values of a profile
    /// that is applied change, what is applied is no longer that profile:
    /// the tuning state of the GPU names no profile from then on, and its
    /// source is `manual`.
    ///
    /// A value above its control's factory maximum is stored when it lies
    /// within the ceiling in force, as an apply would take it; storing needs
    /// no more than `tune`, applying needs `override`. Such a profile is not
    /// applied at start in this build, so marking it "apply at start" is
    /// refused ([`ProfileError::Invalid`]) while a GPU of its model is
    /// present to tell; the start-up apply passes over it either way.
    pub(crate) fn put_profile<'a>(
        &self,
        home: &Home<'_>,
        draft: &ProfileDraft,
        gpu: Option<&DraftGpu>,
        target_of: impl Fn(&PciIds) -> Option<Target<'a>>,
    ) -> Result<Profile, ProfileError> {
        let _op = self.begin();
        let put = self.profiles.change(home, |list| {
            // The values above the factory maximum, when the values were
            // checked against the ranges now.
            let checked: Cell<Option<Vec<AboveMax>>> = Cell::new(None);
            let check = |model: &PciIds, values: &TuningValues| {
                let Some(target) = target_of(model) else {
                    return Err(ProfileError::NotAvailable(
                        "no GPU of the model this profile is for is present, so its values \
                         cannot be checked against what the GPU allows"
                            .to_owned(),
                    ));
                };
                let above = self.check_values(home, &target, values).map_err(|refusal| {
                    match refusal {
                        TuningError::OutOfRange(text) => ProfileError::OutOfRange(text),
                        other => ProfileError::NotAvailable(other.to_string()),
                    }
                })?;
                checked.set(Some(above));
                Ok(())
            };
            let put = rules::put(list, draft, gpu, check, new_profile_id, unix_now())?;
            if put.profile.apply_at_start {
                let profile = &put.profile;
                let above = checked.take().unwrap_or_else(|| {
                    target_of(&profile.gpu_model).map_or_else(Vec::new, |target| {
                        self.above_max_now(home, &target, &profile.values)
                    })
                });
                // Only what is known to lie above: a maximum that cannot be
                // read now is the start-up apply's to judge.
                if let Some(first) = above.iter().find(|above| above.max.is_some()) {
                    return Err(ProfileError::Invalid(not_at_start(first)));
                }
            }
            let changed = put.changed;
            Ok((put, changed))
        })?;
        if put.values_changed {
            self.unlink(home, &put.profile.id);
        }
        Ok(put.profile)
    }

    /// Ends the hold of the profile `id` on what is applied: every journal
    /// entry that names it names no profile from now on, and the listeners
    /// are told the new state of those GPUs. Nothing is written to
    /// hardware.
    fn unlink(&self, home: &Home<'_>, id: &str) {
        let names = |profile: &Option<String>| profile.as_deref() == Some(id);
        let Some(journal) = self.journal() else { return };
        let gpus: Vec<GpuId> = journal
            .entries
            .iter()
            .filter(|entry| names(&entry.profile))
            .map(|entry| entry.gpu.clone())
            .collect();
        if gpus.is_empty() {
            return;
        }
        self.record(home, |journal| {
            for entry in journal.entries.iter_mut().filter(|entry| names(&entry.profile)) {
                entry.profile = None;
                entry.source = TuningSource::Manual;
            }
        });
        for gpu in &gpus {
            self.publish(home, gpu);
        }
    }

    /// Deletes the profile `id` and returns it. Refused while what is
    /// applied to a GPU came from it, and while that cannot be told.
    pub(crate) fn delete_profile(
        &self,
        home: &Home<'_>,
        id: &str,
    ) -> Result<Profile, ProfileError> {
        let _op = self.begin();
        self.profiles.change(home, |list| {
            let found = list.iter().find(|profile| profile.id == id);
            let name = found.ok_or_else(|| ProfileError::NotFound(id.to_owned()))?.name.clone();
            let Some(journal) = self.journal() else {
                return Err(ProfileError::NotAvailable(format!(
                    "the profile `{name}` cannot be deleted now: whether it is applied is not \
                     known, because the tuning journal cannot be used"
                )));
            };
            let holds = |profile: &Option<String>| profile.as_deref() == Some(id);
            if let Some(entry) = journal.entries.iter().find(|entry| holds(&entry.profile)) {
                return Err(ProfileError::NotAvailable(format!(
                    "the profile `{name}` is applied to GPU {}; put back what is applied, or \
                     apply something else, before deleting it",
                    entry.gpu
                )));
            }
            rules::remove(list, id).map(|removed| (removed, true))
        })
    }

    /// Marks the profile that is applied to `gpu` as kept, and returns it
    /// with the tuning state of the GPU. Nothing is written to hardware.
    ///
    /// Refused with `not_available`, and a sentence that says which, when
    /// nothing is applied, when the values were applied by hand, when what
    /// is applied is not known, and when the profile is neither on trial nor
    /// kept already.
    pub(crate) fn keep(
        &self,
        home: &Home<'_>,
        gpu: &GpuId,
    ) -> Result<(Profile, TuningState), TuningError> {
        let _op = self.begin();
        let state = self.state(gpu);
        if state.is_unknown() {
            let why = state.last_incident.map(|incident| incident.detail);
            let why = why.unwrap_or_else(|| "the journal could not be looked at".to_owned());
            let why = format!("what is applied to it is not known ({why})");
            return Err(nothing_to_keep(gpu, &why));
        }
        let journal = self.journal().unwrap_or_default();
        let applied = journal.entry(gpu).filter(|entry| entry.phase == Phase::Applied);
        let Some(entry) = applied else {
            return Err(nothing_to_keep(gpu, "nothing is applied to it"));
        };
        let Some(profile) = self.profile_of(entry) else {
            return Err(nothing_to_keep(
                gpu,
                "the values applied to it were applied by hand, not from a profile. Store them \
                 as a profile and apply that",
            ));
        };
        match profile.state {
            ProfileState::Kept => return Ok((profile, state)),
            ProfileState::OnTrial => {}
            other => {
                return Err(nothing_to_keep(
                    gpu,
                    &format!(
                        "the profile `{}` is {other}, not on trial. Put back what is applied and \
                         apply the profile again first",
                        profile.name
                    ),
                ))
            }
        }
        let kept = self.profiles.change(home, |list| {
            let found = list.iter_mut().find(|listed| listed.id == profile.id);
            let listed = found.ok_or_else(|| ProfileError::NotFound(profile.id.clone()))?;
            let changed = listed.record(ProfileEvent::Kept, None, unix_now());
            Ok((listed.clone(), changed))
        });
        match kept {
            Ok(kept) => Ok((kept, self.state(gpu))),
            Err(refusal) => Err(TuningError::NotAvailable(refusal.to_string())),
        }
    }
}

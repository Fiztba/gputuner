//! Storing, deleting and keeping a profile. None of them writes to
//! hardware; storing reads the ranges the GPU reports, to check the values.

use std::cell::Cell;
use std::hash::{BuildHasher, RandomState};
use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::identity::PciIds;
use gt_core::{
    profile_id_from, Automatic, GpuId, Profile, ProfileDraft, ProfileEvent, ProfileState, TuningSource,
    TuningState, TuningValues,
};

use super::rules::{self, DraftGpu};
use super::ProfileError;
use crate::tuning::store::{JournalEntry, Phase};
use crate::tuning::{unix_now, AboveMax, ApplyLevel, Home, Target, Tuning, TuningError};

/// A new profile id: `p-` and 16 hexadecimal digits that do not repeat.
/// They need not be secret; the randomness is the operating system's,
/// through the keys std's `RandomState` is seeded with.
fn new_profile_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    profile_id_from(RandomState::new().hash_one((nanos, std::process::id())))
}

/// The refusal of a start mark on a profile that holds `above`, a value
/// above its control's factory maximum, for a client without the `override`
/// level.
pub(crate) fn mark_needs_override(above: &AboveMax) -> ProfileError {
    ProfileError::NeedsOverride(format!(
        "nothing was stored: this profile holds {}, and marking a limit above the factory maximum \
         to be applied automatically needs an elevated administrator (the `override` \
         access level, held by a terminal opened with \"Run as administrator\")",
        above.words()
    ))
}

/// The refusal of a start mark on a profile that holds `above`, a value
/// above its control's factory maximum, and is `state`, not kept.
pub(crate) fn mark_not_kept(above: &AboveMax, state: ProfileState) -> ProfileError {
    ProfileError::Invalid(format!(
        "nothing was stored: this profile holds {}, and a profile with a limit above the factory \
         maximum is marked to be applied automatically only once it has been applied \
         and kept; it is {state}. Apply it as an elevated administrator, keep it, and mark it \
         then",
        above.words()
    ))
}

/// The refusal of a start mark on a profile that holds `above`, a value
/// above its control's factory maximum, and has not passed the stability
/// test with these values.
pub(crate) fn mark_not_tested(above: &AboveMax) -> ProfileError {
    ProfileError::Invalid(format!(
        "nothing was stored: this profile holds {}, and a profile with a limit above the factory \
         maximum is marked to be applied automatically only once it has passed the \
         stability test. Apply it, have it pass the test, and mark it then",
        above.words()
    ))
}

/// What a draft does to the start mark of the profile `put` stored, when
/// the profile holds a value above its control's factory maximum (`raised`,
/// the first of them; `None` when it holds none that is known to lie
/// above): the rules of slice 6, part (b). Pure.
///
/// - A mark that was made with `override` stays while the values stay the
///   same: through a new name, and by whoever sends the draft.
/// - Changed values lose the mark, whatever the draft says.
/// - A new mark, or one made before with `tune`, needs the `override` level
///   ([`ProfileError::NeedsOverride`]) and a profile that is `kept` and has
///   passed the stability test ([`ProfileError::Invalid`]); `kept` is the
///   state before the draft.
///
/// Without a value known to lie above, or without a mark, it is
/// [`RaisedMark::Tune`]: milestone 2's rules alone.
pub(crate) fn raised_mark(
    put: &rules::Put,
    raised: Option<&AboveMax>,
    was: Option<&Profile>,
    was_override: bool,
    level: ApplyLevel,
) -> Result<RaisedMark, ProfileError> {
    let marks_before = was.map_or(Automatic::NONE, |was| was.automatic);
    // The same values, with no mark that was not there: one made with
    // `override` stays, whether or not a GPU is there to tell what lies
    // above.
    let kept_mark = put.profile.automatic.any() && !put.values_changed;
    if kept_mark && put.profile.automatic.within(marks_before) && was_override {
        return Ok(RaisedMark::Override);
    }
    let Some(above) = raised.filter(|_| put.profile.automatic.any()) else {
        return Ok(RaisedMark::Tune);
    };
    if put.values_changed {
        return Ok(RaisedMark::Lost);
    }
    if level < ApplyLevel::Override {
        return Err(mark_needs_override(above));
    }
    let state = was.map_or(ProfileState::Untested, |was| was.state);
    if state != ProfileState::Kept {
        return Err(mark_not_kept(above, state));
    }
    if !put.profile.tests.stability_passed() {
        return Err(mark_not_tested(above));
    }
    Ok(RaisedMark::Override)
}

/// What becomes of a profile's start mark ([`raised_mark`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RaisedMark {
    /// Marked, or not, at the `tune` level: what milestone 2 says.
    Tune,
    /// Marked with the `override` level: applied at start with it.
    Override,
    /// Its values changed: it loses the mark.
    Lost,
}

/// Why a profile that holds a value above its control's factory maximum is
/// not marked "apply at start" after a draft that asked for the mark and
/// changed its values in the same save: its `state_detail` in the answer
/// to `put_profile` and in the list, until its state next changes.
pub const MARK_LOST_WITH_VALUES: &str = "its values changed, so it is untested again, and it was \
    not marked to be applied at start: a profile with a limit above the factory maximum is marked \
    only once it has been applied and kept, and has passed the stability test, with those values. \
    Another profile of this GPU model that was marked \
    keeps its mark";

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
    /// no more than `tune`, applying needs `override`. Marking such a
    /// profile "apply at start" ([`raised_mark`]) needs `level` to be
    /// `override` ([`ProfileError::NeedsOverride`]) and the profile to be
    /// `kept` ([`ProfileError::Invalid`]); the mark then records that level,
    /// and the start-up apply is made with it. Changed values lose such a
    /// mark, even in a draft that asks for it: the other profiles of the
    /// model then keep theirs (only a mark that stands takes theirs away),
    /// and the profile's `state_detail` says why it was not marked
    /// ([`MARK_LOST_WITH_VALUES`]) until its state next changes. Whether a value lies above is told while a GPU of the profile's
    /// model is present; a mark made while none is, or on values known to
    /// lie at or below, is a mark at the `tune` level.
    pub(crate) fn put_profile<'a>(
        &self,
        home: &Home<'_>,
        draft: &ProfileDraft,
        gpu: Option<&DraftGpu>,
        target_of: impl Fn(&PciIds) -> Option<Target<'a>>,
        level: ApplyLevel,
    ) -> Result<Profile, ProfileError> {
        let _op = self.begin();
        self.put_profile_locked(home, draft, gpu, target_of, level)
    }

    /// [`Tuning::put_profile`] for a caller that holds the operation.
    pub(crate) fn put_profile_locked<'a>(
        &self,
        home: &Home<'_>,
        draft: &ProfileDraft,
        gpu: Option<&DraftGpu>,
        target_of: impl Fn(&PciIds) -> Option<Target<'a>>,
        level: ApplyLevel,
    ) -> Result<Profile, ProfileError> {
        let put = self.profiles.change_marked(home, |list, marks| {
            let was = draft.id.as_ref().and_then(|id| list.iter().find(|p| &p.id == id)).cloned();
            let was_override = was.as_ref().is_some_and(|was| marks.contains(&was.id));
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
            // The start marks before the draft: a mark that does not stand
            // takes no other profile's mark away.
            let marks_before: Vec<(String, Automatic, u64)> = list
                .iter()
                .map(|p| (p.id.clone(), p.automatic, p.updated_at_unix_s))
                .collect();
            let mut put = rules::put(list, draft, gpu, check, new_profile_id, unix_now())?;
            let id = put.profile.id.clone();
            let mut mark = RaisedMark::Tune;
            if put.profile.automatic.any() {
                let profile = &put.profile;
                let above = checked.take().unwrap_or_else(|| {
                    target_of(&profile.gpu_model).map_or_else(Vec::new, |target| {
                        self.above_max_now(home, &target, &profile.values)
                    })
                });
                // Only what is known to lie above: a maximum that cannot be
                // read now is the start-up apply's to judge, and a mark made
                // then is one at the `tune` level.
                let first = above.iter().find(|above| above.max.is_some());
                mark = raised_mark(&put, first, was.as_ref(), was_override, level)?;
            }
            match mark {
                RaisedMark::Override => {
                    if !marks.contains(&id) {
                        marks.push(id);
                    }
                }
                RaisedMark::Tune => marks.retain(|marked| marked != &id),
                RaisedMark::Lost => {
                    marks.retain(|marked| marked != &id);
                    // The other profiles of the model keep the marks
                    // `rules::put` took away for this one (until
                    // 2026-12-02 they lost them, and no profile of the
                    // model was applied at start, without a word).
                    for other in list.iter_mut().filter(|other| other.id != id) {
                        let before = marks_before.iter().find(|(was, ..)| was == &other.id);
                        if let Some((_, marked, updated)) = before {
                            if other.automatic != *marked {
                                other.automatic = *marked;
                                other.updated_at_unix_s = *updated;
                            }
                        }
                    }
                    if let Some(listed) = list.iter_mut().find(|listed| listed.id == id) {
                        listed.automatic = gt_core::Automatic::NONE;
                        // The answer says why the mark was not given.
                        listed.state_detail = Some(MARK_LOST_WITH_VALUES.to_owned());
                        put.profile = listed.clone();
                    }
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
        let in_force = |entry: &&JournalEntry| entry.phase == Phase::Applied || self.is_aside(gpu);
        let applied = journal.entry(gpu).filter(in_force);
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

//! What was applied before an update is applied again ("What was applied
//! before an update is applied again" in the contract).
//!
//! An install stops the service it replaces, and a stop puts back what is
//! applied. The stopping service leaves a note of what that was
//! (`applied-at-stop.json`). The one that takes its place is told which
//! process it replaces, and applies what the note of that process holds,
//! once: a kept profile, or values set by hand that can neither make the
//! GPU unstable nor lie above the factory maximum. The rest stays off.
//!
//! A profile comes back through the guarded apply of [`super::start_up`]:
//! nobody asks for it at that moment, so the boot guard watches it.

use gt_core::{GpuId, IncidentKind, Profile, ProfileState, Supply, TuningSource, TuningValues};

use super::start_up::{named, CeilingNow, Folder, Start, Watched};
use super::store::{self, AppliedAtStop, LeftApplied};
use crate::tuning::store as tuning_store;
use crate::tuning::{describe, ApplyLevel, Home, Request, Target, Tuning};

/// What a GPU gets back.
pub(super) enum Back {
    /// This profile, with the level its values need.
    Profile(Box<Profile>, ApplyLevel),
    /// These values, set by hand.
    ByHand(TuningValues),
}

/// A line for the log about `gpu`.
fn line_for(gpu: &GpuId, said: &str) -> String {
    format!("after the update, {gpu}: {said}")
}

/// The lines about the GPUs of `note` that were not found, being none of
/// `found`. Pure.
pub(super) fn not_found(note: &AppliedAtStop, found: &[GpuId]) -> Vec<String> {
    let missing = note.gpus.iter().filter(|left| !found.contains(&left.gpu));
    let why = "what was applied is not applied again: this GPU was not found";
    missing.map(|left| line_for(&left.gpu, why)).collect()
}

impl Tuning {
    /// Notes what is applied to each GPU, for the service that replaces
    /// this one, whose process is `process`. Called at a stop that was
    /// asked for, before anything is put back. Writes one file and never
    /// hardware. Returns a line for the log when the note could not be
    /// kept; nothing when it was, and when there is nothing to note.
    pub(crate) fn note_applied(
        &self,
        home: &Home<'_>,
        process: u32,
        session: Option<u64>,
    ) -> Option<String> {
        let _op = self.begin();
        let (dir, trust) = home.writable()?;
        let journal = self.journal()?;
        let applied = journal.entries.iter().filter(|entry| self.state(&entry.gpu).is_applied());
        let gpus: Vec<LeftApplied> = applied
            .map(|entry| LeftApplied {
                gpu: entry.gpu.clone(),
                pci: entry.pci,
                source: entry.source,
                profile: self.profile_of(entry).map(|profile| profile.id),
                values: entry.applied,
            })
            .collect();
        if gpus.is_empty() {
            return None;
        }
        let lost = |why: &str| {
            Some(format!("what is applied could not be noted ({why}), so an update does not apply it again"))
        };
        let Some(boot_session) = session else {
            return lost("this run of Windows cannot be told from the last one");
        };
        let on_mains = self.switching.follows().map(|supply| supply == Supply::Mains);
        let note = AppliedAtStop { process, boot_session, on_mains, gpus, ..AppliedAtStop::default() };
        let kept = tuning_store::ensure_dir(dir, trust)
            .and_then(|()| store::save_applied_at_stop(dir, trust, &note));
        kept.err().and_then(|error| lost(&error.to_string()))
    }

    /// The note the service that ran in `process` left at its stop in this
    /// run of Windows. It is emptied first, so that it is used once; when
    /// that fails nothing comes back.
    pub(super) fn take_note(
        &self,
        folder: &Folder<'_>,
        process: u32,
        session: Option<u64>,
        lines: &mut Vec<String>,
    ) -> Option<AppliedAtStop> {
        const NOTHING: &str = "after the update: what was applied before it is not applied again";
        let note = match store::load_applied_at_stop(folder.dir, folder.trust) {
            Ok(note) => note,
            Err(error) => {
                lines.push(format!("{NOTHING}, because the note of it cannot be read: {error}"));
                return None;
            }
        };
        if note.gpus.is_empty() || note.process != process || Some(note.boot_session) != session {
            return None;
        }
        let empty = AppliedAtStop::default();
        if let Err(error) = store::save_applied_at_stop(folder.dir, folder.trust, &empty) {
            lines.push(format!("{NOTHING}, because the note of it could not be emptied: {error}"));
            return None;
        }
        Some(note)
    }

    /// What `target` gets back of what `left` says was applied to it; `Err`
    /// is the line that says why it gets nothing back. An incident is
    /// recorded where the user can expect it to be in force: for a kept
    /// profile. Reads only.
    pub(super) fn comes_back(
        &self,
        at: &Start<'_, '_>,
        left: &LeftApplied,
        target: &Target<'_>,
    ) -> Result<Back, String> {
        let gpu = target.id;
        let stays_off =
            |what: &str, why: &str| Err(line_for(gpu, &format!("{what} is not applied again: {why}")));
        let by_hand = "what was set by hand";
        if at.tripped.contains(gpu) {
            return stays_off("what was applied", "the boot guard has just tripped on this GPU");
        }
        let state = self.state(gpu);
        if state.is_unknown() || state.is_applied() {
            let why = "something is still applied to this GPU, or that is not known";
            return stays_off("what was applied", why);
        }
        let Some(id) = &left.profile else {
            if target.pci.is_none() || target.pci != left.pci {
                return stays_off(by_hand, "the GPU with that id is of another model");
            }
            if !left.values.safe_for_start_up() {
                let why = "it holds a clock or a voltage, and only a kept profile brings those back";
                return stays_off(by_hand, why);
            }
            if let Some(above) = self.above_max_now(at.home, target, &left.values).first() {
                let why = format!("it holds {}, and only a kept profile brings that back", above.words());
                return stays_off(by_hand, &why);
            }
            return Ok(Back::ByHand(left.values));
        };
        let Some(profile) = self.profiles.get(id) else {
            return stays_off(&format!("the profile {id}"), "it is no longer stored");
        };
        if profile.state != ProfileState::Kept {
            let why = format!("it is {}, and only a kept profile comes back", profile.state);
            return stays_off(&named(&profile), &why);
        }
        match self.level_again(at.home, target, &profile, at.ceiling_now) {
            Ok(level) => Ok(Back::Profile(Box::new(profile), level)),
            Err(why) => {
                let name = named(&profile);
                let detail = format!("{name} was not applied after the update: {why}");
                self.incident(at.home, gpu, IncidentKind::StartApplyRefused, detail, |_| {});
                stays_off(&name, &why)
            }
        }
    }

    /// The level the kept `profile` is applied with again: as when a client
    /// applies it, one with a limit above the factory maximum needs no more
    /// than a ceiling of this app's in force ([`Tuning::apply_profile`]).
    /// `Err` is why it is not applied. Reads only.
    fn level_again(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        profile: &Profile,
        ceiling_now: CeilingNow<'_>,
    ) -> Result<ApplyLevel, String> {
        let above = self.above_max_now(home, target, &profile.values);
        let Some(first) = above.iter().find(|above| above.max.is_some()) else {
            return Ok(ApplyLevel::Tune);
        };
        ceiling_now(target.id).map_err(|why| {
            format!("it holds {}, and no power ceiling of GPUTuner's is in force: {why}", first.words())
        })?;
        Ok(ApplyLevel::Override)
    }

    /// Applies `back` to `target`: what the user or this service had applied
    /// there before the update, with where it came from then (`source`).
    /// **Writes to hardware**, through the one apply. Returns the line for
    /// the log.
    pub(super) fn put_on_again(
        &self,
        home: &Home<'_>,
        session: u64,
        source: TuningSource,
        back: Back,
        target: Target<'_>,
    ) -> String {
        let gpu = target.id.clone();
        let values = match back {
            Back::Profile(profile, level) => {
                let watched = Watched {
                    source: if source.is_automatic() { source } else { TuningSource::AfterUpdate },
                    level,
                    session,
                    refused: IncidentKind::StartApplyRefused,
                    when: "after the update".to_owned(),
                };
                return line_for(&gpu, &self.apply_watched(home, target, &profile, &watched));
            }
            Back::ByHand(values) => values,
        };
        let incident_before = self.state(&gpu).last_incident;
        let request = Request::manual(&values, ApplyLevel::Tune);
        match self.apply_locked(home, move || target, &request) {
            Ok(_) => line_for(&gpu, &format!("what was set by hand was applied again: {}", describe(&values))),
            Err(error) => {
                // A write that failed has recorded its own incident.
                if self.state(&gpu).last_incident == incident_before {
                    let detail = format!("what was set by hand was not applied after the update: {error}");
                    self.incident(home, &gpu, IncidentKind::StartApplyRefused, detail, |_| {});
                }
                line_for(&gpu, &format!("what was set by hand was not applied again: {error}"))
            }
        }
    }
}

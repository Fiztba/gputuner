//! Watching what is applied.
//!
//! The values these controls change live in the driver and are lost when
//! the driver restarts. [`Tuning::check_applied`] reads them back, writes
//! nothing at all, and never applies anything again: values that are gone
//! are marked dropped, and a profile that was on trial with them has
//! failed.

use gt_core::{
    ControlReading, IncidentKind, Partial, ProfileEvent, TuningState, TuningValues,
};

use super::store::{JournalEntry, Phase};
use super::write::{current_of, named, show};
use super::{unix_now, Home, Target, Tuning};

/// Why a profile is `failed` after its values were found gone while it was
/// on trial.
pub const DROPPED_ON_TRIAL: &str = "the values were dropped while this profile was on trial: the \
    driver was reset or another program changed them";

/// What is wrong, when a value that was applied no longer reads as applied.
/// A value that cannot be read is not judged: it may be back at the next
/// look.
fn gone(read: &Partial<Vec<ControlReading>>, applied: &TuningValues) -> Option<String> {
    named(applied).into_iter().find_map(|(id, value)| match current_of(read, id) {
        Ok(now) if now != value => Some(format!(
            "{} reads {} where {} was applied: the driver was reset or another program changed it",
            id.label(),
            show(id, now),
            show(id, value)
        )),
        _ => None,
    })
}

impl Tuning {
    /// Reads back what is applied on every GPU that has something applied.
    /// A value that is no longer what was applied closes the journal entry,
    /// records a `dropped` incident that says what was found, and tells the
    /// listeners; nothing is written to hardware and nothing is applied
    /// again. A profile that was on trial with those values is `failed`; a
    /// kept one stays kept. Returns the new state of each GPU that dropped
    /// in this call.
    ///
    /// With nothing applied it reads no hardware and no file. No lock is
    /// held while a backend is asked; when an apply or revert is running
    /// the look is skipped until the next call. An entry that could not be
    /// looked at when the service started is not watched: what it stands
    /// for is not known to be applied.
    ///
    /// While the journal cannot be read, each call tries to read it again,
    /// so that the state stops being `unknown` once the file can be used.
    pub(crate) fn check_applied(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
    ) -> Vec<TuningState> {
        let (watched, mut generation) = {
            let mem = self.mem();
            let Ok(journal) = &mem.journal else {
                drop(mem);
                self.look_for_the_journal(home, targets);
                return Vec::new();
            };
            let seen = |entry: &&JournalEntry| mem.unknown_because(&entry.gpu).is_none();
            let watched =
                journal.entries.iter().filter(|entry| entry.phase == Phase::Applied).filter(seen);
            (watched.cloned().collect::<Vec<JournalEntry>>(), mem.generation)
        };
        let mut dropped = Vec::new();
        for entry in watched {
            let Some(target) = targets.iter().find(|target| target.id == &entry.gpu) else {
                continue;
            };
            let read = target.backend.read_controls(target.id);
            let Some(detail) = gone(&read, &entry.applied) else { continue };
            // What was read is only worth acting on when nothing changed
            // the journal meanwhile: an apply or a revert writes the
            // hardware on purpose.
            let Some(_op) = self.try_begin() else { continue };
            if self.mem().generation != generation {
                continue;
            }
            // The profile first, so that the list a listener asks for after
            // the tuning event already shows what became of it.
            if let Some(profile) = self.profile_of(&entry) {
                let why = Some(DROPPED_ON_TRIAL.to_owned());
                self.profiles.note(home, &profile.id, ProfileEvent::Dropped, why, unix_now());
            }
            let state = self.incident(home, &entry.gpu, IncidentKind::Dropped, detail, |journal| {
                journal.close_entry(&entry.gpu);
            });
            generation = self.mem().generation;
            dropped.push(state);
        }
        dropped
    }

    /// Tries to read a journal that could not be read. When it can be read
    /// now, the listeners are told the state of every GPU: it is no longer
    /// `unknown`. Skipped while another operation runs.
    fn look_for_the_journal(&self, home: &Home<'_>, targets: &[Target<'_>]) {
        let Some(_op) = self.try_begin() else { return };
        if self.reload_if_unknown(home).is_ok() {
            for target in targets {
                self.publish(home, target.id);
            }
        }
    }
}

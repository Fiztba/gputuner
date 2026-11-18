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

use super::recover::describe;
use super::store::{JournalEntry, Phase};
use super::write::{current_of, named, show};
use super::{unix_now, Home, Target, Tuning};

/// Why a profile is `failed` after its values were found gone while it was
/// on trial.
pub const DROPPED_ON_TRIAL: &str = "the values were dropped while this profile was on trial: the \
    driver was reset or another program changed them";

/// What is wrong, when a value that was applied no longer reads as applied:
/// every control that reads something else, with both numbers. A value that
/// cannot be read is not judged: it may be back at the next look.
///
/// One changed value is enough for the whole apply to count as dropped. So
/// when other values of the same apply are still in place, the sentence
/// says that too, and that nothing watches them or puts them back from now
/// on: they must not be taken for gone.
fn gone(read: &Partial<Vec<ControlReading>>, applied: &TuningValues) -> Option<String> {
    let mut changed = Vec::new();
    let mut in_place = TuningValues::default();
    for (id, value) in named(applied) {
        match current_of(read, id) {
            Ok(now) if now != value => changed.push(format!(
                "{} reads {} where {} was applied",
                id.label(),
                show(id, now),
                show(id, value)
            )),
            Ok(_) => in_place = in_place.overlaid_with(&applied.only(id)),
            Err(_) => {}
        }
    }
    if changed.is_empty() {
        return None;
    }
    let it = if changed.len() == 1 { "it" } else { "them" };
    let mut detail =
        format!("{}: the driver was reset or another program changed {it}", changed.join(", "));
    if !in_place.is_empty() {
        let (is, they, those) =
            if named(&in_place).len() == 1 { ("is", "it", "it") } else { ("are", "they", "them") };
        detail.push_str(&format!(
            "; {}, applied with {it}, {is} still in place: {they} {is} no longer watched, and \
             nothing puts {those} back",
            describe(&in_place)
        ));
    }
    Some(detail)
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

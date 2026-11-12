//! Watching what is applied, and sorting out the journal after a crash.
//!
//! The values these controls change live in the driver and are lost when
//! Windows or the driver restarts. Neither function here ever applies
//! anything again: [`Tuning::check_applied`] writes nothing at all, and
//! [`Tuning::recover_at_start`] writes only to put back values that were
//! left applied with nobody watching them. Both decide from what the
//! hardware holds, not from clocks.

use gt_core::{ControlId, ControlReading, IncidentKind, Partial, TuningState, TuningValues};

use super::apply::{current_of, named, put_back, show, PutBack};
use super::boot::BootSession;
use super::store::{JournalEntry, Phase};
use super::{Home, Target, Tuning};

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

/// What the hardware holds at start, compared with a journal entry.
enum Found {
    /// Every applied value is still in place.
    StillThere,
    /// Every applied value is gone: each control reads what was there
    /// before, or the default the hardware reports. The text says what the
    /// controls read.
    Gone(String),
    /// Anything else: a value that is neither, a mix, or one that could not
    /// be read. The text says what was found.
    Other(String),
}

/// Sorts what `read` holds into the three cases of "After a crash". Pure.
fn classify(read: &Partial<Vec<ControlReading>>, entry: &JournalEntry) -> Found {
    let (mut still, mut gone) = (Vec::new(), Vec::new());
    for (id, applied) in named(&entry.applied) {
        let label = id.label();
        let now = match current_of(read, id) {
            Ok(now) => now,
            Err(why) => return Found::Other(format!("{label} could not be read ({why})")),
        };
        let default = read.value.iter().find(|r| r.id == id).and_then(|r| r.default);
        let before = entry.before.value(id);
        if now == applied {
            still.push(id);
        } else if Some(now) == before || Some(now) == default {
            gone.push(format!("{label} reads {}", show(id, now)));
        } else {
            let before = before.map_or_else(|| "not recorded".to_owned(), |b| show(id, b));
            return Found::Other(format!(
                "{label} reads {}, which is neither what was applied ({}) nor what was there \
                 before ({before})",
                show(id, now),
                show(id, applied)
            ));
        }
    }
    match (still.is_empty(), gone.is_empty()) {
        (false, true) => Found::StillThere,
        (true, false) => Found::Gone(gone.join(", ")),
        (true, true) => Found::Other("the entry names no control".to_owned()),
        (false, false) => Found::Other(format!(
            "some values are still applied and others are not ({})",
            gone.join(", ")
        )),
    }
}

/// The values of a set as text: `the GPU temperature limit of 80.0 C`.
fn describe(values: &TuningValues) -> String {
    let part = |(id, value): (ControlId, i64)| format!("{} of {}", id.label(), show(id, value));
    let text = named(values).into_iter().map(part).collect::<Vec<_>>().join(", ");
    if text.is_empty() {
        "nothing".to_owned()
    } else {
        text
    }
}

/// The values of a set alone: `87.0 C`.
fn plain(values: &TuningValues) -> String {
    let parts = named(values).into_iter().map(|(id, value)| show(id, value));
    parts.collect::<Vec<_>>().join(", ")
}

/// Whether Windows has restarted since `entry` was written, as far as the
/// clock can tell; for the log only.
fn since_then(entry: &JournalEntry) -> &'static str {
    match entry.boot_session.zip(BootSession::current()) {
        Some((then, now)) if then.is_same_as(&now) => " (Windows has not restarted since)",
        Some(_) => " (Windows has restarted since)",
        None => "",
    }
}

impl Tuning {
    /// Reads back what is applied on every GPU that has something applied.
    /// A value that is no longer what was applied closes the journal entry,
    /// records a `dropped` incident that says what was found, and tells the
    /// listeners; nothing is written to hardware and nothing is applied
    /// again. Returns the new state of each GPU that dropped in this call.
    ///
    /// With nothing applied it reads no hardware and no file. No lock is
    /// held while a backend is asked; when an apply or revert is running
    /// the look is skipped until the next call.
    pub(crate) fn check_applied(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
    ) -> Vec<TuningState> {
        let (watched, mut generation) = {
            let mem = self.mem();
            let Ok(journal) = &mem.journal else { return Vec::new() };
            let applied = journal.entries.iter().filter(|entry| entry.phase == Phase::Applied);
            (applied.cloned().collect::<Vec<JournalEntry>>(), mem.generation)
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
            let state = self.incident(home, &entry.gpu, IncidentKind::Dropped, detail, |journal| {
                journal.close_entry(&entry.gpu);
            });
            generation = self.mem().generation;
            dropped.push(state);
        }
        dropped
    }

    /// Sorts out the journal entries a previous run left behind, once, after
    /// discovery. Decided from what the hardware holds:
    ///
    /// - the applied values are gone: the entry is closed as lost;
    /// - they are still there (only the service restarted, so nobody was
    ///   watching them): they are put back, read back, and the entry is
    ///   closed;
    /// - anything else: nothing is written and the entry is closed.
    ///
    /// Each case records an incident. Returns lines for the service log.
    pub(crate) fn recover_at_start(&self, home: &Home<'_>, targets: &[Target<'_>]) -> Vec<String> {
        let _op = self.begin();
        if let Err(why) = home.folder() {
            return vec![format!(
                "tuning recovery: no journal is kept, so there is nothing to recover; {why}"
            )];
        }
        if let Err(error) = self.reload_if_unknown(home) {
            return vec![format!(
                "tuning recovery: the journal could not be read, so nothing was recovered and \
                 nothing can be applied until it can: {error}"
            )];
        }
        let entries = self.journal().map(|journal| journal.entries).unwrap_or_default();
        if entries.is_empty() {
            let nothing = "tuning recovery: the journal holds no entry; nothing was left applied";
            return vec![nothing.to_owned()];
        }
        entries.iter().map(|entry| self.recover_entry(home, targets, entry)).collect()
    }

    /// Deals with one journal entry at start and returns its log line.
    fn recover_entry(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        entry: &JournalEntry,
    ) -> String {
        let gpu = &entry.gpu;
        let what = describe(&entry.applied);
        let since = since_then(entry);
        let line = |detail: &str| format!("tuning recovery for {gpu}: {detail}{since}");
        let close = |kind: IncidentKind, detail: String| {
            self.incident(home, gpu, kind, detail.clone(), |journal| {
                journal.close_entry(gpu);
            });
            line(&detail)
        };
        let unresolved = |why: String| {
            let detail = format!(
                "{what}, applied earlier, could not be accounted for at start: {why}; nothing was \
                 written and the journal entry was closed"
            );
            close(IncidentKind::UnresolvedAtStart, detail)
        };
        let Some(target) = targets.iter().find(|target| target.id == gpu) else {
            return unresolved("that GPU was not found".to_owned());
        };
        if entry.pci.zip(target.pci).is_some_and(|(then, now)| then != now) {
            return unresolved("the GPU with that id is now a different model".to_owned());
        }
        let read = target.backend.read_controls(gpu);
        match classify(&read, entry) {
            Found::Other(why) => unresolved(why),
            Found::Gone(reads) => close(
                IncidentKind::Lost,
                format!(
                    "{what}, applied earlier, is gone ({reads}): Windows or the driver restarted; \
                     the journal entry was closed as lost and nothing was written"
                ),
            ),
            Found::StillThere => {
                let before = plain(&entry.before);
                match put_back(target, &entry.before) {
                    PutBack::NotNeeded | PutBack::Done => close(
                        IncidentKind::RevertedAtStart,
                        format!(
                            "{what} was still applied when the service started, with nobody \
                             watching it; it was put back to {before}"
                        ),
                    ),
                    PutBack::Failed(failure) => {
                        // Still applied, and now watched again: the entry
                        // stays so that a revert can put it back.
                        let detail = format!(
                            "{what} was still applied when the service started and could not be \
                             put back to {before}: {failure}; it stays applied and a revert can \
                             be tried again"
                        );
                        let mut kept = entry.clone();
                        kept.phase = Phase::Applied;
                        let kind = IncidentKind::PutBackFailed;
                        self.incident(home, gpu, kind, detail.clone(), |journal| {
                            journal.set_entry(kept);
                        });
                        line(&detail)
                    }
                }
            }
        }
    }
}

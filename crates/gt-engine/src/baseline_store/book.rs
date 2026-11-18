//! The baselines an engine holds, and where each of them stands.
//!
//! Pure bookkeeping: no file is touched here. The rules:
//!
//! - For a key, the *current* baseline is the first trusted one when there
//!   is one, otherwise the first. It is the one handed out; the others of
//!   that key are kept behind it and written back as they are.
//! - A stored baseline is never replaced, and a trusted one never gives way
//!   to a later one of the same key.
//! - A complete baseline that is only in memory is not replaced either; it
//!   waits to be stored.
//! - A baseline that was held back (something it is built from could not be
//!   read) is replaced by every newer build of the same key, until one is
//!   complete.
//! - An untrusted baseline can be taken again ([`Book::retake`]): the new,
//!   trusted one becomes the current one and the untrusted one stays behind
//!   it. Whether the machine is shown to be back at factory is the caller's
//!   to decide ([`super::retake`]); the book only refuses what can never be
//!   right.
//! - The book also remembers which run of Windows first saw a key clean,
//!   for as long as that key's baseline is untrusted.

use gt_core::{Baseline, BaselineKey};

use super::file::{current_at, SeenClean, StoredBaselines};
use super::Built;

/// Where a held baseline stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kept {
    /// It is in the baseline file.
    Stored,
    /// It is complete and only in memory: nothing was stored yet, the store
    /// failed, or the engine has no folder to store in.
    Memory,
    /// It is in memory and may not be stored, for the reason given.
    HeldBack(String),
}

/// The baselines of one engine.
#[derive(Debug, Default)]
pub(crate) struct Book {
    /// Every baseline held, the stored ones in the order of the file.
    entries: Vec<(Baseline, Kept)>,
    /// The keys that were seen clean and wait for a later run of Windows.
    seen_clean: Vec<SeenClean>,
    /// The keys whose sighting was set or forgotten since the file was last
    /// written: only these are changed in the file, so that a book that is
    /// behind the file never undoes what another engine wrote there.
    unsaved_sightings: Vec<BaselineKey>,
}

impl Book {
    /// A book of what the baseline file holds.
    pub(crate) fn from_stored(file: &StoredBaselines) -> Self {
        let mut book = Self::default();
        book.mark_stored(file);
        book
    }

    /// A book of baselines that exist in memory only and are taken as they
    /// are.
    pub(crate) fn from_memory(baselines: Vec<Baseline>) -> Self {
        let entries = baselines.into_iter().map(|baseline| (baseline, Kept::Memory)).collect();
        Self { entries, ..Self::default() }
    }

    /// Where the current baseline of `key` is among the entries.
    fn current(&self, key: &BaselineKey) -> Option<usize> {
        current_at(self.entries.iter().map(|(baseline, _)| baseline), key)
    }

    /// The current baseline of `key`: the first trusted one, otherwise the
    /// first.
    pub(crate) fn get(&self, key: &BaselineKey) -> Option<&Baseline> {
        self.current(key).map(|at| &self.entries[at].0)
    }

    /// Where the current baseline of `key` stands; `None` when there is
    /// none.
    pub(crate) fn kept(&self, key: &BaselineKey) -> Option<&Kept> {
        self.current(key).map(|at| &self.entries[at].1)
    }

    /// The baselines of `key` that are kept behind the current one, oldest
    /// first.
    pub(crate) fn behind(&self, key: &BaselineKey) -> Vec<&Baseline> {
        let current = self.current(key);
        let others = self.entries.iter().enumerate().filter(|(at, (baseline, _))| {
            &baseline.key == key && Some(*at) != current
        });
        others.map(|(_, (baseline, _))| baseline).collect()
    }

    /// How many baselines are held, the ones kept behind another included.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Takes in a freshly built baseline. It becomes the one held for its
    /// key when there is none yet, or when the one held was held back. A
    /// stored baseline, and a complete one waiting in memory, stay.
    pub(crate) fn offer(&mut self, built: Built) {
        let kept = built.held_back.map_or(Kept::Memory, Kept::HeldBack);
        match self.current(&built.baseline.key) {
            None => self.entries.push((built.baseline, kept)),
            Some(at) if matches!(self.entries[at].1, Kept::HeldBack(_)) => {
                self.entries[at] = (built.baseline, kept);
            }
            Some(_) => {}
        }
    }

    /// Takes `baseline` in place of the untrusted baseline held for its
    /// key, which stays behind it. True when it was taken. Nothing changes,
    /// and the answer is false, unless the current baseline of that key is
    /// complete and untrusted and `baseline` itself is trusted: a trusted
    /// baseline is never replaced, an untrusted one never replaces
    /// anything, and a key that has no baseline is not a retake.
    pub(crate) fn retake(&mut self, baseline: Baseline) -> bool {
        let Some(at) = self.current(&baseline.key) else { return false };
        let (current, kept) = &self.entries[at];
        if current.is_trusted() || matches!(kept, Kept::HeldBack(_)) || !baseline.is_trusted() {
            return false;
        }
        // What the wait was for has happened.
        self.forget_clean(&baseline.key);
        self.entries.push((baseline, Kept::Memory));
        true
    }

    /// The run of Windows that first saw `key` clean, when it waits.
    pub(crate) fn seen_clean_in(&self, key: &BaselineKey) -> Option<u64> {
        self.seen_clean.iter().find(|seen| &seen.key == key).map(|seen| seen.boot_session)
    }

    fn sighting_changed(&mut self, key: &BaselineKey) {
        if !self.unsaved_sightings.contains(key) {
            self.unsaved_sightings.push(key.clone());
        }
    }

    /// Remembers that `key` was first seen clean in `boot_session`. A run
    /// that is already remembered for the key stays: the first one counts.
    pub(crate) fn see_clean(&mut self, key: &BaselineKey, boot_session: u64) {
        if self.seen_clean_in(key).is_none() {
            self.seen_clean.push(SeenClean { key: key.clone(), boot_session });
            self.sighting_changed(key);
        }
    }

    /// Forgets that `key` was seen clean. True when it had been.
    pub(crate) fn forget_clean(&mut self, key: &BaselineKey) -> bool {
        let before = self.seen_clean.len();
        self.seen_clean.retain(|seen| &seen.key != key);
        let forgotten = self.seen_clean.len() != before;
        if forgotten {
            self.sighting_changed(key);
        }
        forgotten
    }

    /// Whether this book holds something the baseline file may lack: a
    /// complete baseline that is not stored, or a sighting that was set or
    /// forgotten since the file was last written.
    pub(crate) fn has_unstored(&self) -> bool {
        self.entries.iter().any(|(_, kept)| *kept == Kept::Memory)
            || !self.unsaved_sightings.is_empty()
    }

    /// Brings `file`, the contents of the baseline file as they are now, up
    /// to what this book holds, and says whether that changed anything.
    ///
    /// - A complete baseline that is only in memory is added when the file
    ///   has none for its key.
    /// - One that this book took in place of an untrusted baseline (it has
    ///   an earlier baseline of its key before it) is added behind the
    ///   file's untrusted current baseline of that key. When the file's
    ///   current baseline is trusted it stays the record, and nothing is
    ///   added.
    /// - The sightings this book set or forgot are set or forgotten in the
    ///   file. Every other sighting in the file is left alone. A sighting is
    ///   only set for a key whose current baseline in the file is untrusted:
    ///   nothing waits for a key that has a trusted baseline, or none.
    ///
    /// A baseline the file holds is never changed or removed.
    pub(crate) fn merge_into(&self, file: &mut StoredBaselines) -> bool {
        let mut changed = false;
        for (at, (baseline, kept)) in self.entries.iter().enumerate() {
            if *kept != Kept::Memory {
                continue;
            }
            let retaken = self.entries[..at].iter().any(|(earlier, _)| earlier.key == baseline.key);
            let wanted = match file.current(&baseline.key) {
                None => true,
                Some(current) => retaken && !current.is_trusted() && baseline.is_trusted(),
            };
            if wanted {
                file.baselines.push(baseline.clone());
                changed = true;
            }
        }
        for key in &self.unsaved_sightings {
            let waits = file.current(key).is_some_and(|current| !current.is_trusted());
            let wanted = self.seen_clean_in(key).filter(|_| waits);
            if file.seen_clean_in(key) != wanted {
                file.set_seen_clean(key, wanted);
                changed = true;
            }
        }
        changed
    }

    /// Records what the baseline file holds. For a key the file has, the
    /// file's baselines are the ones held from now on, whatever was in
    /// memory: the stored record wins. What is in memory for a key the file
    /// does not have stays as it is.
    pub(crate) fn mark_stored(&mut self, file: &StoredBaselines) {
        let in_file = |key: &BaselineKey| file.baselines.iter().any(|stored| &stored.key == key);
        let stored = file.baselines.iter().cloned().map(|baseline| (baseline, Kept::Stored));
        let memory = std::mem::take(&mut self.entries)
            .into_iter()
            .filter(|(baseline, kept)| *kept != Kept::Stored && !in_file(&baseline.key));
        self.entries = stored.chain(memory).collect();
        let seen = std::mem::take(&mut self.seen_clean);
        let only_here = seen.into_iter().filter(|seen| !in_file(&seen.key));
        self.seen_clean = file.seen_clean.iter().cloned().chain(only_here).collect();
        self.unsaved_sightings.retain(|key| !in_file(key));
    }
}

#[cfg(test)]
#[path = "book_tests.rs"]
mod tests;

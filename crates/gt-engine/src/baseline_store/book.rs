//! The baselines an engine holds, and where each of them stands.
//!
//! Pure bookkeeping: no file is touched here. The rules:
//!
//! - A stored baseline is never replaced.
//! - A complete baseline that is only in memory is not replaced either; it
//!   waits to be stored.
//! - A baseline that was held back (something it is built from could not be
//!   read) is replaced by every newer build of the same key, until one is
//!   complete.

use gt_core::{Baseline, BaselineKey};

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

/// The baselines of one engine, at most one per key.
#[derive(Debug, Default)]
pub(crate) struct Book {
    entries: Vec<(Baseline, Kept)>,
}

impl Book {
    /// A book of baselines read from the baseline file. When a key appears
    /// twice the first one wins.
    pub(crate) fn from_stored(stored: Vec<Baseline>) -> Self {
        let mut book = Self::default();
        book.mark_stored(&stored);
        book
    }

    /// A book of baselines that exist in memory only and are taken as they
    /// are. When a key appears twice the first one wins.
    pub(crate) fn from_memory(baselines: Vec<Baseline>) -> Self {
        let mut book = Self::default();
        for baseline in baselines {
            if book.position(&baseline.key).is_none() {
                book.entries.push((baseline, Kept::Memory));
            }
        }
        book
    }

    fn position(&self, key: &BaselineKey) -> Option<usize> {
        self.entries.iter().position(|(baseline, _)| &baseline.key == key)
    }

    /// The baseline held for `key`.
    pub(crate) fn get(&self, key: &BaselineKey) -> Option<&Baseline> {
        self.position(key).map(|at| &self.entries[at].0)
    }

    /// Where the baseline for `key` stands; `None` when there is none.
    pub(crate) fn kept(&self, key: &BaselineKey) -> Option<&Kept> {
        self.position(key).map(|at| &self.entries[at].1)
    }

    /// How many baselines are held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Takes in a freshly built baseline. It becomes the one held for its
    /// key when there is none yet, or when the one held was held back. A
    /// stored baseline, and a complete one waiting in memory, stay.
    pub(crate) fn offer(&mut self, built: Built) {
        let kept = built.held_back.map_or(Kept::Memory, Kept::HeldBack);
        match self.position(&built.baseline.key) {
            None => self.entries.push((built.baseline, kept)),
            Some(at) if matches!(self.entries[at].1, Kept::HeldBack(_)) => {
                self.entries[at] = (built.baseline, kept);
            }
            Some(_) => {}
        }
    }

    /// The complete baselines that are not in the baseline file.
    pub(crate) fn unstored(&self) -> Vec<Baseline> {
        self.entries
            .iter()
            .filter(|(_, kept)| *kept == Kept::Memory)
            .map(|(baseline, _)| baseline.clone())
            .collect()
    }

    /// Records what the baseline file holds. For a key the file has, the
    /// file's baseline is the one held from now on, whatever was in memory:
    /// the stored record wins.
    pub(crate) fn mark_stored(&mut self, file: &[Baseline]) {
        for stored in file {
            match self.position(&stored.key) {
                Some(at) if self.entries[at].1 == Kept::Stored => {}
                Some(at) => self.entries[at] = (stored.clone(), Kept::Stored),
                None => self.entries.push((stored.clone(), Kept::Stored)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline_store::build_baseline;
    use crate::testing::{identity, Fake};
    use gt_core::GpuError;

    fn built(driver: &str, at: u64, fake: &Fake) -> Built {
        build_baseline(fake, &identity("g0", 0x10de, driver), None, None, at)
    }

    fn failing() -> Fake {
        Fake { limits_error: Some(GpuError::DeviceNotFound), ..Fake::default() }
    }

    #[test]
    fn a_held_back_baseline_is_replaced_until_one_is_complete() {
        let mut book = Book::default();
        let first = built("1", 10, &failing());
        let key = first.baseline.key.clone();
        book.offer(first);
        assert!(matches!(book.kept(&key), Some(Kept::HeldBack(reason)) if reason.contains("limits")));
        assert_eq!(book.get(&key).unwrap().recorded_at_unix_s, 10);
        assert!(book.unstored().is_empty(), "a held-back baseline is never offered for storing");
        // Still failing: the newer build takes its place.
        book.offer(built("1", 20, &failing()));
        assert_eq!(book.get(&key).unwrap().recorded_at_unix_s, 20);
        // Complete at last: it stays from now on and waits to be stored.
        book.offer(built("1", 30, &Fake::default()));
        assert_eq!(book.kept(&key), Some(&Kept::Memory));
        book.offer(built("1", 40, &Fake::default()));
        book.offer(built("1", 50, &failing()));
        assert_eq!(book.get(&key).unwrap().recorded_at_unix_s, 30);
        assert_eq!(book.unstored().len(), 1);
        assert_eq!(book.len(), 1);
    }

    #[test]
    fn the_stored_record_wins_over_what_is_in_memory() {
        let on_disk = built("1", 5, &Fake::default()).baseline;
        let mut book = Book::default();
        book.offer(built("1", 30, &Fake::default()));
        book.offer(built("2", 31, &Fake::default()));
        // Another start stored driver 1 first; this engine stored driver 2.
        let newer = book.unstored()[1].clone();
        book.mark_stored(&[on_disk.clone(), newer.clone()]);
        assert_eq!(book.get(&on_disk.key), Some(&on_disk));
        assert_eq!(book.get(&newer.key), Some(&newer));
        assert_eq!(book.kept(&on_disk.key), Some(&Kept::Stored));
        assert!(book.unstored().is_empty());
        // Nothing replaces a stored baseline afterwards.
        book.offer(built("1", 99, &Fake::default()));
        book.offer(built("1", 99, &failing()));
        assert_eq!(book.get(&on_disk.key), Some(&on_disk));
    }

    #[test]
    fn books_keep_one_baseline_per_key() {
        let a = built("1", 1, &Fake::default()).baseline;
        let again = built("1", 2, &Fake::default()).baseline;
        let b = built("2", 3, &Fake::default()).baseline;
        let stored = Book::from_stored(vec![a.clone(), again.clone(), b.clone()]);
        assert_eq!(stored.len(), 2);
        assert_eq!(stored.get(&a.key), Some(&a));
        assert_eq!(stored.kept(&b.key), Some(&Kept::Stored));
        let memory = Book::from_memory(vec![a.clone(), again, b]);
        assert_eq!(memory.len(), 2);
        assert_eq!(memory.get(&a.key), Some(&a));
        assert_eq!(memory.kept(&a.key), Some(&Kept::Memory));
        assert!(Book::default().get(&a.key).is_none() && Book::default().kept(&a.key).is_none());
    }
}

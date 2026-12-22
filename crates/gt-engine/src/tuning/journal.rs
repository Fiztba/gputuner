//! Keeping the journal in memory and the journal in the file in step.
//!
//! Two ways of changing it, for two situations:
//!
//! - [`Tuning::commit`]: the file first, and memory only when the file was
//!   written and flushed. What an apply does before it touches hardware.
//! - [`Tuning::record`]: memory whatever happens to the file. For something
//!   that is already true of the hardware; a file that could not be written
//!   is behind until the next operation writes it, or the service's next
//!   look or its stop does ([`Tuning::catch_up`]).
//!
//! Both also keep track of the entries a previous run left behind: an entry
//! that is gone is no longer one of them.

use gt_core::{ControlId, GpuId, IncidentKind, TuningIncident, TuningState};

use super::store::{self, Journal, Phase, TuningStoreError};
use super::{unix_now, Home, Mem, Tuning, Unreadable};

/// The GPUs a journal holds an entry for.
pub(super) fn gpus_of(journal: &Journal) -> Vec<GpuId> {
    journal.entries.iter().map(|entry| entry.gpu.clone()).collect()
}

impl Mem {
    /// Takes `next` as the journal. A GPU whose entry is gone is no longer
    /// one a previous run left behind, and nothing about it is unknown.
    fn take(&mut self, next: Journal) {
        self.leftover.retain(|gpu| next.entry(gpu).is_some());
        self.unknown.retain(|(gpu, _)| next.entry(gpu).is_some());
        // Laid aside is only what is still there and not in force again.
        let pending = |gpu: &GpuId| {
            next.entry(gpu).is_some_and(|entry| entry.phase == Phase::Pending)
        };
        self.aside = self.aside.take().filter(pending);
        self.journal = Ok(next);
        self.generation += 1;
    }
}

impl Tuning {
    /// The journal as memory has it; `None` when it is not known.
    pub(crate) fn journal(&self) -> Option<Journal> {
        self.mem().journal.as_ref().ok().cloned()
    }

    /// Whether what is applied to `gpu` is not known: the journal cannot be
    /// read, or the entry of this GPU could not be looked at when the
    /// service started.
    pub(crate) fn is_unknown(&self, gpu: &GpuId) -> bool {
        let mem = self.mem();
        mem.journal.is_err() || mem.unknown_because(gpu).is_some()
    }

    /// The GPUs whose journal entry a previous run left behind and this run
    /// has not accounted for yet.
    pub(super) fn leftover(&self) -> Vec<GpuId> {
        self.mem().leftover.clone()
    }

    /// Notes that this run has accounted for the entry of `gpu`: it wrote
    /// the entry itself, or looked at the hardware and decided.
    pub(super) fn settle(&self, gpu: &GpuId) {
        let mut mem = self.mem();
        mem.leftover.retain(|left| left != gpu);
        mem.unknown.retain(|(left, _)| left != gpu);
    }

    /// Notes that the entry of `gpu`, left behind by a previous run, could
    /// not be looked at, with `why` as the incident that says so. True when
    /// that is news; an entry that was already marked keeps its first
    /// incident.
    pub(super) fn mark_unknown(&self, gpu: &GpuId, why: TuningIncident) -> bool {
        let mut mem = self.mem();
        let news = mem.unknown_because(gpu).is_none();
        if news {
            mem.unknown.push((gpu.clone(), why));
            mem.generation += 1;
        }
        news
    }

    /// Reads the journal again when an earlier read failed. The folder is
    /// judged afresh each time. Every entry of a journal read this way was
    /// left behind by a previous run.
    pub(super) fn reload_if_unknown(&self, home: &Home<'_>) -> Result<(), TuningStoreError> {
        let Some((dir, trust)) = home.store else { return Ok(()) };
        if self.mem().journal.is_ok() {
            return Ok(());
        }
        let loaded = store::load_journal(dir, trust);
        let mut mem = self.mem();
        mem.generation += 1;
        match loaded {
            Ok(journal) => {
                mem.leftover = gpus_of(&journal);
                mem.unknown.clear();
                mem.journal = Ok(journal);
                Ok(())
            }
            Err(error) => {
                mem.journal = Err(Unreadable::now(error.to_string()));
                Err(error)
            }
        }
    }

    /// Writes the journal in memory to the file when the file is behind.
    pub(super) fn flush_stale(&self, home: &Home<'_>) -> Result<(), TuningStoreError> {
        let Some((dir, trust)) = home.writable() else { return Ok(()) };
        let pending = {
            let mem = self.mem();
            if !mem.disk_stale {
                return Ok(());
            }
            mem.journal.as_ref().ok().cloned()
        };
        if let Some(journal) = pending {
            store::save_journal(dir, trust, &journal)?;
        }
        self.mem().disk_stale = false;
        Ok(())
    }

    /// Changes the journal: the file first, and memory only when the file
    /// was written and flushed. On failure nothing changed, and the reason
    /// comes back as a sentence. What an apply calls before it touches
    /// hardware: without a folder to write, or with a journal that is not
    /// known, it fails.
    pub(super) fn commit(
        &self,
        home: &Home<'_>,
        change: impl FnOnce(&mut Journal),
    ) -> Result<(), String> {
        let (dir, trust) = home.folder()?;
        let mut next = match &self.mem().journal {
            Ok(journal) => journal.clone(),
            Err(unreadable) => return Err(unreadable.reason.clone()),
        };
        change(&mut next);
        store::save_journal(dir, trust, &next).map_err(|error| error.to_string())?;
        let mut mem = self.mem();
        mem.take(next);
        mem.disk_stale = false;
        Ok(())
    }

    /// Records in the journal something that is already true of the
    /// hardware: memory is changed whatever happens to the file. When the
    /// file cannot be written it is behind until the next operation, which
    /// writes it before it does anything else, or until the service's next
    /// look or its stop, which write and log it ([`Tuning::catch_up`]).
    pub(crate) fn record(&self, home: &Home<'_>, change: impl FnOnce(&mut Journal)) {
        let Some(mut next) = self.journal() else { return };
        change(&mut next);
        let written = match home.writable() {
            Some((dir, trust)) => store::save_journal(dir, trust, &next).is_ok(),
            None => true,
        };
        let mut mem = self.mem();
        mem.take(next);
        mem.disk_stale = !written;
    }

    /// Records `kind` as the newest incident of `gpu`, with `change` made to
    /// the journal in the same write, and tells the listeners.
    pub(crate) fn incident(
        &self,
        home: &Home<'_>,
        gpu: &GpuId,
        kind: IncidentKind,
        detail: String,
        change: impl FnOnce(&mut Journal),
    ) -> TuningState {
        let incident = TuningIncident { at_unix_s: unix_now(), kind, detail };
        self.record(home, |journal| {
            change(journal);
            journal.set_incident(gpu, incident);
        });
        self.publish(home, gpu)
    }

    /// Tells the listeners the state of `gpu` as it is now, and returns it.
    pub(crate) fn publish(&self, home: &Home<'_>, gpu: &GpuId) -> TuningState {
        let state = self.state(gpu);
        home.events.publish_tuning(&state);
        state
    }

    /// Makes `control` of `gpu` read-only for the rest of this run.
    pub(super) fn mark_failed(&self, gpu: &GpuId, control: ControlId, reason: &str) {
        let mut mem = self.mem();
        mem.failed.retain(|(g, c, _)| !(g == gpu && *c == control));
        mem.failed.push((gpu.clone(), control, reason.to_owned()));
    }
}

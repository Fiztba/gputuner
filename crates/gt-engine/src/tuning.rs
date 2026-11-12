//! Tuning: the controls of a GPU, and applying values to them crash-safe.
//!
//! This is the only part of the engine that writes to hardware, and it does
//! so through one function, [`crate::Engine::apply`] (and its inverse,
//! [`crate::Engine::revert`]), for the window, the command line and
//! start-up alike. The rules, from "Milestone 2" in `docs/ARCHITECTURE.md`:
//!
//! 1. *Validate* against ranges read now, the reduce-only rule and the
//!    control's state. Nothing is written if any value fails.
//! 2. *Read* the present value of every control that will be touched.
//! 3. *Journal first.* Before any write, a journal entry is stored and
//!    flushed in the data folder: what is about to be applied and what was
//!    there before. With no data folder to keep it in, nothing is applied.
//! 4. *Write and read back.* A call that fails, or a value that does not
//!    read back as written, stops the apply; what was written is put back.
//! 5. *Watch.* While something is applied, [`crate::Engine::check_applied`]
//!    reads it back; values that are gone are marked dropped and never
//!    applied again by themselves.
//!
//! The pieces:
//!
//! - [`store`]: the journal and the confirmed writes, in the data folder,
//!   through the trust gate only.
//! - `view`: what clients see of a control ([`gt_core::ControlInfo`]).
//! - `apply`: apply, and what writing and putting back have in common.
//! - `revert`: revert.
//! - `watch`: the check of applied values, and recovery at start.
//! - [`boot`]: which run of Windows a journal entry was written in.
//!
//! The engine holds the tuning state (`Tuning`). What it knows lives in
//! memory and is mirrored in the journal file; the file is always written
//! before memory is changed, and before any hardware write.
//!
//! Engines of one process that use the same data folder share one tuning
//! state (`Tuning::for_store`). The service builds a new engine
//! while the old one still serves and then swaps them; without sharing, the
//! new engine would not know of an apply made through the old one in
//! between, and the two could write the same hardware at the same time.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::identity::PciIds;
use gt_core::{
    Baseline, ControlId, GpuBackend, GpuError, GpuId, IncidentKind, TuningIncident, TuningState,
    TuningStatus,
};
use gt_platform::secure_dir::Trust;

use crate::events::Subscribers;

mod apply;
pub mod boot;
mod revert;
pub mod store;
mod view;
mod watch;

pub use boot::BootSession;
pub use store::{
    Confirmed, ConfirmedWrite, Journal, JournalEntry, Phase, StoredIncident, TuningStoreError,
    CONFIRMED_FILE, JOURNAL_FILE, MAX_TUNING_FILE_BYTES, TUNING_FILE_VERSION,
};
pub use view::{NO_RANGE_NOTE, UNVERIFIED_NOTE};

/// Why nothing was applied or put back. The texts are plain sentences for
/// the client; each of the first four is one error code on the wire.
#[derive(Debug, thiserror::Error)]
pub enum TuningError {
    /// A value is outside the range the machine allows now, above the
    /// factory value of a reduce-only control, or not on the control's step
    /// (`out_of_range`). Nothing was written.
    #[error("{0}")]
    OutOfRange(String),
    /// The control cannot be written here: it is unavailable or read-only,
    /// or there is no data folder to keep the journal in (`not_available`).
    /// Nothing was written.
    #[error("{0}")]
    NotAvailable(String),
    /// A value did not read back as it was written (`readback_mismatch`).
    /// The text says whether it could be put back.
    #[error("{0}")]
    ReadbackMismatch(String),
    /// The values belong to a different GPU model (`gpu_mismatch`). Nothing
    /// was written.
    #[error("{0}")]
    GpuMismatch(String),
    /// There is no GPU with this id. A mistake in the request.
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(GpuId),
    /// The values name no control. A mistake in the request.
    #[error("no value was given, so there is nothing to apply")]
    NothingToApply,
    /// The driver refused the write. The tuning state and its newest
    /// incident say what the hardware holds now.
    #[error("the driver did not accept the change: {0}")]
    Backend(GpuError),
    /// The journal cannot be read, so what is applied is not known.
    #[error("what is applied is not known, because the tuning journal cannot be used: {0}")]
    Store(TuningStoreError),
}

/// What an operation needs to know about the engine it runs in.
pub(crate) struct Home<'a> {
    /// The data folder and its trust rule; `None` when the engine has none.
    pub store: Option<&'a (PathBuf, Trust)>,
    /// False for an engine that never writes its folder (direct mode).
    pub writes: bool,
    /// Why nothing is stored, when the engine has no folder or only reads.
    pub memory_reason: &'a str,
    /// Where tuning changes are published.
    pub events: &'a Subscribers,
}

impl Home<'_> {
    /// The folder the journal may be written to, or why there is none.
    fn folder(&self) -> Result<(&Path, &Trust), String> {
        match self.store {
            Some((dir, trust)) if self.writes => Ok((dir.as_path(), trust)),
            _ => Err(format!(
                "nothing can be applied here: {}. Applying needs the installed service, or a \
                 foreground run of it with administrator rights",
                self.memory_reason
            )),
        }
    }
}

/// One GPU as an operation sees it.
pub(crate) struct Target<'a> {
    /// Its id.
    pub id: &'a GpuId,
    /// Its PCI ids as they are known now.
    pub pci: Option<PciIds>,
    /// The branch of the driver that serves it now.
    pub driver_branch: Option<String>,
    /// The backend that reads and writes it.
    pub backend: &'a dyn GpuBackend,
    /// Its baseline, when one is needed and there is one.
    pub baseline: Option<Baseline>,
}

/// What tuning knows, in memory.
struct Mem {
    /// The journal; `Err` with the reason when the file could not be read,
    /// and what is applied is then not known.
    journal: Result<Journal, String>,
    /// True when the journal in memory is newer than the file: a write of
    /// the file failed after the hardware had already changed.
    disk_stale: bool,
    /// The confirmed writes; `Err` with the reason when the file could not
    /// be read, and every control then counts as unverified.
    confirmed: Result<Confirmed, String>,
    /// The controls whose write failed or did not read back in this run,
    /// with the reason. They are read-only for as long as an engine of this
    /// process holds the folder: until the service is started again.
    failed: Vec<(GpuId, ControlId, String)>,
    /// Why the newest attempt to get the data folder ready failed.
    blocked: Option<String>,
    /// Why the newest confirmed write could not be recorded.
    unrecorded: Option<String>,
    /// Raised by every change of the journal, so that a check that read the
    /// hardware without holding a lock can tell whether it is out of date.
    generation: u64,
}

/// The data folders tuning is in use for in this process, each with its
/// state while an engine holds it.
static IN_USE: Mutex<Vec<(PathBuf, Weak<Tuning>)>> = Mutex::new(Vec::new());

/// The tuning state of one data folder. See the module documentation.
pub(crate) struct Tuning {
    /// One apply, revert, drop or recovery at a time.
    op: Mutex<()>,
    mem: Mutex<Mem>,
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The state clients see for `gpu`, from a journal.
fn state_from(journal: &Journal, gpu: &GpuId) -> TuningState {
    let mut state = TuningState::none(gpu.clone());
    state.last_incident = journal.incident(gpu).cloned();
    // An entry that is still pending has not been read back: it is not
    // reported as applied.
    if let Some(entry) = journal.entry(gpu).filter(|entry| entry.phase == Phase::Applied) {
        state.status = TuningStatus::Applied;
        state.applied = Some(entry.applied);
        state.before = Some(entry.before);
        state.applied_at_unix_s = Some(entry.applied_at_unix_s);
        state.source = Some(entry.source);
    }
    state
}

impl Tuning {
    /// The tuning state for `store`: the one an engine of this process
    /// already holds for that folder, or else a new one read from it
    /// ([`Tuning::load`]). Without a folder every engine gets its own, and
    /// it stays empty.
    pub(crate) fn for_store(store: Option<&(PathBuf, Trust)>) -> Arc<Self> {
        let Some((dir, _)) = store else { return Arc::new(Self::load(None)) };
        let mut in_use = IN_USE.lock().unwrap_or_else(PoisonError::into_inner);
        in_use.retain(|(_, held)| held.strong_count() > 0);
        let held = in_use.iter().find(|(folder, _)| folder == dir);
        held.and_then(|(_, held)| held.upgrade()).unwrap_or_else(|| {
            let fresh = Arc::new(Self::load(store));
            in_use.push((dir.clone(), Arc::downgrade(&fresh)));
            fresh
        })
    }

    /// Reads the journal and the confirmed writes from `store`, when there
    /// is one. Read-only: nothing is created. A file that cannot be read
    /// leaves its reason behind; applying is then refused until it can.
    fn load(store: Option<&(PathBuf, Trust)>) -> Self {
        let (journal, confirmed) = match store {
            Some((dir, trust)) => (
                store::load_journal(dir, trust).map_err(|e| e.to_string()),
                store::load_confirmed(dir, trust).map_err(|e| e.to_string()),
            ),
            None => (Ok(Journal::default()), Ok(Confirmed::default())),
        };
        let mem = Mem {
            journal,
            disk_stale: false,
            confirmed,
            failed: Vec::new(),
            blocked: None,
            unrecorded: None,
            generation: 0,
        };
        Self { op: Mutex::new(()), mem: Mutex::new(mem) }
    }

    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for the operation in progress, if any, and holds the next.
    fn begin(&self) -> MutexGuard<'_, ()> {
        self.op.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// As [`Tuning::begin`], but gives up at once when an operation is in
    /// progress.
    fn try_begin(&self) -> Option<MutexGuard<'_, ()>> {
        match self.op.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// What is applied to `gpu`, and its newest incident. From memory: no
    /// file and no hardware is read.
    pub(crate) fn state(&self, gpu: &GpuId) -> TuningState {
        match &self.mem().journal {
            Ok(journal) => state_from(journal, gpu),
            Err(_) => TuningState::none(gpu.clone()),
        }
    }

    /// The journal as memory has it; `None` when it is not known.
    fn journal(&self) -> Option<Journal> {
        self.mem().journal.as_ref().ok().cloned()
    }

    /// Reads the journal again when an earlier read failed. The folder is
    /// judged afresh each time.
    fn reload_if_unknown(&self, home: &Home<'_>) -> Result<(), TuningStoreError> {
        let Some((dir, trust)) = home.store else { return Ok(()) };
        if self.mem().journal.is_ok() {
            return Ok(());
        }
        let loaded = store::load_journal(dir, trust);
        let mut mem = self.mem();
        mem.generation += 1;
        match loaded {
            Ok(journal) => {
                mem.journal = Ok(journal);
                Ok(())
            }
            Err(error) => {
                mem.journal = Err(error.to_string());
                Err(error)
            }
        }
    }

    /// Writes the journal in memory to the file when the file is behind.
    fn flush_stale(&self, home: &Home<'_>) -> Result<(), TuningStoreError> {
        let Some((dir, trust)) = home.store.filter(|_| home.writes) else { return Ok(()) };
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
    fn commit(&self, home: &Home<'_>, change: impl FnOnce(&mut Journal)) -> Result<(), String> {
        let (dir, trust) = home.folder()?;
        let mut next = self.mem().journal.clone()?;
        change(&mut next);
        store::save_journal(dir, trust, &next).map_err(|error| error.to_string())?;
        let mut mem = self.mem();
        mem.journal = Ok(next);
        mem.disk_stale = false;
        mem.generation += 1;
        Ok(())
    }

    /// Records in the journal something that is already true of the
    /// hardware: memory is changed whatever happens to the file. When the
    /// file cannot be written it is behind until the next operation, which
    /// writes it before it does anything else.
    fn record(&self, home: &Home<'_>, change: impl FnOnce(&mut Journal)) {
        let Some(mut next) = self.journal() else { return };
        change(&mut next);
        let written = match home.store.filter(|_| home.writes) {
            Some((dir, trust)) => store::save_journal(dir, trust, &next).is_ok(),
            None => true,
        };
        let mut mem = self.mem();
        mem.journal = Ok(next);
        mem.disk_stale = !written;
        mem.generation += 1;
    }

    /// Records `kind` as the newest incident of `gpu`, with `change` made to
    /// the journal in the same write, and tells the listeners.
    fn incident(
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
    fn publish(&self, home: &Home<'_>, gpu: &GpuId) -> TuningState {
        let state = self.state(gpu);
        home.events.publish_tuning(&state);
        state
    }

    /// Makes `control` of `gpu` read-only for the rest of this run.
    fn mark_failed(&self, gpu: &GpuId, control: ControlId, reason: &str) {
        let mut mem = self.mem();
        mem.failed.retain(|(g, c, _)| !(g == gpu && *c == control));
        mem.failed.push((gpu.clone(), control, reason.to_owned()));
    }
}

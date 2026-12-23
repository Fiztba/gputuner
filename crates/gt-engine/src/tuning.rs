//! Tuning: the controls of a GPU, and applying values to them crash-safe.
//!
//! This is the only part of the engine that writes to hardware, and it does
//! so through one function, [`crate::Engine::apply`] (and its inverse,
//! [`crate::Engine::revert`]), for the window, the command line and
//! start-up alike. The rules, from "Milestone 2" in `docs/ARCHITECTURE.md`:
//!
//! 1. *Validate* against ranges read now, the reduce-only rule and the
//!    control's state, control by control: no rule ties two controls
//!    together. Nothing is written if any value fails.
//! 2. *Read* the present value of every control that will be touched.
//! 3. *Journal first.* Before any write, a journal entry is stored and
//!    flushed in the data folder: what is about to be applied and what was
//!    there before. With no data folder to keep it in, nothing is applied.
//! 4. *Write and read back,* control by control, in the fixed order of
//!    [`gt_core::ControlId::ALL`], for every apply and every put-back. A
//!    call that fails, or a value that does not read back exactly as
//!    written, stops the apply; what was written is put back.
//! 5. *Watch.* While something is applied, [`crate::Engine::check_applied`]
//!    reads it back; values that are gone are marked dropped and never
//!    applied again by themselves, with one exception decided by the owner:
//!    a kept fan setting found gone after a waking or an adapter's restart
//!    is applied again, once (`watch`).
//! 6. *The fan loop.* A fan setting this app holds (`fixed`, `curve`,
//!    `target`) is run sample by sample, with its guard (`fan_loop`).
//!
//! The pieces:
//!
//! - [`store`]: the journal and the confirmed writes, in the data folder,
//!   through the trust gate only.
//! - `journal`: how the journal in memory and the one in the file are kept
//!   in step.
//! - `view`: what clients see of a control ([`gt_core::ControlInfo`]), and
//!   the range each control may be set in.
//! - `write`: writing with read-back and putting values back, which apply,
//!   revert and recovery share.
//! - `apply`: apply, for values named by hand, a profile, or start-up.
//! - `above`: values above a control's factory maximum, which only a
//!   client with the `override` level ([`ApplyLevel`]) may apply, within
//!   the ceiling in force.
//! - `target`: the platform controller's GPU target, which an apply of the
//!   power limit above the factory maximum raises first, and every
//!   put-back of such an apply writes back first.
//! - `finish`: the two endings of an apply.
//! - `revert`: revert, and the put-back of a limit above the factory
//!   maximum before an override is removed.
//! - `watch`: the check of applied values.
//! - `sharing`: the power limit the driver lets go of when the machine is
//!   unplugged or plugged in, which is written again.
//! - `fan_loop`: the loop that runs a fan setting of this app's, its guard,
//!   and what it keeps of wakings and adapter restarts.
//! - `recover`: sorting out, at start, what a previous run left behind.
//! - [`safeguard`]: setting a limit above the factory maximum aside when it
//!   may be causing trouble, for every case, and the count of samples that
//!   report a hardware brake.
//! - `searching`: what the auto-tuner's search does to a GPU.
//! - [`boot`]: which run of Windows a journal entry was written in.
//!
//! The engine holds the tuning state (`Tuning`). What it knows lives in
//! memory and is mirrored in the journal file; the file is always written
//! before memory is changed, and before any hardware write. The stored
//! profiles ([`crate::profiles`]) hang on the same state, because what
//! happens to applied values moves the state of the profile they came from.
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
    Baseline, ControlId, GpuBackend, GpuError, GpuId, IncidentKind, PowerMap, TuningIncident,
    TuningState, TuningStatus,
};
use gt_platform::secure_dir::Trust;

use crate::events::Subscribers;
use crate::profiles::{Profiles, StartUp};

mod above;
mod apply;
pub(crate) mod aside;
mod behind;
pub mod boot;
mod fan_loop;
mod finish;
mod journal;
mod recover;
mod revert;
pub mod safeguard;
pub(crate) mod searching;
pub(crate) mod sharing;
pub mod store;
mod shutdown;
pub(crate) mod target;
mod view;
mod watch;
mod write;

pub(crate) use above::AboveMax;
pub(crate) use apply::Request;
pub use boot::BootSession;
pub use fan_loop::FanStep;
pub(crate) use fan_loop::LoopInfo;
pub(crate) use recover::{describe, plain};
pub use recover::{FOUND_AT_START, LEFT_UNWATCHED, LOST_ON_TRIAL, REPLACED_ON_TRIAL};
pub use watch::DROPPED_ON_TRIAL;
pub(crate) use write::{in_place, without};
pub(crate) use safeguard::{raised_words, Aside, Done};
pub use safeguard::{brake_count, BrakeSample, BRAKE_SAMPLES, SET_ASIDE_PROFILE};
pub use store::{
    Confirmed, ConfirmedWrite, Journal, JournalEntry, Phase, RaisedValue, StoredIncident,
    TuningStoreError, CONFIRMED_FILE, JOURNAL_FILE, MAX_TUNING_FILE_BYTES, TUNING_FILE_VERSION,
};
pub(crate) use view::Raised;
pub use view::{NO_RANGE_NOTE, UNVERIFIED_NOTE};

/// The access level of the client an apply is made for, as the service
/// decided it from the client's token: the engine never works it out
/// itself. Ordered: `Override` allows everything `Tune` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApplyLevel {
    /// Changes within the machine's own limits: up to a control's factory
    /// maximum. What the service itself applies at start is made at this
    /// level, unless the profile's start mark was made with `Override` for
    /// a limit above the factory maximum.
    Tune,
    /// An elevated administrator: also above a control's factory maximum,
    /// up to the ceiling of this app's that is in force for it.
    Override,
}

/// Why nothing was applied, put back or kept. The texts are plain sentences
/// for the client; each of the first five is one error code on the wire.
#[derive(Debug, thiserror::Error)]
pub enum TuningError {
    /// A value is outside the range the machine allows now, above the
    /// factory value of a reduce-only control, or not on the control's step
    /// (`out_of_range`). Nothing was written.
    #[error("{0}")]
    OutOfRange(String),
    /// The control cannot be written here: it is unavailable or read-only,
    /// or there is no data folder to keep the journal in. Also: what is
    /// applied to the GPU is not known, or there is no applied profile to
    /// keep (`not_available`). Nothing was written.
    #[error("{0}")]
    NotAvailable(String),
    /// A value did not read back as it was written (`readback_mismatch`).
    /// The text says whether it could be put back.
    #[error("{0}")]
    ReadbackMismatch(String),
    /// The values, or the profile, belong to a different GPU model
    /// (`gpu_mismatch`). Nothing was written.
    #[error("{0}")]
    GpuMismatch(String),
    /// There is no profile with this id (`not_found`). Nothing was written.
    #[error("there is no profile with the id {0}")]
    NoSuchProfile(String),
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
    /// A value lies above its control's factory maximum, within the ceiling
    /// in force, and the client does not hold the `override` level
    /// (`access_denied`). Nothing was written.
    #[error("{0}")]
    NeedsOverride(String),
    /// The engine has closed its hardware, because Windows is restarting
    /// the graphics adapter: a "not now". Nothing was read or written.
    #[error("{}", crate::ADAPTER_RESTARTING)]
    AdapterRestarting,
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

impl<'a> Home<'a> {
    /// The folder this engine may write, when it has one and writes it.
    pub(crate) fn writable(&self) -> Option<(&'a Path, &'a Trust)> {
        let (dir, trust) = self.store.filter(|_| self.writes)?;
        Some((dir.as_path(), trust))
    }

    /// The folder the journal may be written to, or why there is none.
    fn folder(&self) -> Result<(&'a Path, &'a Trust), String> {
        self.writable().ok_or_else(|| {
            format!(
                "nothing can be applied here: {}. Applying needs the installed service, or a \
                 foreground run of it with administrator rights",
                self.memory_reason
            )
        })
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
    /// The version of that driver.
    pub driver_version: Option<String>,
    /// The version of its firmware.
    pub vbios_version: Option<String>,
    /// The backend that reads and writes it.
    pub backend: &'a dyn GpuBackend,
    /// Its baseline, when one is needed and there is one.
    pub baseline: Option<Baseline>,
    /// Builds, now, the map of the firmware image the engine holds for this
    /// GPU: `None` when no image is held or the backend builds no map from
    /// it. Building reads the image and asks the backend, so an operation
    /// asks at most once, and only when a control it read can use the map
    /// (`view::wants_map`). Read-only.
    pub map: MapSource<'a>,
    /// Lists, now, the maxima that a ceiling of this app's in force wrote
    /// for this GPU: empty when no override journal of ceilings is
    /// `on_trial` or `kept` there. Reads the override journal and the
    /// GPU's driver key, so an operation asks at most once, and only when
    /// the map is asked for too. Read-only.
    pub raised: RaisedSource<'a>,
}

/// Where an operation gets the map of a GPU's firmware image from.
pub(crate) type MapSource<'a> = Box<dyn Fn() -> Option<PowerMap> + 'a>;

/// Where an operation gets the maxima a ceiling in force wrote from.
pub(crate) type RaisedSource<'a> = Box<dyn Fn() -> Vec<Raised> + 'a>;

/// The source of a GPU for which no ceiling is ever looked up: an operation
/// that only reads back, or puts back, what a journal entry names.
pub(crate) fn no_raised<'a>() -> RaisedSource<'a> {
    Box::new(Vec::new)
}

/// The source of a GPU for which no map is ever built: an operation that
/// only reads back, or puts back, what a journal entry names.
pub(crate) fn no_map<'a>() -> MapSource<'a> {
    Box::new(|| None)
}

/// Why the journal is not known: the file could not be read.
#[derive(Debug, Clone)]
struct Unreadable {
    /// What reading it came to, as a sentence.
    reason: String,
    /// When the read failed, in seconds since the Unix epoch.
    at_unix_s: u64,
}

impl Unreadable {
    fn now(reason: String) -> Self {
        Self { reason, at_unix_s: unix_now() }
    }
}

/// What tuning knows, in memory.
struct Mem {
    /// The journal; `Err` with the reason when the file could not be read,
    /// and what is applied is then not known.
    journal: Result<Journal, Unreadable>,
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
    /// The GPUs whose journal entry was read from the file and has not been
    /// accounted for in this run: left behind by a previous run of the
    /// service. Recovery at start sorts out exactly these.
    leftover: Vec<GpuId>,
    /// Those among them that recovery could not look at (the GPU was not
    /// found, or its control could not be read), each with the incident
    /// that says why. Their entry is kept, and what is applied to them is
    /// not known.
    unknown: Vec<(GpuId, TuningIncident)>,
    /// The GPU whose applied values are switched off for a moment
    /// ([`aside`]): its entry is `pending`, and clients see it as applied.
    aside: Option<GpuId>,
}

impl Mem {
    /// Why what is applied to `gpu` is not known, when its journal entry
    /// could not be looked at.
    fn unknown_because(&self, gpu: &GpuId) -> Option<&TuningIncident> {
        self.unknown.iter().find(|(unknown, _)| unknown == gpu).map(|(_, why)| why)
    }
}

/// The data folders tuning is in use for in this process, each with its
/// state while an engine holds it.
static IN_USE: Mutex<Vec<(PathBuf, Weak<Tuning>)>> = Mutex::new(Vec::new());

/// The tuning state of one data folder. See the module documentation.
pub(crate) struct Tuning {
    /// One apply, revert, drop, recovery or change of a profile at a time.
    op: Mutex<()>,
    mem: Mutex<Mem>,
    /// The stored profiles of the same folder.
    pub(crate) profiles: Profiles,
    /// The start-up applies of this run that are not settled yet.
    pub(crate) start_up: StartUp,
    /// The supply the profiles follow, and which GPU has not followed yet.
    pub(crate) switching: crate::profiles::Switching,
    /// What feeds the machine, for the power limit the driver lets go of
    /// when that changes.
    pub(crate) sharing: sharing::Sharing,
    /// What was last logged about a file that is behind memory
    /// ([`Tuning::catch_up`]).
    behind: Mutex<behind::Said>,
    /// The first runs under an override of this folder that wait for their
    /// check, and whether a decision at start waits.
    pub(crate) overrides: crate::ceiling::watch::Watched,
    /// The safeguard's counts of samples in a row that report a hardware
    /// brake, per GPU.
    brakes: safeguard::Brakes,
    /// The cap on the processor's frequency of the same folder: shared the
    /// same way, so that an engine that replaces another takes it over.
    pub(crate) cpu_cap: crate::cpu_cap::CpuCap,
    /// The adapter power budget's numbers and calibration of the same
    /// folder: shared the same way, so that an engine that replaces another
    /// goes on with a calibration under way.
    pub(crate) budget: crate::budget::Budget,
    /// The fan loops of the same folder (in memory only): shared the same
    /// way, so that a loop goes on in the engine that replaces another
    /// after an adapter's restart.
    pub(crate) fan_loops: fan_loop::FanLoops,
    /// The test of a tune under way and the newest results of the same
    /// folder: shared the same way, so that a test goes on in the engine
    /// that replaces another.
    pub(crate) validation: crate::validation::Validation,
    /// The auto-tuner's search of the same folder: shared the same way, so
    /// that it goes on in the engine opened anew after a driver reset.
    pub(crate) search: crate::search::Searches,
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The state clients see for `gpu`, from a journal. `unknown` is why the
/// entry of this GPU could not be looked at when the service started, when
/// it could not.
/// `aside` says that its values are only laid aside ([`aside`]).
fn state_from(
    journal: &Journal,
    gpu: &GpuId,
    unknown: Option<&TuningIncident>,
    aside: bool,
) -> TuningState {
    let mut state = TuningState::none(gpu.clone());
    state.last_incident = journal.incident(gpu).cloned();
    let Some(entry) = journal.entry(gpu) else { return state };
    if let Some(why) = unknown {
        // The entry says what was applied once. Whether it still is, nobody
        // has seen: it is not reported as applied, nor as nothing. For as
        // long as that lasts the incident shown is the one that says why,
        // whatever happened since.
        state.status = TuningStatus::Unknown;
        state.last_incident = Some(why.clone());
        return state;
    }
    // An entry that is still pending has not been read back: it is not
    // reported as applied.
    if entry.phase == Phase::Applied || aside {
        state.status = TuningStatus::Applied;
        state.applied = Some(entry.applied);
        state.before = Some(entry.before);
        state.applied_at_unix_s = Some(entry.applied_at_unix_s);
        state.source = Some(entry.source);
        state.profile.clone_from(&entry.profile);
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

    /// Reads the journal, the confirmed writes and the profiles from
    /// `store`, when there is one. Read-only: nothing is created. A file
    /// that cannot be read leaves its reason behind; applying is then
    /// refused until it can. Every entry the journal holds was left by a
    /// previous run.
    fn load(store: Option<&(PathBuf, Trust)>) -> Self {
        let (journal, confirmed) = match store {
            Some((dir, trust)) => (
                store::load_journal(dir, trust).map_err(|e| Unreadable::now(e.to_string())),
                store::load_confirmed(dir, trust).map_err(|e| e.to_string()),
            ),
            None => (Ok(Journal::default()), Ok(Confirmed::default())),
        };
        let leftover = journal.as_ref().map(journal::gpus_of).unwrap_or_default();
        let mem = Mem {
            journal,
            disk_stale: false,
            confirmed,
            failed: Vec::new(),
            blocked: None,
            unrecorded: None,
            generation: 0,
            leftover,
            unknown: Vec::new(),
            aside: None,
        };
        Self {
            op: Mutex::new(()),
            mem: Mutex::new(mem),
            profiles: Profiles::load(store),
            start_up: StartUp::default(),
            switching: crate::profiles::Switching::default(),
            sharing: sharing::Sharing::default(),
            behind: Mutex::default(),
            overrides: crate::ceiling::watch::Watched::default(),
            brakes: safeguard::Brakes::default(),
            cpu_cap: crate::cpu_cap::CpuCap::load(store),
            budget: crate::budget::Budget::load(store),
            fan_loops: fan_loop::FanLoops::default(),
            validation: crate::validation::Validation::load(store),
            search: crate::search::Searches::load(store),
        }
    }

    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Raises the count a look of the watch compares, as every change of
    /// the journal does: the fan loop wrote the fans, so what a look read
    /// before is out of date.
    fn bump_generation(&self) {
        self.mem().generation += 1;
    }

    /// Waits for the operation in progress, if any, and holds the next.
    pub(crate) fn begin(&self) -> MutexGuard<'_, ()> {
        self.op.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// As [`Tuning::begin`], but gives up at once when an operation is in
    /// progress.
    pub(crate) fn try_begin(&self) -> Option<MutexGuard<'_, ()>> {
        match self.op.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// The platform controller's GPU target the applied entry of `gpu`
    /// records from before this app raised it; `None` when nothing is
    /// applied there or the entry records none. From memory: no file and no
    /// hardware is read.
    pub(crate) fn platform_target_before(&self, gpu: &GpuId) -> Option<u32> {
        let mem = self.mem();
        let entry = mem.journal.as_ref().ok()?.entry(gpu)?;
        entry.platform_target_before_mw.filter(|_| entry.phase == Phase::Applied)
    }

    /// What is applied to `gpu`, and its newest incident. From memory: no
    /// file and no hardware is read.
    ///
    /// The status is `unknown`, never "nothing applied", in two cases, and
    /// the newest incident then says why: the journal cannot be read
    /// (`journal_unreadable`, for every GPU, for as long as that lasts), or
    /// the journal holds an entry for this GPU that could not be looked at
    /// when the service started (`unknown_at_start`).
    pub(crate) fn state(&self, gpu: &GpuId) -> TuningState {
        let mem = self.mem();
        match &mem.journal {
            Ok(journal) => {
                let aside = mem.aside.as_ref() == Some(gpu);
                state_from(journal, gpu, mem.unknown_because(gpu), aside)
            }
            Err(unreadable) => {
                let mut state = TuningState::none(gpu.clone());
                state.status = TuningStatus::Unknown;
                state.last_incident = Some(TuningIncident {
                    at_unix_s: unreadable.at_unix_s,
                    kind: IncidentKind::JournalUnreadable,
                    detail: format!("the tuning journal cannot be used: {}", unreadable.reason),
                });
                state
            }
        }
    }
}

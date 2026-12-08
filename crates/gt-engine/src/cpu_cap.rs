//! The CPU limits, one for each group of cores (`docs/ARCHITECTURE.md`, "The
//! adapter budget without its rule, and CPU limits for each group of cores",
//! with "The cap as a control set by hand" for everything not changed
//! there). The adapter power budget's cap is the same control, set for
//! every group alike.
//!
//! A limit is the mains value of "Maximum processor frequency" in the
//! active power plan for one efficiency class. A *group* is a class that has
//! cores on the machine ([`PowerPlan::core_groups`]); a class without cores
//! is never written. A class Windows has no setting for is *absent*: it is
//! never written, never expected to hold a value, and never taken for a
//! change by somebody else; without class 0 there is no limit at all. It has
//! nothing to do with a GPU: an engine that has closed its hardware while a
//! display adapter restarts still reads, sets, clears and watches it. It
//! follows the discipline of every control of this app:
//!
//! 1. *Validate* each class with
//!    [`gt_core::cpu_cap::check_class_limit`] against what the plan held
//!    for that class before this app's first change: the journal's value
//!    while a limit of this app's is in the class, else what the plan holds
//!    now. It only lowers.
//! 2. *Journal first.* The entry (the plan, the values from before, what is
//!    asked and what is about to be written for each class, when, the run
//!    of Windows, the client's account and the service's process) is
//!    written to its own file in the data folder and flushed before the plan
//!    is touched.
//! 3. *Write and read back,* class by class: only the classes a request
//!    names, and those whose value changes, are written. A value that does
//!    not read back as written is put back, and the apply is reported as
//!    failed.
//! 4. *Watch* ([`CpuCap::watch`]): the active plan became another one (the
//!    limits are put back in the plan that was left and applied in the one
//!    that is active, unless that one already holds a lower value), or a
//!    value is no longer this app's (the apply is dropped and not repeated).
//! 5. *Put back*: on request ("clear"), at a stop of the service and at a
//!    shutdown of Windows, and at the start of a process that finds an entry
//!    another process left behind.
//!
//! The user's limits are also kept in a file of their own (`limits`) and
//! applied again at the start of the service. The guard's *hold* for each
//! class ([`CpuCap::hold`]) is never stored: the plan holds, for each class,
//! the lower of the asked limit and the hold.
//!
//! A put-back never writes over somebody else's value: a class whose value
//! is no longer one this app wrote is left as it is ([`put_back_target`]).
//!
//! The power plan is reached through a seam, [`PowerPlan`], so that every
//! test gives a fake. The real one, [`PlatformPowerPlan`], is given to an
//! engine only by the code that starts it: the installed service gives the
//! one that writes, the command line's direct mode one that only reads, and
//! every other engine has none and reports the cap as `unavailable`.
//!
//! The pieces: `journal` (the file), `limits` (the user's limits' file),
//! `state` (what clients see), `apply` (set, clear, the hold and every
//! put-back), `watch` (the watch and the start).

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

use gt_core::cpu_cap::{
    ClassCaps, ClassLimits, ClassPresence, CoreGroup, CpuCapIncident, CpuCapRefusal, PlanCaps,
    CPU_CAP_CLASSES,
};
use gt_platform::secure_dir::Trust;

use crate::tuning::store::TuningStoreError;
use crate::tuning::Home;

pub(crate) mod apply;
pub mod journal;
pub mod limits;
mod state;
mod watch;

pub use journal::{CapEntry, CapFile, CPU_CAP_FILE, CPU_CAP_FILE_VERSION};
pub use limits::{LimitsFile, LIMITS_CORRUPT_FILE, LIMITS_FILE};
pub use journal::CPU_CAP_CORRUPT_FILE;
pub use watch::{SettleFailure, Settled};

/// What `service uninstall` does with the cap's journal in `data_dir`, once
/// the service has stopped: an entry a run of the service left is settled
/// by the same code as at a start of the service ([`Settled`]): put back
/// where the plan still holds what this app wrote (**which writes the power
/// plan** through `plan`) and closed, also when somebody else replaced the
/// values; when the put-back fails the entry is kept. The folder and the
/// file are judged against `trust` before anything in them is used, as
/// every read of the journal is; a folder or a file that is not there is no
/// entry. A journal file that is not valid or fails the file check is set
/// aside as [`CPU_CAP_CORRUPT_FILE`] (**renames a file in the data
/// folder**), so that the next uninstall finds none; a folder that fails its
/// check is left as it is. The user's stored limits are not applied and not
/// touched. Not held back in Safe Mode: the plan's calls work there, and
/// nothing would put the cap back otherwise.
pub fn settle_left_behind(data_dir: &std::path::Path, trust: &Trust, plan: &dyn PowerPlan) -> Settled {
    let unusable = match journal::load(data_dir, trust) {
        Err(TuningStoreError::Unusable { reason, .. }) => Some(reason),
        Err(TuningStoreError::UntrustedFile { source, .. }) => Some(format!("it {source}")),
        _ => None,
    };
    if let Some(why) = unusable {
        let file = crate::trusted::file_in(data_dir, CPU_CAP_FILE);
        let head = format!("cap: the cap's journal {} cannot be used ({why})", file.display());
        return match journal::set_aside(data_dir, trust) {
            Ok(()) => Settled {
                lines: vec![format!(
                    "{head}; it was set aside as {CPU_CAP_CORRUPT_FILE}, and what it recorded is \
                     not known"
                )],
                failure: Some(SettleFailure::SetAside { aside: CPU_CAP_CORRUPT_FILE.to_owned(), why }),
            },
            Err(error) => Settled {
                lines: vec![format!("{head}, and it could not be set aside: {error}")],
                failure: Some(SettleFailure::Unreadable {
                    why: format!("{why}; it could not be set aside: {error}"),
                }),
            },
        };
    }
    let store = (data_dir.to_path_buf(), trust.clone());
    let cap = CpuCap::load(Some(&store));
    let events = crate::events::Subscribers::default();
    let ctx = Ctx {
        home: Home { store: Some(&store), writes: true, memory_reason: "", events: &events },
        plan: Some(plan),
        safe_mode: false,
        boot_session: None,
    };
    let _op = cap.begin();
    cap.settle_locked(&ctx, watch::Occasion::Uninstall)
}

/// The active power plan as the engine reads and writes it, and the
/// processor's groups of cores. A trait so that tests can give their own;
/// the real one is [`PlatformPowerPlan`]. Every error is a plain sentence.
pub trait PowerPlan: Send + Sync {
    /// The id of the active power plan, as Windows writes it. Only reads.
    fn active_plan(&self) -> Result<String, String>;

    /// The caps the plan `plan` holds on mains, one per efficiency class, in
    /// megahertz (`0`: none), with the classes this Windows has the setting
    /// for; an absent class reads as `0`. Only reads.
    fn mains_caps(&self, plan: &str) -> Result<PlanCaps, String>;

    /// **Writes the mains caps** of the plan `plan` for the classes in
    /// `caps.present` (the classes to write; the others are not touched),
    /// and has Windows take them when that plan is the active one. Nothing
    /// else is changed.
    fn write_mains_caps(&self, plan: &str, caps: &PlanCaps) -> Result<(), String>;

    /// The processor's nominal frequency in megahertz, as Windows reports it
    /// for its fastest core; `None` when it does not say. Only reads.
    fn nominal_mhz(&self) -> Option<u32>;

    /// The machine's groups of cores, one for each efficiency class that
    /// has cores. Only reads.
    fn core_groups(&self) -> Result<Vec<CoreGroup>, String>;

    /// The highest frequency the processor names for a core of `class`, in
    /// megahertz; `None` where it names none. Only reads.
    fn top_mhz(&self, class: usize) -> Option<u32>;
}

/// The machine's own power plans, through `gt-platform`'s [`power_plan`]
/// (gt_platform::power_plan), and its groups of cores
/// ([`gt_platform::core_groups`]).
///
/// [`PlatformPowerPlan::writing`] **writes the power plan** when it is asked
/// to: only the installed service's engine is given it.
/// [`PlatformPowerPlan::reading_only`] refuses every write.
pub struct PlatformPowerPlan {
    writes: bool,
    /// The groups, read once: they do not change while Windows runs.
    groups: OnceLock<Result<Vec<CoreGroup>, String>>,
    /// Each class's top, read once.
    tops: Mutex<[Option<Option<u32>>; CPU_CAP_CLASSES]>,
}

impl PlatformPowerPlan {
    /// The machine's power plans, read and **written**.
    pub fn writing() -> Self {
        Self { writes: true, groups: OnceLock::new(), tops: Mutex::new([None; CPU_CAP_CLASSES]) }
    }

    /// The machine's power plans, read only: a write is refused before
    /// Windows is asked anything.
    pub fn reading_only() -> Self {
        Self { writes: false, ..Self::writing() }
    }
}

impl PowerPlan for PlatformPowerPlan {
    fn active_plan(&self) -> Result<String, String> {
        gt_platform::power_plan::active_plan().map_err(|error| error.to_string())
    }

    fn mains_caps(&self, plan: &str) -> Result<PlanCaps, String> {
        gt_platform::power_plan::read_frequency_caps(plan)
            .map(|caps| PlanCaps::new(caps.mains_mhz, caps.present))
            .map_err(|error| error.to_string())
    }

    fn write_mains_caps(&self, plan: &str, caps: &PlanCaps) -> Result<(), String> {
        if !self.writes {
            return Err("this engine only reads the power plan and writes nothing".to_owned());
        }
        gt_platform::power_plan::write_mains_frequency_caps(plan, &caps.mhz, &caps.present)
            .map_err(|error| error.to_string())
    }

    fn nominal_mhz(&self) -> Option<u32> {
        gt_platform::power_plan::nominal_mhz()
    }

    fn core_groups(&self) -> Result<Vec<CoreGroup>, String> {
        self.groups.get_or_init(gt_platform::core_groups::core_groups).clone()
    }

    fn top_mhz(&self, class: usize) -> Option<u32> {
        if let Some(known) = self.tops.lock().unwrap_or_else(PoisonError::into_inner).get(class).copied().flatten() {
            return known;
        }
        let first = self
            .core_groups()
            .ok()?
            .into_iter()
            .find(|group| group.class == class)
            .and_then(|group| group.logical_processors.first().copied());
        let named = first.and_then(gt_platform::core_groups::named_maximum_on);
        if let Some(slot) = self.tops.lock().unwrap_or_else(PoisonError::into_inner).get_mut(class) {
            *slot = Some(named);
        }
        named
    }
}

/// Why a cap was not set or not put back. The texts are plain sentences for
/// the client.
#[derive(Debug, thiserror::Error)]
pub enum CpuCapError {
    /// The cap asked for is outside the range this app offers, or above a
    /// cap the plan already holds (`out_of_range`). Nothing was written.
    #[error(transparent)]
    Refused(#[from] CpuCapRefusal),
    /// The cap cannot be set here: the state's reason says why
    /// (`not_available`). Nothing was written.
    #[error("{0}")]
    NotAvailable(String),
    /// A value did not read back as it was written (`readback_mismatch`).
    /// The text says what was put back, and whether that worked.
    #[error("{0}")]
    ReadbackMismatch(String),
    /// Windows refused to read or write the power plan. The text says what
    /// the plan holds and what was put back.
    #[error("{0}")]
    Windows(String),
    /// The cap's journal could not be read or written, so nothing was
    /// written to the power plan.
    #[error("the cap's journal cannot be used, so nothing was written to the power plan: {0}")]
    Store(TuningStoreError),
}

/// What a set or a clear came to: the state afterwards, and the lines for
/// the service's log, one for every write and put-back (with the plan, the
/// values before and after and the client's account) and every incident.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuCapChange {
    /// The state afterwards, as `get_cpu_cap` gives it.
    pub state: gt_core::cpu_cap::CpuCapState,
    /// The lines for the log.
    pub lines: Vec<String>,
}

/// What the cap's journal is in memory: the file's contents, or why it
/// could not be read (and then nothing is set or put back until it can).
struct Mem {
    file: Result<CapFile, String>,
    /// Lines for the log about changes a request made before it failed
    /// (the watch it ran first moved or dropped the cap): the next look of
    /// the watch hands them on, so that no change goes unlogged.
    unlogged: Vec<String>,
    /// Why the watch could not read the power plan at its last look, once
    /// it has said so: said once for each cause, and once when the plan
    /// can be read again.
    watch_unread: Option<String>,
    /// The user's limits as stored (empty where there is no folder).
    limits: ClassLimits,
    /// What reading the limits' file found wrong, to be said (and an
    /// unusable file set aside) at the start of the service.
    limits_loaded: Option<limits::Loaded>,
    /// The guard's hold for each class. Never stored.
    holds: ClassLimits,
    /// The classes whose hold the watch ended because somebody else changed
    /// them, for the caller to learn of ([`CpuCap::take_ended_holds`]).
    holds_ended: Vec<usize>,
}

/// The cap's state of one data folder, shared by every engine of the process
/// that uses that folder (it hangs on the shared tuning state): an engine
/// that replaces another takes an applied cap over as it is.
pub(crate) struct CpuCap {
    /// One set, clear, watch, start or stop at a time.
    op: Mutex<()>,
    mem: Mutex<Mem>,
}

/// What an operation needs to know about the engine it runs in.
pub(crate) struct Ctx<'a> {
    /// The data folder, the event listeners and why nothing is stored.
    pub home: Home<'a>,
    /// The power plan; `None` for an engine that was given none.
    pub plan: Option<&'a dyn PowerPlan>,
    /// Whether Windows runs in Safe Mode.
    pub safe_mode: bool,
    /// Which run of Windows this is, when it can be told.
    pub boot_session: Option<u64>,
}

impl Ctx<'_> {
    /// The data folder the journal may be written to, when there is one.
    fn folder(&self) -> Option<(&std::path::Path, &Trust)> {
        self.home.writable()
    }
}

impl CpuCap {
    /// Reads the cap's journal and the user's limits from `store`, when
    /// there is one. Read-only: nothing is created. A file that cannot be
    /// read leaves its reason.
    pub(crate) fn load(store: Option<&(std::path::PathBuf, Trust)>) -> Self {
        let file = match store {
            Some((dir, trust)) => journal::load(dir, trust).map_err(|error| error.to_string()),
            None => Ok(CapFile::default()),
        };
        let loaded = store.map(|(dir, trust)| limits::load(dir, trust));
        let mem = Mem {
            file,
            unlogged: Vec::new(),
            watch_unread: None,
            limits: loaded.as_ref().map_or([None; CPU_CAP_CLASSES], |loaded| loaded.limits),
            limits_loaded: loaded.filter(|loaded| loaded.failure.is_some()),
            holds: [None; CPU_CAP_CLASSES],
            holds_ended: Vec::new(),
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

    /// As [`CpuCap::begin`], but gives up at once when one is in progress.
    fn try_begin(&self) -> Option<MutexGuard<'_, ()>> {
        match self.op.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// The journal's entry, from memory; `None` when there is none or the
    /// journal cannot be read.
    pub(crate) fn entry(&self) -> Option<CapEntry> {
        self.mem().file.as_ref().ok().and_then(|file| file.entry.clone())
    }

    /// The user's limits as stored, from memory.
    pub(crate) fn limits(&self) -> ClassLimits {
        self.mem().limits
    }

    /// The guard's holds, from memory.
    pub(crate) fn holds(&self) -> ClassLimits {
        self.mem().holds
    }

    /// The classes whose hold the watch ended since the last time this was
    /// asked, because somebody else changed them; then forgotten.
    pub(crate) fn take_ended_holds(&self) -> Vec<usize> {
        std::mem::take(&mut self.mem().holds_ended)
    }

    /// The newest incident, from memory.
    fn incident(&self) -> Option<CpuCapIncident> {
        self.mem().file.as_ref().ok().and_then(|file| file.incident.clone())
    }

    /// Keeps `lines` for the next look of the watch.
    fn keep_unlogged(&self, lines: Vec<String>) {
        self.mem().unlogged.extend(lines);
    }

    /// The lines kept for the log, which are then forgotten.
    fn take_unlogged(&self) -> Vec<String> {
        std::mem::take(&mut self.mem().unlogged)
    }

    /// The journal as memory has it, or why it cannot be read.
    fn file(&self) -> Result<CapFile, String> {
        self.mem().file.clone()
    }

    /// Ends every hold: nothing of this app's is in the plan any more. The
    /// classes that had one are kept for the caller to learn of.
    fn end_holds(&self) {
        let mut mem = self.mem();
        let ended: Vec<usize> = (0..CPU_CAP_CLASSES).filter(|&class| mem.holds[class].is_some()).collect();
        for class in ended {
            mem.holds[class] = None;
            if !mem.holds_ended.contains(&class) {
                mem.holds_ended.push(class);
            }
        }
    }

    /// Writes `next` to the file and flushes it, and takes it into memory
    /// only when that worked: what is done before the power plan is touched.
    fn commit(&self, ctx: &Ctx<'_>, next: CapFile) -> Result<(), CpuCapError> {
        let Some((dir, trust)) = ctx.folder() else {
            return Err(CpuCapError::NotAvailable(state::no_folder(ctx.home.memory_reason)));
        };
        journal::save(dir, trust, &next).map_err(CpuCapError::Store)?;
        self.mem().file = Ok(next);
        Ok(())
    }

    /// Takes `next` into memory whatever happens to the file, for what is
    /// already true of the power plan; returns why the file could not be
    /// written, when it could not. The next change writes it again.
    fn record(&self, ctx: &Ctx<'_>, next: CapFile) -> Option<String> {
        let saved = match ctx.folder() {
            Some((dir, trust)) => journal::save(dir, trust, &next).err().map(|e| e.to_string()),
            None => Some(state::no_folder(ctx.home.memory_reason)),
        };
        self.mem().file = Ok(next);
        saved
    }

    /// Stores the user's limits `next`, in memory whatever happens to the
    /// file; a line for the log when the file could not be written.
    fn store_limits(&self, ctx: &Ctx<'_>, next: ClassLimits, who: &str) -> Option<String> {
        self.mem().limits = next;
        let (dir, trust) = ctx.folder()?;
        let file = LimitsFile {
            limits_mhz: next,
            who: who.to_owned(),
            stored_at_unix_s: crate::tuning::unix_now(),
            ..LimitsFile::default()
        };
        limits::save(dir, trust, &file).err().map(|why| {
            format!("cap: the CPU limits could not be stored ({why}); they hold until the service stops")
        })
    }

    /// Publishes the state as it is now to the engine's listeners.
    fn publish(&self, ctx: &Ctx<'_>) -> gt_core::cpu_cap::CpuCapState {
        let state = self.state(ctx);
        ctx.home.events.publish_cpu_cap(&state);
        state
    }
}

/// What a put-back writes into a plan that holds `now`: for every class
/// whose value is one this app wrote (`ours`), the value from `before`; for
/// every other class, what it holds, so that nobody else's value is written
/// over. A class that is absent stays absent, whatever `before` says of it
/// (an entry of an earlier build holds three numbers). Pure.
pub fn put_back_target(now: &PlanCaps, ours: &[u32], before: &ClassCaps) -> PlanCaps {
    let each: [Vec<u32>; CPU_CAP_CLASSES] = std::array::from_fn(|_| ours.to_vec());
    put_back_by_class(now, &each, before)
}

/// [`put_back_target`] with this app's values for each class apart. Pure.
pub fn put_back_by_class(now: &PlanCaps, ours: &[Vec<u32>; CPU_CAP_CLASSES], before: &ClassCaps) -> PlanCaps {
    let to = std::array::from_fn(|class| {
        if now.present[class] && ours[class].contains(&now.mhz[class]) {
            before[class]
        } else {
            now.mhz[class]
        }
    });
    PlanCaps::new(to, now.present)
}

/// What a put-back of `entry` writes into a plan that holds `now`. Pure.
pub fn put_back_entry_target(now: &PlanCaps, entry: &CapEntry) -> PlanCaps {
    let ours: [Vec<u32>; CPU_CAP_CLASSES] = std::array::from_fn(|class| entry.ours_in(class));
    put_back_by_class(now, &ours, &entry.before_mhz)
}

/// The write that takes a plan from `now` to `to`: the classes whose value
/// changes, and only those. Pure.
pub fn changes(now: &PlanCaps, to: &PlanCaps) -> PlanCaps {
    let write: ClassPresence = std::array::from_fn(|class| now.present[class] && to.mhz[class] != now.mhz[class]);
    PlanCaps::new(to.mhz, write)
}

/// Caps as text for the log and the incidents: `3000 MHz` when every class
/// that is there holds the same, else each class's in turn, `3000 MHz /
/// 2500 MHz / no cap`; `0` is "no cap". A class this Windows has no setting
/// for is said to be absent, never "no cap". Pure.
pub fn caps_text(caps: &PlanCaps) -> String {
    let one = |mhz: u32| if mhz == 0 { "no cap".to_owned() } else { format!("{mhz} MHz") };
    let there: Vec<u32> =
        (0..CPU_CAP_CLASSES).filter(|&class| caps.present[class]).map(|c| caps.mhz[c]).collect();
    let absent = caps.absent();
    let values = if there.iter().all(|&mhz| Some(&mhz) == there.first()) {
        there.first().map_or_else(|| "nothing".to_owned(), |&mhz| one(mhz))
    } else {
        (0..CPU_CAP_CLASSES)
            .map(|class| if caps.present[class] { one(caps.mhz[class]) } else { "absent".to_owned() })
            .collect::<Vec<_>>()
            .join(" / ")
    };
    if absent.is_empty() {
        return values;
    }
    let numbers = absent.iter().map(usize::to_string).collect::<Vec<_>>().join(" and ");
    let word = if absent.len() == 1 { "class" } else { "classes" };
    format!("{values} (Windows has no setting for efficiency {word} {numbers} here)")
}

/// What this app writes to each class, as text for the log: `3000 MHz` when
/// every class that is there gets the same, else each in turn, with
/// `nothing` for a class this app leaves as it is. Pure.
pub fn written_text(written: &ClassCaps, present: &ClassPresence) -> String {
    let there: Vec<u32> = (0..CPU_CAP_CLASSES).filter(|&class| present[class]).map(|c| written[c]).collect();
    match there.first() {
        Some(&first) if first != 0 && there.iter().all(|&mhz| mhz == first) => format!("{first} MHz"),
        _ => (0..CPU_CAP_CLASSES)
            .filter(|&class| present[class])
            .map(|class| match written[class] {
                0 => "nothing".to_owned(),
                mhz => format!("{mhz} MHz"),
            })
            .collect::<Vec<_>>()
            .join(" / "),
    }
}

/// What the journal's values from before come to on a Windows whose
/// classes are `present`: an absent class holds `0`.
fn before_caps(entry: &CapEntry, present: ClassPresence) -> PlanCaps {
    PlanCaps::new(entry.before_mhz, present)
}

#[cfg(test)]
mod settle_tests;
#[cfg(test)]
mod tests;

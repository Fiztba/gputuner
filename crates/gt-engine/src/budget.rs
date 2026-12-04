//! The adapter power budget: its three numbers, the calibration of the
//! system reserve, the measured total, and the drain guard
//! (`docs/ARCHITECTURE.md`, "The budget without its rule", "The guard steps
//! down by itself").
//!
//! - *The numbers' file* ([`file`]): the reserve, whether the budget is on,
//!   the user's own total draw limit, the newest drain and how the newest
//!   calibration ended, in `budget.json` in the data folder. An engine with
//!   no data folder it writes stores nothing.
//! - *The measured total* ([`gt_core::budget::measured_total`]): from the
//!   newest pass of the sampler, whenever a rating and a reserve are stored,
//!   on or off. It reads nothing the sampler has not read already: a GPU
//!   whose draw was not read counts at the power limit its own samples last
//!   showed, and no GPU's controls are read for it ("The idle GPU").
//! - *A calibration of the reserve* is run by the engine, one at a time,
//!   driven by the sampler's passes ([`run`]): forty-five seconds idle and
//!   forty-five with every core busy, on battery, through the load the
//!   engine was given ([`load`]). It writes nothing to the power plan.
//! - *The drain guard* ([`guard`], [`hold`], `drain`): with the budget on,
//!   each pass on mains feeds the guard's rule; at the first sign that the
//!   battery drains it begins a hold on each group of cores and steps it
//!   down, a step a sample while the sign lasts, then lets it back up. The
//!   hold goes through the CPU limits' own seam ([`crate::cpu_cap`]: journal
//!   first, read back, watched), **which writes the power plan**. Nothing is
//!   learned.
//!
//! The state belongs to the data folder, not to one engine: it hangs on the
//! shared tuning state, so that an engine that replaces another goes on
//! with a calibration under way.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use gt_core::budget::{measured_total, total_draw_limit_in_use, BudgetState, GpuCount, LimitRefusal, MeasuredTotal, ResultRefusal};
use gt_core::guard::{Drain, GuardState, GuardStatus, Sag};
use gt_core::{GpuId, SystemSample};
use gt_platform::secure_dir::Trust;

use crate::cpu_cap::CpuCap;
use crate::tuning::store::TuningStoreError;

mod drain;
pub mod file;
pub mod guard;
pub mod hold;
pub mod kernel;
pub mod load;
mod ops;
mod record;
mod reserve;
pub mod run;
mod switch;

pub use drain::HOLD_ACCOUNT;
pub use file::{BudgetFile, BUDGET_FILE};
pub use kernel::LoadWork;
pub use load::{CalibrationLoad, ThreadLoad};
pub use switch::{BATTERY_NOT_READ, NO_BATTERY, NO_RATING, NO_RESERVE};

/// Why nothing is calibrated in Safe Mode.
pub const CALIBRATION_SAFE_MODE: &str =
    "Windows is running in Safe Mode, where GPUTuner changes nothing, so nothing is calibrated";
/// Why an engine that was given no load calibrates nothing.
pub const NO_LOAD: &str =
    "this engine was given no load to make, so it calibrates nothing; the installed service does";

/// Why a calibration was not started, or a number not stored. The texts
/// are plain sentences for the client that say what to do; nothing was
/// changed.
#[derive(Debug, thiserror::Error)]
pub enum BudgetError {
    /// A calibration is under way: one at a time, and no reserve is entered
    /// meanwhile.
    #[error("{0}")]
    Underway(String),
    /// The machine is not in the state the step needs: the power state, the
    /// battery's rate or its charge.
    #[error("{0}")]
    WrongState(String),
    /// It cannot be done here: no energy meter, Safe Mode, no data folder
    /// this engine writes, no load, a numbers' file that cannot be read, or
    /// what the budget needs before it is switched on.
    #[error("{0}")]
    NotAvailable(String),
    /// The reserve entered is outside the bounds.
    #[error(transparent)]
    OutOfRange(#[from] ResultRefusal),
    /// The total draw limit entered is above the adapter's rating, leaves
    /// nothing beside the reserve, or has no rating to stay within.
    #[error(transparent)]
    LimitRefused(#[from] LimitRefusal),
    /// The numbers' file could not be written, so nothing was stored.
    #[error("the budget's numbers could not be stored: {0}")]
    Store(TuningStoreError),
}

/// What a request came to: the state afterwards, and the lines for the
/// service's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetChange {
    /// The state afterwards, as `get_budget` gives it.
    pub state: BudgetState,
    /// The lines for the log.
    pub lines: Vec<String>,
}

/// A calibration under way, with what it has set going.
struct Running {
    run: run::Run,
    /// The load it uses, kept so that the same one is stopped whichever
    /// engine ends the run.
    load: Arc<dyn CalibrationLoad>,
    /// Whether the load runs.
    loaded: bool,
    /// The client's account.
    who: String,
    /// The meter of how busy the processors are, open while the load runs.
    busy: Option<Box<dyn BusyMeter>>,
    /// Why there is no such meter, when it could not be opened.
    busy_unread: Option<String>,
}

/// How busy the machine's logical processors are, read by a calibration
/// while its load runs, to tell a load that is not one. A trait so that
/// tests give their own; the real one is `gt-platform`'s
/// [`ProcessorBusy`](gt_platform::processor_busy::ProcessorBusy), opened
/// through [`crate::SystemSource::open_busy_meter`]. Only reads.
pub trait BusyMeter: Send {
    /// The share of the logical processors' time that was busy since the
    /// reading before, in percent; `None` when this reading could not be
    /// made (the first after opening has nothing to compare with).
    fn busy_percent(&mut self) -> Option<f64>;
}

impl BusyMeter for gt_platform::processor_busy::ProcessorBusy {
    fn busy_percent(&mut self) -> Option<f64> {
        gt_platform::processor_busy::ProcessorBusy::busy_percent(self)
    }
}

/// One GPU's sample as the budget counts it: its draw (0 W for a GPU that
/// Windows switched off) and its power limit in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GpuDraw {
    /// Its draw, in milliwatts; `None` when it was not read.
    pub draw_mw: Option<u32>,
    /// Its power limit in force, in milliwatts; `None` when not read.
    pub limit_mw: Option<u32>,
}

/// What memory holds.
struct Mem {
    /// The numbers' file, or why it could not be read (and then nothing is
    /// stored until it can).
    file: Result<BudgetFile, String>,
    run: Option<Running>,
    /// The GPUs of the pass under way, gathered until its system sample
    /// arrives.
    gpus: Vec<(GpuId, GpuDraw)>,
    /// The newest system sample handed over.
    newest: Option<SystemSample>,
    /// The GPUs of the newest pass.
    newest_gpus: Vec<(GpuId, GpuDraw)>,
    /// Each GPU's power limit in force as its own samples last showed it.
    limits_seen: Vec<(GpuId, u32)>,
    /// The most the CPU package has drawn since the service started, in
    /// milliwatts.
    most_cpu_mw: Option<u32>,
    /// The drain guard's rule; a new one whenever the budget is switched on
    /// or off, and for every new process.
    guard: guard::Guard,
    /// The guard's hold on the groups of cores.
    hold: hold::Hold,
    /// The newest drain, as memory holds it (the file has it as of its
    /// last write).
    drain: Option<Drain>,
    /// The newest sag since the service started.
    last_sag: Option<Sag>,
    /// The note that a setting aside is owed: what the guard saw when a
    /// proof came with every group held at its floor, the safeguard's sign
    /// to set a GPU's limit above the factory maximum aside. It stays until
    /// a try leaves nothing raised applied ([`Budget::battery_tried`]).
    battery_aside: Option<BatteryOwed>,
    /// The newest setting aside the safeguard made for a proof of the
    /// guard's, since the service started, as clients see it.
    battery_set_aside: Option<gt_core::guard::BatteryAside>,
    /// When a numbers' file that could not be read is next read again, by
    /// the steady clock.
    read_again_at_steady_ms: u64,
}

/// The note that the battery's part of the safeguard owes a setting aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatteryOwed {
    /// What the guard saw, as the end of a sentence.
    pub seen: String,
    /// Whether it was tried already: a later try is a try again.
    pub tried: bool,
    /// Every cause of a failed put-back already logged for this note
    /// (`g0: ...`), so that each is logged once, not once per pass; at most
    /// [`MOST_CAUSES_SAID`] of them, after which no further cause is
    /// logged for this note.
    pub said: Vec<String>,
    /// Whether a try of this note set something aside and the state's
    /// record of it is this note's.
    pub recorded: bool,
}

/// The most causes of a failed put-back kept and logged for one setting
/// aside ([`BatteryOwed::said`]): a cause whose text changes from try to try
/// (a figure read back, a code) would otherwise add a string and a line of
/// the log at every pass of the sampler. This app's choice.
pub(crate) const MOST_CAUSES_SAID: usize = 5;

/// The line logged once the note has kept [`MOST_CAUSES_SAID`] causes.
pub(crate) fn causes_full_line(seen: &str) -> String {
    format!(
        "safeguard: {MOST_CAUSES_SAID} causes of a failed put-back have been logged for the battery's part of \
         the safeguard ({seen}); further causes are not logged, and the put-back is still tried again at every \
         pass of the sampler until it works"
    )
}

/// What the note kept of one try's causes ([`Budget::battery_tried`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CausesKept {
    /// The causes new to the note that it did not keep, because it holds
    /// [`MOST_CAUSES_SAID`] already: their lines are not logged.
    pub refused: Vec<String>,
    /// Whether this try's causes filled the note: the line that says that
    /// further causes are not logged is due ([`causes_full_line`]).
    pub filled: bool,
}

/// The figures a decision of the budget is made from that can change while
/// a request waits for the operation: they are read again once it is held
/// ([`Budget::begin`]). Each is a look at memory.
pub(crate) trait Figures {
    /// Now, in milliseconds since 1970, from the engine's clock.
    fn wall_ms(&self) -> u64;
    /// The adapter rating from the machine's settings.
    fn rating_mw(&self) -> Option<u32>;
    /// Whether the meter of the CPU package's draw is open, or why not.
    fn meter(&self) -> Result<(), String>;
}

/// The budget's operation, held ([`Budget::begin`]).
pub(crate) struct Op<'a> {
    _held: MutexGuard<'a, ()>,
}

/// The budget's numbers, calibration and guard of one data folder, shared
/// by every engine of the process that uses that folder.
pub(crate) struct Budget {
    /// One start, pass, cancel, stop or change of the numbers at a time.
    op: Mutex<()>,
    mem: Mutex<Mem>,
    /// The clock that never goes back, which a calibration and the guard
    /// take their lengths from: [`steady_now_ms`], unless a test gives its
    /// own. It belongs here, beside the run, because a run outlives the
    /// engine that started it.
    steady: Mutex<SteadyClock>,
}

/// A clock in milliseconds that never goes back.
pub(crate) type SteadyClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Milliseconds since the first time this process asked, by
/// [`Instant`]: a clock that never goes back, whatever the wall clock does.
pub(crate) fn steady_now_ms() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = *ORIGIN.get_or_init(Instant::now);
    u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// What an operation needs to know about the engine it runs in.
pub(crate) struct Ctx<'a> {
    /// The cap's context: the data folder, the event listeners, the power
    /// plan, Safe Mode and the run of Windows.
    pub cap: crate::cpu_cap::Ctx<'a>,
    /// The CPU limits of the same folder, which the guard's hold goes
    /// through.
    pub caps: &'a CpuCap,
    /// The load; `None` for an engine that was given none.
    pub load: Option<&'a Arc<dyn CalibrationLoad>>,
    /// Where the meter of how busy the processors are comes from.
    pub system: &'a dyn crate::SystemSource,
    /// Whether the meter of the CPU package's draw is open, or why not.
    pub meter: Result<(), String>,
    /// Now, in milliseconds since 1970, from the engine's clock: for what
    /// is stored and shown, and never compared to decide a wait. Read again,
    /// with the steady clock, the rating and the meter, once the operation
    /// is held ([`Budget::begin`]).
    pub now_ms: u64,
    /// Now, in milliseconds of a clock that never goes back
    /// ([`Budget::steady_ms`]): every length of a calibration and of the
    /// drain guard is taken from it. It begins anew in every process, so
    /// nothing counted by it is stored.
    pub steady_ms: u64,
    /// The adapter rating from the machine's settings.
    pub rating_mw: Option<u32>,
    /// The GPUs the engine samples.
    pub gpu_ids: Vec<GpuId>,
    /// Where the figures above are read again once the operation is held.
    pub figures: &'a dyn Figures,
}

impl<'a> Ctx<'a> {
    /// The data folder the file may be written to, when there is one.
    fn folder(&self) -> Option<(&std::path::Path, &Trust)> {
        self.cap.home.writable()
    }

    /// This context with the figures that can change while a request waits
    /// read again: the two clocks (`steady_ms` given), the rating and the
    /// meter. Each a look at memory.
    fn renewed(&self, steady_ms: u64) -> Ctx<'a> {
        let home = &self.cap.home;
        Ctx {
            cap: crate::cpu_cap::Ctx {
                home: crate::tuning::Home {
                    store: home.store,
                    writes: home.writes,
                    memory_reason: home.memory_reason,
                    events: home.events,
                },
                plan: self.cap.plan,
                safe_mode: self.cap.safe_mode,
                boot_session: self.cap.boot_session,
            },
            caps: self.caps,
            load: self.load,
            system: self.system,
            meter: self.figures.meter(),
            now_ms: self.figures.wall_ms(),
            steady_ms,
            rating_mw: self.figures.rating_mw(),
            gpu_ids: self.gpu_ids.clone(),
            figures: self.figures,
        }
    }
}

impl Budget {
    /// Reads the numbers' file from `store`, when there is one. Read-only:
    /// nothing is created. A file that cannot be read leaves its reason.
    pub(crate) fn load(store: Option<&(std::path::PathBuf, Trust)>) -> Self {
        let file = match store {
            Some((dir, trust)) => file::load(dir, trust).map_err(|error| error.to_string()),
            None => Ok(BudgetFile::default()),
        };
        let drain = file.as_ref().ok().and_then(|file| file.last_drain.clone());
        let mem = Mem {
            file,
            run: None,
            gpus: Vec::new(),
            newest: None,
            newest_gpus: Vec::new(),
            limits_seen: Vec::new(),
            most_cpu_mw: None,
            guard: guard::Guard::new(),
            hold: hold::Hold::new(),
            drain,
            last_sag: None,
            battery_aside: None,
            battery_set_aside: None,
            read_again_at_steady_ms: 0,
        };
        Self { op: Mutex::new(()), mem: Mutex::new(mem), steady: Mutex::new(Arc::new(steady_now_ms)) }
    }

    /// Now by the clock that never goes back, in milliseconds.
    pub(crate) fn steady_ms(&self) -> u64 {
        let clock = Arc::clone(&self.steady.lock().unwrap_or_else(PoisonError::into_inner));
        clock()
    }

    /// Gives the budget the clock that never goes back, in place of
    /// [`steady_now_ms`]. For tests.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn use_steady_clock(&self, clock: SteadyClock) {
        *self.steady.lock().unwrap_or_else(PoisonError::into_inner) = clock;
    }

    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for the operation in progress, if any, and holds the next;
    /// with it, `ctx` with the figures that may have changed meanwhile read
    /// again ([`Ctx::renewed`]).
    fn begin<'a>(&self, ctx: &Ctx<'a>) -> (Op<'_>, Ctx<'a>) {
        let held = self.op.lock().unwrap_or_else(PoisonError::into_inner);
        (Op { _held: held }, ctx.renewed(self.steady_ms()))
    }

    /// The state as clients see it, from memory: reads no GPU, no file and
    /// no power plan, so that it can be asked with the operation held, and
    /// at a stop that abandons its threads.
    pub(crate) fn state(&self, ctx: &Ctx<'_>) -> BudgetState {
        let mem = self.mem();
        let file = mem.file.as_ref().ok();
        let enabled = file.is_some_and(|file| file.enabled);
        let limit = file.and_then(|file| total_draw_limit_in_use(ctx.rating_mw, file.total_draw_limit_mw));
        let reserve = file.and_then(|file| file.reserve);
        let measured = match (limit, reserve) {
            (Some(limit), Some(reserve)) => Some(measured_of(&mem, &ctx.gpu_ids, reserve.mw, limit)),
            _ => None,
        };
        let battery = mem.newest.map(|sample| sample.battery_present);
        let missing = file.map(|file| switch::missing_of(ctx.rating_mw, file, battery)).unwrap_or_default();
        BudgetState {
            enabled,
            adapter_rating_mw: ctx.rating_mw,
            total_draw_limit_mw: file.and_then(|file| file.total_draw_limit_mw),
            limit_in_use_mw: limit,
            reserve,
            measured,
            missing,
            calibration: mem.run.as_ref().map(|running| running.run.view()),
            last_calibration: file.and_then(|file| file.last_calibration.clone()),
            guard: guard_state(ctx, &mem, enabled),
            file_unread: mem.file.as_ref().err().map(|why| unread_sentence(why)),
        }
    }

    /// What the override's adapter warning needs of the budget's numbers,
    /// from memory: the user's own limit, the reserve, and the most the CPU
    /// package has drawn since the service started. With a numbers' file
    /// that cannot be read, neither of the first two. Reads nothing.
    pub(crate) fn fit_figures(&self) -> FitFigures {
        let mem = self.mem();
        let file = mem.file.as_ref().ok();
        FitFigures {
            own_limit_mw: file.and_then(|file| file.total_draw_limit_mw),
            reserve_mw: file.and_then(|file| file.reserve).map(|reserve| reserve.mw),
            cpu_most_mw: mem.most_cpu_mw,
        }
    }

    /// The note that a setting aside is owed, when one is: since a proof
    /// came with every group held at its floor, and until a try leaves
    /// nothing raised applied. The engine asks after every pass of the
    /// sampler and hands it to the safeguard. Reads nothing.
    pub(crate) fn battery_owed(&self) -> Option<BatteryOwed> {
        self.mem().battery_aside.clone()
    }

    /// Notes that a setting aside is owed for what the guard saw, `seen`.
    /// A note that is owed already stays as it is.
    pub(crate) fn owe_battery_aside(&self, seen: String) {
        let mut mem = self.mem();
        if mem.battery_aside.is_none() {
            mem.battery_aside = Some(BatteryOwed { seen, tried: false, said: Vec::new(), recorded: false });
        }
    }

    /// What a try of the note came to: with nothing owed any more the note
    /// is gone; else it is marked tried and keeps the causes of `causes`
    /// among those already logged. `aside` are the GPUs whose raised limit
    /// the try set aside: the state's record of the newest setting aside
    /// follows, and the state is published when that changed it. The note
    /// keeps at most [`MOST_CAUSES_SAID`] causes; what it did not keep, and
    /// whether this try filled it, is returned.
    pub(crate) fn battery_tried(&self, ctx: &Ctx<'_>, owed: bool, causes: &[String], aside: &[GpuId]) -> CausesKept {
        let mut kept = CausesKept::default();
        let changed = {
            let mut mem = self.mem();
            let Some(mut note) = mem.battery_aside.take() else { return kept };
            let before = mem.battery_set_aside.clone();
            match mem.battery_set_aside.as_mut() {
                Some(record) if note.recorded => {
                    for gpu in aside {
                        if !record.gpus.contains(gpu) {
                            record.gpus.push(gpu.clone());
                        }
                    }
                    record.put_back = !owed;
                }
                _ if !aside.is_empty() => {
                    mem.battery_set_aside = Some(gt_core::guard::BatteryAside {
                        at_unix_s: ctx.now_ms / 1_000,
                        gpus: aside.to_vec(),
                        put_back: !owed,
                    });
                    note.recorded = true;
                }
                _ => {}
            }
            if owed {
                note.tried = true;
                for cause in causes {
                    if note.said.contains(cause) {
                        continue;
                    }
                    if note.said.len() < MOST_CAUSES_SAID {
                        note.said.push(cause.clone());
                        kept.filled |= note.said.len() == MOST_CAUSES_SAID;
                    } else {
                        kept.refused.push(cause.clone());
                    }
                }
                mem.battery_aside = Some(note);
            }
            before != mem.battery_set_aside
        };
        if changed {
            let _ = self.publish(ctx);
        }
        kept
    }

    /// Publishes the state as it is now to the engine's listeners.
    fn publish(&self, ctx: &Ctx<'_>) -> BudgetState {
        let state = self.state(ctx);
        ctx.cap.home.events.publish_budget(&state);
        state
    }

    /// Writes `next` to the file and memory; why it could not be written.
    fn save_file(&self, ctx: &Ctx<'_>, next: BudgetFile) -> Result<(), String> {
        let Some((dir, trust)) = ctx.folder() else {
            return Err("this engine has no data folder it writes".to_owned());
        };
        file::save(dir, trust, &next).map_err(|why| why.to_string())?;
        self.mem().file = Ok(next);
        Ok(())
    }

    /// Whether the numbers' file could not be read, so that the budget is
    /// not known to be on or off: its tick then reads it again.
    pub(crate) fn unread(&self) -> bool {
        self.mem().file.is_err()
    }

    /// Whether a calibration is under way.
    pub(crate) fn under_way(&self) -> bool {
        self.mem().run.is_some()
    }

    /// The step of the calibration under way, if any. One look at memory:
    /// it cannot reach a backend.
    pub(crate) fn running_step(&self) -> Option<gt_core::budget::CalibrationStep> {
        self.mem().run.as_ref().map(|running| running.run.step())
    }

    /// Whether the budget is switched on, from memory.
    pub(crate) fn enabled(&self) -> bool {
        self.mem().file.as_ref().is_ok_and(|file| file.enabled)
    }

    /// Whether the guard holds the CPU now, from memory.
    pub(crate) fn holding(&self) -> bool {
        self.mem().hold.active()
    }
}

/// The budget's numbers the override's adapter warning is worked out from,
/// in milliwatts ([`Budget::fit_figures`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FitFigures {
    /// The user's own total draw limit, where one is set.
    pub own_limit_mw: Option<u32>,
    /// The system reserve, once one is stored.
    pub reserve_mw: Option<u32>,
    /// The most the CPU package has drawn since the service started.
    pub cpu_most_mw: Option<u32>,
}

/// Why the numbers' file could not be read, as the state says it
/// ([`BudgetState::file_unread`]), from the reason the read gave. Pure.
fn unread_sentence(why: &str) -> String {
    format!("the budget's numbers' file, {BUDGET_FILE}, could not be read: {why}")
}

/// Each GPU of `ids` as the newest pass counts it: its draw, and the limit
/// in force its own samples last showed. From memory.
fn counted_gpus(mem: &Mem, ids: &[GpuId]) -> Vec<GpuCount> {
    ids.iter()
        .map(|gpu| {
            let draw = mem.newest_gpus.iter().find(|(id, _)| id == gpu).map(|(_, draw)| *draw);
            let seen = mem.limits_seen.iter().find(|(id, _)| id == gpu).map(|(_, mw)| *mw);
            GpuCount {
                gpu: gpu.clone(),
                draw_mw: draw.and_then(|draw| draw.draw_mw),
                limit_mw: draw.and_then(|draw| draw.limit_mw).or(seen),
            }
        })
        .collect()
}

/// The measured total of the newest pass, against `limit_mw`. From memory.
fn measured_of(mem: &Mem, ids: &[GpuId], reserve_mw: u32, limit_mw: u32) -> MeasuredTotal {
    let cpu = mem.newest.and_then(|sample| sample.cpu_package_power_mw);
    measured_total(cpu, &counted_gpus(mem, ids), reserve_mw, limit_mw)
}

/// The drain guard as clients see it, from memory: off with the budget,
/// not watching during a calibration, the hold's phase while it holds,
/// else as its newest reading said (before its first, as the newest sample
/// would make it). The end of a settling, and when a hold rises, are shown
/// as Unix time now plus what is left by the steady clock.
fn guard_state(ctx: &Ctx<'_>, mem: &Mem, enabled: bool) -> GuardState {
    let settling = mem.guard.settling_until_unix_s(ctx.steady_ms, ctx.now_ms);
    let (status, reason) = if !enabled {
        (GuardStatus::Off, None)
    } else if mem.run.is_some() {
        (GuardStatus::CannotWatch, Some(guard::CALIBRATION.to_owned()))
    } else if let Some(status) = mem.hold.status() {
        (status, None)
    } else {
        match mem.guard.status() {
            Some((GuardStatus::Watching, _)) if settling.is_some() => (GuardStatus::Settling, None),
            Some(said) => said,
            None => match &mem.newest {
                Some(s) => guard::watch_status(s.on_ac, s.battery_present, s.discharging, s.battery_voltage_mv),
                None => (GuardStatus::Watching, None),
            },
        }
    };
    GuardState {
        status,
        reason,
        hold: mem.hold.view(ctx.steady_ms, ctx.now_ms).filter(|_| enabled),
        last_drain: mem.drain.clone(),
        last_sag: mem.last_sag,
        settling_until_unix_s: settling.filter(|_| status == GuardStatus::Settling),
        battery_aside: mem.battery_set_aside.clone(),
    }
}

#[cfg(test)]
mod tests;

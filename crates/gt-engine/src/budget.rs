//! The adapter power budget's two numbers from the machine itself, and
//! their calibration (`docs/ARCHITECTURE.md`, "The calibration").
//!
//! - *The numbers' file* ([`file`]): the system reserve, the CPU minimum and
//!   how the newest calibration ended, in `budget.json` in the data folder.
//!   An engine with no data folder it writes stores nothing.
//! - *A calibration* is run by the engine, one at a time, driven by the
//!   sampler's passes: the service hands the engine every sample
//!   ([`crate::Engine::calibration_sample`]), and each system sample, with
//!   the GPU samples of the same pass, is one second's readings for the
//!   pure state machine in [`run`]. The CPU minimum (on mains) measures the
//!   CPU's curve: it sets the cap on the processor's frequency to its floor
//!   **before** the load starts, **through the engine's own cap control**
//!   ([`crate::cpu_cap`]: journal first, which **writes the power plan**),
//!   keeps every core busy and raises the cap step by step, a point at a
//!   time; the reserve (on battery) reads forty-five seconds idle and
//!   forty-five with every core busy. It ends by itself, load stopped before
//!   the cap is cleared, when the curve is done, when the power state
//!   changes under it, when a GPU wakes up, when a reading it needs is
//!   missing for ten seconds, when it is cancelled and when the service
//!   stops. Every end writes an outcome with its sentence; only a run that
//!   is judged good stores a number.
//! - *The load* ([`load`]) is reached through a seam, so that no test makes
//!   any; the clock and the readings are given by whoever drives it.
//! - *The clamp* ("The clamp, second design: a standing cap"): with the
//!   budget switched on ([`switch`]), the cap stands where the curve
//!   ([`curve`]) holds the CPU to its share, and the same passes feed the
//!   pure governor ([`governor`]), which only trims; its moves go
//!   through the engine's own cap control with the account
//!   [`BUDGET_ACCOUNT`], journal first, and so **write the power plan**
//!   ([`clamp`]).
//! - *The drain guard* ("The guard's rule, in numbers"): the same passes,
//!   while no calibration is under way, feed the pure rule ([`guard`])
//!   first. A sag of the battery's voltage puts a ceiling on the governor's
//!   cap for as long as it lasts and a minute more; a proof that the battery
//!   helps on mains stores a **learned limit** in the numbers' file, and the
//!   total draw limit in use (the allowance, the share, the standing cap)
//!   is the lower of it and the user's own limit or the rating, at once.
//!   Nothing is ever raised by it; the learned limit is forgotten only by a
//!   client, or when a new adapter rating is stored (`drain`).
//!
//! The state belongs to the data folder, not to one engine: it hangs on the
//! shared tuning state, so that an engine that replaces another goes on
//! with a calibration under way.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use gt_core::budget::{BudgetState, ClampState, LimitRefusal, ResultRefusal};
use gt_core::guard::{GuardState, GuardStatus};
use gt_core::{GpuId, SystemSample};
use gt_platform::secure_dir::Trust;

use crate::cpu_cap::CpuCap;
use crate::tuning::store::TuningStoreError;

mod clamp;
pub mod curve;
mod drain;
pub mod file;
pub mod governor;
pub mod guard;
pub mod kernel;
pub mod load;
mod ops;
mod record;
mod reserve;
pub mod run;
mod switch;

pub use clamp::{BUDGET_ACCOUNT, LIMITS_REFRESH_MS};
pub use file::{BudgetFile, BUDGET_FILE};
pub use kernel::LoadWork;
pub use load::{CalibrationLoad, ThreadLoad};

/// Why nothing is calibrated in Safe Mode.
pub const CALIBRATION_SAFE_MODE: &str =
    "Windows is running in Safe Mode, where GPUTuner changes nothing, so nothing is calibrated";
/// Why an engine that was given no load calibrates nothing.
pub const NO_LOAD: &str =
    "this engine was given no load to make, so it calibrates nothing; the installed service does";

/// Why a calibration was not started, or a reserve not stored. The texts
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
    /// It cannot be done here: no energy meter, the cap unavailable, Safe
    /// Mode, no data folder this engine writes, no load, or a numbers' file
    /// that cannot be read.
    #[error("{0}")]
    NotAvailable(String),
    /// A cap of this app's applied by hand is in force: clear it first.
    #[error("{0}")]
    CapApplied(String),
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

/// What memory holds.
struct Mem {
    /// The numbers' file, or why it could not be read (and then nothing is
    /// stored until it can).
    file: Result<BudgetFile, String>,
    run: Option<Running>,
    /// The GPUs of the pass under way, gathered until its system sample
    /// arrives.
    gpus: Vec<(GpuId, governor::GpuDraw)>,
    /// The newest system sample handed over.
    newest: Option<SystemSample>,
    /// The GPUs of the newest pass.
    newest_gpus: Vec<(GpuId, governor::GpuDraw)>,
    /// The GPUs' highest limits as read last.
    limits: Option<Limits>,
    /// How many reads of the GPUs' limits have begun ([`Budget::fetch`]).
    limits_asked: u64,
    /// The clamp's governor; a new one whenever the budget is switched on
    /// or off, and for every new process.
    governor: governor::Governor,
    /// Whether the start of this process has said how the clamp starts.
    announced: bool,
    /// The drain guard's rule; a new one whenever the budget is switched on
    /// or off, and for every new process.
    guard: guard::Guard,
    /// The ceiling the guard's trim holds the cap under, while it trims.
    guard_ceiling: Option<u32>,
    /// Whether the guard wanted a trim at the newest pass.
    guard_trimming: bool,
    /// The newest sag since the service started.
    last_sag: Option<gt_core::guard::Sag>,
    /// The newest proof not learned from since the service started.
    not_learned: Option<gt_core::guard::NotLearned>,
    /// The note that a setting aside is owed: what the guard saw when a
    /// proof came with the cap at its floor, the safeguard's sign to set a
    /// GPU's limit above the factory maximum aside. It stays until a try
    /// leaves nothing raised applied ([`Budget::battery_tried`]).
    battery_aside: Option<BatteryOwed>,
    /// The newest setting aside the safeguard made for a proof of the
    /// guard's, since the service started, as clients see it.
    battery_set_aside: Option<gt_core::guard::BatteryAside>,
    /// When a numbers' file that could not be read is next read again, by
    /// the steady clock.
    read_again_at_steady_ms: u64,
    /// While the budget is off: what the clamp's figures would hold if it
    /// were switched on, as the clients were last told it (or as the first
    /// pass after the start found it), so that a pass tells them a change
    /// of it once ([`Budget::off_pass`]).
    off_told: Option<ClampState>,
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

/// Every GPU's limits as read at `at_steady_ms` of the steady clock, by the
/// read that drew `ticket` ([`Budget::fetch`]): a read that began earlier
/// never replaces one that began later.
#[derive(Clone)]
struct Limits {
    at_steady_ms: u64,
    ticket: u64,
    each: Vec<GpuLimit>,
}

/// Why a GPU's highest limit is not known when it rests and has not been
/// read since the service started: it is not woken to be read.
pub(crate) const RESTING_UNREAD: &str =
    "it rests, as Windows has let it, and has not been read since the service started; it is not woken to be read";

/// Why the GPUs' highest limits are not known before their first read.
pub(crate) const NOT_READ_YET: &str = "the GPUs' power limits have not been read yet";

/// What one read of the GPUs' limits came to for one GPU
/// ([`HighestLimits::highest_limits`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LimitRead {
    /// It was read.
    Read(GpuLimit),
    /// It rests ("The idle GPU"), so it was not read: what was read of it
    /// last stands.
    Resting(GpuId),
}

/// A read of the GPUs' limits made before the operation was taken, to be
/// stored under it ([`Budget::keep`]).
pub(crate) struct Fetched {
    ticket: u64,
    at_steady_ms: u64,
    read: Vec<LimitRead>,
}

/// One GPU's power limit as the budget needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GpuLimit {
    /// The GPU.
    pub gpu: GpuId,
    /// The top of its power limit's range, in milliwatts, or why it is not
    /// known.
    pub highest: Result<u32, String>,
    /// Its power limit in force, in milliwatts, when known.
    pub in_force: Option<u32>,
}

/// Where the GPUs' limits come from: the top of each GPU's power limit's
/// range, as the engine works it out for its controls (the factory maximum,
/// or the ceiling while an override's ceiling is in force), and the limit in
/// force, from the same read. A trait so that the budget does not reach
/// into the engine. Only reads; **each read is a vendor call**, so it is
/// never made with the budget's operation held ([`Budget::fetch`]).
pub(crate) trait HighestLimits {
    /// Every GPU with its limits. A GPU that the idle GPU's rule says rests
    /// is not read ([`LimitRead::Resting`]) unless `wake`: what a client's
    /// request made on purpose asks.
    fn highest_limits(&self, wake: bool) -> Vec<LimitRead>;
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

thread_local! {
    /// How many budget operations this thread holds: a read of the GPUs'
    /// limits is never made while it holds one.
    static HOLDING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether this thread holds a budget's operation.
fn holding_op() -> bool {
    HOLDING.with(|holding| holding.get() > 0)
}

/// The budget's operation, held ([`Budget::begin`]).
pub(crate) struct Op<'a> {
    _held: MutexGuard<'a, ()>,
}

impl Drop for Op<'_> {
    fn drop(&mut self) {
        HOLDING.with(|holding| holding.set(holding.get().saturating_sub(1)));
    }
}

/// The budget's numbers and calibration of one data folder, shared by every
/// engine of the process that uses that folder.
pub(crate) struct Budget {
    /// One start, pass, cancel, stop or change of the reserve at a time.
    op: Mutex<()>,
    mem: Mutex<Mem>,
    /// The clock that never goes back, which a calibration takes its
    /// lengths from: [`steady_now_ms`], unless a test gives its own. It
    /// belongs here, beside the run, because a run outlives the engine that
    /// started it.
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
    /// The cap on the processor's frequency of the same folder.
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
    /// ([`Budget::steady_ms`]): every length of a calibration, of the
    /// governor, of the drain guard and of the clamp is taken from it. It
    /// begins anew in every process, so nothing counted by it is stored.
    pub steady_ms: u64,
    /// The adapter rating from the machine's settings.
    pub rating_mw: Option<u32>,
    /// How many GPUs the engine samples.
    pub gpu_count: usize,
    /// Where the GPUs' highest limits are read.
    pub limits: &'a dyn HighestLimits,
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
            gpu_count: self.gpu_count,
            limits: self.limits,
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
        let mem = Mem {
            file,
            run: None,
            gpus: Vec::new(),
            newest: None,
            newest_gpus: Vec::new(),
            limits: None,
            limits_asked: 0,
            governor: governor::Governor::new(),
            announced: false,
            guard: guard::Guard::new(),
            guard_ceiling: None,
            guard_trimming: false,
            last_sag: None,
            not_learned: None,
            battery_aside: None,
            battery_set_aside: None,
            read_again_at_steady_ms: 0,
            off_told: None,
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
    /// again ([`Ctx::renewed`]): the clocks, the rating and the meter, so
    /// that a request queued behind another decides on them as they are
    /// once it holds the operation. No vendor call is made while it is held
    /// ([`Budget::fetch`]).
    fn begin<'a>(&self, ctx: &Ctx<'a>) -> (Op<'_>, Ctx<'a>) {
        let held = self.op.lock().unwrap_or_else(PoisonError::into_inner);
        HOLDING.with(|holding| holding.set(holding.get().saturating_add(1)));
        (Op { _held: held }, ctx.renewed(self.steady_ms()))
    }

    /// The state as clients see it, from memory: reads no GPU, no file and
    /// no power plan, so that it can be asked with the operation held, and
    /// at a stop that abandons its threads.
    ///
    /// While the budget is off, the clamp says what would hold if it were
    /// switched on now ([`clamp::would_hold`]), from the GPUs' limits as
    /// they were read last ([`Budget::state_read`] reads them first, for a
    /// client's `get_budget`).
    pub(crate) fn state(&self, ctx: &Ctx<'_>) -> BudgetState {
        let mem = self.mem();
        let file = mem.file.as_ref().ok();
        let enabled = file.is_some_and(|file| file.enabled);
        let clamp = match file {
            Some(file) if enabled => clamp::view(&mem.governor, clamp::allowance(file, ctx.rating_mw)),
            Some(file) => clamp::would_hold(file, ctx.rating_mw, &known_limits(&mem, ctx.gpu_count)),
            None => ClampState::off(),
        };
        let in_use = file.map(|file| curve::in_use(&file.cpu_curve, &file.curve_draw_seen_mw));
        let rise_end = in_use.as_deref().and_then(gt_core::budget::curve_rise_end_mhz);
        let seen = file.and_then(|file| file.floor_draw_seen_mw);
        BudgetState {
            enabled,
            adapter_rating_mw: ctx.rating_mw,
            total_draw_limit_mw: file.and_then(|file| file.total_draw_limit_mw),
            floor_draw_seen_mw: higher(seen, mem.governor.floor_seen_mw()),
            clamp,
            reserve: file.and_then(|file| file.reserve),
            cpu_minimum: file.and_then(|file| file.cpu_minimum),
            cpu_curve: file.map(|file| file.cpu_curve.clone()).unwrap_or_default(),
            curve_margin_percent: gt_core::budget::CURVE_MARGIN_PERCENT,
            curve_rise_end_mhz: rise_end,
            calibration: mem.run.as_ref().map(|running| running.run.view()),
            last_calibration: file.and_then(|file| file.last_calibration.clone()),
            limit_in_use_mw: file.and_then(|file| clamp::limit_in_use(file, ctx.rating_mw)),
            guard: self.guard_state(ctx, &mem, enabled),
            file_unread: mem.file.as_ref().err().map(|why| unread_sentence(why)),
        }
    }

    /// The drain guard as clients see it, from memory: off with the budget,
    /// not watching during a calibration, else as its newest reading said
    /// (before its first, as the newest sample would make it). The end of a
    /// settling is shown as Unix time now plus what is left of it by the
    /// steady clock.
    fn guard_state(&self, ctx: &Ctx<'_>, mem: &Mem, enabled: bool) -> GuardState {
        let (status, reason) = if !enabled {
            (GuardStatus::Off, None)
        } else if mem.run.is_some() {
            (GuardStatus::NotWatching, Some(guard::CALIBRATION.to_owned()))
        } else {
            mem.guard.status().unwrap_or_else(|| match &mem.newest {
                Some(s) => guard::watch_status(s.on_ac, s.battery_present, s.discharging, s.battery_voltage_mv),
                None => (GuardStatus::Watching, None),
            })
        };
        // Settling only where the status is the guard's own reading's.
        let own = enabled && mem.run.is_none();
        GuardState {
            status,
            reason,
            learned: mem.file.as_ref().ok().and_then(|file| file.learned),
            last_sag: mem.last_sag,
            not_learned: mem.not_learned,
            settling_until_unix_s: mem.guard.settling_until_unix_s(ctx.steady_ms, ctx.now_ms).filter(|_| own),
            battery_aside: mem.battery_set_aside.clone(),
        }
    }

    /// What the override's adapter warning needs of the budget's numbers,
    /// from memory: the user's own limit, the learned one, the reserve, and
    /// the CPU's floor draw (the higher of the measured CPU minimum and the
    /// highest package draw seen with the cap at its floor, stored or of
    /// this run). With a numbers' file that cannot be read, none of them.
    /// Reads nothing.
    pub(crate) fn fit_figures(&self) -> FitFigures {
        let mem = self.mem();
        let file = mem.file.as_ref().ok();
        let seen = higher(file.and_then(|file| file.floor_draw_seen_mw), mem.governor.floor_seen_mw());
        let minimum = file.and_then(|file| file.cpu_minimum).map(|minimum| minimum.mw);
        FitFigures {
            enabled: file.is_some_and(|file| file.enabled),
            own_limit_mw: file.and_then(|file| file.total_draw_limit_mw),
            learned_limit_mw: file.and_then(|file| file.learned).map(|learned| learned.mw),
            reserve_mw: file.and_then(|file| file.reserve).map(|reserve| reserve.mw),
            cpu_floor_mw: gt_core::budget::cpu_floor_draw_mw(minimum, seen),
        }
    }

    /// The note that a setting aside is owed, when one is: since a proof
    /// came with the cap at its floor, and until a try leaves nothing raised
    /// applied. The engine asks after every pass of the sampler and hands
    /// it to the safeguard, which sets a limit above the factory maximum
    /// aside where one is applied. Reads nothing.
    pub(crate) fn battery_owed(&self) -> Option<BatteryOwed> {
        self.mem().battery_aside.clone()
    }

    /// Notes that a setting aside is owed for what the guard saw, `seen`.
    /// A note that is owed already stays as it is: the new proof asks for
    /// what it asks for already.
    pub(crate) fn owe_battery_aside(&self, seen: String) {
        let mut mem = self.mem();
        if mem.battery_aside.is_none() {
            mem.battery_aside =
                Some(BatteryOwed { seen, tried: false, said: Vec::new(), recorded: false });
        }
    }

    /// What a try of the note came to: with nothing owed any more the note
    /// is gone; else it is marked tried and keeps the causes of `causes`
    /// among those already logged. `aside` are the GPUs whose raised limit
    /// the try set aside (a first try, or a later one that put it back):
    /// the state's record of the newest setting aside follows, and the
    /// state is published when that changed it. The note keeps at most
    /// [`MOST_CAUSES_SAID`] causes; what it did not keep, and whether this
    /// try filled it, is returned, so that the caller logs no line for a
    /// cause it did not keep.
    pub(crate) fn battery_tried(&self, ctx: &Ctx<'_>, owed: bool, causes: &[String], aside: &[GpuId]) -> CausesKept {
        let mut kept = CausesKept::default();
        let changed = {
            let mut mem = self.mem();
            let Some(mut note) = mem.battery_aside.take() else { return kept };
            let before = mem.battery_set_aside.clone();
            match mem.battery_set_aside.as_mut() {
                // A later try of the same note: what it put back joins the
                // record, which is put back once nothing is owed.
                Some(record) if note.recorded => {
                    for gpu in aside {
                        if !record.gpus.contains(gpu) {
                            record.gpus.push(gpu.clone());
                        }
                    }
                    record.put_back = !owed;
                }
                // The note's first setting aside is a new record.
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
        // What the clients were told the budget would hold while it is off,
        // for the passes that tell a change of it ([`Budget::off_pass`]).
        self.mem().off_told = (!state.enabled).then(|| state.clamp.clone());
        ctx.cap.home.events.publish_budget(&state);
        state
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

    /// The state for a client's `get_budget`: with the budget off and an
    /// allowance, the GPUs' limits are read first (before anything is
    /// locked, and not those of a GPU that rests: an open window asks every
    /// few seconds, which is not a request to wake a GPU), then
    /// [`Budget::state`].
    pub(crate) fn state_read(&self, ctx: &Ctx<'_>) -> BudgetState {
        let wanted = {
            let mem = self.mem();
            let off = mem.file.as_ref().ok().filter(|file| !file.enabled);
            off.is_some_and(|file| clamp::allowance(file, ctx.rating_mw).is_ok())
        };
        if wanted {
            let fetched = self.fetch(ctx, false);
            self.keep(fetched);
        }
        self.state(ctx)
    }

    /// Whether the budget is switched on, from memory.
    pub(crate) fn enabled(&self) -> bool {
        self.mem().file.as_ref().is_ok_and(|file| file.enabled)
    }
}

/// The budget's numbers the override's adapter warning is worked out from,
/// in milliwatts ([`Budget::fit_figures`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FitFigures {
    /// Whether the budget is switched on.
    pub enabled: bool,
    /// The user's own total draw limit, where one is set.
    pub own_limit_mw: Option<u32>,
    /// The limit the drain guard learned, if any.
    pub learned_limit_mw: Option<u32>,
    /// The system reserve, once one is stored.
    pub reserve_mw: Option<u32>,
    /// The CPU's floor draw, once it is measured or was seen.
    pub cpu_floor_mw: Option<u32>,
}

/// Why the numbers' file could not be read, as the state says it
/// ([`BudgetState::file_unread`]), from the reason the read gave. Pure.
fn unread_sentence(why: &str) -> String {
    format!("the budget's numbers' file, {BUDGET_FILE}, could not be read: {why}")
}

/// The GPUs' limits as memory holds them: as read last, or, before the
/// first read, nothing for an engine with no GPU and why they are not known
/// for one with GPUs. Reads nothing.
fn known_limits(mem: &Mem, gpu_count: usize) -> Result<Vec<GpuLimit>, String> {
    match &mem.limits {
        Some(known) => Ok(known.each.clone()),
        None if gpu_count == 0 => Ok(Vec::new()),
        None => Err(NOT_READ_YET.to_owned()),
    }
}

/// The higher of two figures that may be missing. Pure.
fn higher(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests;

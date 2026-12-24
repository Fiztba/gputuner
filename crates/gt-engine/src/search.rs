//! The auto-tuner's search, as the service runs it ("Milestone 6: the
//! auto-tuner" in `docs/ARCHITECTURE.md`).
//!
//! A search is a row of steps. For each the service puts a value in force
//! and begins a test of it ([`crate::validation`]); a client runs the load
//! and says how it ended; the service judges and decides what is next.
//!
//! - [`rules`]: which value is next, and when it ends. Pure.
//! - [`quiet`]: the limits that go with a raised curve when the gain is to be
//!   spent on less power. Pure.
//! - [`file`]: `search.json`, written before each value is.
//! - `steps`: putting a step in force, taking what its test came to, and
//!   the end: the profile, or what was applied before.
//! - this file: the search in memory, and what clients see of it.
//!
//! **A reset of the graphics driver is an ordinary event of a search.** The
//! value it happened at has failed; the vendor's libraries are opened anew
//! at once ([`Searches::wants_driver_anew`]); then everything is put back,
//! read back, and the search goes on below. If the driver does not answer
//! within [`ANSWERS_WITHIN_MS`], the search ends.
//!
//! The search hangs on the tuning state of the data folder, so it goes on in
//! the engine that replaces another.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::search::{
    SearchFault, SearchGoal, SearchLeft, SearchOutcome, SearchResult, SearchRun, SearchStage, SearchState,
    SearchStep,
};
use gt_core::validation::TestResult;
use gt_core::{ControlId, GpuId};
use gt_platform::secure_dir::Trust;

use crate::tuning::store::TuningStoreError;
use crate::validation::silence::Silence;
use crate::validation::Moment;

pub mod file;
mod quiet;
mod rules;
mod steps;

use file::{Record, SearchFile};
pub(crate) use quiet::PowerRange;
use rules::{Course, Next};
pub(crate) use rules::Tune;
pub(crate) use steps::{Around, Asked};

/// How long the service waits, between two steps, for the client to ask for
/// the next. It asks at once.
const SILENT_AFTER_MS: u64 = 15_000;

/// How long the driver gets to answer again after a reset. Opening it anew
/// takes about ten seconds, and the client has to come back after it.
const ANSWERS_WITHIN_MS: u64 = 90_000;

/// Why a call about a search changed nothing. The texts are plain sentences
/// for the client.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// A search cannot begin now, or there is none (`not_available`).
    #[error("{0}")]
    NotAvailable(String),
    /// There is no GPU with this id (`invalid_params`).
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(GpuId),
    /// The number is not that of the search under way, nor of the last one
    /// (`not_found`).
    #[error("there is no search with the number {0}")]
    NoSuchSearch(u64),
    /// The record could not be written, so the search did not begin.
    #[error("the search did not begin, because its record could not be stored: {0}")]
    Store(TuningStoreError),
}

/// What a change came to: the state afterwards, and lines for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchChange {
    /// The state, as `get_search` gives it.
    pub state: SearchState,
    /// Lines for the service log.
    pub lines: Vec<String>,
}

/// The wait for the graphics driver after a reset.
#[derive(Debug, Clone, Copy)]
struct Waits {
    since: Moment,
    /// Whether the vendor's libraries have been opened anew.
    opened: bool,
}

/// A search under way.
struct Live {
    id: u64,
    record: Record,
    load_version: String,
    began: Moment,
    /// Since the client last said something of the search, between two steps.
    silence: Silence,
    /// The number of the step's test, while it runs.
    test: Option<u64>,
    /// The tune in force, with everything beside it; `None` when that is not
    /// certain.
    in_force: Option<Tune>,
    /// What was found gone since the step's values were written, and whether
    /// a reset of the driver took it.
    lost: Option<(String, bool)>,
    waits: Option<Waits>,
    /// The power limit the GPU had of its own when it began, in milliwatts:
    /// a reset of the driver lowers it.
    own_limit_mw: Option<i64>,
    /// Since when the GPU has not been there: its adapter restarts, or is
    /// gone.
    away: Option<Moment>,
    /// Whether a write that was no value's has failed before.
    failed_before: bool,
    /// Whether anything has been written yet.
    touched: bool,
    /// Whether the client's word is not awaited: it was told to stop.
    stopping: bool,
    /// Whether somebody put back or replaced what the search applied.
    taken_away: bool,
    /// What the search is to end as, once the driver answers.
    ending: Option<(SearchOutcome, String)>,
    /// What the proof and the comparison came to; while limits are fitted, the
    /// comparison of the best.
    proof: Option<TestResult>,
    compared: Option<TestResult>,
    /// How it can be gone on with when the user stops it now: below the last
    /// value it tried.
    left: Option<Course>,
}

struct Mem {
    file: Result<SearchFile, String>,
    run: Option<Live>,
    /// The last search that ended in this process, for a client that asks
    /// for the next step after the service has ended it.
    ended: Option<(u64, SearchResult)>,
    /// Lines the log has not had yet.
    unsaid: Vec<String>,
}

/// The searches of one data folder.
pub(crate) struct Searches {
    mem: Mutex<Mem>,
}

impl Searches {
    /// Reads the record from `store`, when there is one. Read-only.
    pub(crate) fn load(store: Option<&(PathBuf, Trust)>) -> Self {
        let file = match store {
            Some((dir, trust)) => file::load(dir, trust).map_err(|error| error.to_string()),
            None => Ok(SearchFile::default()),
        };
        Self { mem: Mutex::new(Mem { file, run: None, ended: None, unsaid: Vec::new() }) }
    }

    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(&self, look: impl FnOnce(&mut Live) -> T) -> Option<T> {
        self.mem().run.as_mut().map(look)
    }

    /// Whether a search is under way. From memory.
    pub(crate) fn under_way(&self) -> bool {
        self.mem().run.is_some()
    }

    /// Whether the log has not had every line yet. From memory.
    pub(crate) fn has_lines(&self) -> bool {
        !self.mem().unsaid.is_empty()
    }

    /// The GPU a search is under way on. From memory.
    pub(crate) fn gpu(&self) -> Option<GpuId> {
        self.with(|live| live.record.gpu.clone())
    }

    /// Whether a search holds `gpu`. From memory.
    pub(crate) fn holds(&self, gpu: &GpuId) -> bool {
        self.with(|live| &live.record.gpu == gpu) == Some(true)
    }

    /// Whether it was a reset of the driver that took `lost` from the search
    /// under way: a clock it tries is among it. The memory clock beside a
    /// curve that is still there is another program's doing.
    pub(crate) fn blames_a_reset(&self, lost: &[ControlId]) -> bool {
        let of_memory = self.with(|live| live.record.goal == SearchGoal::Memory) == Some(true);
        lost.contains(&ControlId::VfCurve) || (of_memory && lost.contains(&ControlId::MemClockOffset))
    }

    /// Whether the values of a search on `gpu` are known to be gone or not
    /// certain, so that nothing is to be read into what the GPU holds.
    pub(crate) fn is_uncertain(&self, gpu: &GpuId) -> bool {
        self.with(|live| &live.record.gpu == gpu && live.in_force.is_none()) == Some(true)
    }

    /// Whether the record says that a run before this one searched on `gpu`:
    /// what it left applied is the search's to speak of.
    pub(crate) fn left_applied(&self, gpu: &GpuId) -> bool {
        let mem = self.mem();
        let record = mem.file.as_ref().ok().and_then(|file| file.under_way.as_ref());
        mem.run.is_none() && record.is_some_and(|record| &record.gpu == gpu)
    }

    /// Whether the vendor's libraries are to be opened anew for the search,
    /// at once. From memory.
    pub(crate) fn wants_driver_anew(&self) -> bool {
        self.with(|live| live.waits.is_some_and(|waits| !waits.opened)) == Some(true)
    }

    /// Whether the search waits for its client to run a test or ask for the
    /// next step, and the driver is not to be opened anew meanwhile.
    pub(crate) fn needs_driver_as_it_is(&self) -> bool {
        self.with(|live| live.waits.is_none()) == Some(true)
    }

    /// The search as clients see it. `step_left_s` is what is left of the
    /// step's test.
    fn state(&self, step_left_s: Option<u32>) -> SearchState {
        let mem = self.mem();
        let file = mem.file.as_ref().ok();
        let left = file.and_then(|file| file.left.as_ref()).map(|record| {
            let at = record.course.failures().last();
            SearchLeft {
                gpu: record.gpu.clone(),
                goal: record.goal,
                offset_khz: at.map_or(0, |failure| failure.offset_khz),
                stopped: at.is_some_and(|failure| failure.fault != SearchFault::WentDown),
            }
        });
        SearchState {
            run: mem.run.as_ref().map(|live| live.seen(step_left_s)),
            left,
            last: file.and_then(|file| file.last.clone()),
        }
    }
}

impl Live {
    fn seen(&self, step_left_s: Option<u32>) -> SearchRun {
        let course = &self.record.course;
        let (stage, tune) = match self.waits {
            Some(_) => (SearchStage::Recovering, Tune::default()),
            None => course.stage(),
        };
        let step_left_s = step_left_s.unwrap_or_else(|| course.next().about_s());
        SearchRun {
            id: self.id,
            gpu: self.record.gpu.clone(),
            goal: self.record.goal,
            stage,
            offset_khz: tune.clock_khz(),
            limit_uv: tune.limit_uv,
            power_limit_mw: tune.power_limit_mw,
            held_khz: course.held_khz(),
            memory_gain_hundredths: course.memory_gain(),
            failures: course.failures().to_vec(),
            started_at_unix_s: self.record.started_at_unix_s,
            left_s: course.left_s(step_left_s),
            stopping: self.stopping,
        }
    }

    /// Has it end as `outcome`, unless something else ended it before.
    fn end_as(&mut self, outcome: SearchOutcome, detail: impl Into<String>) {
        self.ending.get_or_insert_with(|| (outcome, detail.into()));
    }

    /// Notes at `now` that the driver was reset: nothing is certain, and it
    /// is to be opened anew.
    fn was_reset(&mut self, now: Moment) {
        self.in_force = None;
        self.waits = Some(Waits { since: now, opened: false });
    }

    /// Why it cannot go on, whatever its steps come to.
    fn stands_in_the_way(&mut self, now: Moment, on_battery: bool) -> Option<&'static str> {
        let silent_ms = self.silence.look(now);
        if now.slept_ms > self.began.slept_ms + 1000 {
            Some("the machine went to sleep")
        } else if on_battery {
            Some("the power adapter was unplugged")
        } else if self.test.is_none() && self.waits.is_none() && silent_ms >= SILENT_AFTER_MS {
            Some("the program that ran it was not heard of any more")
        } else {
            None
        }
    }
}

/// The step of a client that asks after the search has ended.
fn done(result: SearchResult) -> SearchStep {
    SearchStep::Done { result }
}

impl Next {
    /// About how long it takes, in seconds.
    fn about_s(&self) -> u32 {
        match self {
            Next::Settle(least, _) => *least,
            Next::Climb(_) => gt_core::validation::CHECK_SECONDS,
            Next::Prove(_) => rules::PROOF_SECONDS.0,
            Next::Fit(_) | Next::Compare(_) => rules::COMPARE_ABOUT_S,
            Next::End(..) => 0,
        }
    }
}

//! One calibration of the system reserve, second by second, as a pure
//! state machine: what each sampling pass's readings count towards, when
//! the load is to be started, when it is over, and what it came to. It
//! reads no clock and touches nothing: the time and the readings are given,
//! and what is to be done is returned ([`Step`]).
//!
//! Every time it is given is in milliseconds of a clock that never goes
//! back (the service's is [`std::time::Instant`]'s): every length of a run
//! is taken from it, so that a wall clock set back cannot hold the cores
//! busy. The Unix time of its start is given once
//! ([`Run::begun_at_unix`]); what is stored and shown in seconds since 1970
//! is that start plus the run's length. Whatever its steps think, a run
//! ends after [`Run::limit_s`] by that clock.

use gt_core::budget::{
    median, reserve_figure_mw, reserve_result, watts_text, CalibrationPhase, CalibrationRun,
    CalibrationStep, Reserve, ReserveOrigin, RESERVE_PHASE_SECONDS, RESERVE_SETTLE_SECONDS,
};

/// How long a reading the calibration needs may be missing before it ends
/// by itself, in milliseconds: ten seconds.
pub const MISSING_FOR_MS: u64 = 10_000;
/// The least number of figures each of the reserve's phases needs.
pub const RESERVE_MIN_FIGURES: usize = 10;
/// The least share of the logical processors' time that must be busy, on
/// average over the counted seconds while the load runs, for the load to be
/// one, in percent. Below it the load did not reach every processor and the
/// figure would be too low. This app's choice.
pub const LOAD_MIN_BUSY_PERCENT: u32 = 90;
/// How long a run may go on beyond the most its steps take
/// ([`Run::seconds`]) before it ends as failed, in seconds. This app's
/// choice.
pub const RUN_SPARE_SECONDS: u32 = 60;
/// How long the load runs beyond the run's own limit ([`Run::limit_s`])
/// before it stops by itself, in seconds, counted from the run's start by
/// the same clock. This app's choice: the run ends at its limit at the
/// first pass or look after it, and the looks come several times a second,
/// so a load still running ten seconds after the limit is one nobody is
/// watching; ten seconds is also how long a missing reading is borne
/// ([`MISSING_FOR_MS`]). Because it lies beyond the limit, it never ends a
/// run the looks would have let finish.
pub const LOAD_SPARE_SECONDS: u32 = 10;
/// The longest a run may go without a pass or a look, by the clock that
/// never goes back, and still be one measurement, in milliseconds: three
/// seconds. Longer, and it ends as not stored. This app's choice: the
/// service looks at a run five times a second and hands it a pass every
/// second, so three seconds is fifteen looks and three samples late, which
/// a busy machine does not make; and a figure taken after a gap the run did
/// not see, such as a sleep, would sit among those from before.
pub const UNWATCHED_MS: u64 = 3_000;

const fn ms(seconds: u32) -> u64 {
    seconds as u64 * 1_000
}

/// What one sampling pass read, as far as a calibration is concerned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// Whether the machine is on mains; `None` when that could not be read.
    pub on_ac: Option<bool>,
    /// The battery's rate in milliwatts, negative while it discharges.
    pub battery_rate_mw: Option<i32>,
    /// The CPU package's draw in milliwatts.
    pub cpu_mw: Option<u32>,
    /// The sum of the draw of every GPU that reported one, in milliwatts.
    pub gpus_mw: u32,
    /// True when a GPU's draw could not be read in this pass.
    pub gpu_unread: bool,
    /// How busy the logical processors were, in tenths of a percent of
    /// their time; `None` when it was not read.
    pub busy_permille: Option<u32>,
}

/// What a measurement came to, once it is judged good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Measured {
    /// The system reserve to store.
    Reserve(Reserve),
}

/// Why a calibration ended before its result was judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    /// A client cancelled it.
    Cancelled,
    /// The power adapter was plugged in (`true`) or pulled (`false`).
    PowerChanged {
        /// Whether the machine is on mains now.
        on_ac: bool,
    },
    /// A reading it needs was missing for ten seconds; which one.
    Missing(&'static str),
    /// The service stops; the words of the log for why ("for a stop of the
    /// service").
    Stopped(String),
    /// The load could not be started.
    LoadFailed(String),
    /// It ran for its whole limit ([`Run::limit_s`]) by the clock that
    /// never goes back, whatever its steps said.
    OverTime {
        /// The limit, in seconds.
        limit_s: u64,
    },
    /// Its load stopped by itself at its own deadline (the run's limit and
    /// [`LOAD_SPARE_SECONDS`]) before the run was looked at again: nothing
    /// was watching it.
    LoadStopped {
        /// How long the load ran, in whole seconds.
        after_s: u64,
    },
    /// No pass and no look came for longer than [`UNWATCHED_MS`]: the
    /// machine slept, or the service was held up.
    Unwatched {
        /// How long nothing came, in whole seconds.
        gap_s: u64,
    },
}

/// What the caller is to do after a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing: the run goes on.
    Go,
    /// Start the load now, after the idle phase.
    StartLoad,
    /// It is over: the result, or why it is not stored, as a sentence.
    Done(Result<Measured, String>),
    /// The run ends early, for this reason.
    End(EndReason),
}

/// One calibration under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    step: CalibrationStep,
    phase: CalibrationPhase,
    /// When it began, by the clock that never goes back.
    started_ms: u64,
    /// When it began, in milliseconds since 1970: for what is stored and
    /// shown only, never for a length.
    started_unix_ms: u64,
    /// When a reading it needs was last there (the start, before any).
    last_whole_ms: u64,
    /// When it was last given a pass or a look (the start, before any).
    last_look_ms: u64,
    /// When its load was started, by the clock that never goes back;
    /// `None` while none was.
    load_from_ms: Option<u64>,
    /// The idle phase's figures.
    early: Vec<i64>,
    /// The loaded phase's figures.
    late: Vec<i64>,
    gpu_uncounted: bool,
    /// The busy readings of the counted seconds while the load ran: their
    /// sum in tenths of a percent, and how many.
    busy_total: u64,
    busy_count: u32,
}

/// The step in the words of a sentence.
pub fn step_words(step: CalibrationStep) -> &'static str {
    match step {
        CalibrationStep::Reserve => "the system reserve",
    }
}

impl Run {
    /// A run of the reserve that begins at `now_ms` (by the clock that
    /// never goes back; also taken as its Unix start until
    /// [`Run::begun_at_unix`] says otherwise), idle.
    pub fn reserve(now_ms: u64) -> Self {
        Self {
            step: CalibrationStep::Reserve,
            phase: CalibrationPhase::Idle,
            started_ms: now_ms,
            started_unix_ms: now_ms,
            last_whole_ms: now_ms,
            last_look_ms: now_ms,
            load_from_ms: None,
            early: Vec::new(),
            late: Vec::new(),
            gpu_uncounted: false,
            busy_total: 0,
            busy_count: 0,
        }
    }

    /// The run with `unix_ms`, milliseconds since 1970, as the Unix time of
    /// its start: what is stored and shown is worked from it.
    pub fn begun_at_unix(mut self, unix_ms: u64) -> Self {
        self.started_unix_ms = unix_ms;
        self
    }

    /// The Unix time, in seconds since 1970, at `now_ms` of the clock that
    /// never goes back: the start's plus the run's length.
    fn unix_s_at(&self, now_ms: u64) -> u64 {
        self.started_unix_ms.saturating_add(now_ms.saturating_sub(self.started_ms)) / 1_000
    }

    /// The most a run lasts before it ends as failed, in seconds: the most
    /// its steps take ([`Run::seconds`]) and [`RUN_SPARE_SECONDS`].
    pub fn limit_s(&self) -> u64 {
        u64::from(self.seconds()) + u64::from(RUN_SPARE_SECONDS)
    }

    /// Whether the run has used its whole limit at `now_ms`.
    fn over_time(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.started_ms) >= self.limit_s() * 1_000
    }

    /// When the run's load stops by itself, in milliseconds after the run's
    /// start: its limit and [`LOAD_SPARE_SECONDS`].
    fn load_end_ms(&self) -> u64 {
        (self.limit_s() + u64::from(LOAD_SPARE_SECONDS)) * 1_000
    }

    /// How long a load started at `now_ms` is to run at most, in
    /// milliseconds: what is left until the run's load ends by itself.
    /// Told to the load at its start.
    pub fn load_limit_ms(&self, now_ms: u64) -> u64 {
        (self.started_ms + self.load_end_ms()).saturating_sub(now_ms)
    }

    /// Notes that the load was started at `now_ms`, after the idle phase.
    pub fn mark_load_started(&mut self, now_ms: u64) {
        self.load_from_ms = Some(now_ms);
    }

    /// Whether the load the run started has stopped by itself at `now_ms`
    /// ([`super::load::load_over`], as the load decides it): `Some` with how
    /// long it ran, in whole seconds.
    fn load_stopped(&self, now_ms: u64) -> Option<u64> {
        let from = self.load_from_ms?;
        let end_ms = self.load_end_ms();
        super::load::load_over(self.started_ms, end_ms, now_ms)
            .then(|| (self.started_ms + end_ms).saturating_sub(from) / 1_000)
    }

    /// What ends the run before anything a pass or a look at `now_ms`
    /// carries is taken: its load that stopped by itself, or a gap longer
    /// than [`UNWATCHED_MS`] since the last pass or look. Otherwise the look
    /// is noted and `None`.
    fn unwatched(&mut self, now_ms: u64) -> Option<Step> {
        if let Some(after_s) = self.load_stopped(now_ms) {
            return Some(Step::End(EndReason::LoadStopped { after_s }));
        }
        let gap_ms = now_ms.saturating_sub(self.last_look_ms);
        if gap_ms > UNWATCHED_MS {
            return Some(Step::End(EndReason::Unwatched { gap_s: gap_ms / 1_000 }));
        }
        self.last_look_ms = self.last_look_ms.max(now_ms);
        None
    }

    /// The seconds left at `now_ms` of the most its steps take, for what
    /// is said: 0 once they are up.
    pub fn left_s(&self, now_ms: u64) -> u64 {
        u64::from(self.seconds()).saturating_sub(self.elapsed_s(now_ms))
    }

    /// Whether at least one reading of how busy the processors were was
    /// counted while the load ran.
    pub fn load_checked(&self) -> bool {
        self.busy_count > 0
    }

    /// Counts one reading of how busy the processors were, for a counted
    /// second while the load runs.
    fn count_busy(&mut self, busy_permille: Option<u32>) {
        if let Some(permille) = busy_permille {
            self.busy_total += u64::from(permille);
            self.busy_count += 1;
        }
    }

    /// Why the load was not one: the average busy share over its counted
    /// seconds below [`LOAD_MIN_BUSY_PERCENT`]. `None` when it was, or when
    /// nothing was read.
    fn weak_load(&self) -> Option<String> {
        if self.busy_count == 0 {
            return None;
        }
        let average = self.busy_total / u64::from(self.busy_count);
        (average < u64::from(LOAD_MIN_BUSY_PERCENT) * 10).then(|| {
            format!(
                "the load reached only {} % of the logical processors' time (at least \
                 {LOAD_MIN_BUSY_PERCENT} % is needed), so the figure would be too low",
                average / 10
            )
        })
    }

    /// What is measured.
    pub fn step(&self) -> CalibrationStep {
        self.step
    }

    /// How long the whole run takes at most, in seconds.
    pub fn seconds(&self) -> u32 {
        2 * RESERVE_PHASE_SECONDS
    }

    /// The run as clients see it.
    pub fn view(&self) -> CalibrationRun {
        let started = self.started_unix_ms / 1_000;
        CalibrationRun {
            step: self.step,
            phase: self.phase,
            started_at_unix_s: started,
            ends_at_unix_s: started + u64::from(self.seconds()),
        }
    }

    /// Whole seconds since the start at `now_ms`.
    pub fn elapsed_s(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.started_ms) / 1_000
    }

    /// The figures counted so far: (idle, loaded).
    pub fn counted(&self) -> (usize, usize) {
        (self.early.len(), self.late.len())
    }

    /// The first reading this run needs that `reading` lacks, if any.
    fn lacking(reading: &Reading) -> Option<&'static str> {
        if reading.on_ac.is_none() {
            return Some("the power state");
        }
        if reading.battery_rate_mw.is_none() {
            return Some("the battery's rate");
        }
        if reading.cpu_mw.is_none() {
            return Some("the CPU package's draw");
        }
        None
    }

    /// Takes one pass's `reading` at `now_ms` and says what is to be done.
    ///
    /// In order: a run whose load stopped by itself, or that was given no
    /// pass or look for longer than [`UNWATCHED_MS`] (it slept, or the
    /// service was held up), ends, and nothing this pass carries is
    /// counted; a run that has used its whole limit ([`Run::limit_s`])
    /// ends, whatever else; the adapter plugged in ends it; at the end of
    /// its time it is judged (that pass's reading counts for nothing); a
    /// reading it needs that has been missing for ten seconds ends it.
    /// Then it asks for the load at the first pass after its idle phase,
    /// and counts each figure of a phase after the phase's first fifteen
    /// seconds.
    pub fn pass(&mut self, now_ms: u64, reading: &Reading) -> Step {
        if let Some(step) = self.unwatched(now_ms) {
            return step;
        }
        if self.over_time(now_ms) {
            return Step::End(EndReason::OverTime { limit_s: self.limit_s() });
        }
        if let Some(on_ac) = reading.on_ac.filter(|&on_ac| on_ac) {
            return Step::End(EndReason::PowerChanged { on_ac });
        }
        let t = now_ms.saturating_sub(self.started_ms);
        if t >= ms(self.seconds()) {
            return Step::Done(self.judge_reserve(now_ms));
        }
        match Self::lacking(reading) {
            None => self.last_whole_ms = now_ms,
            Some(what) if now_ms.saturating_sub(self.last_whole_ms) >= MISSING_FOR_MS => {
                return Step::End(EndReason::Missing(what));
            }
            Some(_) => {}
        }
        self.reserve_pass(t, reading)
    }

    /// Ends the run at `now_ms` without passes: when its load stopped by
    /// itself, when nothing looked at it for longer than [`UNWATCHED_MS`],
    /// when it has used its whole limit, or the battery's rate has been
    /// missing for ten seconds (no pass came at all: the sampler stopped),
    /// `End`; else `Go`, with the look noted.
    pub fn tick(&mut self, now_ms: u64) -> Step {
        if let Some(step) = self.unwatched(now_ms) {
            return step;
        }
        if self.over_time(now_ms) {
            return Step::End(EndReason::OverTime { limit_s: self.limit_s() });
        }
        if now_ms.saturating_sub(self.last_whole_ms) >= MISSING_FOR_MS {
            return Step::End(EndReason::Missing("the battery's rate"));
        }
        Step::Go
    }

    fn reserve_pass(&mut self, t: u64, reading: &Reading) -> Step {
        let phase_ms = ms(RESERVE_PHASE_SECONDS);
        if self.phase == CalibrationPhase::Idle && t >= phase_ms {
            self.phase = CalibrationPhase::Loaded;
            // This pass is the loaded phase's first: it would be left out.
            return Step::StartLoad;
        }
        let into_phase = match self.phase {
            CalibrationPhase::Idle => t,
            CalibrationPhase::Loaded => t - phase_ms,
        };
        if into_phase < ms(RESERVE_SETTLE_SECONDS) {
            return Step::Go;
        }
        let figure =
            reserve_figure_mw(reading.battery_rate_mw, reading.cpu_mw, reading.gpus_mw);
        if let Some(figure) = figure {
            self.gpu_uncounted |= reading.gpu_unread;
            match self.phase {
                CalibrationPhase::Idle => self.early.push(figure),
                CalibrationPhase::Loaded => {
                    self.late.push(figure);
                    self.count_busy(reading.busy_permille);
                }
            }
        }
        Step::Go
    }

    /// The result of a reserve whose time is up, at `now_ms`: what to store,
    /// or why nothing is, as a sentence.
    fn judge_reserve(&self, now_ms: u64) -> Result<Measured, String> {
        if let Some(weak) = self.weak_load() {
            return Err(weak);
        }
        let (idle, loaded) = (self.early.len(), self.late.len());
        if idle < RESERVE_MIN_FIGURES || loaded < RESERVE_MIN_FIGURES {
            return Err(format!(
                "the battery's rate did not come often enough: {idle} figure(s) with the machine \
                 idle and {loaded} with every core busy, and each needs at least \
                 {RESERVE_MIN_FIGURES}"
            ));
        }
        let (Some(idle), Some(loaded)) = (median(&self.early), median(&self.late)) else {
            return Err("no figure was counted".to_owned());
        };
        let mw = reserve_result(idle, loaded).map_err(|e| e.to_string())?;
        Ok(Measured::Reserve(Reserve {
            mw,
            origin: ReserveOrigin::Measured,
            at_unix_s: self.unix_s_at(now_ms),
            idle_mw: Some(to_mw(idle)),
            loaded_mw: Some(to_mw(loaded)),
            gpu_uncounted: self.gpu_uncounted,
        }))
    }
}

/// A median in milliwatts as stored: below zero is 0.
fn to_mw(value: i64) -> u32 {
    u32::try_from(value.max(0)).unwrap_or(u32::MAX)
}

/// The sentence for a stored result.
pub fn stored_text(measured: &Measured) -> String {
    let w = |mw: u32| watts_text(i64::from(mw));
    match measured {
        Measured::Reserve(reserve) => {
            let mut text = format!(
                "the system reserve is {} W: {} W with the machine idle and {} W with every core \
                 busy, and the higher of the two is stored",
                w(reserve.mw),
                w(reserve.idle_mw.unwrap_or(0)),
                w(reserve.loaded_mw.unwrap_or(0))
            );
            if reserve.gpu_uncounted {
                text.push_str(
                    "; a GPU's draw could not be read, so it is counted into the reserve, which \
                     is therefore on the high side",
                );
            }
            text
        }
    }
}

/// The sentence for a run of `step` that ended after `seconds` for
/// `reason`, with nothing stored.
pub fn ended_text(step: CalibrationStep, seconds: u64, reason: &EndReason) -> String {
    let what = step_words(step);
    let ended = format!("the calibration of {what} ended after {seconds} s");
    match reason {
        EndReason::Cancelled => {
            format!("the calibration of {what} was cancelled after {seconds} s; nothing was stored")
        }
        EndReason::PowerChanged { on_ac: true } => format!(
            "{ended} because the power adapter was plugged in; nothing was stored. Start it again \
             on battery"
        ),
        EndReason::PowerChanged { on_ac: false } => format!(
            "{ended} because the power adapter was unplugged; nothing was stored. Start it again \
             on mains"
        ),
        EndReason::Missing(reading) => {
            format!("{ended} because {reading} was not read for ten seconds; nothing was stored")
        }
        EndReason::Stopped(why) => format!("{ended} {why}; nothing was stored"),
        EndReason::LoadFailed(why) => {
            format!("{ended} because the load could not be started: {why}; nothing was stored")
        }
        EndReason::OverTime { limit_s } => format!(
            "{ended} because it reached its limit of {limit_s} s, longer than any calibration of \
             {what} takes, so it was ended as failed; nothing was stored"
        ),
        EndReason::LoadStopped { after_s } => format!(
            "{ended} because its load stopped by itself after {after_s} s, at its own limit, \
             because the run was not being watched (the service's checks of it did not come in \
             time); nothing was stored. Start it again"
        ),
        EndReason::Unwatched { gap_s } => format!(
            "{ended} because no reading came for {gap_s} s (the machine may have slept, or the \
             service was held up), so nothing it measured is used; nothing was stored. Start it \
             again"
        ),
    }
}

/// The sentence for a run of `step` whose result is not stored, for
/// `refusal`.
pub fn refused_text(step: CalibrationStep, refusal: &str) -> String {
    format!("the calibration of {} stored nothing: {refusal}", step_words(step))
}

#[cfg(test)]
mod tests;

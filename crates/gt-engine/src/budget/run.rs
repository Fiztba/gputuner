//! One calibration, second by second, as a pure state machine: what each
//! sampling pass's readings count towards, when the cap is to be set and
//! the load started, when it is over, and what it came to. It reads no
//! clock and touches nothing: the time and the readings are given, and what
//! is to be done is returned ([`Step`]).

use gt_core::budget::{
    cpu_minimum_result, median, reserve_figure_mw, reserve_result, watts_text, CalibrationPhase,
    CalibrationRun, CalibrationStep, CpuMinimum, Reserve, ReserveOrigin,
    CPU_MINIMUM_COUNTED_SECONDS, CPU_MINIMUM_SECONDS, RESERVE_PHASE_SECONDS,
    RESERVE_SETTLE_SECONDS,
};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

/// How long a reading the calibration needs may be missing before it ends
/// by itself, in milliseconds: ten seconds.
pub const MISSING_FOR_MS: u64 = 10_000;
/// How many seconds of the CPU minimum's run are read with no cap of this
/// app's, before the cap is set to its floor.
pub const CPU_MINIMUM_UNCAPPED_SECONDS: u32 = 5;
/// The least number of figures each of the reserve's phases needs.
pub const RESERVE_MIN_FIGURES: usize = 10;
/// The least share of the logical processors' time that must be busy, on
/// average over the counted seconds while the load runs, for the load to be
/// one, in percent. Below it the load did not reach every processor and the
/// figure would be too low. This app's choice.
pub const LOAD_MIN_BUSY_PERCENT: u32 = 90;

const fn ms(seconds: u32) -> u64 {
    seconds as u64 * 1_000
}

/// What one sampling pass read, as far as a calibration is concerned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measured {
    /// The CPU minimum to store.
    CpuMinimum(CpuMinimum),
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
    /// The cap it set was taken away, or replaced, while it ran.
    CapGone,
    /// A cap was set by hand while it ran, before it set its own.
    CapSetByHand,
    /// The load could not be started.
    LoadFailed(String),
    /// The cap could not be set to its floor.
    CapFailed(String),
}

/// What the caller is to do after a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing: the run goes on.
    Go,
    /// Set the cap to its floor now (the CPU minimum, after five seconds).
    SetCap,
    /// Start the load now (the reserve, after its idle phase).
    StartLoad,
    /// The time is up: the result, or why it is not stored, as a sentence.
    Done(Result<Measured, String>),
    /// The run ends early, for this reason.
    End(EndReason),
}

/// One calibration under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    step: CalibrationStep,
    phase: CalibrationPhase,
    started_ms: u64,
    /// When a reading it needs was last there (the start, before any).
    last_whole_ms: u64,
    cap_set: bool,
    /// The CPU minimum: the draw without the cap. The reserve: the idle
    /// phase's figures.
    early: Vec<i64>,
    /// The CPU minimum: the draw under the cap. The reserve: the loaded
    /// phase's figures.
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
        CalibrationStep::CpuMinimum => "the CPU minimum",
        CalibrationStep::Reserve => "the system reserve",
    }
}

impl Run {
    /// A run of `step` that begins at `now_ms` (milliseconds since 1970).
    /// The CPU minimum is loaded from the start; the reserve begins idle.
    pub fn new(step: CalibrationStep, now_ms: u64) -> Self {
        let phase = match step {
            CalibrationStep::CpuMinimum => CalibrationPhase::Loaded,
            CalibrationStep::Reserve => CalibrationPhase::Idle,
        };
        Self {
            step,
            phase,
            started_ms: now_ms,
            last_whole_ms: now_ms,
            cap_set: false,
            early: Vec::new(),
            late: Vec::new(),
            gpu_uncounted: false,
            busy_total: 0,
            busy_count: 0,
        }
    }

    /// Whether at least one reading of how busy the processors were was
    /// counted while the load ran.
    pub fn load_checked(&self) -> bool {
        self.busy_count > 0
    }

    /// Counts one reading of how busy the processors were, for a counted
    /// second while the load runs.
    fn count_busy(&mut self, reading: &Reading) {
        if let Some(permille) = reading.busy_permille {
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

    /// Whether the cap has been set to its floor.
    pub fn cap_set(&self) -> bool {
        self.cap_set
    }

    /// Notes that the cap was set to its floor.
    pub fn mark_cap_set(&mut self) {
        self.cap_set = true;
    }

    /// How long the whole run takes, in seconds.
    pub fn seconds(&self) -> u32 {
        match self.step {
            CalibrationStep::CpuMinimum => CPU_MINIMUM_SECONDS,
            CalibrationStep::Reserve => 2 * RESERVE_PHASE_SECONDS,
        }
    }

    /// The run as clients see it.
    pub fn view(&self) -> CalibrationRun {
        let started = self.started_ms / 1_000;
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

    /// The figures counted so far: (early, late); see the fields.
    pub fn counted(&self) -> (usize, usize) {
        (self.early.len(), self.late.len())
    }

    /// The first reading this run needs that `reading` lacks, if any.
    fn lacking(&self, reading: &Reading) -> Option<&'static str> {
        if reading.on_ac.is_none() {
            return Some("the power state");
        }
        if self.step == CalibrationStep::Reserve && reading.battery_rate_mw.is_none() {
            return Some("the battery's rate");
        }
        if reading.cpu_mw.is_none() {
            return Some("the CPU package's draw");
        }
        None
    }

    /// Takes one pass's `reading` at `now_ms` and says what is to be done.
    ///
    /// In order: a change of the power state ends it; at the end of its time
    /// it is judged (that pass's reading counts for nothing); a reading it
    /// needs that has been missing for ten seconds ends it. Then the CPU
    /// minimum counts the draw of its first five seconds as "uncapped",
    /// asks for the cap at the first pass after them, and counts the draw of
    /// its last ten seconds once the cap is set; the reserve asks for the
    /// load at the first pass after its idle phase, and counts each figure
    /// of a phase after the phase's first fifteen seconds.
    pub fn pass(&mut self, now_ms: u64, reading: &Reading) -> Step {
        let wanted_ac = self.step == CalibrationStep::CpuMinimum;
        if let Some(on_ac) = reading.on_ac.filter(|&on_ac| on_ac != wanted_ac) {
            return Step::End(EndReason::PowerChanged { on_ac });
        }
        let t = now_ms.saturating_sub(self.started_ms);
        if t >= ms(self.seconds()) {
            return Step::Done(self.judge(now_ms));
        }
        match self.lacking(reading) {
            None => self.last_whole_ms = now_ms,
            Some(what) if now_ms.saturating_sub(self.last_whole_ms) >= MISSING_FOR_MS => {
                return Step::End(EndReason::Missing(what));
            }
            Some(_) => {}
        }
        match self.step {
            CalibrationStep::CpuMinimum => self.cpu_minimum_pass(t, reading),
            CalibrationStep::Reserve => self.reserve_pass(t, reading),
        }
    }

    /// Ends the run at `now_ms` without passes: when a reading it needs has
    /// been missing for ten seconds (no pass came at all, for one: the
    /// sampler stopped), `End`; else `Go`.
    pub fn tick(&self, now_ms: u64) -> Step {
        if now_ms.saturating_sub(self.last_whole_ms) >= MISSING_FOR_MS {
            let what = match self.step {
                CalibrationStep::CpuMinimum => "the CPU package's draw",
                CalibrationStep::Reserve => "the battery's rate",
            };
            return Step::End(EndReason::Missing(what));
        }
        Step::Go
    }

    fn cpu_minimum_pass(&mut self, t: u64, reading: &Reading) -> Step {
        let uncapped_until = ms(CPU_MINIMUM_UNCAPPED_SECONDS);
        let counted_from = ms(CPU_MINIMUM_SECONDS - CPU_MINIMUM_COUNTED_SECONDS);
        if let Some(mw) = reading.cpu_mw {
            if t < uncapped_until {
                self.early.push(i64::from(mw));
                self.count_busy(reading);
            } else if self.cap_set && t >= counted_from {
                self.late.push(i64::from(mw));
                self.count_busy(reading);
            }
        }
        if t >= uncapped_until && !self.cap_set {
            return Step::SetCap;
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
                    self.count_busy(reading);
                }
            }
        }
        Step::Go
    }

    /// The result of a run whose time is up, at `now_ms`: what to store, or
    /// why nothing is, as a sentence.
    fn judge(&self, now_ms: u64) -> Result<Measured, String> {
        let at_unix_s = now_ms / 1_000;
        if let Some(weak) = self.weak_load() {
            return Err(weak);
        }
        match self.step {
            CalibrationStep::CpuMinimum => {
                let (Some(uncapped), Some(capped)) = (median(&self.early), median(&self.late))
                else {
                    return Err(format!(
                        "the CPU package's draw was not read often enough: {} time(s) without \
                         the cap and {} time(s) with it",
                        self.early.len(),
                        self.late.len()
                    ));
                };
                // Medians of readings that each fit a u32.
                let (uncapped, capped) = (to_mw(uncapped), to_mw(capped));
                let mw = cpu_minimum_result(capped, uncapped).map_err(|e| e.to_string())?;
                Ok(Measured::CpuMinimum(CpuMinimum {
                    mw,
                    at_unix_s,
                    cap_mhz: CPU_CAP_FLOOR_MHZ,
                    uncapped_mw: uncapped,
                }))
            }
            CalibrationStep::Reserve => {
                let (idle, loaded) = (self.early.len(), self.late.len());
                if idle < RESERVE_MIN_FIGURES || loaded < RESERVE_MIN_FIGURES {
                    return Err(format!(
                        "the battery's rate did not come often enough: {idle} figure(s) with the \
                         machine idle and {loaded} with every core busy, and each needs at least \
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
                    at_unix_s,
                    idle_mw: Some(to_mw(idle)),
                    loaded_mw: Some(to_mw(loaded)),
                    gpu_uncounted: self.gpu_uncounted,
                }))
            }
        }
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
        Measured::CpuMinimum(minimum) => format!(
            "the CPU minimum is {} W: with every core busy the CPU package drew {} W with the cap \
             at {} MHz and {} W without it",
            w(minimum.mw),
            w(minimum.mw),
            minimum.cap_mhz,
            w(minimum.uncapped_mw)
        ),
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
        EndReason::CapGone => format!(
            "{ended} because the cap it set on the processor's frequency was taken away or \
             replaced while it ran; nothing was stored"
        ),
        EndReason::CapSetByHand => format!(
            "{ended} because a cap on the processor's frequency was set by hand while it ran; \
             nothing was stored"
        ),
        EndReason::LoadFailed(why) => {
            format!("{ended} because the load could not be started: {why}; nothing was stored")
        }
        EndReason::CapFailed(why) => format!(
            "{ended} because the cap on the processor's frequency could not be set to its floor: \
             {why}; nothing was stored"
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

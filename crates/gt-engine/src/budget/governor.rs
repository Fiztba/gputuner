//! The clamp's governor (`docs/ARCHITECTURE.md`, "The clamp"): a pure state
//! machine, fed one reading a second, that says what to do with the cap on
//! the processor's frequency so that the CPU package's draw plus the GPUs'
//! draw stays at or below the allowance. It reads no clock and touches
//! nothing: the time and the readings are given ([`Reading`]), what is to be
//! done is returned ([`Decision`]), and whoever acts says how that went
//! ([`Governor::done`]).
//!
//! - *The average.* The last [`CLAMP_AVERAGE_READINGS`] readings, counted
//!   afresh after every move. The GPUs' draw is the sum of every GPU's; a
//!   GPU whose draw cannot be read counts at its limit in force.
//! - *Over the allowance* for [`CLAMP_OVER_SECONDS`]: the cap is lowered.
//!   From no cap the first moves are a search: the first comes down to
//!   [`start_mhz`] (twice the nominal frequency Windows reports, rounded
//!   down to a step), and each next one [`MOST_STEPS`] steps lower, until
//!   the draw *answers*: until a move lowers the CPU package's draw by at
//!   least [`CLAMP_BAND_MW`]. After that each move is sized from how many
//!   watts the move before bought per megahertz, to bring the draw to the
//!   middle of the band under the allowance, between one step and
//!   [`MOST_STEPS`]; never below the floor.
//! - *After a move* the governor gives the draw [`ANSWER_MS`] to answer and
//!   ignores the readings of that time; then it averages and judges again.
//! - *Under the allowance by more than the band* for
//!   [`CLAMP_UNDER_SECONDS`]: the cap is raised by half of the last lowering,
//!   at least one step. Two raises in a row that change the draw by less
//!   than the band: the cap no longer binds and is taken away.
//! - *At the floor and still over:* `at_floor`, with `over_by_mw`; nothing
//!   more is lowered. The highest average seen with the cap at its floor is
//!   kept ([`Governor::floor_seen_mw`]).
//! - *On battery:* `on_battery`; nothing is changed, and the cap stays.
//! - *A reading missing* for `CLAMP_MISSING_SECONDS` (the package's draw,
//!   the power state, or a GPU's draw and its limit both): the cap is taken
//!   away, `let_go` with the reason, until readings are back; also when no
//!   reading comes at all ([`Governor::tick`]).
//! - *Somebody else.* When the cap the governor holds is no longer the one
//!   the cap control holds for the budget (somebody replaced the value and
//!   the control dropped it), the governor starts again from no cap. A
//!   second such loss, or a move that failed, within [`FIGHT_WINDOW_MS`] of
//!   the first stops it: `let_go`, until the budget is switched on again.
//!   So it never fights another program over the setting.

use std::collections::VecDeque;

use gt_core::budget::{
    watts_text, ClampState, ClampStatus, CLAMP_AVERAGE_READINGS, CLAMP_BAND_MW,
    CLAMP_OVER_SECONDS, CLAMP_UNDER_SECONDS,
};
use gt_core::cpu_cap::{CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};

/// How long after a move the draw is given to answer before the governor
/// judges again, in milliseconds: the experiment saw the draw follow the
/// cap within two to three seconds.
pub const ANSWER_MS: u64 = 3_000;
/// The most steps of [`CPU_CAP_STEP_MHZ`] one move makes, and the size of
/// each move of the search.
pub const MOST_STEPS: u32 = 10;
/// The search's first cap is this many times the nominal frequency.
pub const START_TIMES_NOMINAL: u32 = 2;
/// Within this time of a cap lost to somebody else (or a move that failed),
/// a second one stops the governor, in milliseconds: ten minutes.
pub const FIGHT_WINDOW_MS: u64 = 600_000;
/// How long after a move that failed the governor asks for none, in
/// milliseconds: a minute.
pub const RETRY_AFTER_MS: u64 = 60_000;
/// The least change of the draw a move must make for its watts per
/// megahertz to be taken, in milliwatts.
const SLOPE_MIN_MW: u32 = 1_000;
/// The least change of the draw a raise must make to count as having
/// changed anything, where the move before told what a megahertz buys and
/// the raise was expected to buy less than twice the band; in milliwatts.
/// Above the noise of an average of three readings.
const QUIET_MIN_MW: u32 = 2_000;

/// Where the search starts: [`START_TIMES_NOMINAL`] times the nominal
/// frequency Windows reports, rounded down to a step, and never below the
/// floor. `None` when Windows reports none. Pure.
pub fn start_mhz(nominal_mhz: Option<u32>) -> Option<u32> {
    let start = nominal_mhz?.checked_mul(START_TIMES_NOMINAL)?;
    Some(down_to_step(start).max(CPU_CAP_FLOOR_MHZ))
}

fn down_to_step(mhz: u32) -> u32 {
    mhz / CPU_CAP_STEP_MHZ * CPU_CAP_STEP_MHZ
}

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// One GPU in one reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuDraw {
    /// Its draw, in milliwatts; `None` when it could not be read.
    pub draw_mw: Option<u32>,
    /// Its power limit in force, in milliwatts; `None` when not known.
    pub limit_mw: Option<u32>,
}

/// One second's readings, and what the governor needs to know about the
/// cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// Now, in milliseconds since 1970.
    pub now_ms: u64,
    /// Whether the machine runs on mains; `None` when not known.
    pub on_ac: Option<bool>,
    /// The CPU package's draw, in milliwatts.
    pub cpu_mw: Option<u32>,
    /// Every GPU.
    pub gpus: Vec<GpuDraw>,
    /// The allowance in milliwatts, or why there is none.
    pub allowance_mw: Result<u32, String>,
    /// The cap the cap control holds for the budget, in megahertz.
    pub held_mhz: Option<u32>,
    /// The highest cap the budget may hold (the lowest the plan held
    /// before), when known; `None`: no upper end.
    pub highest_mhz: Option<u32>,
    /// Where the search starts ([`start_mhz`]); `None` when it cannot.
    pub start_mhz: Option<u32>,
}

/// What to do with the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing.
    Leave,
    /// Set it to this many megahertz.
    Set(u32),
    /// Take it away.
    TakeAway,
}

/// What a reading came to: the action, and lines for the log that say why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// What to do.
    pub action: Action,
    /// Why, with the draws that caused it; empty when there is nothing to
    /// say.
    pub lines: Vec<String>,
}

/// How an action went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// The cap was set to this many megahertz (it may be lower than asked
    /// for, where the power plan allows no more).
    Set(u32),
    /// The cap was taken away.
    TakenAway,
    /// It failed; `held` is the cap the control holds for the budget now.
    Failed {
        /// Why, as a sentence.
        why: String,
        /// The cap the cap control holds for the budget afterwards.
        held: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Lower,
    Raise,
}

/// A move, until its answer has been judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Move {
    kind: Kind,
    from: Option<u32>,
    to: u32,
    cpu_before: u32,
    /// What a raise was expected to buy, from the watts per megahertz the
    /// move before it showed.
    expected_mw: Option<u32>,
    judged: bool,
}

/// Watts per megahertz, as the milliwatts a number of megahertz bought.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slope {
    mw: u32,
    mhz: u32,
}

/// The governor: its memory between readings.
#[derive(Debug, Clone)]
pub struct Governor {
    window: VecDeque<(u32, u32)>,
    cap: Option<u32>,
    /// Whether the draw has answered a move since the cap was set from none.
    answered: bool,
    last: Option<Move>,
    slope: Option<Slope>,
    last_lowering_mhz: u32,
    quiet_raises: u32,
    settle_until_ms: u64,
    retry_after_ms: u64,
    over: u32,
    under: u32,
    last_complete_ms: Option<u64>,
    first_ms: Option<u64>,
    let_go: Option<String>,
    stopped: Option<String>,
    interfered_at_ms: Option<u64>,
    floor_seen_mw: Option<u32>,
    limits_mw: Option<u32>,
    /// The action asked for and the CPU's average then, until it is done.
    pending: Option<(Action, u32)>,
    state: ClampState,
}

impl Default for Governor {
    fn default() -> Self {
        Self::new()
    }
}

impl Governor {
    /// A governor with no cap and nothing read yet: `idle`.
    pub fn new() -> Self {
        Self {
            window: VecDeque::new(),
            cap: None,
            answered: false,
            last: None,
            slope: None,
            last_lowering_mhz: 0,
            quiet_raises: 0,
            settle_until_ms: 0,
            retry_after_ms: 0,
            over: 0,
            under: 0,
            last_complete_ms: None,
            first_ms: None,
            let_go: None,
            stopped: None,
            interfered_at_ms: None,
            floor_seen_mw: None,
            limits_mw: None,
            pending: None,
            state: ClampState { status: ClampStatus::Idle, ..ClampState::off() },
        }
    }

    /// The state for the clients, as of the newest reading.
    pub fn state(&self) -> &ClampState {
        &self.state
    }

    /// The cap the governor holds, in megahertz.
    pub fn cap_mhz(&self) -> Option<u32> {
        self.cap
    }

    /// The highest average of the package's draw seen with the cap at its
    /// floor, in milliwatts.
    pub fn floor_seen_mw(&self) -> Option<u32> {
        self.floor_seen_mw
    }

    /// The GPUs' limits in force together, in milliwatts, as of the newest
    /// reading; `None` while one is not known.
    pub fn limits_mw(&self) -> Option<u32> {
        self.limits_mw
    }

    /// Takes one second's readings and says what to do with the cap.
    pub fn decide(&mut self, r: &Reading) -> Decision {
        self.pending = None;
        self.first_ms.get_or_insert(r.now_ms);
        let mut lines = Vec::new();
        self.limits_mw = limits_total(&r.gpus);
        self.state.allowance_mw = r.allowance_mw.as_ref().ok().copied();
        self.state.fitting_sustained_mw = fitting(self.state.allowance_mw, self.limits_mw);
        self.reconcile(r, &mut lines);
        if let Some(why) = self.stopped.clone() {
            self.set_status(ClampStatus::LetGo, Some(why));
            return self.away_if_held(r, lines, 0);
        }
        let allowance = match &r.allowance_mw {
            Ok(allowance) => *allowance,
            Err(why) => {
                self.clear_counts();
                self.set_status(ClampStatus::Unavailable, Some(why.clone()));
                if self.cap.is_some() && r.now_ms >= self.retry_after_ms {
                    lines.push(format!("the cap is taken away: {why}"));
                }
                return self.away_if_held(r, lines, 0);
            }
        };
        if r.on_ac == Some(false) {
            self.clear_counts();
            self.forget_last();
            self.let_go = None;
            self.last_complete_ms = Some(r.now_ms);
            self.state.cpu_mw = r.cpu_mw;
            self.state.gpus_mw = gpus_total(&r.gpus);
            self.set_status(ClampStatus::OnBattery, None);
            return leave(lines);
        }
        let gpus = gpus_total(&r.gpus);
        let (Some(cpu), Some(gpus), Some(true)) = (r.cpu_mw, gpus, r.on_ac) else {
            let what = missing_what(r.on_ac, r.cpu_mw, gpus);
            return self.missing(r, lines, what);
        };
        self.last_complete_ms = Some(r.now_ms);
        if self.let_go.take().is_some() {
            lines.push("the readings are back: the clamp steers again, from no cap".to_owned());
            self.clear_counts();
            self.forget_last();
            self.update_status(None);
        }
        if r.now_ms < self.settle_until_ms {
            return leave(lines);
        }
        self.window.push_back((cpu, gpus));
        while self.window.len() > CLAMP_AVERAGE_READINGS {
            self.window.pop_front();
        }
        let (avg_cpu, avg_gpus) = average(&self.window);
        let total = avg_cpu.saturating_add(avg_gpus);
        self.state.cpu_mw = Some(avg_cpu);
        self.state.gpus_mw = Some(avg_gpus);
        if self.window.len() == CLAMP_AVERAGE_READINGS {
            self.judge(avg_cpu);
            if self.cap.is_some_and(|cap| cap <= CPU_CAP_FLOOR_MHZ) {
                self.floor_seen_mw = Some(self.floor_seen_mw.map_or(avg_cpu, |seen| seen.max(avg_cpu)));
            }
        }
        if total > allowance {
            self.over += 1;
            self.under = 0;
        } else if total.saturating_add(CLAMP_BAND_MW) < allowance {
            self.under += 1;
            self.over = 0;
        } else {
            self.over = 0;
            self.under = 0;
        }
        self.update_status(Some((total, allowance)));
        if r.now_ms < self.retry_after_ms {
            return leave(lines);
        }
        if self.quiet_raises >= 2 {
            if let Some(cap) = self.cap {
                lines.push(format!(
                    "two raises in a row changed the CPU package's draw by less than {} W: the \
                     cap of {cap} MHz no longer binds and is taken away",
                    w(CLAMP_BAND_MW)
                ));
                return self.ask(Action::TakeAway, avg_cpu, lines);
            }
        }
        if self.over >= CLAMP_OVER_SECONDS {
            if self.cap.is_some_and(|cap| cap <= CPU_CAP_FLOOR_MHZ) {
                return leave(lines);
            }
            return self.lower(r, lines, avg_cpu, avg_gpus, allowance);
        }
        if self.under >= CLAMP_UNDER_SECONDS {
            if let Some(cap) = self.cap {
                return self.raise(r, lines, cap, avg_cpu, avg_gpus, allowance);
            }
        }
        leave(lines)
    }

    /// Takes in how the action of the newest decision went. Returns lines
    /// for the log.
    pub fn done(&mut self, now_ms: u64, done: Done) -> Vec<String> {
        let Some((action, cpu_before)) = self.pending.take() else { return Vec::new() };
        match (action, done) {
            (Action::Set(_), Done::Set(mhz)) => {
                let from = self.cap;
                let kind = match from {
                    Some(from) if mhz > from => Kind::Raise,
                    _ => Kind::Lower,
                };
                if from.is_none() {
                    self.answered = false;
                }
                if kind == Kind::Lower {
                    let first = MOST_STEPS * CPU_CAP_STEP_MHZ;
                    self.last_lowering_mhz = from.map_or(first, |from| from.saturating_sub(mhz));
                    self.quiet_raises = 0;
                }
                let expected_mw = match (kind, from, self.slope) {
                    (Kind::Raise, Some(from), Some(slope)) => {
                        let bought = u64::from(slope.mw) * u64::from(mhz - from) / u64::from(slope.mhz.max(1));
                        Some(u32::try_from(bought).unwrap_or(u32::MAX))
                    }
                    _ => None,
                };
                self.last = Some(Move { kind, from, to: mhz, cpu_before, expected_mw, judged: false });
                self.cap = Some(mhz);
                self.settle_until_ms = now_ms.saturating_add(ANSWER_MS);
                self.clear_counts();
                self.update_status(None);
                Vec::new()
            }
            (_, Done::TakenAway) => {
                self.reset();
                if self.let_go.is_none() && self.stopped.is_none() {
                    if self.state.status != ClampStatus::Unavailable {
                        self.update_status(None);
                    }
                }
                Vec::new()
            }
            (_, Done::Failed { why, held }) => {
                self.reset();
                self.cap = held;
                self.answered = true;
                self.retry_after_ms = now_ms.saturating_add(RETRY_AFTER_MS);
                let what = format!("the cap could not be changed: {why}");
                let mut lines = Vec::new();
                if let Some(stop) = self.interfered(now_ms, &what) {
                    lines.push(format!("the clamp lets go: {stop}"));
                } else {
                    lines.push(format!(
                        "{what}; the clamp asks for no move for {} s",
                        RETRY_AFTER_MS / 1_000
                    ));
                    self.update_status(None);
                }
                lines
            }
            _ => Vec::new(),
        }
    }

}

fn leave(lines: Vec<String>) -> Decision {
    Decision { action: Action::Leave, lines }
}

/// How many steps bring `excess` milliwatts off at `slope`, to the nearest
/// step, between one and [`MOST_STEPS`]. Pure. (To the nearest, not up: the
/// target is the middle of the band, so half a step either way stays in it
/// wherever a step buys less than the band.)
fn steps_for(excess: u32, slope: Slope) -> u32 {
    let mw = u64::from(slope.mw.max(1));
    let mhz = (u64::from(excess) * u64::from(slope.mhz)).div_ceil(mw);
    let step = u64::from(CPU_CAP_STEP_MHZ);
    let steps = (mhz + step / 2) / step;
    u32::try_from(steps).unwrap_or(MOST_STEPS).clamp(1, MOST_STEPS)
}

/// The averages of the CPU's and the GPUs' draws over `window`.
fn average(window: &VecDeque<(u32, u32)>) -> (u32, u32) {
    let n = window.len().max(1) as u64;
    let cpu: u64 = window.iter().map(|(cpu, _)| u64::from(*cpu)).sum();
    let gpus: u64 = window.iter().map(|(_, gpus)| u64::from(*gpus)).sum();
    // An average of `u32`s fits in a `u32`.
    ((cpu / n) as u32, (gpus / n) as u32)
}

/// The GPUs' draw together: each GPU's draw, or its limit in force where
/// its draw cannot be read. `None` when a GPU has neither. Pure.
pub fn gpus_total(gpus: &[GpuDraw]) -> Option<u32> {
    gpus.iter().try_fold(0u32, |sum, gpu| Some(sum.saturating_add(gpu.draw_mw.or(gpu.limit_mw)?)))
}

/// The GPUs' limits in force together; `None` while one is not known. Pure.
pub fn limits_total(gpus: &[GpuDraw]) -> Option<u32> {
    gpus.iter().try_fold(0u32, |sum, gpu| Some(sum.saturating_add(gpu.limit_mw?)))
}

/// The sustained limit that would fit beside the GPUs' limits in force:
/// the allowance less those limits; `None` while either is not known, and
/// when nothing is left. Pure.
pub fn fitting(allowance_mw: Option<u32>, limits_mw: Option<u32>) -> Option<u32> {
    allowance_mw?.checked_sub(limits_mw?).filter(|&left| left > 0)
}

/// What a reading lacks, in the words of the log.
fn missing_what(on_ac: Option<bool>, cpu: Option<u32>, gpus: Option<u32>) -> &'static str {
    if on_ac.is_none() {
        "whether the machine runs on mains"
    } else if cpu.is_none() {
        "the CPU package's draw"
    } else if gpus.is_none() {
        "the draw of a GPU, or its power limit in force,"
    } else {
        "a reading"
    }
}

mod moves;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_model;

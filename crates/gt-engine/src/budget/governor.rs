//! The clamp's governor (`docs/ARCHITECTURE.md`, "The clamp, second design:
//! a standing cap"): a pure state machine, fed one reading a second, that
//! says what to do with the cap on the processor's frequency. It reads no
//! clock and touches nothing: the time and the readings are given
//! ([`Reading`]), what is to be done is returned ([`Decision`]), and whoever
//! acts says how that went ([`Governor::done`]). The time it is given is the
//! steady clock's ([`Reading::steady_ms`]), never Unix time: a wall clock
//! that is set back or forward neither stretches nor ends one of its waits.
//!
//! - *The power state comes from the reading itself,* the same sample as the
//!   draws. Anything but "on mains" (on battery, or a sample that does not
//!   know) is `on_battery`: no move of any kind, no count, no judgement.
//!   Checked before everything else that could move the cap.
//! - *The standing cap* is the rule's ([`super::curve::rule`]): set when it
//!   is first asked for ([`Governor::stand`], which a switch-on calls at
//!   once), and whenever the rule gives another one. A cap that a trim holds
//!   below it stays where it is when the standing cap rises: the governor
//!   comes back up by itself.
//! - *Trims.* Over the allowance (the CPU package's draw plus the GPUs') on
//!   [`CLAMP_OVER_SECONDS`](gt_core::budget::CLAMP_OVER_SECONDS) readings in a row: the cap is lowered by a move
//!   sized from the curve's slope at the cap, to bring the pair to the middle
//!   of the band, between one step and [`MOST_STEPS`], never below the
//!   floor; and the draw seen at the cap it was at is handed back to be kept
//!   ([`Decision::seen`]). Under by more than the band for
//!   [`CLAMP_UNDER_SECONDS`](gt_core::budget::CLAMP_UNDER_SECONDS) readings in a row: one step back up, never above
//!   the standing cap. With a curve there is always a standing cap (a cap,
//!   or the floor), so the clamp never takes its cap away by itself; only a
//!   switch-off does.
//! - *After a move* the draw is given [`ANSWER_MS`] to answer; the readings
//!   of that time are not judged.
//! - *At the floor and still over:* `at_floor` with `over_by_mw`; nothing
//!   more is lowered. The highest three-reading average with the cap at the
//!   floor is kept ([`Governor::floor_seen_mw`]).
//! - *A reading missing* (the package's draw, or a GPU's draw and its limit
//!   in force both) for `CLAMP_MISSING_SECONDS`, or no reading at all for as
//!   long ([`Governor::tick`]): `let_go` with the reason, and nothing is
//!   trimmed until the readings are back. The cap stays where it is, at or
//!   below the standing cap: it does not need the readings to hold.
//! - *Somebody else.* When the cap the governor holds is no longer the one
//!   the cap control holds for the budget, the governor sets the standing cap
//!   again at its next judgement. A second such loss, or a move that failed,
//!   within [`FIGHT_WINDOW_MS`] of the first stops it: `let_go`, until the
//!   budget is switched on again. So it never fights another program over the
//!   setting.
//! - *The drain guard's ceiling* ([`Governor::set_ceiling`]): while the
//!   guard trims for a sag of the battery's voltage, the cap is held at or
//!   under its ceiling. A cap above it is lowered to it as a trim; the
//!   standing cap, the governor's own trims and its raises go on underneath
//!   it. Once it is lifted the cap comes back up as after any trim.

use std::collections::VecDeque;

use gt_core::budget::{ClampState, ClampStatus, CurvePoint, CLAMP_AVERAGE_READINGS};
use gt_core::cpu_cap::CPU_CAP_STEP_MHZ;

use super::curve::{self, Rule, Standing};

/// How long after a move the draw is given to answer before the governor
/// judges again, in milliseconds: the experiment saw the draw follow the
/// cap within two to three seconds.
pub const ANSWER_MS: u64 = 3_000;
/// The most steps of [`CPU_CAP_STEP_MHZ`] one trim makes.
pub const MOST_STEPS: u32 = 5;
/// Within this time of a cap lost to somebody else (or a move that failed),
/// a second one stops the governor, in milliseconds: ten minutes.
pub const FIGHT_WINDOW_MS: u64 = 600_000;
/// How long after a move that failed the governor asks for none, in
/// milliseconds: a minute.
pub const RETRY_AFTER_MS: u64 = 60_000;

fn down_to_step(mhz: u32) -> u32 {
    mhz / CPU_CAP_STEP_MHZ * CPU_CAP_STEP_MHZ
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
/// rule and the cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// Now, in milliseconds of a clock that never goes back (the budget's
    /// steady clock, `Ctx::steady_ms`), **not** Unix time: every length the
    /// governor counts (the answer after a move, the minute after a failed
    /// one, the ten minutes of a fight, the seconds a reading is missing)
    /// is counted by it. The governor stamps nothing for the wire, so it
    /// takes no Unix time at all.
    pub steady_ms: u64,
    /// Whether the machine runs on mains, from the same sample as the draws;
    /// `None` when that sample does not know, which counts as not on mains.
    pub on_ac: Option<bool>,
    /// The CPU package's draw, in milliwatts.
    pub cpu_mw: Option<u32>,
    /// Every GPU.
    pub gpus: Vec<GpuDraw>,
    /// The allowance in milliwatts, or why there is none.
    pub allowance_mw: Result<u32, String>,
    /// The clamp's band, in milliwatts: the band of the total draw limit in
    /// use at this reading ([`curve::band_of`]); `None` where no limit is in
    /// use, and then there is no rule and nothing is moved.
    pub band_mw: Option<u32>,
    /// The GPUs' highest limits together, in milliwatts, or why one is not
    /// known.
    pub gpu_limits_mw: Result<u32, String>,
    /// The curve in use ([`curve::in_use`]); empty when none is stored.
    pub curve: Vec<CurvePoint>,
    /// The cap the cap control holds for the budget, in megahertz.
    pub held_mhz: Option<u32>,
    /// The highest cap the budget may hold (the lowest the plan held
    /// before), when known; `None`: no upper end.
    pub highest_mhz: Option<u32>,
}

/// What to do with the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing.
    Leave,
    /// Set it to this many megahertz.
    Set(u32),
}

/// What a reading came to: the action, lines for the log that say why, and
/// a draw seen at a cap to be kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// What to do.
    pub action: Action,
    /// Why, with the draws that caused it; empty when there is nothing to
    /// say.
    pub lines: Vec<String>,
    /// The CPU package's draw seen at a cap while the pair was over the
    /// allowance, to be taken into the curve when it is higher.
    pub seen: Option<CurvePoint>,
}

/// How an action went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// The cap was set to this many megahertz (it may be lower than asked
    /// for, where the power plan allows no more).
    Set(u32),
    /// It failed; `held` is the cap the control holds for the budget now.
    Failed {
        /// Why, as a sentence.
        why: String,
        /// The cap the cap control holds for the budget afterwards.
        held: Option<u32>,
    },
}

/// What an action asked for was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The standing cap, for this standing.
    Standing(Standing),
    /// A trim down.
    Trim,
    /// A step back up.
    Raise,
}

/// The governor: its memory between readings.
#[derive(Debug, Clone)]
pub struct Governor {
    /// The cap the governor holds.
    cap: Option<u32>,
    /// The standing cap last set; `None` until one is.
    standing: Option<Standing>,
    /// Whether the cap is below the standing cap because of a trim.
    trimmed: bool,
    window: VecDeque<(u32, u32)>,
    /// The CPU's draws of the readings over the allowance in a row.
    over_cpu: Vec<u32>,
    under: u32,
    // Every time below is by the steady clock ([`Reading::steady_ms`]),
    // which begins at zero in every process; none of it is ever stored.
    settle_until_ms: u64,
    retry_after_ms: u64,
    last_complete_ms: Option<u64>,
    first_ms: Option<u64>,
    let_go: Option<String>,
    stopped: Option<String>,
    interfered_at_ms: Option<u64>,
    floor_seen_mw: Option<u32>,
    limits_mw: Option<u32>,
    pending: Option<Kind>,
    /// The drain guard's ceiling on the cap ([`Governor::set_ceiling`]).
    ceiling: Option<u32>,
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
            cap: None,
            standing: None,
            trimmed: false,
            window: VecDeque::new(),
            over_cpu: Vec::new(),
            under: 0,
            settle_until_ms: 0,
            retry_after_ms: 0,
            last_complete_ms: None,
            first_ms: None,
            let_go: None,
            stopped: None,
            interfered_at_ms: None,
            floor_seen_mw: None,
            limits_mw: None,
            pending: None,
            ceiling: None,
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

    /// Whether the cap is held below the standing cap by a trim.
    pub fn trimmed(&self) -> bool {
        self.trimmed
    }

    /// Sets (`Some`, in megahertz) or lifts (`None`) the drain guard's
    /// ceiling on the cap: from the next judgement the governor holds the
    /// cap at or under it. A cap above it is lowered to it as a trim; the
    /// standing cap, its own trims and its raises go on underneath it and
    /// never above it. Once it is lifted the cap comes back up to the
    /// standing cap the way it does after the governor's own trims, a step
    /// at a time while the draw leaves room.
    pub fn set_ceiling(&mut self, ceiling_mhz: Option<u32>) {
        self.ceiling = ceiling_mhz;
    }

    /// The drain guard's ceiling on the cap, in megahertz.
    pub fn ceiling_mhz(&self) -> Option<u32> {
        self.ceiling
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

    /// Takes the rule's figures into the state.
    fn note_rule(&mut self, r: &Reading) -> Result<Rule, String> {
        self.state.allowance_mw = r.allowance_mw.as_ref().ok().copied();
        self.state.gpu_limits_mw = r.gpu_limits_mw.as_ref().ok().copied();
        let rule = curve::rule(&r.curve, &r.allowance_mw, &r.gpu_limits_mw, r.band_mw);
        let rule_ok = rule.as_ref().ok();
        self.state.cpu_share_mw = rule_ok.and_then(|rule| rule.share_mw);
        self.state.standing_cap_mhz = rule_ok.map(|rule| rule.standing.cap_mhz());
        rule
    }

    /// Sets the standing cap the rule gives when it is not the one set, and
    /// nothing else: what a switch-on asks for at once, whatever the power
    /// state. `rule` is the rule now; see [`Governor::decide`] for the rest.
    pub fn stand(&mut self, r: &Reading) -> Decision {
        self.pending = None;
        self.limits_mw = limits_total(&r.gpus);
        self.state.set_fitting(r.allowance_mw.as_ref().ok().copied(), self.limits_mw);
        let mut lines = Vec::new();
        self.reconcile(r, &mut lines);
        let rule = match self.note_rule(r) {
            Ok(rule) => rule,
            Err(why) => {
                self.set_status(ClampStatus::Unavailable, Some(why));
                return leave(lines);
            }
        };
        match self.standing_move(r, &rule, lines) {
            Ok(decision) => decision,
            Err(lines) => {
                self.update_status(None, Some(rule.standing));
                leave(lines)
            }
        }
    }

    /// Takes one second's readings and says what to do with the cap.
    pub fn decide(&mut self, r: &Reading) -> Decision {
        self.pending = None;
        self.first_ms.get_or_insert(r.steady_ms);
        let mut lines = Vec::new();
        self.limits_mw = limits_total(&r.gpus);
        self.state.set_fitting(r.allowance_mw.as_ref().ok().copied(), self.limits_mw);
        self.reconcile(r, &mut lines);
        let rule = self.note_rule(r);
        // The power state first, from this very sample: anything but mains
        // moves nothing.
        if r.on_ac != Some(true) {
            self.clear_counts();
            self.last_complete_ms = Some(r.steady_ms);
            self.state.cpu_mw = r.cpu_mw;
            self.state.gpus_mw = gpus_total(&r.gpus);
            self.set_status(ClampStatus::OnBattery, None);
            return leave(lines);
        }
        if let Some(why) = self.stopped.clone() {
            self.set_status(ClampStatus::LetGo, Some(why));
            return leave(lines);
        }
        let rule = match rule {
            Ok(rule) => rule,
            Err(why) => {
                self.clear_counts();
                self.set_status(ClampStatus::Unavailable, Some(why));
                return leave(lines);
            }
        };
        if r.steady_ms < self.retry_after_ms {
            self.update_status(None, Some(rule.standing));
            return leave(lines);
        }
        let lines = match self.standing_move(r, &rule, lines) {
            Ok(decision) => return decision,
            Err(lines) => lines,
        };
        let lines = match self.ceiling_move(lines) {
            Ok(decision) => return decision,
            Err(lines) => lines,
        };
        self.judge(r, &rule, lines)
    }

    /// Takes in how the action of the newest decision went, at `steady_ms`
    /// of the steady clock. Returns lines for the log.
    pub fn done(&mut self, steady_ms: u64, done: Done) -> Vec<String> {
        let Some(kind) = self.pending.take() else { return Vec::new() };
        match done {
            Done::Set(mhz) => {
                self.cap = Some(mhz);
                match kind {
                    Kind::Standing(standing) => {
                        self.standing = Some(standing);
                        // Held under the standing cap by the guard's
                        // ceiling: it comes back up as after a trim.
                        self.trimmed = self
                            .ceiling
                            .is_some_and(|ceiling| mhz <= ceiling && mhz < standing.cap_mhz());
                    }
                    Kind::Trim => self.trimmed = true,
                    Kind::Raise => {
                        let top = self.standing.map(Standing::cap_mhz);
                        self.trimmed = top.is_none_or(|top| mhz < top);
                    }
                }
                self.settle_until_ms = steady_ms.saturating_add(ANSWER_MS);
                self.clear_counts();
                self.refresh_status();
                Vec::new()
            }
            Done::Failed { why, held } => {
                self.cap = held;
                self.standing = None;
                self.clear_counts();
                self.retry_after_ms = steady_ms.saturating_add(RETRY_AFTER_MS);
                let what = format!("the cap could not be changed: {why}");
                match self.interfered(steady_ms, &what) {
                    Some(stop) => vec![format!("the clamp lets go: {stop}")],
                    None => {
                        self.refresh_status();
                        vec![format!(
                            "{what}; the clamp asks for no move for {} s",
                            RETRY_AFTER_MS / 1_000
                        )]
                    }
                }
            }
        }
    }

    /// The status after a move, from the cap and the standing cap.
    fn refresh_status(&mut self) {
        let standing = self.standing;
        self.update_status(None, standing);
    }
}

fn leave(lines: Vec<String>) -> Decision {
    Decision { action: Action::Leave, lines, seen: None }
}

/// How many steps bring `excess` milliwatts off at a slope of `mw` per
/// `mhz`, to the nearest step, between one and [`MOST_STEPS`]. Pure. (To the
/// nearest, not up: the target is the middle of the band, so half a step
/// either way stays in it wherever a step buys less than the band.)
fn steps_for(excess: u32, slope: Option<(u32, u32)>) -> u32 {
    let Some((mw, mhz)) = slope else { return 1 };
    let mhz = (u64::from(excess) * u64::from(mhz)).div_ceil(u64::from(mw.max(1)));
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
/// when nothing is left ([`gt_core::budget::fitting_sustained`] says
/// which). Pure.
pub fn fitting(allowance_mw: Option<u32>, limits_mw: Option<u32>) -> Option<u32> {
    gt_core::budget::fitting_sustained(allowance_mw, limits_mw).ok()
}

/// What a reading lacks, in the words of the log.
fn missing_what(cpu: Option<u32>, gpus: Option<u32>) -> &'static str {
    if cpu.is_none() {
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
mod tests_ceiling;
#[cfg(test)]
mod tests_model;
#[cfg(test)]
mod tests_small;

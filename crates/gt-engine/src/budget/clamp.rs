//! The clamp in the engine ("The clamp"): each sampling pass, with the
//! budget on, feeds the governor ([`super::governor`]) one reading, and its
//! moves go through the engine's own cap control ([`crate::cpu_cap`]) with
//! the account [`BUDGET_ACCOUNT`], journal first: **each move writes the
//! power plan**. The cap's watch, its put-back at a stop, a shutdown and the
//! next start are the cap control's, as for any cap.
//!
//! - *What the governor is told about the cap* is what the cap control's
//!   journal holds for the budget ([`budget_cap`]): when somebody else
//!   replaces the value, the control drops the cap as built, and the
//!   governor sees that it holds none and starts again from no cap; a second
//!   loss within ten minutes stops it (see [`super::governor`]), so the two
//!   never fight.
//! - *The first move* from no cap is held to the cap the plan already holds
//!   (this app only lowers), read from the cap's state at that moment.
//! - *What is logged:* every move with the draws that caused it, the cap
//!   control's own lines, and every change of the clamp's status.
//! - *The event* `budget` goes out when the status, its reason, the cap, the
//!   allowance or what fits beside the GPUs changes, or a higher floor draw
//!   is stored; the draws of each second are in the state `get_budget`
//!   answers, not in an event of their own.

use gt_core::budget::{
    allowance_mw, total_draw_limit_in_use, watts_text, ClampState, ClampStatus,
};
use gt_core::cpu_cap::{lowest_cap, CpuCapStatus, CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};
use gt_core::SystemSample;

use super::governor::{self, Action, Decision, Done, GpuDraw, Governor, Reading};
use super::{file, Budget, BudgetFile, Ctx};
use crate::cpu_cap::CapEntry;
use crate::tuning::store::Phase;

/// The account every move of the clamp is written for, in the cap's journal
/// and the log.
pub const BUDGET_ACCOUNT: &str = "the adapter budget";

/// How much higher than the stored figure the floor draw seen must be for
/// the file to be written again, in milliwatts.
const FLOOR_STORE_STEP_MW: u32 = 1_000;

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// The allowance from the numbers' file and the adapter rating: the total
/// draw limit in use (never above the rating) less the system reserve, or
/// why there is none. Pure.
pub(super) fn allowance(file: &BudgetFile, rating_mw: Option<u32>) -> Result<u32, String> {
    let Some(limit) = total_draw_limit_in_use(rating_mw, file.total_draw_limit_mw) else {
        return Err("no adapter rating is stored, so there is no allowance to keep".to_owned());
    };
    let limit = rating_mw.map_or(limit, |rating| limit.min(rating));
    let Some(reserve) = file.reserve.map(|reserve| reserve.mw) else {
        return Err("no system reserve is stored, so there is no allowance to keep".to_owned());
    };
    allowance_mw(limit, reserve).ok_or_else(|| {
        format!(
            "the total draw limit of {} W leaves nothing beside the system reserve of {} W",
            w(limit),
            w(reserve)
        )
    })
}

/// The clamp as clients see it: the governor's state, with the allowance
/// and what fits beside the GPUs worked out from the numbers as they are
/// now. Pure.
pub(super) fn view(governor: &Governor, allowance: Result<u32, String>) -> ClampState {
    let mut state = governor.state().clone();
    state.allowance_mw = allowance.as_ref().ok().copied();
    state.fitting_sustained_mw = governor::fitting(state.allowance_mw, governor.limits_mw());
    if let Err(why) = allowance {
        if state.status != ClampStatus::Unavailable {
            state.status = ClampStatus::Unavailable;
            state.reason = Some(why);
            state.over_by_mw = None;
        }
    }
    state
}

/// The cap the cap control's journal holds for the budget: an applied
/// entry written with [`BUDGET_ACCOUNT`].
pub(super) fn budget_cap(ctx: &Ctx<'_>) -> Option<CapEntry> {
    ctx.caps.entry().filter(|entry| entry.who == BUDGET_ACCOUNT && entry.phase == Phase::Applied)
}

/// The clamp's status in the words of the log.
pub(super) fn status_words(state: &ClampState) -> String {
    let reason = state.reason.as_deref().unwrap_or("no reason was given");
    match state.status {
        ClampStatus::Off => "off".to_owned(),
        ClampStatus::Unavailable => format!("unable to act: {reason}"),
        ClampStatus::OnBattery => {
            "on battery, where the cap is a mains value: nothing is steered until mains is back"
                .to_owned()
        }
        ClampStatus::Idle => "idle: the draw is within the allowance with no cap".to_owned(),
        ClampStatus::Holding => match state.cap_mhz {
            Some(cap) => format!("holding the CPU down with a cap of {cap} MHz"),
            None => "holding the CPU down".to_owned(),
        },
        ClampStatus::AtFloor => format!(
            "at the floor: the cap is at {CPU_CAP_FLOOR_MHZ} MHz and the draw is still over the \
             allowance by {} W, which the CPU alone cannot meet",
            w(state.over_by_mw.unwrap_or(0))
        ),
        ClampStatus::LetGo => format!("let go: {reason}"),
    }
}

/// Whether a change from `before` to `after` is one the clients are told
/// of by an event.
fn notable(before: &ClampState, after: &ClampState) -> bool {
    before.status != after.status
        || before.reason != after.reason
        || before.cap_mhz != after.cap_mhz
        || before.allowance_mw != after.allowance_mw
        || before.fitting_sustained_mw != after.fitting_sustained_mw
}

impl Budget {
    /// Where the search starts, from the nominal frequency Windows reports,
    /// asked once. Reads the nominal frequency the first time only.
    fn search_start(&self, ctx: &Ctx<'_>) -> Option<u32> {
        let known = self.mem().nominal;
        let nominal = match known {
            Some(nominal) => nominal,
            None => {
                let nominal = ctx.cap.plan.and_then(|plan| plan.nominal_mhz());
                self.mem().nominal = Some(nominal);
                nominal
            }
        };
        governor::start_mhz(nominal)
    }

    /// One sampling pass for the clamp, with the GPUs noted for it. Does
    /// nothing while the budget is off. A move **writes the power plan**,
    /// through the cap control. Returns the lines for the log. Called with
    /// the operation held.
    pub(super) fn clamp_pass(&self, ctx: &Ctx<'_>, sample: &SystemSample, mut gpus: Vec<GpuDraw>) -> Vec<String> {
        let Some(file) = self.mem().file.clone().ok().filter(|file| file.enabled) else {
            return Vec::new();
        };
        let held = budget_cap(ctx);
        if gpus.len() < ctx.gpu_count {
            gpus.resize(ctx.gpu_count, GpuDraw { draw_mw: None, limit_mw: None });
        }
        let reading = Reading {
            now_ms: ctx.now_ms,
            on_ac: sample.on_ac,
            cpu_mw: sample.cpu_package_power_mw,
            gpus,
            allowance_mw: allowance(&file, ctx.rating_mw),
            held_mhz: held.as_ref().map(|entry| entry.applied_mhz),
            highest_mhz: held.as_ref().and_then(|entry| lowest_cap(&entry.before_mhz)),
            start_mhz: self.search_start(ctx),
        };
        let (before, decision) = {
            let mut mem = self.mem();
            let before = mem.governor.state().clone();
            (before, mem.governor.decide(&reading))
        };
        self.carry_out(ctx, before, decision)
    }

    /// One look without a pass for the clamp: it lets go when no pass has
    /// come for ten seconds. Called with the operation held.
    pub(super) fn clamp_tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if !self.enabled() {
            return Vec::new();
        }
        let held = budget_cap(ctx).map(|entry| entry.applied_mhz);
        let (before, decision) = {
            let mut mem = self.mem();
            let before = mem.governor.state().clone();
            (before, mem.governor.tick(ctx.now_ms, held))
        };
        self.carry_out(ctx, before, decision)
    }

    /// Carries out the governor's decision through the cap control, tells
    /// the governor how it went, stores a higher floor draw, and says what
    /// changed: the lines for the log, and the event when it is notable.
    fn carry_out(&self, ctx: &Ctx<'_>, before: ClampState, decision: Decision) -> Vec<String> {
        let mut lines: Vec<String> =
            decision.lines.iter().map(|line| format!("budget: {line}")).collect();
        let done = match decision.action {
            Action::Leave => None,
            Action::Set(mhz) => Some(self.move_cap(ctx, mhz, &mut lines)),
            Action::TakeAway => Some(self.take_away(ctx, &mut lines)),
        };
        if let Some(done) = done {
            let said = self.mem().governor.done(ctx.now_ms, done);
            lines.extend(said.into_iter().map(|line| format!("budget: {line}")));
        }
        let stored = self.store_floor_seen(ctx, &mut lines);
        let after = self.mem().governor.state().clone();
        if before.status != after.status || before.reason != after.reason {
            lines.push(format!("budget: the clamp is now {}", status_words(&after)));
        }
        if stored || notable(&before, &after) {
            self.publish(ctx);
        }
        lines
    }

    /// Sets the budget's cap to `mhz` through the cap control. **Writes the
    /// power plan**, journal first. A first move is held to the cap the plan
    /// already holds.
    fn move_cap(&self, ctx: &Ctx<'_>, mhz: u32, lines: &mut Vec<String>) -> Done {
        let mut mhz = mhz;
        if budget_cap(ctx).is_none() {
            let state = ctx.caps.state(&ctx.cap);
            if state.status == CpuCapStatus::Unavailable {
                let why = state.reason.unwrap_or_default();
                return Done::Failed { why: format!("the cap cannot be set here: {why}"), held: None };
            }
            if let Some(highest) = state.highest_mhz.filter(|&highest| highest < mhz) {
                let fits = highest / CPU_CAP_STEP_MHZ * CPU_CAP_STEP_MHZ;
                if fits < CPU_CAP_FLOOR_MHZ {
                    return Done::Failed {
                        why: format!(
                            "the power plan already holds a cap of {highest} MHz, below the lowest \
                             this app sets"
                        ),
                        held: None,
                    };
                }
                lines.push(format!(
                    "budget: the power plan already holds a cap of {highest} MHz, so the first move \
                     goes to {fits} MHz"
                ));
                mhz = fits;
            }
        }
        match ctx.caps.set(&ctx.cap, mhz, BUDGET_ACCOUNT) {
            Ok(change) => {
                lines.extend(change.lines);
                Done::Set(mhz)
            }
            Err(error) => {
                let held = budget_cap(ctx).map(|entry| entry.applied_mhz);
                Done::Failed { why: error.to_string(), held }
            }
        }
    }

    /// Takes the budget's cap away through the cap control, where it holds
    /// one. **Writes the power plan.**
    fn take_away(&self, ctx: &Ctx<'_>, lines: &mut Vec<String>) -> Done {
        if budget_cap(ctx).is_none() {
            return Done::TakenAway;
        }
        match ctx.caps.clear(&ctx.cap, BUDGET_ACCOUNT) {
            Ok(change) => {
                lines.extend(change.lines);
                Done::TakenAway
            }
            Err(error) => {
                let held = budget_cap(ctx).map(|entry| entry.applied_mhz);
                Done::Failed { why: error.to_string(), held }
            }
        }
    }

    /// Writes the highest draw seen at the floor to the file when it is at
    /// least a watt above the stored one. Returns whether it was stored.
    fn store_floor_seen(&self, ctx: &Ctx<'_>, lines: &mut Vec<String>) -> bool {
        let (seen, current) = {
            let mem = self.mem();
            (mem.governor.floor_seen_mw(), mem.file.clone())
        };
        let (Some(seen), Ok(current)) = (seen, current) else { return false };
        let stored = current.floor_draw_seen_mw;
        if stored.is_some_and(|stored| seen < stored.saturating_add(FLOOR_STORE_STEP_MW)) {
            return false;
        }
        let Some((dir, trust)) = ctx.folder() else { return false };
        let next = BudgetFile { floor_draw_seen_mw: Some(seen), ..current };
        match file::save(dir, trust, &next) {
            Ok(()) => {
                self.mem().file = Ok(next);
                lines.push(format!(
                    "budget: the highest CPU package draw seen with the cap at its floor is {} W",
                    w(seen)
                ));
                true
            }
            Err(why) => {
                lines.push(format!(
                    "budget: the highest draw seen at the floor, {} W, could not be stored: {why}",
                    w(seen)
                ));
                false
            }
        }
    }

    /// What a start of the service says about the clamp, on every engine
    /// taken into use: with the budget on, that the clamp starts with no cap
    /// (the first engine of the process), or goes on as it was (one that
    /// replaces another). Writes nothing.
    pub(crate) fn at_start(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let mut mem = self.mem();
        let Some(file) = mem.file.as_ref().ok().filter(|file| file.enabled) else {
            return Vec::new();
        };
        let allowance = match allowance(file, ctx.rating_mw) {
            Ok(mw) => format!("an allowance of {} W", w(mw)),
            Err(why) => format!("no allowance yet ({why})"),
        };
        if mem.announced {
            return vec![format!(
                "budget: the adapter budget is on, with {allowance}, and the clamp goes on as it \
                 was in this run of the service"
            )];
        }
        mem.announced = true;
        vec![format!(
            "budget: the adapter budget is on, with {allowance}: the clamp starts with no cap, and \
             sets one only when the draw calls for it"
        )]
    }
}

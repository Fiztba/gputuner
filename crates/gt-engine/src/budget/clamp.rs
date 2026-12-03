//! The clamp in the engine ("The clamp, second design: a standing cap"):
//! each sampling pass, with the budget on, feeds the governor
//! ([`super::governor`]) one reading, and its moves go through the engine's
//! own cap control ([`crate::cpu_cap`]) with the account [`BUDGET_ACCOUNT`],
//! journal first: **each move writes the power plan**. The cap's watch, its
//! put-back at a stop, a shutdown and the next start are the cap control's,
//! as for any cap.
//!
//! - *The reading* takes the power state and the draws from one sample; the
//!   GPUs' highest limits from the engine's controls (read again at most
//!   every [`LIMITS_REFRESH_MS`], and at once when the budget is switched
//!   on); the curve in use from the numbers' file ([`super::curve::in_use`]).
//!   The GPUs' limits are read **before** the budget's operation is taken
//!   and only stored under it ([`Budget::fetch`], [`Budget::keep`]): a read
//!   is a vendor call, and one that hangs must not hold up a stop, a
//!   switch-off or any request. A GPU that rests ("The idle GPU") is not
//!   read by the budget's own work: what was read of it last stands, and
//!   it is "not known" where nothing was; a switch-on and the start of the
//!   calibration of the CPU minimum, which a client asks on purpose, read
//!   it.
//! - *What the governor is told about the cap* is what the cap control's
//!   journal holds for the budget ([`budget_cap`]): when somebody else
//!   replaces the value, the control drops the cap as built, and the
//!   governor sees that it holds none; a second loss within ten minutes
//!   stops it, so the two never fight.
//! - *A first move* is held to the cap the plan already holds (this app only
//!   lowers), read from the cap's state at that moment.
//! - *What is kept:* a draw the governor saw at a cap that is a watt or more
//!   above what the curve in use gives there, and the highest draw seen at
//!   the floor, both in the numbers' file.
//! - *What is logged:* the share, the standing cap and why at every change,
//!   every move with the draws that caused it, the cap control's own lines,
//!   and every change of the clamp's status.
//! - *The event* `budget` goes out when the status, its reason, the cap, the
//!   allowance, the share, the standing cap or what fits beside the GPUs
//!   changes, or a higher draw is stored; the draws of each second are in
//!   the state `get_budget` answers, not in an event of their own.

use gt_core::budget::{
    allowance_mw, total_draw_limit_in_use, watts_text, ClampState, ClampStatus,
};
use gt_core::cpu_cap::{lowest_cap, CpuCapStatus, CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};
use gt_core::guard::limit_in_use_mw;
use gt_core::{GpuId, SystemSample};

use super::curve;
use super::governor::{self, Action, Decision, Done, GpuDraw, Reading};
use super::{file, Budget, BudgetFile, Ctx, Fetched, GpuLimit, LimitRead, Limits};
use crate::cpu_cap::CapEntry;
use crate::tuning::store::Phase;

/// The account every move of the clamp is written for, in the cap's journal
/// and the log.
pub const BUDGET_ACCOUNT: &str = "the adapter budget";

/// How often the GPUs' highest limits are read again while the budget is
/// on, in milliseconds of the steady clock (`Ctx::steady_ms`).
pub const LIMITS_REFRESH_MS: u64 = 10_000;

/// How much higher than the stored figure the floor draw seen must be for
/// the file to be written again, in milliwatts.
const FLOOR_STORE_STEP_MW: u32 = 1_000;

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// The total draw limit in use from the numbers' file and the adapter
/// rating: the lower of the user's own limit (or the rating), never above
/// the rating, and the limit the drain guard learned
/// ([`gt_core::guard::limit_in_use_mw`]). `None` without a rating. Pure.
pub(super) fn limit_in_use(file: &BudgetFile, rating_mw: Option<u32>) -> Option<u32> {
    let own = total_draw_limit_in_use(rating_mw, file.total_draw_limit_mw)
        .map(|limit| rating_mw.map_or(limit, |rating| limit.min(rating)));
    limit_in_use_mw(own, file.learned.map(|learned| learned.mw))
}

/// The clamp's band from the numbers' file and the adapter rating: the band
/// of the total draw limit in use ([`curve::band_of`]); `None` without a
/// limit in use, where there is no allowance either. Pure.
pub(super) fn band(file: &BudgetFile, rating_mw: Option<u32>) -> Option<u32> {
    curve::band_of(limit_in_use(file, rating_mw))
}

/// The allowance from the numbers' file and the adapter rating: the total
/// draw limit in use ([`limit_in_use`]) less the system reserve, or why
/// there is none. Pure.
pub(super) fn allowance(file: &BudgetFile, rating_mw: Option<u32>) -> Result<u32, String> {
    let Some(limit) = limit_in_use(file, rating_mw) else {
        return Err("no adapter rating is stored, so there is no allowance to keep".to_owned());
    };
    let Some(reserve) = file.reserve.map(|reserve| reserve.mw) else {
        return Err("no system reserve is stored, so there is no allowance to keep".to_owned());
    };
    allowance_mw(limit, reserve).ok_or_else(|| {
        let learned = file.learned.is_some_and(|learned| learned.mw == limit);
        let whose = if learned { " (the one the drain guard learned)" } else { "" };
        format!(
            "the total draw limit in use, {} W{whose}, leaves nothing beside the system reserve of {} W",
            w(limit),
            w(reserve)
        )
    })
}

/// The GPUs' highest limits together, or why one of them is not known.
/// Pure.
pub(super) fn limits_sum(each: &[(GpuId, Result<u32, String>)]) -> Result<u32, String> {
    each.iter().try_fold(0u32, |sum, (gpu, limit)| match limit {
        Ok(mw) => Ok(sum.saturating_add(*mw)),
        Err(why) => Err(format!(
            "the highest power limit of GPU {gpu} is not known ({why}), so the CPU's share cannot \
             be worked out"
        )),
    })
}

/// The GPUs' limits in force together, or `None` while one is not known.
/// Pure.
pub(super) fn in_force_sum(each: &[GpuLimit]) -> Option<u32> {
    each.iter().try_fold(0u32, |sum, limit| Some(sum.saturating_add(limit.in_force?)))
}

/// The clamp of a budget that is off: status `off`, and the figures that
/// would hold if it were switched on now, as far as the numbers are known.
/// No allowance (no rating or no reserve): nothing after it. A GPU whose
/// highest limit is not known: none of the share's figures. No curve: no
/// standing cap. The GPUs' limits not read yet (`Err`): none of the
/// figures beside the GPUs. The cap held and the draws stay empty. Pure.
pub(super) fn would_hold(file: &BudgetFile, rating_mw: Option<u32>, limits: &Result<Vec<GpuLimit>, String>) -> ClampState {
    let mut state = ClampState::off();
    let Ok(allowance) = allowance(file, rating_mw) else { return state };
    state.allowance_mw = Some(allowance);
    let Ok(limits) = limits else {
        state.set_fitting(Some(allowance), None);
        return state;
    };
    state.set_fitting(Some(allowance), in_force_sum(limits));
    let Ok(highest) = limits_sum(&highest_of(limits)) else { return state };
    state.gpu_limits_mw = Some(highest);
    state.cpu_share_mw = gt_core::budget::cpu_share_mw(allowance, highest);
    let used = curve::in_use(&file.cpu_curve, &file.curve_draw_seen_mw);
    if let Ok(rule) = curve::rule(&used, &Ok(allowance), &Ok(highest), band(file, rating_mw)) {
        state.standing_cap_mhz = Some(rule.standing.cap_mhz());
        if let curve::Standing::Floor { over_by_mw } = rule.standing {
            state.over_by_mw = Some(over_by_mw);
        }
    }
    state
}

/// Each GPU's highest limit alone.
fn highest_of(limits: &[GpuLimit]) -> Vec<(GpuId, Result<u32, String>)> {
    limits.iter().map(|limit| (limit.gpu.clone(), limit.highest.clone())).collect()
}

/// The clamp as clients see it: the governor's state, with the allowance
/// and what fits beside the GPUs worked out from the numbers as they are
/// now. Pure.
pub(super) fn view(governor: &governor::Governor, allowance: Result<u32, String>) -> ClampState {
    let mut state = governor.state().clone();
    state.allowance_mw = allowance.as_ref().ok().copied();
    let allowance_mw = state.allowance_mw;
    state.set_fitting(allowance_mw, governor.limits_mw());
    // The share follows the numbers at once; the standing cap is the one
    // set, which follows at the next pass.
    if let (Some(allowance), Some(limits)) = (state.allowance_mw, state.gpu_limits_mw) {
        state.cpu_share_mw = gt_core::budget::cpu_share_mw(allowance, limits);
    }
    if let Err(why) = allowance {
        if state.status != ClampStatus::Unavailable {
            state.status = ClampStatus::Unavailable;
            state.reason = Some(why);
            state.over_by_mw = None;
        }
        state.cpu_share_mw = None;
        state.standing_cap_mhz = None;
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
            "on battery (or the power state is not known), where the cap is a mains value: \
             nothing is moved until a sample says mains again"
                .to_owned()
        }
        ClampStatus::Idle => "idle: the budget holds no cap yet".to_owned(),
        ClampStatus::Holding => match state.cap_mhz {
            Some(cap) => format!("holding the CPU to its share with a cap of {cap} MHz"),
            None => "holding the CPU to its share".to_owned(),
        },
        ClampStatus::AtFloor => format!(
            "at the floor: the cap is at {CPU_CAP_FLOOR_MHZ} MHz and the budget cannot be met by \
             {} W, which the CPU alone cannot make up",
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
        || before.fitting_none != after.fitting_none
        || before.gpu_limits_mw != after.gpu_limits_mw
        || before.cpu_share_mw != after.cpu_share_mw
        || before.standing_cap_mhz != after.standing_cap_mhz
}

impl Budget {
    /// Reads every GPU's limits through the engine's controls: **a vendor
    /// call for each GPU read**, so never with the operation held (that
    /// would make a stop, a switch-off and every request wait behind a
    /// driver call that hangs). A GPU that rests is not read unless `wake`.
    /// The read is stored by [`Budget::keep`], once the operation is held
    /// where the caller takes it.
    pub(crate) fn fetch(&self, ctx: &Ctx<'_>, wake: bool) -> Fetched {
        debug_assert!(!super::holding_op(), "the GPUs' limits are read with the budget's operation held");
        let ticket = {
            let mut mem = self.mem();
            mem.limits_asked = mem.limits_asked.saturating_add(1);
            mem.limits_asked
        };
        let at_steady_ms = self.steady_ms();
        let read = ctx.limits.highest_limits(wake);
        Fetched { ticket, at_steady_ms, read }
    }

    /// Stores a read made by [`Budget::fetch`], unless a read that began
    /// later is stored already. A GPU that rests keeps what was read of it
    /// last, or is "not known" ([`super::RESTING_UNREAD`]) where nothing
    /// was. Memory only.
    pub(crate) fn keep(&self, fetched: Fetched) {
        let mut mem = self.mem();
        if mem.limits.as_ref().is_some_and(|known| known.ticket > fetched.ticket) {
            return;
        }
        let before = mem.limits.as_ref().map(|known| known.each.as_slice()).unwrap_or_default();
        let each = fetched
            .read
            .into_iter()
            .map(|read| match read {
                LimitRead::Read(limit) => limit,
                LimitRead::Resting(gpu) => before.iter().find(|limit| limit.gpu == gpu).cloned().unwrap_or(GpuLimit {
                    gpu,
                    highest: Err(super::RESTING_UNREAD.to_owned()),
                    in_force: None,
                }),
            })
            .collect();
        mem.limits = Some(Limits { at_steady_ms: fetched.at_steady_ms, ticket: fetched.ticket, each });
    }

    /// For a client's request that changes the numbers and publishes the
    /// state (the reserve, the user's own limit, a forget, a new rating):
    /// with the budget off, the GPUs' limits are read first, before the
    /// operation is taken (not those of a GPU that rests), so that what the
    /// state says would hold is worked out from limits as they are. Nothing
    /// with the budget on, where the clamp's passes keep them.
    pub(super) fn fetch_for_request(&self, ctx: &Ctx<'_>) -> Option<Fetched> {
        let off = self.mem().file.as_ref().is_ok_and(|file| !file.enabled);
        self.fetch_if(ctx, off, false)
    }

    /// [`Budget::fetch`] when `due`, else nothing.
    pub(super) fn fetch_if(&self, ctx: &Ctx<'_>, due: bool, wake: bool) -> Option<Fetched> {
        due.then(|| self.fetch(ctx, wake))
    }

    /// [`Budget::keep`] of a read, when one was made.
    pub(super) fn keep_if(&self, fetched: Option<Fetched>) {
        if let Some(fetched) = fetched {
            self.keep(fetched);
        }
    }

    /// The GPUs' limits as read last; why they are not known before the
    /// first read on an engine with GPUs. Memory only.
    pub(super) fn known_limits(&self, ctx: &Ctx<'_>) -> Result<Vec<GpuLimit>, String> {
        super::known_limits(&self.mem(), ctx.gpu_count)
    }

    /// Every GPU's highest limit as read last, or why they are not known.
    /// Memory only.
    pub(super) fn gpu_limits(&self, ctx: &Ctx<'_>) -> Result<Vec<(GpuId, Result<u32, String>)>, String> {
        self.known_limits(ctx).map(|limits| highest_of(&limits))
    }

    /// The GPUs' highest limits together as read last, or why it is not
    /// known. Memory only.
    pub(super) fn limits_total(&self, ctx: &Ctx<'_>) -> Result<u32, String> {
        self.gpu_limits(ctx).and_then(|each| limits_sum(&each))
    }

    /// Whether the clamp's pass is to read the GPUs' limits before it takes
    /// the operation: with the budget on, when they were never read, when
    /// the last read is [`LIMITS_REFRESH_MS`] old, or when a GPU that was
    /// resting when last read (and so is not known) shows a sample of its
    /// limit in this pass: it is awake now. Memory only.
    pub(super) fn clamp_read_due(&self, ctx: &Ctx<'_>) -> bool {
        let mem = self.mem();
        if !mem.file.as_ref().is_ok_and(|file| file.enabled) {
            return false;
        }
        let Some(known) = &mem.limits else { return true };
        if ctx.steady_ms.saturating_sub(known.at_steady_ms) >= LIMITS_REFRESH_MS {
            return true;
        }
        let unread = |gpu: &GpuId| {
            known.each.iter().any(|limit| limit.gpu == *gpu && limit.highest.as_ref().err().is_some_and(|why| why == super::RESTING_UNREAD))
        };
        mem.gpus.iter().any(|(gpu, draw)| draw.limit_mw.is_some() && unread(gpu))
    }

    /// The reading for the governor from `sample` and the GPUs of its pass.
    /// The GPUs' limits as read last. Memory and the cap's journal only.
    pub(super) fn reading(&self, ctx: &Ctx<'_>, file: &BudgetFile, sample: Option<&SystemSample>, mut gpus: Vec<GpuDraw>) -> Reading {
        let held = budget_cap(ctx);
        if gpus.len() < ctx.gpu_count {
            gpus.resize(ctx.gpu_count, GpuDraw { draw_mw: None, limit_mw: None });
        }
        Reading {
            steady_ms: ctx.steady_ms,
            on_ac: sample.and_then(|sample| sample.on_ac),
            cpu_mw: sample.and_then(|sample| sample.cpu_package_power_mw),
            gpus,
            allowance_mw: allowance(file, ctx.rating_mw),
            band_mw: band(file, ctx.rating_mw),
            gpu_limits_mw: self.limits_total(ctx),
            curve: curve::in_use(&file.cpu_curve, &file.curve_draw_seen_mw),
            held_mhz: held.as_ref().map(|entry| entry.applied_mhz),
            highest_mhz: held.as_ref().and_then(|entry| lowest_cap(&entry.before_mhz)),
        }
    }

    /// One sampling pass for the clamp, with the GPUs noted for it. Does
    /// nothing while the budget is off. A move **writes the power plan**,
    /// through the cap control. Returns the lines for the log. Called with
    /// the operation held.
    pub(super) fn clamp_pass(&self, ctx: &Ctx<'_>, sample: &SystemSample, gpus: Vec<GpuDraw>) -> Vec<String> {
        let Some(file) = self.mem().file.clone().ok().filter(|file| file.enabled) else {
            return Vec::new();
        };
        // The drain guard first, with the same sample: a limit it learns is
        // in this very pass's reading, and its trim a ceiling on this
        // pass's decision.
        let mut lines = Vec::new();
        let fed = self.guard_pass(ctx, file, sample, &gpus, &mut lines);
        let reading = self.reading(ctx, &fed.file, Some(sample), gpus);
        let trim = self.place_ceiling(&fed, &reading, &mut lines);
        let (before, decision) = {
            let mut mem = self.mem();
            let before = mem.governor.state().clone();
            (before, mem.governor.decide(&reading))
        };
        let (said, notable) = self.carry(ctx, before, decision);
        lines.extend(said);
        let noted = self.note_trim(trim, &mut lines);
        if notable || fed.notable || noted {
            self.publish(ctx);
        }
        lines
    }

    /// One sampling pass while the budget is off, no calibration is under
    /// way and the numbers' file was read: the state then says what would
    /// hold if the budget were switched on now, from the GPUs' limits too,
    /// and those change behind the budget's back (a profile applied). The
    /// figures are worked out again, with the GPUs' limits read only when a
    /// GPU's sample of this pass shows a limit in force other than the one
    /// read last, and otherwise as they were read last, however long ago
    /// (a read made because time has passed would keep a resting GPU
    /// awake on every machine that has the numbers and leaves the budget
    /// off); when they
    /// differ from what the clients were last told, the state is published,
    /// once. The first pass of a process only notes them. Reads the GPUs'
    /// controls when it reads, before the operation is taken, and not those
    /// of a GPU that rests; writes nothing.
    pub(crate) fn off_pass(&self, ctx: &Ctx<'_>) {
        // Never read because time has passed: the budget is off on most
        // machines for good, and a read of a GPU's controls every ten
        // seconds would keep a GPU that could rest awake ("The idle GPU").
        // A sample that shows a limit comes from a GPU that is awake.
        let due = {
            let mem = self.mem();
            let off = mem.file.as_ref().ok().filter(|file| !file.enabled && mem.run.is_none());
            off.is_some_and(|file| allowance(file, ctx.rating_mw).is_ok())
        } && self.limits_moved();
        let fetched = self.fetch_if(ctx, due, false);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        // Looked at again under the operation: a switch-on or a calibration
        // that came in between wins.
        let file = {
            let mem = self.mem();
            match &mem.file {
                Ok(file) if !file.enabled && mem.run.is_none() => file.clone(),
                _ => return,
            }
        };
        let limits = match allowance(&file, ctx.rating_mw) {
            Ok(_) => self.known_limits(ctx),
            Err(_) => Ok(Vec::new()),
        };
        let now = would_hold(&file, ctx.rating_mw, &limits);
        let changed = {
            let mut mem = self.mem();
            match &mem.off_told {
                Some(told) => *told != now,
                None => {
                    mem.off_told = Some(now);
                    false
                }
            }
        };
        if changed {
            self.publish(ctx);
        }
    }

    /// Whether a GPU's sample of the newest pass shows a limit in force
    /// other than the one read last with the GPUs' limits. From memory.
    /// With no limits read yet, a sample that shows a limit is news too;
    /// with no sample that shows one (no GPU, or every GPU resting),
    /// nothing has moved.
    fn limits_moved(&self) -> bool {
        let mem = self.mem();
        mem.newest_gpus.iter().any(|(gpu, draw)| {
            let known = mem.limits.as_ref();
            let read = known
                .and_then(|known| known.each.iter().find(|limit| limit.gpu == *gpu))
                .and_then(|limit| limit.in_force);
            draw.limit_mw.is_some_and(|sampled| read != Some(sampled))
        })
    }

    /// Sets the standing cap at once, whatever the power state: what a
    /// switch-on does. **Writes the power plan**, through the cap control.
    /// Returns the lines for the log. Called with the operation held, with
    /// the GPUs' limits read just before it was taken
    /// ([`Budget::set_enabled`]).
    pub(super) fn clamp_stand(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some(file) = self.mem().file.clone().ok().filter(|file| file.enabled) else {
            return Vec::new();
        };
        // Each GPU as the newest pass read it, and its limit in force as
        // read for the switch-on where that pass did not have it: so that
        // the answer to the switch-on already says what sustained limit
        // fits.
        let limits = self.known_limits(ctx).unwrap_or_default();
        let newest_gpus = self.mem().newest_gpus.clone();
        let gpus = limits
            .iter()
            .map(|limit| {
                let seen = newest_gpus.iter().find(|(id, _)| *id == limit.gpu).map(|(_, gpu)| *gpu);
                GpuDraw {
                    draw_mw: seen.and_then(|gpu| gpu.draw_mw),
                    limit_mw: seen.and_then(|gpu| gpu.limit_mw).or(limit.in_force),
                }
            })
            .collect();
        let newest = self.mem().newest;
        let reading = self.reading(ctx, &file, newest.as_ref(), gpus);
        let (before, decision) = {
            let mut mem = self.mem();
            let before = mem.governor.state().clone();
            (before, mem.governor.stand(&reading))
        };
        self.carry_out(ctx, before, decision)
    }

    /// One look without a pass for the clamp: it lets go when no pass has
    /// come for ten seconds, and moves nothing. Called with the operation
    /// held.
    pub(super) fn clamp_tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if !self.enabled() {
            return Vec::new();
        }
        let held = budget_cap(ctx).map(|entry| entry.applied_mhz);
        let (before, decision) = {
            let mut mem = self.mem();
            let before = mem.governor.state().clone();
            (before, mem.governor.tick(ctx.steady_ms, held))
        };
        self.carry_out(ctx, before, decision)
    }

    /// Carries out the governor's decision through the cap control, tells
    /// the governor how it went, keeps a higher draw seen, and says what
    /// changed: the lines for the log, and the event when it is notable.
    fn carry_out(&self, ctx: &Ctx<'_>, before: ClampState, decision: Decision) -> Vec<String> {
        let (lines, notable) = self.carry(ctx, before, decision);
        if notable {
            self.publish(ctx);
        }
        lines
    }

    /// As [`Budget::carry_out`], without the event: the lines, and whether
    /// the change is one the clients are to be told of.
    fn carry(&self, ctx: &Ctx<'_>, before: ClampState, decision: Decision) -> (Vec<String>, bool) {
        let mut lines: Vec<String> =
            decision.lines.iter().map(|line| format!("budget: {line}")).collect();
        let done = match decision.action {
            Action::Leave => None,
            Action::Set(mhz) => Some(self.move_cap(ctx, mhz, &mut lines)),
        };
        if let Some(done) = done {
            let said = self.mem().governor.done(ctx.steady_ms, done);
            lines.extend(said.into_iter().map(|line| format!("budget: {line}")));
        }
        let mut stored = self.store_floor_seen(ctx, &mut lines);
        if let Some(seen) = decision.seen {
            stored |= self.store_seen(ctx, seen, &mut lines);
        }
        let after = self.mem().governor.state().clone();
        if before.status != after.status || before.reason != after.reason {
            lines.push(format!("budget: the clamp is now {}", status_words(&after)));
        }
        (lines, stored || notable(&before, &after))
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
                    "budget: the power plan already holds a cap of {highest} MHz, so the cap goes \
                     to {fits} MHz"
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

    /// Writes `next` to the file and memory; the line for the log when it
    /// could not be written.
    pub(super) fn save_file(&self, ctx: &Ctx<'_>, next: BudgetFile) -> Result<(), String> {
        let Some((dir, trust)) = ctx.folder() else {
            return Err("this engine has no data folder it writes".to_owned());
        };
        file::save(dir, trust, &next).map_err(|why| why.to_string())?;
        self.mem().file = Ok(next);
        Ok(())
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
        if ctx.folder().is_none() {
            return false;
        }
        match self.save_file(ctx, BudgetFile { floor_draw_seen_mw: Some(seen), ..current }) {
            Ok(()) => {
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

    /// Takes a draw the governor saw at a cap into the file, when it is at
    /// least a watt above what the curve in use gives there. Returns whether
    /// it was stored; the standing cap follows at the next pass.
    fn store_seen(&self, ctx: &Ctx<'_>, seen: gt_core::budget::CurvePoint, lines: &mut Vec<String>) -> bool {
        let Ok(current) = self.mem().file.clone() else { return false };
        let mut kept = current.curve_draw_seen_mw.clone();
        if !curve::note_seen(&mut kept, &current.cpu_curve, seen) || ctx.folder().is_none() {
            return false;
        }
        let at = curve::bucket(seen.cap_mhz);
        match self.save_file(ctx, BudgetFile { curve_draw_seen_mw: kept, ..current }) {
            Ok(()) => {
                lines.push(format!(
                    "budget: the CPU package drew {} W at {at} MHz, more than the curve says: kept, \
                     and the standing cap is worked out with it from now on",
                    w(seen.mw)
                ));
                true
            }
            Err(why) => {
                lines.push(format!(
                    "budget: the draw of {} W seen at {at} MHz could not be stored: {why}",
                    w(seen.mw)
                ));
                false
            }
        }
    }

    /// The share and the standing cap with why, from the numbers as they are
    /// now, in the words of the log; or why there is none. The GPUs' limits
    /// as read last.
    pub(super) fn rule_line(&self, ctx: &Ctx<'_>) -> String {
        let Ok(file) = self.mem().file.clone() else {
            return "the budget's numbers' file cannot be used".to_owned();
        };
        let limits = self.limits_total(ctx);
        let used = curve::in_use(&file.cpu_curve, &file.curve_draw_seen_mw);
        match curve::rule(&used, &allowance(&file, ctx.rating_mw), &limits, band(&file, ctx.rating_mw)) {
            Ok(rule) => curve::rule_words(&rule),
            Err(why) => format!("there is no standing cap yet: {why}"),
        }
    }

    /// What a start of the service says about the clamp, on every engine
    /// taken into use: with the budget on, the share and the standing cap
    /// that is set as soon as the first sample on mains has come (the first
    /// engine of the process, and every engine taken into use before the
    /// budget has had a sample: discovery may build two in one start), or
    /// that the clamp goes on as it was (one that replaces another after
    /// that). Writes nothing; with the budget on it reads the GPUs'
    /// controls first (not those of a GPU that rests), with nothing locked.
    pub(crate) fn at_start(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let fetched = self.fetch_if(ctx, self.enabled(), false);
        self.keep_if(fetched);
        self.started(ctx)
    }

    /// [`Budget::at_start`] with the GPUs' limits as read last: also what a
    /// numbers' file read late says ([`Budget::tick`], with the operation
    /// held).
    pub(super) fn started(&self, ctx: &Ctx<'_>) -> Vec<String> {
        // A calibration the process before stopped without ending.
        let mut lines = self.stamp_left(ctx);
        lines.extend(self.clamp_at_start(ctx));
        lines
    }

    /// [`Budget::at_start`] for the clamp.
    fn clamp_at_start(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some(file) = self.mem().file.clone().ok().filter(|file| file.enabled) else {
            return Vec::new();
        };
        let allowance = match allowance(&file, ctx.rating_mw) {
            Ok(mw) => format!("an allowance of {} W", w(mw)),
            Err(why) => format!("no allowance yet ({why})"),
        };
        let rule = self.rule_line(ctx);
        let mut mem = self.mem();
        // Only a clamp that has had a sample has anything to go on with.
        if mem.announced && mem.newest.is_some() {
            return vec![format!(
                "budget: the adapter budget is on, with {allowance}, and the clamp goes on as it \
                 was in this run of the service; {rule}"
            )];
        }
        mem.announced = true;
        vec![format!(
            "budget: the adapter budget is on, with {allowance}; {rule}; the standing cap is set as \
             soon as the first sample on mains has come"
        )]
    }
}

//! The drain guard in the engine ("The guard steps down by itself"): each
//! sampling pass with the budget on and no calibration under way feeds the
//! pure rule ([`super::guard`]) and then the hold ([`super::hold`]); what
//! they say is carried out here.
//!
//! - *The hold* is written through the CPU limits' own seam
//!   ([`crate::cpu_cap::CpuCap::hold`]: journal first, read back, watched),
//!   **which writes the power plan**. The plan holds, for each group, the
//!   lower of the user's limit and the hold. A write that fails ends the
//!   hold.
//! - *Ending at once:* a reading on battery, a gap in the readings, the
//!   watch ending every hold because somebody else changed the plan, a
//!   calibration, the budget switched off.
//! - *The newest drain* is written to the numbers' file when it begins and
//!   when its hold ends; how low the hold went is kept in memory between.
//!   Nothing is learned.
//! - *At the floor:* a proof with every group held at its floor asks the
//!   safeguard, once for the hold, to set a GPU's raised limit aside.

use gt_core::budget::total_draw_limit_in_use;
use gt_core::cpu_cap::{CpuCapStatus, CpuLimit};
use gt_core::guard::{holds_words, Drain, DrainSign};
use gt_core::SystemSample;

use super::guard::{proof_name, GuardReading};
use super::hold::{Group, HoldReading};
use super::{measured_of, Budget, BudgetFile, Ctx};

/// The account the guard's hold is written for.
pub const HOLD_ACCOUNT: &str = "the drain guard";

/// What a drain's sign is called in the log.
fn sign_name(sign: DrainSign) -> &'static str {
    match sign {
        DrainSign::Sag => "a sag",
        DrainSign::Discharging => "the battery discharging on mains",
    }
}

impl Budget {
    /// The guard's part of a pass, with the budget on and no calibration
    /// under way. Called with the operation held. Returns the lines for the
    /// log and whether the clients are to be told.
    pub(super) fn guard_pass(&self, ctx: &Ctx<'_>, file: &BudgetFile, sample: &SystemSample) -> (Vec<String>, bool) {
        let mut lines = Vec::new();
        let mut notable = self.watch_ended(ctx, &mut lines);
        let limit_mw = total_draw_limit_in_use(ctx.rating_mw, file.total_draw_limit_mw);
        let reserve_mw = file.reserve.map(|reserve| reserve.mw);
        let reading = {
            let mem = self.mem();
            GuardReading {
                steady_ms: ctx.steady_ms,
                unix_ms: ctx.now_ms,
                on_ac: sample.on_ac,
                battery_present: sample.battery_present,
                discharging: sample.discharging,
                battery_percent: sample.battery_percent,
                battery_voltage_mv: sample.battery_voltage_mv,
                // The package and the GPUs, an unread GPU at its limit.
                draw_mw: measured_of(&mem, &ctx.gpu_ids, 0, 0).total_mw,
                reserve_mw,
                limit_mw,
            }
        };
        let (answer, changed) = {
            let mut mem = self.mem();
            let before = mem.guard.status();
            let settling = mem.guard.settling_until_steady_ms();
            let answer = mem.guard.feed(&reading);
            if answer.sag.is_some() {
                mem.last_sag = answer.sag;
            }
            let settled = settling != mem.guard.settling_until_steady_ms();
            (answer.clone(), settled || before != Some((answer.status, answer.reason.clone())))
        };
        lines.extend(answer.lines.iter().map(|line| format!("budget: {line}")));
        notable |= changed || answer.new_sag || answer.sag_ended || answer.broken;
        if answer.on_battery || answer.broken {
            let why = if answer.broken { "a gap in the readings" } else { "the machine runs on battery" };
            let ended = self.end_hold(ctx, why);
            notable |= !ended.is_empty();
            lines.extend(ended);
            return (lines, notable);
        }
        // The groups are read only when a hold begins: a read of the plan.
        let groups = if answer.sign.begins.is_some() && !self.holding() { groups(ctx) } else { Ok(Vec::new()) };
        let fed = {
            let mut mem = self.mem();
            let status = mem.hold.status();
            let fed = mem.hold.feed(&HoldReading {
                steady_ms: ctx.steady_ms,
                sign: answer.sign,
                proof: answer.proof.is_some(),
                groups: groups.as_deref().unwrap_or_default(),
                limits: ctx.caps.limits(),
                speeds: sample.cpu_class_mhz,
            });
            // How low the hold went, in memory; the file has it at the end.
            if fed.began.is_none() && mem.hold.active() {
                let lowest = mem.hold.lowest().to_vec();
                if let Some(drain) = mem.drain.as_mut() {
                    drain.lowest = lowest;
                }
            }
            notable |= status != mem.hold.status();
            fed
        };
        lines.extend(fed.lines.iter().map(|line| format!("budget: {line}")));
        if let Some(sign) = fed.began {
            notable = true;
            let total_mw = answer.draw_mw.zip(reserve_mw).map(|(draw, reserve)| draw.saturating_add(reserve));
            let lowest = self.mem().hold.lowest().to_vec();
            let drain = Drain { at_unix_s: ctx.now_ms / 1_000, sign, total_mw, lowest };
            match &groups {
                Ok(groups) if !groups.is_empty() => lines.push(format!(
                    "budget: drain sign: {}. The guard steps the CPU down: {}.",
                    sign_name(sign),
                    holds_words(self.mem().hold.holds())
                )),
                Ok(_) => lines.push(format!("budget: drain sign: {}. No group of cores to hold.", sign_name(sign))),
                Err(why) => {
                    lines.push(format!("budget: drain sign: {}. The CPU limits cannot be set: {why}", sign_name(sign)))
                }
            }
            lines.extend(self.keep_drain(ctx, drain));
        }
        if !fed.write.is_empty() {
            notable = true;
            lines.extend(self.write_hold(ctx, fed.write));
        }
        if fed.ended {
            lines.extend(self.drain_lowest(ctx));
        }
        if fed.set_aside {
            notable = true;
            let proof = answer.proof.map_or("a proof", proof_name);
            lines.push("budget: every group is at its floor; a raised GPU limit is set aside.".to_owned());
            self.owe_battery_aside(format!(
                "the drain guard had proof that the battery helps on mains ({proof}) with every group of cores \
                 held at its floor"
            ));
        }
        (lines, notable)
    }

    /// The holds the CPU limits' watch ended since the last pass, because
    /// somebody else changed the plan, let go of. Returns whether one was.
    fn watch_ended(&self, ctx: &Ctx<'_>, lines: &mut Vec<String>) -> bool {
        let ended = ctx.caps.take_ended_holds();
        if ended.is_empty() {
            return false;
        }
        let gone = {
            let mut mem = self.mem();
            if !mem.hold.active() {
                return false;
            }
            mem.hold.drop_classes(&ended, ctx.steady_ms)
        };
        let classes: Vec<String> = ended.iter().map(usize::to_string).collect();
        lines.push(format!(
            "budget: the plan was changed by somebody else; the guard let go of class {}.",
            classes.join(", ")
        ));
        if gone {
            lines.push("budget: the guard's hold ends.".to_owned());
            lines.extend(self.drain_lowest(ctx));
        }
        true
    }

    /// Writes `write` through the CPU limits' seam; a write that fails ends
    /// the hold. **Writes the power plan.**
    fn write_hold(&self, ctx: &Ctx<'_>, write: Vec<CpuLimit>) -> Vec<String> {
        match ctx.caps.hold(&ctx.cap, write, HOLD_ACCOUNT) {
            Ok(change) => change.lines,
            Err(error) => {
                let mut lines = vec![format!("budget: the guard's hold could not be written: {error}")];
                lines.extend(self.end_hold(ctx, "its write failed"));
                lines
            }
        }
    }

    /// Ends the guard's hold at once, for `why`, every held group let go
    /// through the CPU limits' seam (**which writes the power plan**), and
    /// the newest drain written with how low it went. Nothing without a
    /// hold. Returns the lines for the log.
    pub(super) fn end_hold(&self, ctx: &Ctx<'_>, why: &str) -> Vec<String> {
        let write = {
            let mut mem = self.mem();
            if !mem.hold.active() {
                return Vec::new();
            }
            mem.hold.end(ctx.steady_ms)
        };
        let mut lines = vec![format!("budget: the guard's hold ends: {why}.")];
        if !write.is_empty() {
            match ctx.caps.hold(&ctx.cap, write, HOLD_ACCOUNT) {
                Ok(change) => lines.extend(change.lines),
                Err(error) => lines.push(format!("budget: the hold could not be taken away: {error}")),
            }
        }
        lines.extend(self.drain_lowest(ctx));
        lines
    }

    /// The newest drain with how low the hold went, written to the file.
    fn drain_lowest(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let drain = {
            let mut mem = self.mem();
            let lowest = mem.hold.lowest().to_vec();
            let Some(drain) = mem.drain.as_mut() else { return Vec::new() };
            drain.lowest = lowest;
            drain.clone()
        };
        self.keep_drain(ctx, drain)
    }

    /// Keeps `drain` as the newest, in memory and in the numbers' file.
    /// Returns a line when the file could not be written; none for an
    /// engine with no data folder it writes, which keeps it in memory only.
    fn keep_drain(&self, ctx: &Ctx<'_>, drain: Drain) -> Vec<String> {
        let current = {
            let mut mem = self.mem();
            mem.drain = Some(drain.clone());
            mem.file.clone()
        };
        let Ok(current) = current else { return Vec::new() };
        if ctx.folder().is_none() {
            return Vec::new();
        }
        match self.save_file(ctx, BudgetFile { last_drain: Some(drain), ..current }) {
            Ok(()) => Vec::new(),
            Err(why) => vec![format!("budget: the newest drain could not be stored: {why}")],
        }
    }
}

/// The groups of cores the hold can hold, from the CPU limits' state (a
/// read of the power plan), without a class this Windows has no setting
/// for; or why the CPU limits cannot be set.
fn groups(ctx: &Ctx<'_>) -> Result<Vec<Group>, String> {
    let state = ctx.caps.state(&ctx.cap);
    if state.status == CpuCapStatus::Unavailable {
        return Err(state.reason.unwrap_or_else(|| "they are unavailable.".to_owned()));
    }
    let Some(groups) = state.groups else {
        return Err("the groups of cores could not be read.".to_owned());
    };
    Ok(groups
        .iter()
        .filter(|group| !state.absent_classes.contains(&group.class))
        .map(|group| Group { class: group.class, top_mhz: group.top_mhz, kind: Some(group.kind) })
        .collect())
}

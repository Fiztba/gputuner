//! Switching the budget on and off, and the user's own total draw limit
//! ("The clamp", choices 3 and 4): both stored in the numbers' file with the
//! same discipline as the numbers.
//!
//! - *Switching on* is refused, with nothing changed and a sentence that
//!   says what is missing: with no data folder this engine writes, a
//!   numbers' file that cannot be read, a calibration under way, no adapter
//!   rating, no system reserve, a limit that leaves nothing beside the
//!   reserve, no energy meter, the cap unavailable here, a cap of this
//!   app's applied (clear it first), no curve of the CPU, and a GPU whose
//!   highest limit is not known. Once on, the standing cap is set at once
//!   through the cap control, **which writes the power plan**.
//! - *Switching off* takes the budget's cap away, if it holds one, through
//!   the cap control: **which writes the power plan**.
//! - *The total draw limit* is judged by
//!   [`gt_core::budget::check_total_draw_limit`]; `None` goes back to the
//!   adapter's rating.

use gt_core::budget::{check_total_draw_limit, watts_text};
use gt_core::cpu_cap::CpuCapStatus;

use super::clamp::{allowance, budget_cap, BUDGET_ACCOUNT};
use super::governor::Governor;
use super::ops::no_folder;
use super::{file, higher, Budget, BudgetChange, BudgetError, BudgetFile, Ctx};

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

impl Budget {
    /// The file as memory holds it, with the folder to write it to, or why
    /// nothing can be stored.
    pub(super) fn writable<'a>(
        &self,
        ctx: &'a Ctx<'_>,
    ) -> Result<(BudgetFile, (&'a std::path::Path, &'a gt_platform::secure_dir::Trust)), BudgetError> {
        let Some(folder) = ctx.folder() else {
            return Err(BudgetError::NotAvailable(no_folder(ctx.cap.home.memory_reason)));
        };
        let current = self.mem().file.clone().map_err(|why| {
            BudgetError::NotAvailable(format!(
                "the budget's numbers' file cannot be used, so nothing is stored: {why}"
            ))
        })?;
        Ok((current, folder))
    }

    /// Switches the budget on or off for the client `who`. See the module
    /// documentation for the refusals. Switching off **writes the power
    /// plan** where the budget holds a cap.
    pub(crate) fn set_enabled(
        &self,
        ctx: &Ctx<'_>,
        on: bool,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        // A switch-on reads every GPU's limits, a resting one too (a client
        // asks on purpose): before the operation is taken, so that no vendor
        // call is made with it held.
        let fetched = self.fetch_if(ctx, on, true);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        let (current, (dir, trust)) = self.writable(ctx)?;
        let words = if on { "on" } else { "off" };
        if current.enabled == on {
            let line = format!(
                "budget: switching the budget {words} was asked by {who}, and it is {words} \
                 already, so nothing was changed"
            );
            return Ok(BudgetChange { state: self.state(ctx), lines: vec![line] });
        }
        if on {
            if let Some(refusal) = self.on_refusal(ctx, &current) {
                return Err(refusal);
            }
        }
        let seen = self.mem().governor.floor_seen_mw();
        let next = BudgetFile {
            enabled: on,
            floor_draw_seen_mw: higher(current.floor_draw_seen_mw, seen),
            ..current
        };
        file::save(dir, trust, &next).map_err(BudgetError::Store)?;
        let allowance = allowance(&next, ctx.rating_mw);
        {
            let mut mem = self.mem();
            mem.file = Ok(next);
            mem.governor = Governor::new();
            mem.announced = true;
            // A new guard: it settles from its first reading on mains.
            mem.guard = super::guard::Guard::new();
            mem.guard_ceiling = None;
            mem.guard_trimming = false;
        }
        let mut lines = Vec::new();
        if on {
            let allowance = allowance.map_or_else(|why| why, |mw| format!("{} W", w(mw)));
            lines.push(format!(
                "budget: switched on by {who}, with an allowance of {allowance} for the CPU package \
                 and the GPUs together: the standing cap is set at once"
            ));
            lines.extend(self.clamp_stand(ctx));
        } else {
            lines.push(format!("budget: switched off by {who}"));
            lines.extend(self.release(ctx, who));
        }
        Ok(BudgetChange { state: self.publish(ctx), lines })
    }

    /// Why the budget may not be switched on now; `None` when it may.
    /// Reads the cap's state (the power plan), nothing else.
    fn on_refusal(&self, ctx: &Ctx<'_>, current: &BudgetFile) -> Option<BudgetError> {
        let not_available = |text: String| Some(BudgetError::NotAvailable(text));
        if self.under_way() {
            return Some(BudgetError::Underway(
                "a calibration is under way: switch the budget on once it has ended".to_owned(),
            ));
        }
        if ctx.rating_mw.is_none() {
            return not_available(
                "no adapter rating is stored: enter the rating printed on the power adapter, then \
                 switch the budget on"
                    .to_owned(),
            );
        }
        if current.reserve.is_none() {
            return not_available(
                "no system reserve is stored: measure it on battery with the calibration, or enter \
                 it, then switch the budget on"
                    .to_owned(),
            );
        }
        if let Err(why) = allowance(current, ctx.rating_mw) {
            return not_available(format!("{why}: lower the reserve or raise the limit first"));
        }
        if let Err(why) = &ctx.meter {
            return not_available(format!(
                "the CPU package's draw cannot be read here, so the budget has nothing to steer \
                 by: {why}"
            ));
        }
        let cap = ctx.caps.state(&ctx.cap);
        if cap.status == CpuCapStatus::Unavailable {
            let reason = cap.reason.unwrap_or_default();
            return not_available(format!(
                "the cap on the processor's frequency cannot be set here, so the budget has no \
                 lever: {reason}"
            ));
        }
        if let Some(entry) = ctx.caps.entry() {
            return Some(BudgetError::CapApplied(format!(
                "a cap of {} MHz on the processor's frequency is applied by hand: clear it first, \
                 then switch the budget on",
                entry.applied_mhz
            )));
        }
        if current.cpu_curve.is_empty() {
            return not_available(
                "no curve of the CPU is stored, so there is no cap to stand for its share: run the \
                 calibration of the CPU minimum on mains, which measures it, then switch the budget \
                 on"
                    .to_owned(),
            );
        }
        // As read for this switch-on, just before the operation was taken.
        if let Err(why) = self.limits_total(ctx) {
            return not_available(format!("{why}: switch the budget on once it can be read"));
        }
        None
    }

    /// Takes away the cap the budget holds, for a switch off by `who`.
    /// **Writes the power plan** where it holds one. Returns the lines.
    fn release(&self, ctx: &Ctx<'_>, who: &str) -> Vec<String> {
        let Some(entry) = budget_cap(ctx) else {
            return vec!["budget: it held no cap, so nothing was taken away".to_owned()];
        };
        let account = format!("{BUDGET_ACCOUNT}, switched off by {who}");
        match ctx.caps.clear(&ctx.cap, &account) {
            Ok(change) => change.lines,
            Err(error) => vec![format!(
                "budget: its cap of {} MHz could not be taken away: {error}; it stays in the power \
                 plan until it is cleared, the service stops, or the service starts next",
                entry.applied_mhz
            )],
        }
    }

    /// Stores the user's own total draw limit (`Some`, in milliwatts), or
    /// goes back to the adapter's rating (`None`), for the client `who`.
    /// Writes the numbers' file and nothing else; the clamp steers by it
    /// from its next pass.
    pub(crate) fn set_limit(
        &self,
        ctx: &Ctx<'_>,
        mw: Option<u32>,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        let fetched = self.fetch_for_request(ctx);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        let (current, (dir, trust)) = self.writable(ctx)?;
        if let Some(mw) = mw {
            let reserve = current.reserve.map(|reserve| reserve.mw);
            check_total_draw_limit(mw, ctx.rating_mw, reserve)?;
        }
        let was = current.total_draw_limit_mw;
        let next = BudgetFile { total_draw_limit_mw: mw, ..current };
        file::save(dir, trust, &next).map_err(BudgetError::Store)?;
        let allowance = allowance(&next, ctx.rating_mw)
            .map_or_else(|why| format!("none ({why})"), |mw| format!("{} W", w(mw)));
        self.mem().file = Ok(next);
        let was = was.map_or("the adapter's rating".to_owned(), |mw| format!("{} W", w(mw)));
        let line = match mw {
            Some(mw) => format!(
                "budget: the total draw limit is {} W, set by {who} (it was {was}); the allowance is \
                 {allowance}",
                w(mw)
            ),
            None => format!(
                "budget: the total draw limit is the adapter's rating again, for {who} (it was \
                 {was}); the allowance is {allowance}"
            ),
        };
        Ok(BudgetChange { state: self.publish(ctx), lines: vec![line] })
    }
}

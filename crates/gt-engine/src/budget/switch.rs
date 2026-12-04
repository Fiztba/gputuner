//! Switching the budget on and off, and the user's own total draw limit:
//! both stored in the numbers' file with the same discipline as the
//! numbers.
//!
//! - *Switching on* means that the guard watches. It is refused, with
//!   nothing changed and a sentence that says what is missing: with no data
//!   folder this engine writes, a numbers' file that cannot be read, a
//!   calibration under way, and whatever [`Budget::missing`] names (no
//!   adapter rating, no system reserve, no battery). Nothing is written to
//!   the power plan by it.
//! - *Switching off* ends a hold of the guard's at once, through the CPU
//!   limits' seam: **which writes the power plan** where a hold is in force.
//! - *The total draw limit* is judged by
//!   [`gt_core::budget::check_total_draw_limit`]; `None` goes back to the
//!   adapter's rating.

use gt_core::budget::{check_total_draw_limit, total_draw_limit_in_use, watts_text};

use super::ops::no_folder;
use super::{file, Budget, BudgetChange, BudgetError, BudgetFile, Ctx};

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
    /// plan** where the guard holds the CPU.
    pub(crate) fn set_enabled(
        &self,
        ctx: &Ctx<'_>,
        on: bool,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        let (current, (dir, trust)) = self.writable(ctx)?;
        let words = if on { "on" } else { "off" };
        if current.enabled == on {
            let line = format!("budget: {who} asked for it {words}; it is {words} already");
            return Ok(BudgetChange { state: self.state(ctx), lines: vec![line] });
        }
        if on {
            if self.under_way() {
                return Err(BudgetError::Underway("A calibration is under way. Wait for it to end.".to_owned()));
            }
            let missing = self.missing(ctx, &current);
            if !missing.is_empty() {
                return Err(BudgetError::NotAvailable(missing.join(" ")));
            }
        }
        let next = BudgetFile { enabled: on, ..current };
        file::save(dir, trust, &next).map_err(BudgetError::Store)?;
        let mut lines = Vec::new();
        {
            let mut mem = self.mem();
            mem.file = Ok(next);
            // A new guard: it settles from its first reading on mains.
            mem.guard = super::guard::Guard::new();
        }
        if on {
            lines.push(format!("budget: switched on by {who}: the drain guard watches"));
        } else {
            lines.push(format!("budget: switched off by {who}"));
            lines.extend(self.end_hold(ctx, "the budget was switched off"));
        }
        Ok(BudgetChange { state: self.publish(ctx), lines })
    }

    /// What is missing before the budget can be switched on, from `file` and
    /// the newest sample, each a short sentence: the adapter's rating, the
    /// system reserve, a limit above the reserve, and a battery. Memory only.
    pub(super) fn missing(&self, ctx: &Ctx<'_>, file: &BudgetFile) -> Vec<String> {
        let battery = self.mem().newest.map(|sample| sample.battery_present);
        missing_of(ctx.rating_mw, file, battery)
    }

    /// Stores the user's own total draw limit (`Some`, in milliwatts), or
    /// goes back to the adapter's rating (`None`), for the client `who`.
    /// Writes the numbers' file and nothing else; the guard judges by it
    /// from its next reading.
    pub(crate) fn set_limit(
        &self,
        ctx: &Ctx<'_>,
        mw: Option<u32>,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        let (current, (dir, trust)) = self.writable(ctx)?;
        if let Some(mw) = mw {
            let reserve = current.reserve.map(|reserve| reserve.mw);
            check_total_draw_limit(mw, ctx.rating_mw, reserve)?;
        }
        let was = current.total_draw_limit_mw;
        let next = BudgetFile { total_draw_limit_mw: mw, ..current };
        file::save(dir, trust, &next).map_err(BudgetError::Store)?;
        self.mem().file = Ok(next);
        let was = was.map_or("the rating".to_owned(), |mw| format!("{} W", w(mw)));
        let line = match mw {
            Some(mw) => format!("budget: the total draw limit is {} W, set by {who} (it was {was})", w(mw)),
            None => format!("budget: the total draw limit is the rating again, for {who} (it was {was})"),
        };
        Ok(BudgetChange { state: self.publish(ctx), lines: vec![line] })
    }
}

/// [`Budget::missing`] from the rating, the file and the newest sample's
/// word on the battery (`None`: no sample yet). Pure.
pub(super) fn missing_of(rating_mw: Option<u32>, file: &BudgetFile, battery: Option<Option<bool>>) -> Vec<String> {
    let mut missing = Vec::new();
    let limit = total_draw_limit_in_use(rating_mw, file.total_draw_limit_mw);
    if limit.is_none() {
        missing.push(NO_RATING.to_owned());
    }
    match (file.reserve, limit) {
        (None, _) => missing.push(NO_RESERVE.to_owned()),
        (Some(reserve), Some(limit)) if limit <= reserve.mw => missing.push(format!(
            "The limit of {} W leaves nothing beside the reserve of {} W.",
            w(limit),
            w(reserve.mw)
        )),
        _ => {}
    }
    match battery {
        None => missing.push(BATTERY_NOT_READ.to_owned()),
        Some(Some(true)) => {}
        Some(_) => missing.push(NO_BATTERY.to_owned()),
    }
    missing
}

/// What is missing without a rating.
pub const NO_RATING: &str = "No adapter rating.";
/// What is missing without a reserve.
pub const NO_RESERVE: &str = "No system reserve.";
/// What is missing without a battery.
pub const NO_BATTERY: &str = "No battery found.";
/// What is missing before the first sample.
pub const BATTERY_NOT_READ: &str = "The battery has not been read yet.";

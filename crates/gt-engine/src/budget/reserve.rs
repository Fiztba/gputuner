//! The system reserve a user enters, or forgets: stored in the numbers'
//! file with the origin `entered`, beside a measured one's two figures.

use gt_core::budget::{check_reserve_mw, watts_text, Reserve, ReserveOrigin};

use super::ops::no_folder;
use super::{file, Budget, BudgetChange, BudgetError, Ctx};

impl Budget {
    /// Stores a system reserve the user enters (`Some`, in milliwatts) with
    /// the origin `entered`, keeping a measured one's two figures beside
    /// it, or forgets the reserve (`None`), for the client `who`. Writes the
    /// numbers' file and nothing else. Refused while a calibration runs.
    pub(crate) fn set_reserve(
        &self,
        ctx: &Ctx<'_>,
        mw: Option<u32>,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        let _op = self.begin();
        if self.under_way() {
            return Err(BudgetError::Underway(
                "a calibration is under way: a reserve can be entered once it has ended".to_owned(),
            ));
        }
        let Some((dir, trust)) = ctx.folder() else {
            return Err(BudgetError::NotAvailable(no_folder(ctx.cap.home.memory_reason)));
        };
        let current = self.mem().file.clone().map_err(|why| {
            BudgetError::NotAvailable(format!(
                "the budget's numbers' file cannot be used, so nothing is stored: {why}"
            ))
        })?;
        let mut next = current.clone();
        next.reserve = match mw {
            Some(mw) => {
                let mw = check_reserve_mw(i64::from(mw))?;
                let had = current.reserve;
                Some(Reserve {
                    mw,
                    origin: ReserveOrigin::Entered,
                    at_unix_s: ctx.now_ms / 1_000,
                    idle_mw: had.and_then(|had| had.idle_mw),
                    loaded_mw: had.and_then(|had| had.loaded_mw),
                    gpu_uncounted: had.is_some_and(|had| had.gpu_uncounted),
                })
            }
            None => None,
        };
        file::save(dir, trust, &next).map_err(BudgetError::Store)?;
        self.mem().file = Ok(next);
        let was = current.reserve.map_or("none".to_owned(), |had| {
            format!("{} W", watts_text(i64::from(had.mw)))
        });
        let line = match mw {
            Some(mw) => format!(
                "budget: the system reserve is {} W, entered by {who} (it was {was})",
                watts_text(i64::from(mw))
            ),
            None => format!("budget: the system reserve was forgotten, for {who} (it was {was})"),
        };
        Ok(BudgetChange { state: self.publish(ctx), lines: vec![line] })
    }
}

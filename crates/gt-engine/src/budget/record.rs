//! How a run's outcome is recorded in the numbers' file.

use gt_core::budget::{CalibrationOutcome, CalibrationStep};

use super::ops::no_folder;
use super::run::Measured;
use super::{file, Budget, Ctx};

impl Budget {
    /// Writes the outcome, and the number for a good result, to the file,
    /// and returns what memory is to hold then, with why the file could not
    /// be written when it could not. A number is to be taken into memory
    /// only when the file took it; the outcome always is. Memory itself is
    /// not changed here.
    pub(super) fn recorded(
        &self,
        ctx: &Ctx<'_>,
        step: CalibrationStep,
        measured: Option<Measured>,
        text: String,
        at_unix_s: u64,
    ) -> (Option<super::BudgetFile>, Option<String>) {
        // A file that cannot be read is never rewritten.
        let Ok(current) = self.mem().file.clone() else {
            return (None, Some("it could not be read when the service started".to_owned()));
        };
        let mut next = current.clone();
        // The run has ended: its stamp goes with its outcome.
        next.under_way = None;
        let stored = measured.is_some();
        if let Some(Measured::Reserve(reserve)) = measured {
            next.reserve = Some(reserve);
        }
        let outcome = CalibrationOutcome { step, at_unix_s, stored, text: text.clone() };
        next.last_calibration = Some(outcome);
        let saved = match ctx.folder() {
            Some((dir, trust)) => file::save(dir, trust, &next).map_err(|e| e.to_string()),
            None => Err(no_folder(ctx.cap.home.memory_reason)),
        };
        match saved {
            Ok(()) => (Some(next), None),
            Err(why) => {
                // Nothing stored: memory keeps the numbers it had.
                let mut kept = current;
                // Memory knows the run has ended; the stamp left in the file
                // goes with the next write, or is recorded at the next start.
                kept.under_way = None;
                let text = if stored {
                    format!("{text}; but it could not be stored: {why}")
                } else {
                    text
                };
                kept.last_calibration =
                    Some(CalibrationOutcome { step, at_unix_s, stored: false, text });
                (Some(kept), Some(why))
            }
        }
    }
}

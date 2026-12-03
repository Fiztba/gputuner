//! What a calibration of the curve needs to know of the GPUs at its start,
//! and how a run's outcome is recorded in the numbers' file.

use gt_core::budget::{watts_text, CalibrationOutcome, CalibrationStep, CURVE_GPU_IDLE_DIVISOR};
use gt_core::GpuId;

use super::ops::no_folder;
use super::run::Measured;
use super::{file, Budget, Ctx};

impl Budget {
    /// Every GPU's highest limit, as read for this start just before the
    /// operation was taken ([`Budget::start`]), when each could be read and
    /// every GPU drew no more than a third of it in the newest pass;
    /// otherwise the sentence that says what to do. Memory only.
    pub(super) fn gpu_refusal(&self, ctx: &Ctx<'_>) -> Result<Vec<(GpuId, u32)>, String> {
        let limits = self.gpu_limits(ctx).map_err(|why| {
            format!("the GPUs' highest power limits are not known ({why}), so the curve cannot be measured safely beside them")
        })?;
        let newest = self.mem().newest_gpus.clone();
        let w = |mw: u32| watts_text(i64::from(mw));
        let mut known = Vec::new();
        for (gpu, limit) in limits {
            let limit = limit.map_err(|why| {
                format!(
                    "the highest power limit of GPU {gpu} cannot be read ({why}), so the curve \
                     cannot be measured safely beside it"
                )
            })?;
            let draw = newest.iter().find(|(id, _)| *id == gpu).and_then(|(_, draw)| draw.draw_mw);
            let Some(draw) = draw else {
                return Err(format!(
                    "the draw of GPU {gpu} cannot be read, so the curve cannot be measured safely \
                     beside it: try again in a few seconds"
                ));
            };
            let bound = limit / CURVE_GPU_IDLE_DIVISOR;
            if draw > bound {
                return Err(format!(
                    "GPU {gpu} draws {} W, more than {} W, a third of its highest limit of {} W: \
                     close what uses the GPU first, then start the calibration again",
                    w(draw),
                    w(bound),
                    w(limit)
                ));
            }
            known.push((gpu, limit));
        }
        Ok(known)
    }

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
        match measured {
            Some(Measured::Curve { curve, minimum, .. }) => {
                next.cpu_curve = curve;
                next.cpu_minimum = Some(minimum);
            }
            Some(Measured::Reserve(reserve)) => next.reserve = Some(reserve),
            None => {}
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

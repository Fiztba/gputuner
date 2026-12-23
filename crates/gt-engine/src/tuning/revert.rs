//! Revert: putting back what was there before this app's first change.
//!
//! The inverse of an apply, with the same discipline: the value the journal
//! recorded as "before" is written, read back, and only then is the journal
//! entry cleared. A revert is offered whatever state the control is in, and
//! an entry whose values could not be put back stays, so that it can be
//! tried again. It is also what settles an entry that could not be looked at
//! when the service started: the values from before are written, read back,
//! and the entry is gone.
//!
//! The fans are always given back to the driver (`automatic`), whatever the
//! journal records as what they held before.
//!
//! An entry may name several controls, and they are put back one by one.
//! When one of them cannot be put back, the entry stays for that one and
//! for those not yet tried, and no longer names the ones that are back: the
//! journal says what the hardware holds, and the watch does not take a
//! value that was put back for one that was dropped.

use gt_core::{ControlId, IncidentKind, Reverted, TuningValues};

use super::above::{above_factory_max, AboveMax};
use super::finish::left_behind;
use super::store::JournalEntry;
use super::write::{handed_back, put_back, without, Failure, PutBack};
use super::{Home, Target, Tuning, TuningError};

impl Tuning {
    /// Puts back what was there before this app's first change to `target`,
    /// with the same read-back, and clears the journal entry. **Writes to
    /// hardware** when something is applied. With nothing applied it
    /// succeeds and restores nothing.
    pub(crate) fn revert(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
    ) -> Result<Reverted, TuningError> {
        let _op = self.begin();
        let reverted = self.revert_locked(home, target)?;
        self.search_put_back(home, target.id);
        Ok(reverted)
    }

    /// When anything the journal names as applied to `target` lies above its
    /// control's factory maximum, puts back the whole apply, as
    /// [`Tuning::revert`] does, and returns what was put back with the
    /// values that lay above. **Writes to hardware** then. `None` when
    /// nothing applied lies above, and nothing is written. An entry still
    /// pending, or one that could not be looked at at start, counts as
    /// applied; so does a control whose factory maximum cannot be read now
    /// (fail closed). The caller holds the operation ([`Tuning::begin`]).
    ///
    /// `Err` when the journal cannot be read, so that whether anything lies
    /// above is not known, or when the put-back failed: nothing more may be
    /// done then.
    pub(crate) fn put_back_above_max(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
    ) -> Result<Option<(Reverted, Vec<AboveMax>)>, TuningError> {
        self.reload_if_unknown(home).map_err(TuningError::Store)?;
        let journal = self.journal().ok_or_else(|| {
            TuningError::NotAvailable(
                "whether a limit above the factory maximum is applied is not known, because the \
                 tuning journal cannot be used"
                    .to_owned(),
            )
        })?;
        let Some(entry) = journal.entry(target.id) else { return Ok(None) };
        let read = target.backend.read_controls(target.id);
        let above = above_factory_max(&self.seen(home, target, &read), &entry.applied);
        if above.is_empty() {
            return Ok(None);
        }
        let reverted = self.revert_locked(home, target)?;
        Ok(Some((reverted, above)))
    }

    /// [`Tuning::revert`], for a caller that holds the operation
    /// ([`Tuning::begin`]) already: the removal of an override, which puts
    /// back a limit above the factory maximum before it deletes anything.
    pub(crate) fn revert_locked(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
    ) -> Result<Reverted, TuningError> {
        self.reload_if_unknown(home).map_err(TuningError::Store)?;
        let entry = self.journal().and_then(|journal| journal.entry(target.id).cloned());
        let Some(entry) = entry else {
            let state = self.state(target.id);
            return Ok(Reverted { state, restored: TuningValues::default() });
        };
        // An engine that cannot keep the journal never writes to hardware.
        home.folder().map_err(TuningError::NotAvailable)?;
        if entry.pci.zip(target.pci).is_some_and(|(then, now)| then != now) {
            return Err(TuningError::GpuMismatch(
                "the values in the journal were applied to a different GPU model and are not put \
                 back on this one"
                    .to_owned(),
            ));
        }
        let outcome = put_back(target, &entry.before, entry.platform_target_before_mw);
        let (failure, settled) = match outcome {
            PutBack::NotNeeded | PutBack::Done => {
                // The fans are the driver's again: no loop runs them.
                self.fan_loops.stop(target.id);
                self.record(home, |journal| {
                    journal.close_entry(target.id);
                });
                // A profile that was on trial here is untested again, and
                // the listeners hear of that before they hear of the revert.
                self.replaced(home, Some(&entry), None);
                let state = self.publish(home, target.id);
                // What was put back: the fans given back to the driver.
                return Ok(Reverted { state, restored: handed_back(&entry.before) });
            }
            PutBack::Failed { failure, settled } => (failure, settled),
        };
        // The entry stays: what was applied may still be in place, and a
        // revert can be tried again.
        let stuck = failure.control();
        let to = handed_back(&entry.before).setting(stuck).map(|value| value.show(stuck));
        let detail = format!(
            "{} could not be put back to {}: {failure}; what was applied may still be in place{}",
            stuck.label(),
            to.unwrap_or_else(|| "what was there before".to_owned()),
            left_behind(&entry.before, stuck, &settled)
        );
        self.mark_failed(target.id, stuck, &detail);
        // What is back is no longer applied, and the entry stops naming it.
        let rest = (!settled.is_empty()).then(|| settled_out(&entry, &settled));
        self.incident(home, target.id, IncidentKind::PutBackFailed, detail.clone(), |journal| {
            if let Some(rest) = rest {
                journal.set_entry(rest);
            }
        });
        Err(match failure {
            Failure::Call { error, .. } => TuningError::Backend(error),
            Failure::Mismatch { .. } | Failure::Target(_) => TuningError::ReadbackMismatch(detail),
            Failure::OutsideRange { .. } => TuningError::OutOfRange(detail),
        })
    }
}

/// `entry` without the controls in `settled`, which hold their value from
/// before again: what the entry still stands for after a put-back that
/// failed part of the way. The platform controller's GPU target from before
/// goes with the power limit: once that is back, the target is too. Pure.
pub(super) fn settled_out(entry: &JournalEntry, settled: &[ControlId]) -> JournalEntry {
    let target_back = settled.contains(&ControlId::PowerLimit);
    JournalEntry {
        applied: without(&entry.applied, settled),
        before: without(&entry.before, settled),
        platform_target_before_mw: entry.platform_target_before_mw.filter(|_| !target_back),
        // The shape asked goes with the curve.
        vf_shape_asked: entry.vf_shape_asked.filter(|_| !settled.contains(&ControlId::VfCurve)),
        ..entry.clone()
    }
}

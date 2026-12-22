//! Switching what is applied off for a moment and on again, for a comparison
//! of the tune with the GPU's own settings (`docs/ARCHITECTURE.md`, "Slice D,
//! the comparison").
//!
//! While it is off, the journal's entry is `pending` on disk: the values may
//! or may not be in place. So the watch leaves it alone, and a start of the
//! service after a crash puts it back like any apply that did not finish. In
//! memory it is known to be laid aside, and clients see it as applied: it
//! will be again in a moment, and nobody has taken it away.
//!
//! The fans are left as they are on both sides: they make the GPU neither
//! faster nor slower by themselves, and their loop goes on.

use gt_core::{ControlId, GpuId, TuningValues};

use super::apply::plan_target;
use super::store::{JournalEntry, Phase};
use super::write::{put_back, without, write_with_target, PutBack, Stopped};
use super::{Home, Mem, Target, Tuning};

/// What of a tune makes the GPU faster or slower: all but the fans.
pub(crate) fn compared_part(values: &TuningValues) -> TuningValues {
    without(values, &[ControlId::Fans])
}

impl Mem {
    /// Whether the values of `entry` count as applied: they are, or they are
    /// only laid aside.
    pub(super) fn in_force(&self, entry: &JournalEntry) -> bool {
        entry.phase == Phase::Applied || self.aside.as_ref() == Some(&entry.gpu)
    }
}

impl Tuning {
    /// Whether what is applied to `gpu` is laid aside now.
    pub(crate) fn is_aside(&self, gpu: &GpuId) -> bool {
        self.mem().aside.as_ref() == Some(gpu)
    }

    /// **Writes to hardware.** Switches what is applied to `target` off: what
    /// was there before it is written, all but the fans, and read back. `Err`
    /// says why it could not be done; then all of it is put back for good, as
    /// a revert puts it back. The caller holds the operation.
    pub(crate) fn lay_aside(&self, home: &Home<'_>, target: &Target<'_>) -> Result<(), String> {
        let journal = self.journal().ok_or("what is applied is not known")?;
        let entry = journal.entry(target.id).filter(|entry| entry.phase == Phase::Applied);
        let entry = entry.ok_or("nothing is applied")?.clone();
        // Known to be laid aside before the entry says "pending", so that
        // nobody sees it as gone in between.
        self.mem().aside = Some(target.id.clone());
        let pending = JournalEntry { phase: Phase::Pending, ..entry.clone() };
        if let Err(why) = self.commit(home, |journal| journal.set_entry(pending)) {
            self.mem().aside = None;
            return Err(format!("the journal could not be written: {why}"));
        }
        let before = compared_part(&entry.before);
        match put_back(target, &before, entry.platform_target_before_mw) {
            PutBack::NotNeeded | PutBack::Done => Ok(()),
            PutBack::Failed { failure, .. } => {
                let why = failure.naming_the_control();
                // The ordinary way back, which records what it comes to.
                self.mem().aside = None;
                Err(match self.revert_locked(home, target) {
                    Ok(_) => format!("{why}; what was applied was put back"),
                    Err(error) => format!("{why}; {error}"),
                })
            }
        }
    }

    /// **Writes to hardware.** Switches what [`Tuning::lay_aside`] laid aside
    /// on again: writes it as its apply did and reads it back. `Err` says why
    /// it could not be done; then nothing stays applied, as after an apply
    /// that failed. The caller holds the operation.
    pub(crate) fn take_up(&self, home: &Home<'_>, target: &Target<'_>) -> Result<(), String> {
        let journal = self.journal().ok_or("what is applied is not known")?;
        let entry = journal.entry(target.id).filter(|_| self.is_aside(target.id));
        let entry = entry.ok_or("nothing is laid aside")?.clone();
        let values = compared_part(&entry.applied);
        let read = target.backend.read_controls(target.id);
        let seen = self.seen(home, target, &read);
        let recorded = entry.platform_target_before_mw;
        let first = match plan_target(target, &seen, &read, &values, recorded) {
            Ok(plan) => plan.write,
            Err(error) => {
                let put_back = self.revert_locked(home, target).err();
                let more = put_back.map(|error| format!("; {error}")).unwrap_or_default();
                return Err(format!("{error}{more}"));
            }
        };
        match write_with_target(target, &values, first) {
            Ok(_) => {
                let applied = JournalEntry { phase: Phase::Applied, ..entry };
                self.record(home, |journal| journal.set_entry(applied));
                Ok(())
            }
            Err(Stopped { failure, .. }) => {
                Err(self.undo(home, target, &entry, failure).to_string())
            }
        }
    }
}

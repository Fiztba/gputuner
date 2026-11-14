//! The two endings of an apply: the values read back, or they did not.
//!
//! Either way the journal says what the hardware holds, and the profile the
//! values came from, or the one they replaced, is told what happened to it.

use gt_core::{Applied, ControlId, IncidentKind, ProfileEvent, TuningSource};

use super::store::{self, JournalEntry, Phase};
use super::write::{named, put_back, show, Failure, PutBack};
use super::{unix_now, Home, Target, Tuning, TuningError};

impl Tuning {
    /// What `previous`, the entry a GPU had, stood for is taken away on
    /// purpose: the values are put back, or replaced by an apply. A profile
    /// that was on trial there is untested again, unless it is `by`, the
    /// profile that takes its place; and a start-up apply that was still
    /// within its two minutes has ended in an orderly way.
    pub(super) fn replaced(
        &self,
        home: &Home<'_>,
        previous: Option<&JournalEntry>,
        by: Option<&str>,
    ) {
        let Some(previous) = previous else { return };
        if previous.source == TuningSource::StartUp {
            self.start_up_released(home, &previous.gpu);
        }
        if let Some(id) = previous.profile.as_deref().filter(|id| Some(*id) != by) {
            self.profiles.note(home, id, ProfileEvent::PutBack, None, unix_now());
        }
    }

    /// The end of an apply that read back: the entry is marked applied, the
    /// profile it came from is on trial (or stays kept), first-time
    /// controls are recorded as confirmed, and listeners are told.
    pub(super) fn finish(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        mut entry: JournalEntry,
        unverified: Vec<ControlId>,
    ) -> Applied {
        entry.phase = Phase::Applied;
        let (profile, at) = (entry.profile.clone(), entry.applied_at_unix_s);
        // The hardware holds the values whatever happens to this write; the
        // entry on disk already says what they are and what was there.
        self.record(home, |journal| journal.set_entry(entry));
        // Before the listeners hear of the apply, so that the list they ask
        // for next already shows the profile as applied.
        if let Some(id) = &profile {
            self.profiles.note(home, id, ProfileEvent::Applied, None, at);
        }
        let first_confirmed = self.confirm(home, target, unverified);
        Applied { state: self.publish(home, target.id), first_confirmed }
    }

    /// Records `controls` as confirmed on this GPU model and driver branch.
    /// Returns the ones that were recorded now for the first time. A control
    /// that cannot be recorded stays unverified, and the reason is kept for
    /// its note.
    fn confirm(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        controls: Vec<ControlId>,
    ) -> Vec<ControlId> {
        let Some((dir, trust)) = home.writable() else { return Vec::new() };
        if controls.is_empty() {
            return Vec::new();
        }
        let (pci, branch) = (target.pci.as_ref(), target.driver_branch.as_deref());
        // Read again, so that nothing recorded since this engine started is
        // lost.
        let outcome = store::load_confirmed(dir, trust).and_then(|mut confirmed| {
            let now = unix_now();
            let is_new = |id: &ControlId| !confirmed.holds(pci, branch, *id);
            let first: Vec<ControlId> = controls.iter().copied().filter(is_new).collect();
            if !first.iter().all(|id| confirmed.add(pci, branch, *id, now)) {
                return Ok(None);
            }
            store::save_confirmed(dir, trust, &confirmed)?;
            Ok(Some((confirmed, first)))
        });
        let mut mem = self.mem();
        match outcome {
            Ok(Some((confirmed, first))) => {
                mem.confirmed = Ok(confirmed);
                mem.unrecorded = None;
                first
            }
            Ok(None) => {
                let why = "the GPU model or the driver branch is not known";
                mem.unrecorded = Some(why.to_owned());
                Vec::new()
            }
            Err(error) => {
                mem.unrecorded = Some(error.to_string());
                Vec::new()
            }
        }
    }

    /// The end of an apply that failed: what the journal says was there
    /// before is put back, the entry is closed, the control that failed
    /// falls to read-only for this run, and the incident is recorded. A
    /// profile that was on trial here is untested again: nothing of it
    /// stays applied. Returns the error for the client.
    pub(super) fn undo(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        entry: &JournalEntry,
        failure: Failure,
    ) -> TuningError {
        let outcome = put_back(target, &entry.before);
        let before = named(&entry.before).into_iter().map(|(id, value)| show(id, value));
        let before = before.collect::<Vec<_>>().join(", ");
        let refused = matches!(failure, Failure::Call { .. });
        let (ending, kind) = match &outcome {
            // The driver refused and nothing changed.
            PutBack::NotNeeded if refused => (
                "; nothing was changed and nothing stays applied".to_owned(),
                IncidentKind::ApplyFailed,
            ),
            PutBack::Done if refused => (
                "; what was there before was put back and nothing stays applied".to_owned(),
                IncidentKind::ApplyFailed,
            ),
            PutBack::NotNeeded | PutBack::Done => (
                "; it was put back and nothing stays applied".to_owned(),
                IncidentKind::ApplyFailed,
            ),
            PutBack::Failed(again) => (
                format!("; it could not be put back to {before}: {again}"),
                IncidentKind::PutBackFailed,
            ),
        };
        let failed = failure.control();
        let (error, detail) = match failure {
            // Only putting a value back checks the range a second time.
            Failure::OutsideRange { .. } => {
                let detail = format!("{failure}{ending}");
                (TuningError::OutOfRange(detail.clone()), detail)
            }
            Failure::Mismatch { control, wanted, found } => {
                let wanted = show(control, wanted);
                let label = control.label();
                let start = match found {
                    Ok(found) => format!(
                        "{label} was written as {wanted} but reads back as {}",
                        show(control, found)
                    ),
                    Err(why) => format!(
                        "{label} was written as {wanted} but could not be read back ({why})"
                    ),
                };
                let message = format!("{start}{ending}");
                (TuningError::ReadbackMismatch(message.clone()), message)
            }
            Failure::Call { control, wanted, error } => {
                let asked =
                    format!("{} could not be set to {}", control.label(), show(control, wanted));
                let detail =
                    format!("{asked}: the driver did not accept the write ({error}){ending}");
                (TuningError::Backend(error), detail)
            }
        };
        self.mark_failed(target.id, failed, &detail);
        // A profile that was applied here before, and was being applied
        // again, is no longer applied; one that never was is not moved.
        if let Some(id) = &entry.profile {
            self.profiles.note(home, id, ProfileEvent::PutBack, None, unix_now());
        }
        self.incident(home, target.id, kind, detail, |journal| {
            journal.close_entry(target.id);
        });
        error
    }
}

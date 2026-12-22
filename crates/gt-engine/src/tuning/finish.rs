//! The two endings of an apply: the values read back, or they did not.
//!
//! Either way the journal says what the hardware holds, and the profile the
//! values came from, or the one they replaced, is told what happened to it.

use gt_core::{Applied, ControlId, IncidentKind, ProfileEvent, TuningValues};

use super::recover::describe;
use super::revert::settled_out;
use super::store::{self, JournalEntry, Phase};
use super::write::{handed_back, named, put_back, Failure, PutBack};
use super::{unix_now, Home, Target, Tuning, TuningError};

/// The controls of `before` that were not put back after `stuck`, the one
/// whose put-back failed, as the end of a sentence; empty when there is
/// none. `settled` are the controls that hold their value from before.
pub(super) fn left_behind(
    before: &TuningValues,
    stuck: ControlId,
    settled: &[ControlId],
) -> String {
    let left = |(id, _): (ControlId, gt_core::ControlValue)| {
        (id != stuck && !settled.contains(&id)).then_some(id)
    };
    let labels: Vec<&str> =
        named(before).into_iter().filter_map(left).map(ControlId::label).collect();
    match labels.len() {
        0 => String::new(),
        1 => format!("; {} was not put back either", labels[0]),
        _ => format!("; {} were not put back either", labels.join(", ")),
    }
}

/// The end of the sentence about an apply that failed and could then not be
/// undone: which control could not be put back, to what and why, and which
/// were not put back after it. `failed` is the control whose write made the
/// apply fail: when the same one cannot be put back, it is "it". The fans
/// are put back to `automatic`, whatever they held before.
fn not_put_back(
    before: &TuningValues,
    failed: ControlId,
    again: &Failure,
    settled: &[ControlId],
) -> String {
    let stuck = again.control();
    let subject = if stuck == failed { "it" } else { stuck.label() };
    let to = handed_back(before).setting(stuck).map(|value| value.show(stuck));
    let to = to.unwrap_or_else(|| "what was there before".to_owned());
    let also = left_behind(before, stuck, settled);
    format!("; {subject} could not be put back to {to}: {again}{also}")
}

/// The end of the sentence about an apply that failed and could not be
/// undone, after [`not_put_back`]: what stays applied, as the journal entry
/// still names it, and what to do about it.
fn still_applied(left: &TuningValues) -> String {
    format!(
        "; what was applied may still be in place ({}): it stays applied in part, is watched, and \
         putting back what was there before (a revert) can be tried again",
        describe(left)
    )
}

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
        if previous.source.is_automatic() {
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
        notes: Vec<String>,
    ) -> Applied {
        entry.phase = Phase::Applied;
        let (profile, at) = (entry.profile.clone(), entry.applied_at_unix_s);
        self.fan_loops.seen(target.id);
        if let Some(id) = profile.as_deref().filter(|_| !entry.source.is_automatic()) {
            self.switching.applied_by_hand(id);
        }
        // The hardware holds the values whatever happens to this write; the
        // entry on disk already says what they are and what was there.
        self.record(home, |journal| journal.set_entry(entry));
        // Before the listeners hear of the apply, so that the list they ask
        // for next already shows the profile as applied.
        if let Some(id) = &profile {
            self.profiles.note(home, id, ProfileEvent::Applied, None, at);
        }
        let first_confirmed = self.confirm(home, target, unverified);
        Applied { state: self.publish(home, target.id), first_confirmed, notes }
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

    /// The end of an apply that failed. **Writes to hardware**: what the
    /// journal says was there before is put back, for every control the
    /// entry names, so that nothing stays applied (a control that already
    /// holds its value is not written). An entry that records the platform
    /// controller's GPU target from before has the target written back to
    /// it first, and the power limit after it. The entry is closed, the control
    /// that failed falls to read-only for this run, and the incident is
    /// recorded. A profile that was on trial here is untested again:
    /// nothing of it stays applied. Returns the error for the client.
    ///
    /// When that put-back fails, what was applied may still be in place, and
    /// the entry is kept as a failed revert keeps it: without the controls
    /// that are back, marked applied, with what the journal records of its
    /// values above the factory maximum, so that the watch, the safeguard, a
    /// revert and an orderly stop act on it; the profile is not moved.
    pub(super) fn undo(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        entry: &JournalEntry,
        failure: Failure,
    ) -> TuningError {
        let outcome = put_back(target, &entry.before, entry.platform_target_before_mw);
        // What the entry still stands for when the put-back failed: the
        // controls that are not back, as a failed revert keeps them.
        let kept = match &outcome {
            PutBack::Failed { settled, .. } => {
                let mut kept = settled_out(entry, settled);
                kept.phase = Phase::Applied;
                Some(kept)
            }
            PutBack::NotNeeded | PutBack::Done => None,
        };
        let refused = failure.refused();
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
            PutBack::Failed { failure: again, settled } => {
                let still = kept.as_ref().map_or_else(String::new, |kept| still_applied(&kept.applied));
                let ending = not_put_back(&entry.before, failure.control(), again, settled);
                (format!("{ending}{still}"), IncidentKind::PutBackFailed)
            }
        };
        let failed = failure.control();
        let (error, detail) = match failure {
            // Only putting a value back checks the range a second time.
            Failure::OutsideRange { .. } => {
                let detail = format!("{failure}{ending}");
                (TuningError::OutOfRange(detail.clone()), detail)
            }
            Failure::Mismatch { control, wanted, found } => {
                let wanted = wanted.show(control);
                let label = control.label();
                let start = match found {
                    Ok(found) => format!("{label} was written as {wanted} but reads back as {found}"),
                    Err(why) => format!(
                        "{label} was written as {wanted} but could not be read back ({why})"
                    ),
                };
                let message = format!("{start}{ending}");
                (TuningError::ReadbackMismatch(message.clone()), message)
            }
            Failure::Call { control, wanted, error } => {
                let asked =
                    format!("{} could not be set to {}", control.label(), wanted.show(control));
                let detail =
                    format!("{asked}: the driver did not accept the write ({error}){ending}");
                // When the way back failed too, the client is told what
                // stays applied, not only what the driver said.
                if kept.is_some() {
                    (TuningError::ReadbackMismatch(detail.clone()), detail)
                } else {
                    (TuningError::Backend(error), detail)
                }
            }
            // The controller's GPU target, written for the power limit
            // before the policy's own limit: a read-back mismatch, whether
            // the call failed or the target reads something else, and the
            // sentence names the target and both numbers.
            Failure::Target(fault) => {
                let message = format!("{fault}{ending}");
                (TuningError::ReadbackMismatch(message.clone()), message)
            }
        };
        self.mark_failed(target.id, failed, &detail);
        // A profile that was applied here before, and was being applied
        // again, is no longer applied; one that never was is not moved. While
        // the entry stays, what it names is still applied in part, and the
        // profile is left as it is, as a failed revert leaves it.
        if let Some(id) = entry.profile.as_ref().filter(|_| kept.is_none()) {
            self.profiles.note(home, id, ProfileEvent::PutBack, None, unix_now());
        }
        // A put-back that failed keeps the entry for what is not back, with
        // what the journal records of its values above the factory maximum:
        // the watch, the safeguard, a revert and an orderly stop act on it.
        self.incident(home, target.id, kind, detail, |journal| match kept {
            Some(kept) => journal.set_entry(kept),
            None => {
                journal.close_entry(target.id);
            }
        });
        error
    }
}

//! Apply: the operation that writes new values to hardware, and the pieces
//! it shares with revert and recovery (writing with read-back, and putting
//! values back).
//!
//! The discipline is the same everywhere. The journal in the data folder is
//! written and flushed before the backend is asked to write anything; the
//! control is read back after every write; and a write that fails or does
//! not read back is undone by writing what was there before, read back in
//! its turn.

use gt_core::{
    format_temp_mc, validate_gpu_temp_limit, Applied, CapabilityState, ControlId, ControlInfo,
    ControlReading, ControlUnit, GpuError, IncidentKind, Partial, TuningSource, TuningValues,
};

use super::boot::BootSession;
use super::store::{self, JournalEntry, Phase, TuningStoreError};
use super::view::{self, Known};
use super::{unix_now, Home, Target, Tuning, TuningError};

/// A value of a control as text for a message, in the unit people use.
pub(super) fn show(id: ControlId, value: i64) -> String {
    match id.unit() {
        ControlUnit::MillidegreesC => format_temp_mc(value),
        ControlUnit::Milliwatts => format!("{value} mW"),
        ControlUnit::Kilohertz => format!("{value} kHz"),
        ControlUnit::Percent => format!("{value} %"),
    }
}

/// The controls `values` names, each with its value.
pub(super) fn named(values: &TuningValues) -> Vec<(ControlId, i64)> {
    let pair = |id: ControlId| values.value(id).map(|value| (id, value));
    values.controls().into_iter().filter_map(pair).collect()
}

/// The current value of `id` in what a backend read, or why there is none.
pub(super) fn current_of(
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
) -> Result<i64, String> {
    let reading = read.value.iter().find(|reading| reading.id == id);
    reading.and_then(|reading| reading.current).ok_or_else(|| {
        let error = read.error_for(id.as_str()).or_else(|| read.errors.first().map(|e| &e.error));
        error.map_or_else(|| "the driver returned no value".to_owned(), ToString::to_string)
    })
}

/// How the write of one control went wrong.
pub(super) enum Failure {
    /// The backend's write call failed.
    Call { control: ControlId, wanted: i64, error: GpuError },
    /// The value did not read back as it was written; `found` is what it
    /// reads now, or why it could not be read.
    Mismatch { control: ControlId, wanted: i64, found: Result<i64, String> },
    /// The value to put back is outside the range the hardware reports
    /// now. Nothing was written.
    OutsideRange { control: ControlId, value: i64, min: i64, max: i64 },
}

impl Failure {
    /// The control whose write failed.
    pub(super) fn control(&self) -> ControlId {
        match self {
            Self::Call { control, .. }
            | Self::Mismatch { control, .. }
            | Self::OutsideRange { control, .. } => *control,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Call { error, .. } => write!(f, "the driver did not accept the write ({error})"),
            Self::Mismatch { control, found: Ok(found), .. } => {
                write!(f, "it reads {} after the write", show(*control, *found))
            }
            Self::Mismatch { found: Err(why), .. } => {
                write!(f, "it could not be read after the write ({why})")
            }
            Self::OutsideRange { control, value, min, max } => write!(
                f,
                "{} is outside the {} to {} the GPU reports now, so it was not written",
                show(*control, *value),
                show(*control, *min),
                show(*control, *max)
            ),
        }
    }
}

/// Writes `values` control by control, in the fixed order, and reads each
/// one back before the next is written. Stops at the first that fails.
pub(super) fn write_and_verify(target: &Target<'_>, values: &TuningValues) -> Result<(), Failure> {
    for (control, wanted) in named(values) {
        let one = values.only(control);
        let written = target.backend.write_control(target.id, &one);
        written.map_err(|error| Failure::Call { control, wanted, error })?;
        let read = target.backend.read_controls(target.id);
        match current_of(&read, control) {
            Ok(found) if found == wanted => {}
            found => return Err(Failure::Mismatch { control, wanted, found }),
        }
    }
    Ok(())
}

/// How putting values back went.
pub(super) enum PutBack {
    /// The hardware already held them: nothing was written.
    NotNeeded,
    /// They were written and read back.
    Done,
    /// The write failed or did not read back.
    Failed(Failure),
}

/// Makes the hardware hold `before` again. Reads first, and writes only
/// when something differs or could not be read. A value outside the range
/// the hardware reports now is not written, not even to put it back: what
/// was there before may have been put there by a tool that knew no limit.
pub(super) fn put_back(target: &Target<'_>, before: &TuningValues) -> PutBack {
    let read = target.backend.read_controls(target.id);
    if named(before).into_iter().all(|(id, value)| current_of(&read, id) == Ok(value)) {
        return PutBack::NotNeeded;
    }
    for (control, value) in named(before) {
        let reading = read.value.iter().find(|reading| reading.id == control);
        if let Some((min, max)) = reading.and_then(|reading| reading.min.zip(reading.max)) {
            if value < min || value > max {
                return PutBack::Failed(Failure::OutsideRange { control, value, min, max });
            }
        }
    }
    match write_and_verify(target, before) {
        Ok(()) => PutBack::Done,
        Err(failure) => PutBack::Failed(failure),
    }
}

/// The sentence for a control that cannot be changed.
fn not_available(id: ControlId, why: &str) -> TuningError {
    TuningError::NotAvailable(format!("{} cannot be changed here: {why}", id.label()))
}

/// Why the data folder cannot take the journal, as the client is told.
fn blocked_by(error: &TuningStoreError) -> String {
    let hint = if error.needs_administrator_rights() {
        ". Applying needs the installed service, or a foreground run of it with administrator \
         rights"
    } else {
        ""
    };
    format!(
        "nothing can be applied here, because the journal that is written first cannot be kept: \
         {error}{hint}"
    )
}

/// Checks the value asked for one control against what clients are shown.
fn check_value(info: &ControlInfo, value: i64) -> Result<(), TuningError> {
    let (Some(min), Some(upper), Some(step)) = (info.min, info.max, info.step) else {
        return Err(not_available(info.id, view::NO_RANGE_NOTE));
    };
    match info.id {
        ControlId::GpuTempLimit => validate_gpu_temp_limit(value, min, upper, step)
            .map_err(|refusal| TuningError::OutOfRange(refusal.to_string())),
        // No backend reports these yet, so no value for them gets this far.
        ControlId::VfCurve
        | ControlId::MemClockOffset
        | ControlId::PowerLimit
        | ControlId::Fans => Err(not_available(info.id, "this build does not set it yet")),
    }
}

/// The values the hardware holds now for the controls `values` names.
fn present_values(
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
) -> Result<TuningValues, TuningError> {
    let mut present = TuningValues::default();
    if values.gpu_temp_limit_mc.is_some() {
        let id = ControlId::GpuTempLimit;
        let now = current_of(read, id).map_err(|why| not_available(id, &why))?;
        let now = i32::try_from(now).map_err(|_| not_available(id, "its value is out of range"))?;
        present.gpu_temp_limit_mc = Some(now);
    }
    Ok(present)
}

impl Tuning {
    /// The controls of `target` as clients see them, from a fresh read.
    /// Read-only.
    pub(crate) fn controls(&self, home: &Home<'_>, target: &Target<'_>) -> Vec<ControlInfo> {
        let read = target.backend.read_controls(target.id);
        self.infos(home, target, &read)
    }

    /// Turns what the backend read into what clients see.
    fn infos(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        read: &Partial<Vec<ControlReading>>,
    ) -> Vec<ControlInfo> {
        let id = ControlId::GpuTempLimit;
        let mem = self.mem();
        let journal = mem.journal.as_ref();
        let entry = journal.ok().and_then(|journal| journal.entry(target.id));
        let applied = entry.filter(|entry| entry.phase == Phase::Applied);
        let (pci, branch) = (target.pci.as_ref(), target.driver_branch.as_deref());
        let failed = mem.failed.iter().find(|(gpu, control, _)| gpu == target.id && *control == id);
        // Why this engine cannot apply anything, if it cannot: it has no
        // folder for its journal, the journal cannot be read, or the newest
        // attempt to get the folder ready failed.
        let unknown = journal.err().map(|reason| {
            format!("nothing can be applied here: the tuning journal cannot be used ({reason})")
        });
        let blocked = home.folder().err().or(unknown).or_else(|| mem.blocked.clone());
        let known = Known {
            baseline: target.baseline.as_ref(),
            applied: applied.and_then(|entry| entry.applied.value(id)),
            confirmed: mem.confirmed.as_ref().is_ok_and(|c| c.holds(pci, branch, id)),
            failed: failed.map(|(_, _, reason)| reason.as_str()),
            blocked: blocked.as_deref(),
            unrecorded: mem.unrecorded.as_deref(),
        };
        vec![view::temp_limit_info(read, &known)]
    }

    /// Makes sure the journal has a home before anything else happens: the
    /// data folder is there and trusted, the journal in it is known, and
    /// the file is not behind memory.
    fn ready(&self, home: &Home<'_>) -> Result<(), TuningError> {
        let prepared = home.folder().and_then(|(dir, trust)| {
            store::ensure_dir(dir, trust)
                .and_then(|()| self.reload_if_unknown(home))
                .and_then(|()| self.flush_stale(home))
                .map_err(|error| blocked_by(&error))
        });
        let mut mem = self.mem();
        match prepared {
            Ok(()) => {
                mem.blocked = None;
                Ok(())
            }
            Err(reason) => {
                mem.blocked = Some(reason.clone());
                Err(TuningError::NotAvailable(reason))
            }
        }
    }

    /// Applies `values` to `target`: validates them against ranges read
    /// now, writes the journal entry, writes the hardware, and reads it
    /// back. On any failure nothing stays applied (see the module
    /// documentation). Applying while something is applied keeps the
    /// original "before" values, so a revert always goes back to what was
    /// there before this app's first change.
    ///
    /// `target` is asked for only once the journal has a home, so that an
    /// engine with no usable data folder refuses before any backend is
    /// asked anything.
    pub(crate) fn apply<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        values: &TuningValues,
    ) -> Result<Applied, TuningError> {
        let _op = self.begin();
        if values.is_empty() {
            return Err(TuningError::NothingToApply);
        }
        // Before anything is read from or written to hardware.
        self.ready(home)?;
        let target = &target();

        // 1. Validate against what the hardware reports now.
        let read = target.backend.read_controls(target.id);
        let infos = self.infos(home, target, &read);
        let mut unverified = Vec::new();
        for (id, value) in named(values) {
            let Some(info) = infos.iter().find(|info| info.id == id) else {
                return Err(not_available(id, "this GPU has no such control"));
            };
            if let Some(why) = view::why_not_writable(info) {
                return Err(not_available(id, &why));
            }
            check_value(info, value)?;
            if info.state == CapabilityState::Unverified {
                unverified.push(id);
            }
        }

        // 2. The present values, read just now.
        let present = present_values(&read, values)?;
        // An entry that names another GPU model under this id is not built on.
        let journal = self.journal().unwrap_or_default();
        let existing = journal.entry(target.id).filter(|entry| entry.pci == target.pci);
        let entry = JournalEntry {
            gpu: target.id.clone(),
            pci: target.pci,
            phase: Phase::Pending,
            applied: existing.map_or(*values, |entry| entry.applied.overlaid_with(values)),
            before: existing.map_or(present, |entry| present.overlaid_with(&entry.before)),
            applied_at_unix_s: unix_now(),
            source: TuningSource::Manual,
            boot_session: BootSession::current(),
        };

        // 3. Journal first: on disk and flushed before the backend is called.
        if let Err(reason) = self.commit(home, |journal| journal.set_entry(entry.clone())) {
            let reason = format!(
                "nothing can be applied here, because the journal that is written first cannot \
                 be kept: {reason}"
            );
            self.mem().blocked = Some(reason.clone());
            return Err(TuningError::NotAvailable(reason));
        }

        // 4. Write and read back.
        match write_and_verify(target, values) {
            Ok(()) => Ok(self.finish(home, target, entry, unverified)),
            Err(failure) => Err(self.undo(home, target, &entry, failure)),
        }
    }

    /// The end of an apply that read back: the entry is marked applied,
    /// first-time controls are recorded as confirmed, and listeners are
    /// told.
    fn finish(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        mut entry: JournalEntry,
        unverified: Vec<ControlId>,
    ) -> Applied {
        entry.phase = Phase::Applied;
        // The hardware holds the values whatever happens to this write; the
        // entry on disk already says what they are and what was there.
        self.record(home, |journal| journal.set_entry(entry));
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
        let Ok((dir, trust)) = home.folder() else { return Vec::new() };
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
    /// falls to read-only for this run, and the incident is recorded.
    /// Returns the error for the client.
    fn undo(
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
        self.incident(home, target.id, kind, detail, |journal| {
            journal.close_entry(target.id);
        });
        error
    }
}

//! Apply: the operation that writes new values to hardware, for values
//! named by hand, for a profile and for start-up alike.
//!
//! The discipline is the same everywhere. The journal in the data folder is
//! written and flushed before the backend is asked to write anything; the
//! control is read back after every write; and a write that fails or does
//! not read back is undone by writing what was there before, read back in
//! its turn (`finish` holds both endings).

use gt_core::{
    validate_gpu_temp_limit, Applied, CapabilityState, ControlId, ControlInfo, ControlReading,
    Partial, Profile, TuningSource, TuningValues,
};

use super::boot::BootSession;
use super::store::{self, JournalEntry, Phase, TuningStoreError};
use super::view::{self, Known};
use super::write::{current_of, named, write_and_verify};
use super::{unix_now, Home, Target, Tuning, TuningError};

/// What a profile of another GPU model is refused with.
const GPU_MISMATCH: &str =
    "these values were made for a different GPU model and are not applied to this one";

/// What an apply is asked to do, and on whose behalf.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Request<'p> {
    /// The values to apply.
    pub values: TuningValues,
    /// Who asks: a client by hand, a client with a profile, or the service
    /// at start.
    pub source: TuningSource,
    /// The profile the values are those of; `None` for values named by
    /// hand.
    pub profile: Option<&'p Profile>,
}

impl<'p> Request<'p> {
    /// Values a client named directly.
    pub(crate) fn manual(values: &TuningValues) -> Self {
        Self { values: *values, source: TuningSource::Manual, profile: None }
    }

    /// The values of `profile`, asked for by `source`.
    pub(crate) fn of_profile(profile: &'p Profile, source: TuningSource) -> Self {
        Self { values: profile.values, source, profile: Some(profile) }
    }
}

/// Why nothing is applied to a GPU whose journal entry could not be looked
/// at; `why` is the incident that says what was in the way.
fn held_back(why: &str) -> String {
    format!(
        "nothing more is applied to this GPU for now, because what is applied to it is not \
         known: {why}. Putting back what was there before settles it"
    )
}

/// The sentence for a control that cannot be changed.
pub(super) fn not_available(id: ControlId, why: &str) -> TuningError {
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
        // What could not be looked at is not shown as applied, and nothing
        // is applied on top of it.
        let not_seen = mem.unknown_because(target.id).map(|why| held_back(&why.detail));
        let applied = entry.filter(|entry| not_seen.is_none() && entry.phase == Phase::Applied);
        let (pci, branch) = (target.pci.as_ref(), target.driver_branch.as_deref());
        let failed = mem.failed.iter().find(|(gpu, control, _)| gpu == target.id && *control == id);
        // Why this engine cannot apply anything, if it cannot: it has no
        // folder for its journal, the journal cannot be read, or the newest
        // attempt to get the folder ready failed.
        let unknown = journal.err().map(|unreadable| {
            let reason = &unreadable.reason;
            format!("nothing can be applied here: the tuning journal cannot be used ({reason})")
        });
        let blocked =
            home.folder().err().or(unknown).or(not_seen).or_else(|| mem.blocked.clone());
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

    /// Checks `values` against what `target` allows now, the way an apply
    /// does before it writes anything: every control named must be there
    /// with its range, and every value inside the range and on the step.
    /// Reads the controls and writes nothing. Whether the control can be
    /// written at this moment is not asked: that is for the apply to say.
    pub(crate) fn check_values(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        values: &TuningValues,
    ) -> Result<(), TuningError> {
        let read = target.backend.read_controls(target.id);
        let infos = self.infos(home, target, &read);
        for (id, value) in named(values) {
            let Some(info) = infos.iter().find(|info| info.id == id) else {
                return Err(not_available(id, "this GPU has no such control"));
            };
            if let CapabilityState::Unavailable { reason } = &info.state {
                return Err(not_available(id, reason));
            }
            check_value(info, value)?;
        }
        Ok(())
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

    /// Applies what `request` asks to `target`, as one operation: waits for
    /// an apply, revert or change of a profile in progress.
    /// See [`Tuning::apply_locked`].
    pub(crate) fn apply<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        request: &Request<'_>,
    ) -> Result<Applied, TuningError> {
        let _op = self.begin();
        self.apply_locked(home, target, request)
    }

    /// Applies the stored profile `id` to `target`, with the source
    /// `profile`. The profile is looked up once the operation is held, so
    /// that its values cannot change between the look and the apply.
    /// See [`Tuning::apply_locked`].
    pub(crate) fn apply_profile<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        id: &str,
    ) -> Result<Applied, TuningError> {
        let _op = self.begin();
        self.profiles.reload_if_unreadable(home);
        if let Some(unreadable) = self.profiles.unreadable() {
            return Err(TuningError::NotAvailable(format!(
                "no profile can be applied here, because the stored profiles cannot be read: {}",
                unreadable.reason
            )));
        }
        let found = self.profiles.get(id);
        let profile = found.ok_or_else(|| TuningError::NoSuchProfile(id.to_owned()))?;
        self.apply_locked(home, target, &Request::of_profile(&profile, TuningSource::Profile))
    }

    /// Applies the values of `request` to `target`: validates them against
    /// ranges read now, writes the journal entry, writes the hardware, and
    /// reads it back. On any failure nothing stays applied (see the module
    /// documentation). Applying while something is applied keeps the
    /// original "before" values, so a revert always goes back to what was
    /// there before this app's first change.
    ///
    /// A profile is applied only to a GPU of the model it was made for. The
    /// journal entry names the profile; values named by hand name none, so
    /// that applying by hand on top of a profile ends the profile's hold on
    /// what is applied. Nothing is applied on top of values whose fate is
    /// not known.
    ///
    /// `target` is asked for only once the journal has a home, so that an
    /// engine with no usable data folder refuses before any backend is
    /// asked anything. The caller holds the operation ([`Tuning::begin`]).
    pub(crate) fn apply_locked<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        request: &Request<'_>,
    ) -> Result<Applied, TuningError> {
        let values = &request.values;
        if values.is_empty() {
            return Err(TuningError::NothingToApply);
        }
        // Before anything is read from or written to hardware.
        self.ready(home)?;
        let target = &target();
        if request.profile.is_some_and(|profile| target.pci != Some(profile.gpu_model)) {
            return Err(TuningError::GpuMismatch(GPU_MISMATCH.to_owned()));
        }
        if self.is_unknown(target.id) {
            let why = self.state(target.id).last_incident.map(|incident| incident.detail);
            let why = why.unwrap_or_else(|| "an earlier run left it in the journal".to_owned());
            return Err(TuningError::NotAvailable(held_back(&why)));
        }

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
        let journal = self.journal().unwrap_or_default();
        let previous = journal.entry(target.id);
        // An entry that names another GPU model under this id is not built on.
        let existing = previous.filter(|entry| entry.pci == target.pci);
        let entry = JournalEntry {
            gpu: target.id.clone(),
            pci: target.pci,
            phase: Phase::Pending,
            applied: existing.map_or(*values, |entry| entry.applied.overlaid_with(values)),
            before: existing.map_or(present, |entry| present.overlaid_with(&entry.before)),
            applied_at_unix_s: unix_now(),
            source: request.source,
            profile: request.profile.map(|profile| profile.id.clone()),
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
        // The entry is this run's own now, and what it replaces was taken
        // away on purpose.
        self.settle(target.id);
        self.replaced(home, previous, entry.profile.as_deref());

        // 4. Write and read back.
        match write_and_verify(target, values) {
            Ok(()) => Ok(self.finish(home, target, entry, unverified)),
            Err(failure) => Err(self.undo(home, target, &entry, failure)),
        }
    }
}

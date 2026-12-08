//! Apply: the operation that writes new values to hardware, for values
//! named by hand, for a profile and for start-up alike.
//!
//! The discipline is the same everywhere. The journal in the data folder is
//! written and flushed before the backend is asked to write anything; the
//! control is read back after every write; and a write that fails or does
//! not read back is undone by writing what was there before, read back in
//! its turn (`finish` holds both endings).
//!
//! A value above a control's factory maximum is accepted only while a
//! ceiling of this app's is in force for the control, up to that ceiling
//! (`view::Own::ceiling`), and only for a client with the `override` level
//! ([`ApplyLevel::Override`]). The level is decided by the service and
//! handed in with the request; the engine never works it out.

use gt_core::{
    validate_gpu_temp_limit, validate_value, Applied, CapabilityState, ControlId, ControlInfo,
    ControlReading, Partial, Profile, TuningSource, TuningValues,
};

use super::boot::BootSession;
use super::store::{self, JournalEntry, Phase, RaisedValue, TuningStoreError};
use super::view::{self, Known, Seen};
use super::above::{above_factory_max, needs_override, AboveMax};
use super::target::{plan_for_limit, raise_refused, TargetPlan};
use super::write::{current_of, named, write_with_target, Stopped};
use super::{unix_now, ApplyLevel, Home, Target, Tuning, TuningError};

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
    /// The access level of the client the apply is made for; for the
    /// service's own apply at start, `Tune`, or the level the profile's
    /// start mark was made with for a limit above the factory maximum.
    pub level: ApplyLevel,
}

impl<'p> Request<'p> {
    /// Values a client with `level` named directly.
    pub(crate) fn manual(values: &TuningValues, level: ApplyLevel) -> Self {
        Self { values: *values, source: TuningSource::Manual, profile: None, level }
    }

    /// The values of `profile`, asked for by `source` at `level`.
    pub(crate) fn of_profile(
        profile: &'p Profile,
        source: TuningSource,
        level: ApplyLevel,
    ) -> Self {
        Self { values: profile.values, source, profile: Some(profile), level }
    }
}

/// What the check of a request comes to when nothing in it is refused.
struct Checked {
    /// The controls named whose write would be their first test.
    unverified: Vec<ControlId>,
    /// The values above their control's factory maximum, each within its
    /// ceiling.
    above: Vec<AboveMax>,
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

/// Checks the value asked for one control against the range the control's
/// own rule gives it, and its step. Each control is judged on its own: no
/// value asked for another control, and no value another control holds,
/// plays any part.
///
/// The GPU temperature limit is checked against exactly what clients are
/// shown. Every other control holds one number with a range of its own
/// (`view::Own`): for the power limit and the current limits, from the
/// minimum the driver reports up to the factory maximum, in whole watts or
/// tenths of an ampere; for the platform power budget, from the
/// lowest envelope the platform controller keeps up to the value that was
/// there before this app's first change; for the memory clock offset, the
/// range the library reports now, in whole MHz and nothing off that grid
/// (a value that is not whole MHz is refused as out of range, in a sentence
/// that says so).
///
/// Above the factory maximum a value is accepted only while the control has
/// a ceiling, up to that ceiling and on the step (the ceiling itself
/// whatever the grid); such a value is returned, for the check of the
/// client's level. Without a ceiling, or above it, it is out of range.
fn check_value(seen: &Seen, value: i64) -> Result<Option<AboveMax>, TuningError> {
    let info = &seen.info;
    let refused = |refusal: String| TuningError::OutOfRange(refusal);
    if info.id == ControlId::GpuTempLimit {
        let (Some(min), Some(upper), Some(step)) = (info.min, info.max, info.step) else {
            return Err(not_available(info.id, view::NO_RANGE_NOTE));
        };
        return validate_gpu_temp_limit(value, min, upper, step)
            .map(|()| None)
            .map_err(|e| refused(e.to_string()));
    }
    // A control without a range says in its note why it has none.
    let no_range = || {
        let why = view::why_not_writable(info).unwrap_or_else(|| view::NO_RANGE_NOTE.to_owned());
        not_available(info.id, &why)
    };
    let Some(own) = &seen.own else { return Err(no_range()) };
    let raised = own.ceiling.filter(|_| value > own.max);
    let top = raised.unwrap_or(own.max);
    validate_value(info.id, value, own.min, top, own.step, &own.reported)
        .map_err(|e| refused(e.to_string()))?;
    Ok(raised.map(|_| AboveMax { id: info.id, value, max: Some(own.max) }))
}

/// Checks `values` against what was read, the way an apply does before it
/// writes anything. In this order, and the first refusal is the answer:
///
/// 1. every control named is there, and can be read; `to_apply` asks more:
///    that it can be written at this moment;
/// 2. every value is inside the range of its control and on its step, or,
///    above the factory maximum, within the ceiling in force and on the
///    step.
///
/// A request that names several controls is checked control by control and
/// nothing else: there is no rule across them. Whether the client may ask
/// for a value above the factory maximum is the caller's to decide, from
/// what this returns.
///
/// Returns the controls named whose write would be their first test, and
/// the values above their factory maximum. Pure: `seen` is what the engine
/// sees of each control in `read`.
fn validate(
    seen: &[Seen],
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
    to_apply: bool,
) -> Result<Checked, TuningError> {
    let find = |id: ControlId| seen.iter().find(|one| one.info.id == id);
    let mut unverified = Vec::new();
    for (id, _) in named(values) {
        let Some(one) = find(id) else {
            return Err(not_available(id, &view::why_missing(read, id)));
        };
        let in_the_way = match &one.info.state {
            CapabilityState::Unavailable { reason } => Some(reason.clone()),
            _ if to_apply => view::why_not_writable(&one.info),
            _ => None,
        };
        if let Some(why) = in_the_way {
            return Err(not_available(id, &why));
        }
        if one.info.state == CapabilityState::Unverified {
            unverified.push(id);
        }
    }
    let mut above = Vec::new();
    for (id, value) in named(values) {
        if let Some(one) = find(id) {
            above.extend(check_value(one, value)?);
        }
    }
    Ok(Checked { unverified, above })
}

/// What this apply does with the platform controller's GPU target
/// ([`plan_for_limit`]): only an apply that names the power limit can do
/// anything with it, and `recorded` is the target the entry being replaced
/// holds from before. The factory maximum is the power limit's `max` as
/// `seen` shows it. The target, and the platform power budget beside it,
/// are read only when the limit lies above the factory maximum or a target
/// is recorded; on a machine without a controller nothing is written.
///
/// A raise of the target above the factory maximum is refused, before
/// anything is written, when it would lie above the platform power budget
/// or above the maximum the driver reports for the power limit now
/// ([`raise_refused`]).
fn plan_target(
    target: &Target<'_>,
    seen: &[Seen],
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
    recorded: Option<u32>,
) -> Result<TargetPlan, TuningError> {
    let kept = TargetPlan { write: None, before: recorded };
    let Some(limit) = values.power_limit_mw else { return Ok(kept) };
    let own = seen.iter().find(|one| one.info.id == ControlId::PowerLimit);
    // Validation found the power limit's range, so it is there.
    let factory = own.and_then(|one| one.own.as_ref()).and_then(|own| u32::try_from(own.max).ok());
    let Some(factory) = factory else { return Ok(kept) };
    if recorded.is_none() && limit <= factory {
        return Ok(kept);
    }
    let platform = target.backend.read_power(target.id).value.platform;
    let now = platform.and_then(|platform| platform.target_mw);
    let plan = plan_for_limit(limit, factory, recorded, now);
    if let Some(raised) = plan.write.filter(|&wanted| wanted > factory) {
        let envelope = platform.and_then(|platform| platform.envelope_mw);
        let reading = read.value.iter().find(|reading| reading.id == ControlId::PowerLimit);
        if let Some(refusal) = raise_refused(raised, envelope, reading.and_then(|r| r.max)) {
            return Err(TuningError::OutOfRange(refusal));
        }
    }
    Ok(plan)
}

/// The values the hardware holds now for the controls `values` names.
fn present_values(
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
) -> Result<TuningValues, TuningError> {
    let mut present = TuningValues::default();
    for (id, _) in named(values) {
        let now = current_of(read, id).map_err(|why| not_available(id, &why))?;
        let held = present.with(id, now);
        present = held.ok_or_else(|| not_available(id, "its value is out of range"))?;
    }
    Ok(present)
}

impl Tuning {
    /// The controls of `target` as clients see them, from a fresh read.
    /// Read-only.
    pub(crate) fn controls(&self, home: &Home<'_>, target: &Target<'_>) -> Vec<ControlInfo> {
        let read = target.backend.read_controls(target.id);
        self.seen(home, target, &read).into_iter().map(|seen| seen.info).collect()
    }

    /// Turns what the backend read into what the engine sees of each
    /// control: what clients are shown, and what a value is checked
    /// against. The map of the GPU's firmware image is built at most once,
    /// and only when the read holds a control that can use it; the ceilings
    /// in force are looked up in the same case, once.
    pub(crate) fn seen(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        read: &Partial<Vec<ControlReading>>,
    ) -> Vec<Seen> {
        // Before the lock is taken: building the map asks the backend, and
        // so does the look at the ceilings.
        let (map, raised) = if view::wants_map(read) {
            ((target.map)(), (target.raised)())
        } else {
            (None, Vec::new())
        };
        let mem = self.mem();
        let journal = mem.journal.as_ref();
        let entry = journal.ok().and_then(|journal| journal.entry(target.id));
        // What could not be looked at is not shown as applied, and nothing
        // is applied on top of it.
        let not_seen = mem.unknown_because(target.id).map(|why| held_back(&why.detail));
        let applied = entry.filter(|entry| not_seen.is_none() && entry.phase == Phase::Applied);
        let (pci, branch) = (target.pci.as_ref(), target.driver_branch.as_deref());
        // Why this engine cannot apply anything, if it cannot: it has no
        // folder for its journal, the journal cannot be read, or the newest
        // attempt to get the folder ready failed.
        let unknown = journal.err().map(|unreadable| {
            let reason = &unreadable.reason;
            format!("nothing can be applied here: the tuning journal cannot be used ({reason})")
        });
        let blocked =
            home.folder().err().or(unknown).or(not_seen).or_else(|| mem.blocked.clone());
        let known = |id: ControlId| {
            let failed =
                mem.failed.iter().find(|(gpu, control, _)| gpu == target.id && *control == id);
            Known {
                baseline: target.baseline.as_ref(),
                applied: applied.and_then(|entry| entry.applied.value(id)),
                before: applied.and_then(|entry| entry.before.value(id)),
                confirmed: mem.confirmed.as_ref().is_ok_and(|c| c.holds(pci, branch, id)),
                failed: failed.map(|(_, _, reason)| reason.as_str()),
                blocked: blocked.as_deref(),
                unrecorded: mem.unrecorded.as_deref(),
                raised: view::raised_value(id, &raised),
                raised_factory: view::raised_factory(id, &raised),
            }
        };
        view::all(read, known, map.as_ref())
    }

    /// Checks `values` against what `target` allows now, the way an apply
    /// does before it writes anything: every control named must be there
    /// with its range, and every value inside the range and on the step, or
    /// within the ceiling in force above the factory maximum. Reads the
    /// controls and writes nothing. Whether the control can be written at
    /// this moment is not asked: that is for the apply to say; nor is the
    /// client's level, which only an apply needs. Returns the values above
    /// their control's factory maximum.
    pub(crate) fn check_values(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        values: &TuningValues,
    ) -> Result<Vec<AboveMax>, TuningError> {
        let read = target.backend.read_controls(target.id);
        let seen = self.seen(home, target, &read);
        validate(&seen, &read, values, false).map(|checked| checked.above)
    }

    /// The values of `values` above their control's factory maximum on
    /// `target`, from a fresh read; a control whose factory maximum is not
    /// known counts as above it (fail closed). Reads only.
    pub(crate) fn above_max_now(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        values: &TuningValues,
    ) -> Vec<AboveMax> {
        let read = target.backend.read_controls(target.id);
        above_factory_max(&self.seen(home, target, &read), values)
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
    /// `profile`, for a client with `level`. The profile is looked up once
    /// the operation is held, so that its values cannot change between the
    /// look and the apply. See [`Tuning::apply_locked`].
    pub(crate) fn apply_profile<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        id: &str,
        level: ApplyLevel,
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
        let request = Request::of_profile(&profile, TuningSource::Profile, level);
        self.apply_locked(home, target, &request)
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
    /// A value above its control's factory maximum, within the ceiling in
    /// force, is applied only when the request's level is `override`;
    /// otherwise the apply is refused ([`TuningError::NeedsOverride`]) once
    /// every value has been found in range, and nothing is written.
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
        let seen = self.seen(home, target, &read);
        let Checked { unverified, above } = validate(&seen, &read, values, true)?;
        if request.level < ApplyLevel::Override {
            if let Some(first) = above.first() {
                return Err(needs_override(first));
            }
        }

        // 2. The present values, read just now.
        let present = present_values(&read, values)?;
        // A value that is already there reads back whether or not the driver
        // takes values, so writing it shows nothing: only a control whose
        // value this apply changes can be confirmed by it.
        let unverified: Vec<ControlId> =
            unverified.into_iter().filter(|id| values.value(*id) != present.value(*id)).collect();
        let journal = self.journal().unwrap_or_default();
        let previous = journal.entry(target.id);
        // An entry that names another GPU model under this id is not built on.
        let existing = previous.filter(|entry| entry.pci == target.pci);
        let recorded = existing.and_then(|entry| entry.platform_target_before_mw);
        let plan = plan_target(target, &seen, &read, values, recorded)?;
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
            platform_target_before_mw: plan.before,
        };

        // What lies above the factory maximum is written with the entry, so
        // that the safeguard knows a raised entry for as long as it lasts.
        let named_ids: Vec<ControlId> = named(values).into_iter().map(|(id, _)| id).collect();
        let raised: Vec<RaisedValue> = above
            .iter()
            .filter_map(|above| {
                let factory_max = above.max?;
                let (gpu, control, value) = (target.id.clone(), above.id, above.value);
                Some(RaisedValue { gpu, control, value, factory_max })
            })
            .collect();

        // 3. Journal first: on disk and flushed before the backend is called.
        let committed = self.commit(home, |journal| {
            journal.set_entry(entry.clone());
            journal.set_raised(target.id, &named_ids, raised);
        });
        if let Err(reason) = committed {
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

        // 4. Write and read back: the platform controller's GPU target
        //    first, when it is to be made right, then control by control in
        //    the fixed order.
        match write_with_target(target, values, plan.write) {
            Ok(()) => Ok(self.finish(home, target, entry, unverified)),
            Err(Stopped { failure, .. }) => Err(self.undo(home, target, &entry, failure)),
        }
    }
}

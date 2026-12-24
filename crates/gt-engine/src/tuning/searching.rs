//! What the auto-tuner's search ([`crate::search`]) does to a GPU: the curve
//! raised by one number, with the limits a search for less power gives it, or
//! the memory clock raised, over what was applied beside it, and all of it put
//! back.
//!
//! Every value is an ordinary apply, journal first and read back. Two things
//! differ while a search holds a GPU, because a reset of the graphics driver
//! is an ordinary event of a search:
//!
//! - values found gone are told to the search and nothing else happens: the
//!   entry stays, and the search puts everything back itself;
//! - a write that failed leaves no control read-only and no incident: the
//!   driver is opened anew and the search goes on.

use gt_core::vf::{limit_reaching, limit_shape, validate_vf};
use gt_core::{
    ControlId, ControlValue, GpuId, TuningIncident, TuningSource, TuningValues, VfSetting,
    VfShapeSetting,
};

use super::apply::curve_in_force;
use super::store::{JournalEntry, Phase};
use super::write::{current_of, named, show, write_and_verify};
use super::{view, ApplyLevel, Home, Request, Target, Tuning, TuningError};
use crate::search::{PowerRange, Tune};

/// Why a value of a search is not in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotSet {
    /// It was refused before anything was written.
    Refused(String),
    /// The driver did not take it, as when it is reset meanwhile.
    Failed(String),
}

impl From<TuningError> for NotSet {
    fn from(error: TuningError) -> Self {
        match error {
            TuningError::Backend(_) | TuningError::ReadbackMismatch(_) => {
                Self::Failed(error.to_string())
            }
            other => Self::Refused(other.to_string()),
        }
    }
}

/// What a failed write leaves behind, as it was before the write.
pub(crate) struct Marks {
    failed: Vec<(GpuId, ControlId, String)>,
    incident: Option<TuningIncident>,
}

/// What a search applies as `tune`, beside what it leaves alone.
pub(crate) fn tuned(tune: Tune) -> TuningValues {
    let Tune { offset_khz, limit_uv, power_limit_mw, memory_khz } = tune;
    let shape = VfShapeSetting { offset_khz, limit_uv };
    TuningValues {
        vf_curve: (offset_khz != 0).then(|| VfSetting::of_shape(shape)),
        power_limit_mw,
        memory_clock_offset_khz: (memory_khz != 0).then_some(memory_khz),
        ..TuningValues::default()
    }
}

/// What `entry` applied, as it was asked for: a shape of the curve is made
/// anew at the next apply.
fn as_asked(entry: &JournalEntry) -> TuningValues {
    let curve = entry.applied.vf_curve.map(|curve| {
        entry.vf_shape_asked.map_or_else(|| curve.asked(), VfSetting::of_shape)
    });
    TuningValues { vf_curve: curve, ..entry.applied }
}

impl Tuning {
    /// What is applied to `gpu` now, as it was asked for, and the profile it
    /// came from. From memory.
    pub(crate) fn applied_as_asked(&self, gpu: &GpuId) -> Option<(TuningValues, Option<String>)> {
        let journal = self.journal()?;
        let entry = journal.entry(gpu).filter(|entry| entry.phase == Phase::Applied)?;
        Some((as_asked(entry), entry.profile.clone()))
    }

    /// The step of `clock`, the curve or the memory clock of `target`, and
    /// the most it may be raised by, in kHz, or why it cannot be written.
    /// Reads only.
    pub(crate) fn clock_range(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        clock: ControlId,
    ) -> Result<(i64, i64), String> {
        self.range_of(home, target, clock).map(|own| (own.step, own.max))
    }

    /// What the memory clock of `target` is changed by that is not applied
    /// here, in kHz; `None` when it is as the GPU has it, or cannot be read.
    /// Reads only.
    pub(crate) fn memory_clock_of_others(&self, target: &Target<'_>) -> Option<i32> {
        let journal = self.journal();
        let entry = journal.as_ref().and_then(|journal| journal.entry(target.id));
        let ours = entry.filter(|entry| entry.applied.memory_clock_offset_khz.is_some());
        let khz = match ours {
            Some(entry) => entry.before.memory_clock_offset_khz?,
            None => {
                let read = target.backend.read_controls(target.id);
                i32::try_from(current_of(&read, ControlId::MemClockOffset).ok()?).ok()?
            }
        };
        Some(khz).filter(|&khz| khz != 0)
    }

    /// What a value of `control` is checked against, or why it cannot be
    /// written. Reads only.
    fn range_of(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        control: ControlId,
    ) -> Result<view::Own, String> {
        let read = target.backend.read_controls(target.id);
        let seen = self.seen(home, target, &read).into_iter().find(|one| one.info.id == control);
        let seen = seen.ok_or_else(|| view::why_missing(&read, control))?;
        if let Some(why) = view::why_not_writable(&seen.info) {
            return Err(why);
        }
        seen.own.ok_or_else(|| view::NO_RANGE_NOTE.to_owned())
    }

    /// What the power limit of `target` can be set to; `None` where it cannot
    /// be changed. Reads only.
    pub(crate) fn power_range(&self, home: &Home<'_>, target: &Target<'_>) -> Option<PowerRange> {
        let own = self.range_of(home, target, ControlId::PowerLimit).ok()?;
        let of = |value: i64| u32::try_from(value).ok();
        Some(PowerRange { least_mw: of(own.min)?, step_mw: of(own.step)? })
    }

    /// The voltage limit at which the curve of `target`, raised by
    /// `offset_khz`, still reaches `top_khz`, in microvolts; `None` where
    /// that is not known, or no limit can be applied there. `Err` says why
    /// the curve could not be read. Reads only.
    pub(crate) fn voltage_limit_for(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        offset_khz: i32,
        top_khz: Option<u32>,
    ) -> Result<Option<u32>, String> {
        let Some(top_khz) = top_khz else { return Ok(None) };
        let own = self.range_of(home, target, ControlId::VfCurve)?;
        let Some(curve) = &own.curve else { return Ok(None) };
        let fits = |limit_uv: &u32| {
            let made = limit_shape(curve, offset_khz, *limit_uv);
            made.is_ok_and(|made| validate_vf(&made, curve, own.min, own.max, own.step).is_ok())
        };
        Ok(limit_reaching(curve, offset_khz, top_khz).filter(fits))
    }

    /// The power limit that `target` has of its own, in milliwatts, and no
    /// higher than it can be set: what a search gives back after a reset.
    /// `None` where `beside` applies one, or where there is none. One that is
    /// applied and not in `beside` is not its own: what was there before it
    /// is. Reads only.
    pub(crate) fn own_power_limit(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        beside: &TuningValues,
    ) -> Option<i64> {
        if beside.power_limit_mw.is_some() {
            return None;
        }
        let read = target.backend.read_controls(target.id);
        let seen = self.seen(home, target, &read);
        let info = &seen.iter().find(|one| one.info.id == ControlId::PowerLimit)?.info;
        let journal = self.journal();
        let before = journal.as_ref().and_then(|journal| journal.entry(target.id)?.before.power_limit_mw);
        let now = before.map(i64::from).or(info.current)?;
        Some(info.max.map_or(now, |max| now.min(max)))
    }

    /// **Writes to hardware.** Has the power limit of `target` at `was`
    /// again, which it had of its own when the search began: the driver
    /// begins at its default after a reset. A limit that is not lower is left
    /// alone. The line for the log when it was written; `Err` says why it is
    /// lower and stays so, as a sentence without its full stop.
    pub(crate) fn give_back_power_limit(
        target: &Target<'_>,
        was: Option<i64>,
    ) -> Result<Option<String>, String> {
        let Some(was) = was else { return Ok(None) };
        let read = target.backend.read_controls(target.id);
        let now = current_of(&read, ControlId::PowerLimit)
            .map_err(|why| format!("the power limit could not be read after the reset: {why}"))?;
        if now >= was {
            return Ok(None);
        }
        let watts = |mw: i64| show(ControlId::PowerLimit, mw);
        let values = TuningValues { power_limit_mw: u32::try_from(was).ok(), ..TuningValues::default() };
        write_and_verify(target, &values).map_err(|stopped| {
            format!(
                "the reset of the driver lowered the power limit from {} to {}, and it could not \
                 be set back: {}",
                watts(was),
                watts(now),
                stopped.failure
            )
        })?;
        Ok(Some(format!(
            "search: the reset of the driver lowered the power limit of GPU {} to {}; it is {} again",
            target.id,
            watts(now),
            watts(was)
        )))
    }

    /// Whether the driver of `target` answers everything a search needs: the
    /// `clock` it tries, what of `beside` it writes, the power limit where the
    /// GPU has one of its own (`has_limit`), and how busy the GPU is. Reads
    /// only.
    pub(crate) fn answers_again(
        target: &Target<'_>,
        clock: ControlId,
        beside: &TuningValues,
        has_limit: bool,
    ) -> bool {
        let read = target.backend.read_controls(target.id);
        let readable = |(id, value): (ControlId, ControlValue)| match value {
            ControlValue::Number(_) => current_of(&read, id).is_ok(),
            ControlValue::Fans(_) => target.backend.read_fans(target.id).is_ok(),
            ControlValue::Curve(_) => curve_in_force(target).is_ok(),
        };
        let answers = match clock {
            ControlId::VfCurve => curve_in_force(target).is_ok(),
            other => current_of(&read, other).is_ok(),
        };
        answers
            && named(beside).into_iter().all(readable)
            && (!has_limit || current_of(&read, ControlId::PowerLimit).is_ok())
            && target.backend.sample(target.id, 0).value.gpu_util_percent.is_some()
    }

    /// **Writes to hardware.** Has `tune` in force, with `beside` applied
    /// too; the default is the GPU's own clock. `in_force` is the tune that
    /// is known to be there with `beside`; when `tune` cannot go over it, and
    /// when nothing is known, everything is put back first. The caller holds
    /// the operation.
    pub(crate) fn set_tune<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        beside: &TuningValues,
        tune: Tune,
        in_force: Option<Tune>,
    ) -> Result<(), NotSet> {
        let apply = |values: &TuningValues| {
            let request = Request::manual(values, ApplyLevel::Tune);
            self.apply_locked(home, target_of, &request).map(|_| ())
        };
        let goes_over = |now: Tune| {
            !now.is_own()
                && !tune.is_own()
                && (now.power_limit_mw.is_none() || tune.power_limit_mw.is_some())
        };
        if !in_force.is_some_and(goes_over) {
            self.revert_locked(home, &target_of())?;
            if !beside.is_empty() {
                apply(beside)?;
            }
        }
        if !tune.is_own() {
            apply(&tuned(tune))?;
        }
        Ok(())
    }

    /// **Writes to hardware.** Puts back what a search applied to a GPU and
    /// applies `before` again, by `profile` when that still holds it. `Err`
    /// says which of the two could not be done, as the end of a sentence.
    /// The caller holds the operation.
    pub(crate) fn as_before_the_search<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        before: Option<&TuningValues>,
        profile: Option<&str>,
    ) -> Result<(), String> {
        self.revert_locked(home, &target_of())
            .map_err(|error| format!("what was applied could not be put back: {error}"))?;
        let Some(values) = before.filter(|values| !values.is_empty()) else { return Ok(()) };
        let profile = profile.and_then(|id| self.profiles.get(id));
        let profile = profile.filter(|profile| profile.values == *values);
        let request = match &profile {
            Some(profile) => Request::of_profile(profile, TuningSource::Profile, ApplyLevel::Tune),
            None => Request::manual(values, ApplyLevel::Tune),
        };
        self.apply_locked(home, target_of, &request)
            .map(|_| ())
            .map_err(|error| format!("what was applied before could not be applied again: {error}"))
    }

    /// What a write that fails would change for good on `gpu`.
    pub(crate) fn marks(&self, gpu: &GpuId) -> Marks {
        let incident = self.journal().and_then(|journal| journal.incident(gpu).cloned());
        Marks { failed: self.mem().failed.clone(), incident }
    }

    /// Takes back what a write that failed marked on `gpu`.
    pub(crate) fn restore_marks(&self, home: &Home<'_>, gpu: &GpuId, marks: Marks) {
        self.mem().failed = marks.failed;
        self.record(home, |journal| {
            journal.incidents.retain(|stored| &stored.gpu != gpu);
            if let Some(incident) = marks.incident {
                journal.set_incident(gpu, incident);
            }
        });
        self.publish(home, gpu);
    }

    /// Forgets that anything is laid aside: the entry says `pending`, and
    /// whoever goes on puts it back.
    pub(crate) fn forget_aside(&self) {
        self.mem().aside = None;
    }
}

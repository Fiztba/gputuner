//! Writing a control and reading it back, and putting values back: what
//! apply, revert and recovery at start have in common.
//!
//! The control is read back after every write; and a value is never written,
//! not even to put it back, when it lies outside the range the hardware
//! reports at that moment.
//!
//! Controls are written one at a time, in the fixed order of
//! [`ControlId::ALL`], wherever values are written or put back. The order
//! never changes: where the driver takes one control away with the write of
//! another (the V/F curve with the memory clock offset, on NVIDIA), the
//! backend's write leaves the other as it was.
//!
//! Every control holds one number but the fans and the V/F curve. The
//! fans' setting is read back
//! through the backend's own read of the fans ([`check`]): `automatic` is in
//! place where every fan is under the driver's control, a speed where every
//! fan is under manual control at the speed commanded, one percent either
//! way included. A put-back of the fans always gives them back to the
//! driver ([`handed_back`]), whatever they held before.
//!
//! The V/F curve is read back through the backend's read of the curve:
//! every changeable point must read exactly the offset that was written
//! ([`gt_core::vf_in_place`]). Where the offsets were made from a shape,
//! it is the offsets written that are compared, here and in the watch: the
//! shape is never made afresh for a comparison, so the GPU's own curve
//! moving under an applied voltage limit is no change. A put-back restores
//! the offsets that were read before the apply, each within the range the
//! driver reports at that moment (its own, not brought inward to the
//! curve's step), and judges no step: an offset another program left off
//! the steps goes back as it was read.

use gt_core::{
    fans_in_place, fans_in_place_commanded, vf_in_place, Commanded, ControlId, ControlReading,
    ControlValue, FanSetting, GpuError, InPlace, Partial, TuningValues, VfInPlace,
};

use super::target::{plan_for_put_back, target_now, write_target, TargetFault};
use super::Target;

/// A value of a control as text for a message, in the unit people use:
/// `87.0 C`, `150.0 W`, `12.0 A`.
pub(super) fn show(id: ControlId, value: i64) -> String {
    id.unit().format(value)
}

/// The controls `values` names, each with its value: the fans with their
/// setting.
pub(super) fn named(values: &TuningValues) -> Vec<(ControlId, ControlValue)> {
    values.settings()
}

/// `values` as a put-back writes them: the fans, whatever they held, given
/// back to the driver (`automatic`). Every other value as it is.
pub(crate) fn handed_back(values: &TuningValues) -> TuningValues {
    TuningValues { fans: values.fans.map(|_| FanSetting::Automatic), ..*values }
}

/// The current value of `id` in what a backend read, or why there is none.
pub(super) fn current_of(
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
) -> Result<i64, String> {
    let reading = read.value.iter().find(|reading| reading.id == id);
    reading.and_then(|reading| reading.current).ok_or_else(|| {
        let error = error_about(read, id);
        error.map_or_else(|| "the driver returned no value".to_owned(), ToString::to_string)
    })
}

/// The error in `read` that says why `id` could not be read: the one
/// recorded under the control's wire name, or else the first that is not
/// about another control (a read that failed as a whole).
pub(super) fn error_about(
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
) -> Option<&GpuError> {
    let about_another = |item: &str| ControlId::ALL.iter().any(|other| other.as_str() == item);
    let general = || read.errors.iter().find(|e| !about_another(&e.item)).map(|e| &e.error);
    read.error_for(id.as_str()).or_else(general)
}

/// What a control reads now against a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Check {
    /// It holds the value. For the fans, a note for the log when a fan's
    /// speed reads one percent off.
    Holds(Option<String>),
    /// It holds something else: what it reads, as text.
    Differs(String),
    /// It could not be read: why.
    Unread(String),
}

/// Whether control `id` holds `value` now: a number against `read`, the
/// fans through a read of the fans of their own. Reads only.
pub(super) fn check(
    target: &Target<'_>,
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
    value: ControlValue,
) -> Check {
    check_with(target, read, id, value, None)
}

/// [`check`], with the fans judged against what the fan loop last commanded
/// when `commanded` names it ([`gt_core::fans_in_place_commanded`]): a
/// setting the loop runs is in place where every fan is under manual
/// control at that speed, one percent either way included. Without it a
/// curve or a target is judged by the loose rule of [`fans_in_place`].
/// Reads only.
pub(super) fn check_with(
    target: &Target<'_>,
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
    value: ControlValue,
    commanded: Option<Commanded>,
) -> Check {
    if let (ControlValue::Fans(_), Some(commanded)) = (value, commanded) {
        return match target.backend.read_fans(target.id) {
            Err(error) => Check::Unread(error.to_string()),
            Ok(reading) => match fans_in_place_commanded(commanded, &reading) {
                InPlace::Yes(note) => Check::Holds(note),
                InPlace::No(now) => Check::Differs(now),
                InPlace::Unread(why) => Check::Unread(why),
            },
        };
    }
    match value {
        ControlValue::Number(wanted) => match current_of(read, id) {
            Ok(now) if now == wanted => Check::Holds(None),
            Ok(now) => Check::Differs(show(id, now)),
            Err(why) => Check::Unread(why),
        },
        ControlValue::Fans(setting) => match target.backend.read_fans(target.id) {
            Err(error) => Check::Unread(error.to_string()),
            Ok(reading) => match fans_in_place(&setting, &reading) {
                InPlace::Yes(note) => Check::Holds(note),
                InPlace::No(now) => Check::Differs(now),
                InPlace::Unread(why) => Check::Unread(why),
            },
        },
        ControlValue::Curve(setting) => {
            // The offsets written; a shape is never made afresh to compare.
            let Some(wanted) = setting.offsets() else {
                return Check::Unread(
                    "a shape of the V/F curve was named where the offsets written were looked for"
                        .to_owned(),
                );
            };
            let read = target.backend.read_curve(target.id);
            let Some(curve) = read.value else {
                let why = read.errors.first().map(|error| error.error.to_string());
                return Check::Unread(why.unwrap_or_else(|| "the curve could not be read".to_owned()));
            };
            match vf_in_place(&wanted, &curve) {
                VfInPlace::Yes => Check::Holds(None),
                VfInPlace::Differs(now) => Check::Differs(now),
                VfInPlace::Unread(why) => Check::Unread(why),
            }
        }
    }
}

/// How the write of one control went wrong.
pub(super) enum Failure {
    /// The backend's write call failed.
    Call { control: ControlId, wanted: ControlValue, error: GpuError },
    /// The value did not read back as it was written; `found` is what it
    /// reads now as text, or why it could not be read.
    Mismatch { control: ControlId, wanted: ControlValue, found: Result<String, String> },
    /// The value to put back is outside the range the hardware reports
    /// now. Nothing was written.
    OutsideRange { control: ControlId, value: i64, min: i64, max: i64 },
    /// The write of the platform controller's GPU target, made for the
    /// power limit before the policy's own limit, failed or did not read
    /// back. It counts as a failure of the power limit.
    Target(TargetFault),
}

impl Failure {
    /// The control whose write failed: for the controller's GPU target,
    /// the power limit it was written for.
    pub(super) fn control(&self) -> ControlId {
        match self {
            Self::Call { control, .. }
            | Self::Mismatch { control, .. }
            | Self::OutsideRange { control, .. } => *control,
            Self::Target(_) => ControlId::PowerLimit,
        }
    }

    /// Whether the driver refused the write outright, so that nothing it
    /// was asked for changed. A write of the fans that failed may have
    /// changed the fans before the one that failed, so it is never such a
    /// refusal; nor is a write of the V/F curve that failed, which may fail
    /// after its set call (a slot it was not asked to change reads otherwise
    /// after it), and of whose set call it is not known whether a refusal
    /// leaves every point as it was.
    pub(super) fn refused(&self) -> bool {
        match self {
            Self::Call { control, .. } => !matches!(control, ControlId::Fans | ControlId::VfCurve),
            Self::Target(TargetFault::Call { .. }) => true,
            _ => false,
        }
    }

    /// The failure as a sentence about one control out of several: it
    /// starts with the control's name. Where only one control was written,
    /// the plain text (`to_string`) is enough.
    pub(super) fn naming_the_control(&self) -> String {
        format!("{}: {self}", self.control().label())
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Call { error, .. } => write!(f, "the driver did not accept the write ({error})"),
            Self::Mismatch { found: Ok(found), .. } => {
                write!(f, "it reads {found} after the write")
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
            Self::Target(fault) => write!(f, "{fault}"),
        }
    }
}

/// A write that failed, and how far the writes had got.
pub(super) struct Stopped {
    /// How the write of one control went wrong.
    pub failure: Failure,
    /// The controls written and read back before it, in the order they
    /// were written.
    pub written: Vec<ControlId>,
}

/// **Writes to hardware, and to the platform controller when
/// `target_first` names a value.** Writes the controller's GPU target as
/// `target_first` and reads it back (see [`super::target`]), then `values`
/// as [`write_and_verify`] does. The target's write clears the policy's own
/// limit, which is why it comes first: the power limit is written after it.
/// A target that fails or does not read back stops everything before any
/// control is written.
///
/// Only apply calls this, with the journal already written.
pub(super) fn write_with_target(
    target: &Target<'_>,
    values: &TuningValues,
    target_first: Option<u32>,
) -> Result<Vec<String>, Stopped> {
    if let Some(wanted) = target_first {
        if let Err(fault) = write_target(target.backend, target.id, wanted) {
            return Err(Stopped { failure: Failure::Target(fault), written: Vec::new() });
        }
    }
    write_and_verify(target, values)
}

/// **Writes to hardware.** Writes `values` control by control and reads
/// each one back before the next is written. Stops at the first that fails
/// or does not read back, and says which were written before it. A number
/// must read back exactly; the fans as [`check`] says. Returns the notes
/// of the read-back for the log (a fan speed one percent off), once each.
///
/// The order is the fixed one of [`ControlId::ALL`].
///
/// Only apply and the three ways of putting values back call this, each
/// with the journal already written, and a search that gives a GPU its own
/// power limit back after a reset of the driver, which is no value of this
/// app's and in no journal.
pub(super) fn write_and_verify(
    target: &Target<'_>,
    values: &TuningValues,
) -> Result<Vec<String>, Stopped> {
    let mut written = Vec::new();
    let mut notes = Vec::new();
    for (control, wanted) in named(values) {
        let one = values.only(control);
        if let Err(error) = target.backend.write_control(target.id, &one) {
            let failure = Failure::Call { control, wanted, error };
            return Err(Stopped { failure, written });
        }
        let after = target.backend.read_controls(target.id);
        match check(target, &after, control, wanted) {
            Check::Holds(note) => {
                notes.extend(note);
                written.push(control);
            }
            Check::Differs(now) => {
                let failure = Failure::Mismatch { control, wanted, found: Ok(now) };
                return Err(Stopped { failure, written });
            }
            Check::Unread(why) => {
                let failure = Failure::Mismatch { control, wanted, found: Err(why) };
                return Err(Stopped { failure, written });
            }
        }
    }
    Ok(notes)
}

/// How putting values back went.
pub(super) enum PutBack {
    /// The hardware already held them: nothing was written.
    NotNeeded,
    /// What differed was written and read back.
    Done,
    /// The write of one control failed or did not read back.
    Failed {
        /// How it went wrong, and for which control.
        failure: Failure,
        /// The controls that hold their value from before all the same:
        /// they already did, or were written and read back before the one
        /// that failed. Empty when nothing is known to be back.
        settled: Vec<ControlId>,
    },
}

/// `values` without the controls in `settled`.
pub(crate) fn without(values: &TuningValues, settled: &[ControlId]) -> TuningValues {
    let kept = named(values).into_iter().filter(|(id, _)| !settled.contains(id));
    kept.fold(TuningValues::default(), |rest, (id, _)| rest.overlaid_with(&values.only(id)))
}

/// **Writes to hardware** when something differs. Makes the hardware hold
/// `before` again, with the fans given back to the driver whatever `before`
/// holds for them ([`handed_back`]). Reads first, and writes only the
/// controls that differ or could not be read: a control that already holds
/// its value is left alone. A value outside the range the hardware reports
/// now is not written, not even to put it back: what was there before may
/// have been put there by a tool that knew no limit. Each write is read
/// back, in the order of [`write_and_verify`].
///
/// **Writes to the platform controller** when `target_before` names the
/// GPU target recorded for the entry and `before` names the power limit:
/// before anything else, the target is written back to that value (unless
/// it reads it already) and read back. The target's write clears the
/// policy's own limit, so the power limit is then written after it even
/// where it read its value before. A target that fails or does not read
/// back stops the put-back there, as any control that fails does, and the
/// power limit is not settled.
pub(super) fn put_back(
    target: &Target<'_>,
    before: &TuningValues,
    target_before: Option<u32>,
) -> PutBack {
    let before = &handed_back(before);
    let mut target_written = false;
    if let Some(recorded) = target_before.filter(|_| before.power_limit_mw.is_some()) {
        let now = target_now(target.backend, target.id).ok();
        if let Some(wanted) = plan_for_put_back(Some(recorded), now) {
            if let Err(fault) = write_target(target.backend, target.id, wanted) {
                // What already holds its value from before is back all the
                // same; the power limit is not, whatever it reads.
                let read = target.backend.read_controls(target.id);
                let settled = named(before)
                    .into_iter()
                    .filter(|(id, value)| {
                        *id != ControlId::PowerLimit
                            && matches!(check(target, &read, *id, *value), Check::Holds(_))
                    })
                    .map(|(id, _)| id)
                    .collect();
                return PutBack::Failed { failure: Failure::Target(fault), settled };
            }
            target_written = true;
        }
    }
    let read = target.backend.read_controls(target.id);
    let holds = |(id, value): &(ControlId, ControlValue)| {
        let cleared = target_written && *id == ControlId::PowerLimit;
        !cleared && matches!(check(target, &read, *id, *value), Check::Holds(_))
    };
    let (held, owed): (Vec<_>, Vec<_>) = named(before).into_iter().partition(holds);
    if owed.is_empty() {
        return PutBack::NotNeeded;
    }
    let mut settled: Vec<ControlId> = held.into_iter().map(|(id, _)| id).collect();
    // Nothing is written at all when one of the values may not be written.
    // Giving the fans back to the driver has no range; every offset of the
    // V/F curve has the curve's.
    for (control, value) in owed {
        let values: Vec<i64> = match value {
            ControlValue::Number(value) => vec![value],
            ControlValue::Fans(_) => continue,
            ControlValue::Curve(setting) => setting
                .offsets()
                .map(|offsets| offsets.points().iter().map(|p| i64::from(p.offset_khz)).collect())
                .unwrap_or_default(),
        };
        let reading = read.value.iter().find(|reading| reading.id == control);
        if let Some((min, max)) = reading.and_then(|reading| reading.min.zip(reading.max)) {
            if let Some(&value) = values.iter().find(|&&value| value < min || value > max) {
                let failure = Failure::OutsideRange { control, value, min, max };
                return PutBack::Failed { failure, settled };
            }
        }
    }
    match write_and_verify(target, &without(before, &settled)) {
        Ok(_) => PutBack::Done,
        Err(Stopped { failure, written }) => {
            settled.extend(written);
            PutBack::Failed { failure, settled }
        }
    }
}

/// Whether the hardware holds `values` right now, from a fresh read of the
/// controls (and of the fans, where `values` names them). `Err` says which
/// control does not, and what it reads, or that it could not be read.
/// `commanded` is what the fan loop last commanded, where one runs the fan
/// setting of `values` ([`check_with`]). Reads only.
pub(crate) fn in_place(
    target: &Target<'_>,
    values: &TuningValues,
    commanded: Option<Commanded>,
) -> Result<(), String> {
    let read = target.backend.read_controls(target.id);
    for (id, value) in named(values) {
        match check_with(target, &read, id, value, commanded) {
            Check::Holds(_) => {}
            Check::Differs(now) => {
                return Err(format!(
                    "{} reads {now} where {} was applied",
                    id.label(),
                    value.show(id)
                ))
            }
            Check::Unread(why) => return Err(format!("{} could not be read ({why})", id.label())),
        }
    }
    Ok(())
}

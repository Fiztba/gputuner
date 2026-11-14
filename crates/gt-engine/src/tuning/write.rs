//! Writing a control and reading it back, and putting values back: what
//! apply, revert and recovery at start have in common.
//!
//! The control is read back after every write; and a value is never written,
//! not even to put it back, when it lies outside the range the hardware
//! reports at that moment.

use gt_core::{
    format_temp_mc, ControlId, ControlReading, ControlUnit, GpuError, Partial, TuningValues,
};

use super::Target;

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

/// Whether the hardware holds `values` right now, from a fresh read of the
/// controls. `Err` says which control does not, or could not be read. Reads
/// only.
pub(crate) fn in_place(target: &Target<'_>, values: &TuningValues) -> Result<(), String> {
    let read = target.backend.read_controls(target.id);
    for (id, value) in named(values) {
        match current_of(&read, id) {
            Ok(now) if now == value => {}
            Ok(now) => {
                return Err(format!(
                    "{} reads {} where {} was applied",
                    id.label(),
                    show(id, now),
                    show(id, value)
                ))
            }
            Err(why) => return Err(format!("{} could not be read ({why})", id.label())),
        }
    }
    Ok(())
}

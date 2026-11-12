//! What clients see of a control: its state, range, current and applied
//! value. Pure: everything is worked out from a reading and what the engine
//! knows, and nothing is read here.

use gt_core::baseline::BaselineValueId;
use gt_core::{
    reduce_only_upper_bound, Baseline, CapabilityState, ControlId, ControlInfo, ControlReading,
    GpuError, Partial, GPU_TEMP_LIMIT_STEP_MC,
};

/// The note of a control that has a write path and has never been written
/// and read back on this GPU model and driver branch.
pub const UNVERIFIED_NOTE: &str = "not yet confirmed on this GPU model and driver: the first \
                                   change is a test that is read back and can be put back";

/// The note of a control whose range the driver does not report.
pub const NO_RANGE_NOTE: &str = "the driver does not report its range";

/// The baseline value that holds the factory default of the GPU temperature
/// limit (see `baseline_store::values_from_limits`).
pub(crate) const BASELINE_TEMP_LIMIT_DEFAULT: &str = "temp_limit_default_mc";
/// The baseline value that holds the limit observed when the baseline was
/// taken.
pub(crate) const BASELINE_TEMP_LIMIT_OBSERVED: &str = "temp_limit_current_mc";

/// What the engine knows about a control besides its reading.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Known<'a> {
    /// The GPU's baseline, when there is one.
    pub baseline: Option<&'a Baseline>,
    /// The value this app has applied, when something is applied.
    pub applied: Option<i64>,
    /// Whether a write of the control has once read back correctly on this
    /// GPU model and driver branch.
    pub confirmed: bool,
    /// Why the control fell to read-only in this run, if it did.
    pub failed: Option<&'a str>,
    /// Why this engine cannot apply anything at all, if it cannot.
    pub blocked: Option<&'a str>,
    /// Why the newest confirmed write could not be recorded, if it could
    /// not.
    pub unrecorded: Option<&'a str>,
}

/// The upper bound of the GPU temperature limit: the machine's own factory
/// value as well as it is known (hard rule 6).
fn temp_limit_upper(reading: &ControlReading, baseline: Option<&Baseline>) -> Option<i64> {
    let value = |name: &str| baseline?.values.get(&BaselineValueId::new(name))?.value;
    // A factory default is one a trusted baseline recorded as reported by
    // the hardware; anything else is only an observation.
    let factory = baseline
        .and_then(|b| b.reset_value(&BaselineValueId::new(BASELINE_TEMP_LIMIT_DEFAULT)).value());
    reduce_only_upper_bound(
        reading.default,
        reading.max,
        baseline.is_some_and(Baseline::is_trusted),
        factory,
        value(BASELINE_TEMP_LIMIT_OBSERVED),
    )
}

/// A control that cannot be read, with the reason.
fn unavailable(id: ControlId, reason: String) -> ControlInfo {
    ControlInfo {
        id,
        state: CapabilityState::unavailable(reason),
        unit: id.unit(),
        min: None,
        max: None,
        step: None,
        current: None,
        applied: None,
        reduce_only: id.reduce_only(),
        note: None,
    }
}

/// The GPU temperature limit as clients see it, from what the backend read
/// (`read`) and what the engine knows.
///
/// - `unavailable`, with the reason, when the backend has no reading or the
///   current value could not be read.
/// - `read_only`, with the reason as its note, when the range is not known,
///   the backend has no write path, a write failed or did not read back in
///   this run, or this engine cannot apply anything.
/// - `unverified` until a write has read back correctly on this GPU model
///   and driver branch, then `available`.
///
/// The range offered is the reported minimum up to the reduce-only bound,
/// in whole degrees.
pub(crate) fn temp_limit_info(
    read: &Partial<Vec<ControlReading>>,
    known: &Known<'_>,
) -> ControlInfo {
    let id = ControlId::GpuTempLimit;
    let error = read.error_for(id.as_str()).or_else(|| read.errors.first().map(|e| &e.error));
    let because = |error: Option<&GpuError>| error.map(|e| format!(": {e}")).unwrap_or_default();
    let Some(reading) = read.value.iter().find(|reading| reading.id == id) else {
        let reason = match error {
            Some(error) => format!("it could not be read: {error}"),
            None => "the backend that reads this GPU has no way to read or set it".to_owned(),
        };
        return unavailable(id, reason);
    };
    if reading.current.is_none() {
        let reason = format!("its current value could not be read{}", because(error));
        return unavailable(id, reason);
    }
    let upper = temp_limit_upper(reading, known.baseline);
    let range = reading.min.zip(upper);
    let (state, note) = match range {
        None => (CapabilityState::ReadOnly, Some(format!("{NO_RANGE_NOTE}{}", because(error)))),
        Some((min, upper)) if min > upper => {
            let note = "the range the driver reports holds no value at or below the machine's \
                        own limit";
            (CapabilityState::ReadOnly, Some(note.to_owned()))
        }
        Some(_) if !reading.writable => {
            (CapabilityState::ReadOnly, Some("this driver offers no way to set it".to_owned()))
        }
        Some(_) if known.failed.is_some() => {
            let reason = known.failed.unwrap_or_default();
            let note = format!("a change failed earlier in this run of the service: {reason}");
            (CapabilityState::ReadOnly, Some(note))
        }
        Some(_) if known.blocked.is_some() => {
            (CapabilityState::ReadOnly, known.blocked.map(str::to_owned))
        }
        Some(_) if !known.confirmed => {
            let note = match known.unrecorded {
                Some(why) => format!(
                    "{UNVERIFIED_NOTE}; the last change that read back could not be recorded as \
                     confirmed: {why}"
                ),
                None => UNVERIFIED_NOTE.to_owned(),
            };
            (CapabilityState::Unverified, Some(note))
        }
        Some(_) => (CapabilityState::Available, None),
    };
    ControlInfo {
        id,
        state,
        unit: id.unit(),
        min: reading.min,
        max: upper,
        step: range.map(|_| GPU_TEMP_LIMIT_STEP_MC),
        current: reading.current,
        applied: known.applied,
        reduce_only: id.reduce_only(),
        note,
    }
}

/// Why a control in this state cannot be changed: the reason of an
/// unavailable one, the note of a read-only one. `None` when it can.
pub(crate) fn why_not_writable(info: &ControlInfo) -> Option<String> {
    match &info.state {
        CapabilityState::Available | CapabilityState::Unverified => None,
        CapabilityState::Unavailable { reason } => Some(reason.clone()),
        CapabilityState::ReadOnly => {
            Some(info.note.clone().unwrap_or_else(|| "it can only be read".to_owned()))
        }
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;

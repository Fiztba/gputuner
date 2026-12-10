//! What clients see of a control: its state, range, current and applied
//! value. Pure: everything is worked out from a reading and what the engine
//! knows, and nothing is read here.
//!
//! Every control here has a range, and they share one ladder of
//! states (`state_of`): `read_only` when its range is not known or holds no
//! value, when the backend has no write path, when a write failed in this
//! run, or when this engine cannot apply anything; `unverified` until a
//! write has read back on this GPU model and driver branch; then
//! `available`. What differs from control to control is the range:
//!
//! - the GPU temperature limit ([`temp_limit_info`]), here;
//! - the limits with a factory maximum (the power limit and the three
//!   current limits), and the platform power budget, in `limits`;
//! - the memory clock offset, in `offset`;
//! - the fans, whose setting is not one number, in `fans`: their range is
//!   in percent, and what they hold is shown beside it;
//! - the V/F curve, whose setting is not one number either, in `curve`: the
//!   range of every offset, in kHz, and the curve read beside it.

use gt_core::baseline::BaselineValueId;
use gt_core::{
    reduce_only_upper_bound, Baseline, CapabilityState, ControlId, ControlInfo, ControlReading,
    FanSetting, FansReading, GpuError, Partial, PowerMap, VfCurve, VfSetting,
    GPU_TEMP_LIMIT_STEP_MC,
};

use super::write::error_about;

mod curve;
mod fans;
mod limits;
mod offset;

pub(crate) use limits::{raisable, raised_factory, raised_value, wants_map, Raised};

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
    /// For the fans, whose setting is not one number: the setting this app
    /// has applied, when it has applied one.
    pub applied_fans: Option<FanSetting>,
    /// For the fans: what the fan loop shows of the setting it runs, and a
    /// hand-back that is owed.
    pub fan_loop: Option<&'a super::LoopInfo>,
    /// For the V/F curve, whose setting is not one number: what this app
    /// has applied, when it has applied something: the offsets written,
    /// with the shape they were made from where there was one.
    pub applied_curve: Option<VfSetting>,
    /// What the control held before this app's first change, when this app
    /// has the control applied.
    pub before: Option<i64>,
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
    /// The maximum a ceiling of this app's in force wrote for the policy of
    /// this control, when there is one: an override journal of ceilings
    /// (not the proof) that is `on_trial` or `kept` names a value for it.
    /// Only a limit with a factory maximum that an override raises makes
    /// anything of it (see `limits`).
    pub raised: Option<i64>,
    /// Beside `raised`: the factory maximum the override journal recorded
    /// for that policy's field when the apply was planned. While `raised`
    /// is there, the maximum the driver reports is the raised one, and this
    /// is what the factory maximum is taken from (see `limits`).
    pub raised_factory: Option<i64>,
}

/// The range a control's own rule gives it, for the check of a value that
/// is asked for: the range clients are shown, with the values that are
/// accepted off the grid. No control's range depends on another control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Own {
    /// The lowest value.
    pub min: i64,
    /// The highest value.
    pub max: i64,
    /// The step between values.
    pub step: i64,
    /// The values that are accepted whatever the step: those the hardware
    /// itself reports for the control, and the ends of a range that is not
    /// on the grid.
    pub reported: Vec<i64>,
    /// The highest value that may be applied above `max` with the
    /// `override` level, while a raised ceiling is in force for the
    /// control; `None` otherwise. Always above `max` when it is there.
    pub ceiling: Option<i64>,
    /// For the V/F curve: the curve read with the range, whose changeable
    /// points and frequencies its offsets are checked against. `None` for
    /// every other control.
    pub curve: Option<VfCurve>,
}

/// One control as the engine sees it in one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    /// What clients are shown.
    pub info: ControlInfo,
    /// What a value asked for it is checked against. `None` for the GPU
    /// temperature limit, whose range is exactly the one shown, and for a
    /// control whose range is not known.
    pub own: Option<Own>,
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
        ceiling: None,
        fans: None,
        vf_curve: None,
    }
}

/// `: ` and the error, to end a sentence that says what could not be read;
/// nothing when there is no error to name.
fn because(error: Option<&GpuError>) -> String {
    error.map(|e| format!(": {e}")).unwrap_or_default()
}

/// What the note of a control says where its range leaves it read-only.
/// The sentences differ from control to control; the ladder does not.
struct Wording {
    /// When the range is not known.
    no_range: String,
    /// When the range holds no value.
    empty_range: String,
    /// When the backend has no way to write the control.
    no_write_path: &'static str,
}

/// The state and the note of a control that was read with its current
/// value: the ladder every control that holds one number goes down.
/// `range` is the range that may be applied, when it is known.
fn state_of(
    reading: &ControlReading,
    range: Option<(i64, i64)>,
    wording: Wording,
    known: &Known<'_>,
) -> (CapabilityState, Option<String>) {
    match range {
        None => (CapabilityState::ReadOnly, Some(wording.no_range)),
        Some((min, upper)) if min > upper => {
            (CapabilityState::ReadOnly, Some(wording.empty_range))
        }
        Some(_) if !reading.writable => {
            (CapabilityState::ReadOnly, Some(wording.no_write_path.to_owned()))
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
    let error = error_about(read, id);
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
    let wording = Wording {
        no_range: format!("{NO_RANGE_NOTE}{}", because(error)),
        empty_range: "the range the driver reports holds no value at or below the machine's own \
                      limit"
            .to_owned(),
        no_write_path: "this driver offers no way to set it",
    };
    let (state, note) = state_of(reading, range, wording, known);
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
        ceiling: None,
        fans: None,
        vf_curve: None,
    }
}

/// Every control of a GPU as the engine sees it, in the fixed order, from
/// one read (`read`).
///
/// The GPU temperature limit is always there, `unavailable` when the
/// backend has nothing to say about it. The power limit, the three current
/// limits, the platform power budget and the memory clock offset are each
/// there when the backend reported a reading for it, or an error under its
/// wire name; a backend that says nothing about one has no such control.
/// So are the fans, whose setting comes from `fans`, the read of the fans
/// made beside `read` (`None` when it was not made), and the V/F curve,
/// whose points come from `curve`, the read of the curve made beside it.
///
/// `known` gives what the engine knows about each control. `map` is the map
/// of the firmware image held for the GPU, built now; the caller builds it
/// only when [`wants_map`] says that this read can use it.
pub(crate) fn all<'k>(
    read: &Partial<Vec<ControlReading>>,
    fans: Option<&Result<FansReading, GpuError>>,
    curve: Option<&Partial<Option<VfCurve>>>,
    known: impl Fn(ControlId) -> Known<'k>,
    map: Option<&PowerMap>,
) -> Vec<Seen> {
    let temp_limit = temp_limit_info(read, &known(ControlId::GpuTempLimit));
    let mut seen = vec![Seen { info: temp_limit, own: None }];
    seen.extend(curve::vf_curve(read, curve, &known(ControlId::VfCurve)));
    seen.extend(limits::factory_limits(read, &known, map));
    seen.extend(limits::platform_budget(read, &known(ControlId::PlatformEnvelope)));
    seen.extend(offset::mem_clock_offset(read, &known(ControlId::MemClockOffset)));
    seen.extend(fans::fans(read, fans, &known(ControlId::Fans)));
    // In the order the controls are written in, whoever worked them out.
    seen.sort_by_key(|one| ControlId::ALL.iter().position(|id| *id == one.info.id));
    seen
}

/// Why a control that is not among those [`all`] gives cannot be changed:
/// the read failed as a whole, or the GPU has no such control.
pub(crate) fn why_missing(read: &Partial<Vec<ControlReading>>, id: ControlId) -> String {
    match error_about(read, id) {
        Some(error) => format!("it could not be read: {error}"),
        None => "this GPU has no such control".to_owned(),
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

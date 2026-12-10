//! The control `fans` ("The fans: design" in the contract). Pure, like the
//! rest of `view`.
//!
//! Its setting is not one number: the reading gives the range a user can
//! set, in percent, and the read of the fans gives every fan's control
//! policy and target speed, from which the setting they hold now is worked
//! out. Clients see both in [`gt_core::FansInfo`]; `current` and `applied`
//! stay `null`.
//!
//! - `unavailable` with the backend's reason when it has no reading: the
//!   GPU reports no fans of its own, or their count or range could not be
//!   read; and when the fans themselves could not be read.
//! - `read_only` when the range's two ends are equal (there is nothing to
//!   choose), when the backend has no way to write them, and in the other
//!   cases of the ladder every control goes down.
//!
//! It is listed only when the backend says something about it: a reading,
//! or an error under its wire name.

use gt_core::{
    CapabilityState, ControlId, ControlInfo, ControlReading, FansInfo, FansReading, GpuError,
    Partial,
};

use super::limits::own_error;
use super::{state_of, unavailable, Known, Own, Seen, Wording, NO_RANGE_NOTE};

/// The step of a fan speed, in percent.
const STEP_PERCENT: i64 = gt_core::fans::FAN_STEP_PERCENT;

/// The fans as the engine sees them, or `None` when the backend says
/// nothing about them (see the module documentation). `fans` is the read of
/// the fans made with the same read of the controls; `None` when it was not
/// made.
pub(super) fn fans(
    read: &Partial<Vec<ControlReading>>,
    fans: Option<&Result<FansReading, GpuError>>,
    known: &Known<'_>,
) -> Option<Seen> {
    let id = ControlId::Fans;
    let Some(reading) = read.value.iter().find(|reading| reading.id == id) else {
        let reason = match own_error(read, id)? {
            GpuError::NotSupported { what } if !what.trim().is_empty() => what.clone(),
            error => format!("it could not be read: {error}"),
        };
        return Some(Seen { info: unavailable(id, reason), own: None });
    };
    let fans = match fans {
        Some(Ok(fans)) => fans,
        Some(Err(error)) => {
            let reason = format!("the fans could not be read: {error}");
            return Some(Seen { info: unavailable(id, reason), own: None });
        }
        None => {
            let reason = "the fans could not be read".to_owned();
            return Some(Seen { info: unavailable(id, reason), own: None });
        }
    };
    let range = reading.min.zip(reading.max);
    let empty_range = match range {
        Some((min, max)) => format!(
            "the lowest fan speed the driver reports, {min} %, is above the highest, {max} %"
        ),
        None => String::new(),
    };
    let wording = Wording {
        no_range: NO_RANGE_NOTE.to_owned(),
        empty_range,
        no_write_path: "this graphics driver offers no way to set the fans",
    };
    let (state, note) = match range {
        Some((min, max)) if min == max => (
            CapabilityState::ReadOnly,
            Some(format!(
                "the driver reports {min} % as both the lowest and the highest fan speed, so there \
                 is nothing to change"
            )),
        ),
        _ => state_of(reading, range, wording, known),
    };
    let mut shown = FansInfo::from_reading(fans, known.applied_fans);
    if let Some(running) = known.fan_loop {
        shown.commanded_percent = running.commanded_percent;
        shown.guard_holds = running.guard_holds;
        shown.guard_times = running.guard_times;
        shown.guard_last_at_unix_s = running.guard_last_at_unix_s;
        shown.not_given_back.clone_from(&running.not_given_back);
    }
    let info = ControlInfo {
        id,
        state,
        unit: id.unit(),
        min: reading.min,
        max: reading.max,
        step: range.map(|_| STEP_PERCENT),
        current: None,
        applied: None,
        reduce_only: id.reduce_only(),
        note,
        ceiling: None,
        fans: Some(shown),
        vf_curve: None,
    };
    let own = range.map(|(min, max)| Own {
        min,
        max,
        step: STEP_PERCENT,
        reported: Vec::new(),
        ceiling: None,
        curve: None,
    });
    Some(Seen { info, own })
}

#[cfg(test)]
#[path = "fans_tests.rs"]
mod tests;

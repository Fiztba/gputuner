//! The control `vf_curve` ("The V/F curve: design" in the contract). Pure,
//! like the rest of `view`.
//!
//! Its setting is not one number: the offset of every point that can be
//! changed, or a shape the apply makes into such offsets. The reading gives
//! the range the vendor library reports for the graphics clock offset, in
//! kHz, and the curve itself is read beside it (`read_curve`). The control's
//! `step` is the curve's own step ([`gt_core::vf_step_khz`], 15 MHz on the
//! development laptop), and its `min` and `max` are the library's range
//! brought inward to that step ([`gt_core::inward_range`]: -990 to +990 MHz
//! where the library says -1000 to +1000): every value from one to the
//! other in steps can be applied, and an apply is judged by exactly that.
//! A put-back is not: it restores what was read (see `write`). Clients see
//! the curve in [`gt_core::VfCurveInfo`]: the offsets in force, what this
//! app applied (with the shape it was made from), every point, and the
//! library's graphics clock offset, which the reading carries as its
//! `current`. The control's own `current` and `applied` stay `null`.
//!
//! - `unavailable` with the backend's reason when it has no reading: the
//!   driver does not offer the table's get calls, or they give no point
//!   that can be changed; and when the curve itself could not be read.
//! - `read_only` when the range is not known (this app does not write a
//!   clock without a range), when its two ends are equal or, brought inward
//!   to the step, it holds no value but 0 (there is nothing to choose), when
//!   the backend has no way to write it, and in the other cases of the
//!   ladder every control goes down.
//!
//! It is listed only when the backend says something about it: a reading,
//! or an error under its wire name.

use gt_core::vf::frequency_text;
use gt_core::{
    inward_range, vf_step_khz, CapabilityState, ControlId, ControlInfo, ControlReading, GpuError,
    Partial, VfCurve, VfCurveInfo,
};

use super::super::write::show;
use super::limits::own_error;
use super::{state_of, unavailable, Known, Own, Seen, Wording};

/// The note of a V/F curve whose range is not known, when the backend did
/// not say why.
pub(crate) const NO_CLOCK_RANGE_NOTE: &str = "the graphics driver reports no range for the \
                                              graphics clock offset, and this app does not write a \
                                              clock without a range";

/// The V/F curve as the engine sees it, or `None` when the backend says
/// nothing about it (see the module documentation). `curve` is the read of
/// the curve made with the same read of the controls; `None` when it was
/// not made.
pub(super) fn vf_curve(
    read: &Partial<Vec<ControlReading>>,
    curve: Option<&Partial<Option<VfCurve>>>,
    known: &Known<'_>,
) -> Option<Seen> {
    let id = ControlId::VfCurve;
    let Some(reading) = read.value.iter().find(|reading| reading.id == id) else {
        let reason = match own_error(read, id)? {
            GpuError::NotSupported { what } if !what.trim().is_empty() => what.clone(),
            error => format!("it could not be read: {error}"),
        };
        return Some(Seen { info: unavailable(id, reason), own: None });
    };
    let curve = match curve.map(|read| (&read.value, read.errors.first())) {
        Some((Some(curve), _)) => curve,
        Some((None, Some(error))) => {
            let reason = format!("the curve could not be read: {}", error.error);
            return Some(Seen { info: unavailable(id, reason), own: None });
        }
        Some((None, None)) | None => {
            let reason = "the curve could not be read".to_owned();
            return Some(Seen { info: unavailable(id, reason), own: None });
        }
    };
    // The curve's own step, and the range the driver reports brought inward
    // to it: every value from one end to the other in steps can be applied.
    let step = vf_step_khz(&curve.points);
    let reported = reading.min.zip(reading.max);
    let range = reported.map(|(min, max)| inward_range(min, max, step));
    let error = read.error_for(id.as_str());
    let empty_range = match reported {
        Some((min, max)) => format!(
            "the lowest offset the driver reports, {}, is above the highest, {}",
            show(id, min),
            show(id, max)
        ),
        None => String::new(),
    };
    let wording = Wording {
        no_range: error.map_or_else(|| NO_CLOCK_RANGE_NOTE.to_owned(), ToString::to_string),
        empty_range,
        no_write_path: "this graphics driver offers no way to set the V/F curve",
    };
    let (state, note) = match (reported, range) {
        (Some((min, max)), _) if min == max => (
            CapabilityState::ReadOnly,
            Some(format!(
                "the driver reports {} as both the lowest and the highest offset, so there is \
                 nothing to change",
                show(id, min)
            )),
        ),
        // Brought inward to the step, the range holds no value but 0, or
        // none at all.
        (Some((min, max)), Some((low, high))) if min < max && (low > high || (low, high) == (0, 0)) => (
            CapabilityState::ReadOnly,
            Some(format!(
                "the V/F curve moves in steps of {} on this GPU, and the {} to {} the driver \
                 reports holds no step{}, so there is nothing to change",
                frequency_text(step),
                show(id, min),
                show(id, max),
                if low > high { "" } else { " but 0" }
            )),
        ),
        _ => state_of(reading, range, wording, known),
    };
    let shown = range.filter(|(low, high)| low <= high).or(reported);
    let info = ControlInfo {
        id,
        state,
        unit: id.unit(),
        min: shown.map(|(min, _)| min),
        max: shown.map(|(_, max)| max),
        step: range.map(|_| step),
        current: None,
        applied: None,
        reduce_only: id.reduce_only(),
        note,
        ceiling: None,
        fans: None,
        vf_curve: Some(VfCurveInfo::from_curve(curve, known.applied_curve, reading.current)),
    };
    // Every offset an apply asks for is checked against the inward range,
    // the step and the curve read now.
    let own = range.map(|(min, max)| Own {
        min,
        max,
        step,
        reported: Vec::new(),
        ceiling: None,
        curve: Some(curve.clone()),
    });
    Some(Seen { info, own })
}

#[cfg(test)]
#[path = "curve_tests.rs"]
mod tests;

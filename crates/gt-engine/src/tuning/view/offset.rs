//! The range of the memory clock offset ("The memory clock offset: design"
//! in the contract). Pure, like the rest of `view`.
//!
//! The memory clock offset may be set anywhere in the range the library
//! reports for the memory clock at performance state 0, read at the time of
//! use, in whole MHz ([`MEM_CLOCK_OFFSET_STEP_KHZ`]). Nothing else bounds
//! it: no baseline and no value from before. A value that is not whole MHz
//! is refused whatever the range, the ends included, since the library takes
//! nothing finer. It is not reduce-only.
//!
//! - `unavailable` with the backend's reason when it has no reading: the
//!   library does not offer the call, or answers "not supported".
//! - `read_only` when the range is not known, when its two ends are equal
//!   (there is nothing to choose), when the backend has no way to write it,
//!   and in the other cases of the ladder every control goes down.
//!
//! It is listed only when the backend says something about it: a reading,
//! or an error under its wire name.

use gt_core::{
    CapabilityState, ControlId, ControlInfo, ControlReading, Partial, MEM_CLOCK_OFFSET_STEP_KHZ,
};

use super::super::write::show;
use super::limits::{reported, Reported};
use super::{because, state_of, Known, Own, Seen, Wording, NO_RANGE_NOTE};

/// The note of a memory clock offset whose range holds one value: the
/// lowest and the highest offset the driver reports are the same.
fn one_value_note(value: i64) -> String {
    let id = ControlId::MemClockOffset;
    format!(
        "the driver reports {} as both the lowest and the highest offset, so there is nothing to \
         change",
        show(id, value)
    )
}

/// The memory clock offset as the engine sees it, or `None` when the
/// backend says nothing about it (see the module documentation).
pub(super) fn mem_clock_offset(
    read: &Partial<Vec<ControlReading>>,
    known: &Known<'_>,
) -> Option<Seen> {
    let id = ControlId::MemClockOffset;
    let reading = match reported(read, id)? {
        Reported::Read(reading) => reading,
        Reported::Unavailable(info) => return Some(Seen { info, own: None }),
    };
    let range = reading.min.zip(reading.max);
    let error = read.error_for(id.as_str());
    let empty_range = match range {
        Some((min, max)) => format!(
            "the lowest offset the driver reports, {}, is above the highest, {}",
            show(id, min),
            show(id, max)
        ),
        None => String::new(),
    };
    let wording = Wording {
        no_range: format!("{NO_RANGE_NOTE}{}", because(error)),
        empty_range,
        no_write_path: "this graphics driver offers no way to set it",
    };
    let (state, note) = match range {
        Some((min, max)) if min == max => (CapabilityState::ReadOnly, Some(one_value_note(min))),
        _ => state_of(reading, range, wording, known),
    };
    let info = ControlInfo {
        id,
        state,
        unit: id.unit(),
        min: reading.min,
        max: reading.max,
        step: range.map(|_| MEM_CLOCK_OFFSET_STEP_KHZ),
        current: reading.current,
        applied: known.applied,
        reduce_only: id.reduce_only(),
        note,
        ceiling: None,
        fans: None,
        vf_curve: None,
    };
    // Nothing is accepted off the grid: the library takes whole MHz only.
    let own = range.map(|(min, max)| Own {
        min,
        max,
        step: MEM_CLOCK_OFFSET_STEP_KHZ,
        reported: Vec::new(),
        ceiling: None,
        curve: None,
    });
    Some(Seen { info, own })
}

#[cfg(test)]
#[path = "offset_tests.rs"]
mod tests;

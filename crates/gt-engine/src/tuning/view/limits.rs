//! The ranges of the controls that came with the power section ("Controls"
//! in "Milestones 4 and 6" of the contract): the limits with a factory
//! maximum, and the platform power budget. Pure, like the rest of `view`.
//!
//! **A limit with a factory maximum** is one of four: the power limit, in
//! whole watts, and the three current limits (the core rail, the input
//! current and the memory rail), in tenths of an ampere. Each may be set
//! from the minimum the hardware reports up to its factory maximum, which
//! is the first of these that is known:
//!
//! 1. the map of the firmware image held for the GPU: the factory maximum
//!    of the policy with the limit's role, when that policy is in the
//!    limit's unit;
//! 2. the maximum the hardware reports, when the GPU's baseline is trusted.
//!    For the power limit never above the maximum that baseline recorded;
//!    baselines record no maximum for a current limit, so nothing caps it
//!    there;
//! 3. the value that was there before this app's first change: what the
//!    journal recorded when this app has the control applied, and otherwise
//!    the value in force. The control can then only be lowered.
//!
//! The minimum, default and maximum the hardware reports are accepted
//! whatever the step. Each limit is judged on its own reading: no limit's
//! range takes anything from another control.
//!
//! **A raised ceiling.** The power limit, the core rail current limit and
//! the input current limit may be raised by the power-ceiling override; the
//! memory rail's is never raised. While a ceiling of this app's is in force
//! for one of them (an override journal of ceilings, not the proof, that is
//! `on_trial` or `kept` and names a value for the maximum of the control's
//! policy: [`Raised`]), the control has a *ceiling*: that value, and never
//! more than the maximum the hardware reports for the control now. It is
//! shown, and used, only when it lies above the factory maximum, which
//! stays `max`. The ceiling itself is accepted whatever the step.
//!
//! **The platform power budget** (the platform controller's envelope) may
//! be set from the minimum the backend reports for it, which is the
//! controller's GPU target: the lowest envelope the controller keeps, since
//! a lower one reads back as the target. Its highest value is the value
//! that was there before this app's first change. The two ends are accepted
//! whatever the step. When the backend reports no minimum the control is
//! `read_only`: the lowest value the controller takes is not known.
//!
//! The budget and the power limit do not depend on each other: neither
//! range takes anything from the other control's reading.
//!
//! A control of either kind is listed only when the backend says something
//! about it: a reading, or an error under the control's wire name.

use gt_core::baseline::BaselineValueId;
use gt_core::{
    Baseline, ControlId, ControlInfo, ControlReading, GpuError, Partial, PowerMap,
    PowerPolicyRole, PowerPolicyUnit, CURRENT_STEP_MA, POWER_STEP_MW,
};

use super::super::write::{error_about, show};
use super::{because, state_of, unavailable, Known, Own, Seen, Wording, NO_RANGE_NOTE};

/// The note of a control the backend can read and has no way to write: the
/// driver does not offer the call, or this build does not use the one way
/// there is on this machine.
pub(crate) const NO_WRITE_PATH_NOTE: &str = "this build has no way to set it on this machine";

/// The note of a platform power budget whose lowest value is not known:
/// the backend reports no minimum for it. `error` is what the backend
/// recorded under the control's name, when it did.
fn no_budget_floor_note(error: Option<&GpuError>) -> String {
    let why = error.map(|e| format!(" ({e})")).unwrap_or_default();
    format!(
        "the lowest platform power budget the platform controller takes is not known{why}, so \
         it is not changed here"
    )
}

/// The baseline value that holds the maximum of the power limit the hardware
/// reported when the baseline was taken (see
/// `baseline_store::values_from_limits`).
pub(crate) const BASELINE_POWER_LIMIT_MAX: &str = "power_limit_max_mw";

/// A limit whose range goes from the minimum the hardware reports up to its
/// factory maximum.
struct FactoryLimit {
    /// The control.
    id: ControlId,
    /// The policy that holds its factory maximum in the map of a firmware
    /// image.
    role: PowerPolicyRole,
    /// The unit that policy must have for its numbers to be this control's.
    /// A policy of the role in another unit says nothing about the control.
    unit: PowerPolicyUnit,
    /// The baseline value that holds the maximum the hardware reported when
    /// the baseline was taken; `None` for a control baselines do not record.
    baseline_max: Option<&'static str>,
    /// The step between the values this app applies.
    step: i64,
    /// Whether the power-ceiling override raises the maximum of its policy.
    raisable: bool,
}

/// One maximum a ceiling of this app's in force wrote: the policy's role
/// and unit, and the value written there, raw. The engine lists them from
/// the override journal; which control each one is for is decided here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Raised {
    /// What the policy governs.
    pub role: PowerPolicyRole,
    /// The unit of its values.
    pub unit: PowerPolicyUnit,
    /// The maximum written for it, in that unit.
    pub max: u32,
    /// The factory maximum the override journal recorded for that field
    /// when the apply was planned (what the image held there, while the
    /// field was confirmed), in that unit.
    pub factory: u32,
}

/// Whether `id` is a limit whose factory maximum the power-ceiling override
/// raises: the power limit, the core rail and the input current limit. Pure.
pub(crate) fn raisable(id: ControlId) -> bool {
    FACTORY_LIMITS.iter().any(|limit| limit.id == id && limit.raisable)
}

/// The maximum written for the policy of `id` among `raised`, when `id` is
/// a limit that an override raises and one of them is for its policy, in
/// its unit. `None` for every other control. Pure.
pub(crate) fn raised_value(id: ControlId, raised: &[Raised]) -> Option<i64> {
    raised_for(id, raised).map(|one| i64::from(one.max))
}

/// The factory maximum the override journal recorded for the policy of
/// `id` among `raised`, as [`raised_value`] finds the maximum written there.
/// Pure.
pub(crate) fn raised_factory(id: ControlId, raised: &[Raised]) -> Option<i64> {
    raised_for(id, raised).map(|one| i64::from(one.factory))
}

/// The one of `raised` for the policy of `id`, in its unit, when `id` is a
/// limit that an override raises.
fn raised_for(id: ControlId, raised: &[Raised]) -> Option<&Raised> {
    let limit = FACTORY_LIMITS.iter().find(|limit| limit.id == id && limit.raisable)?;
    raised.iter().find(|one| one.role == limit.role && one.unit == limit.unit)
}

/// The note of a limit for which a ceiling of this app's is in force and
/// whose factory maximum nothing vouches for: neither the override journal
/// nor a confirmed field of the map.
pub(crate) const NO_FACTORY_NOTE: &str = "a raised maximum of this app's is in force for it and \
    its factory maximum is not known, so it is not changed here";

/// The power limit: the factory maximum of the board power policy, in whole
/// watts.
const POWER_LIMIT: FactoryLimit = FactoryLimit {
    id: ControlId::PowerLimit,
    role: PowerPolicyRole::TotalBoardPower,
    unit: PowerPolicyUnit::Milliwatt,
    baseline_max: Some(BASELINE_POWER_LIMIT_MAX),
    step: POWER_STEP_MW,
    raisable: true,
};

/// A current limit: the factory maximum of the policy with `role`, in
/// milliamperes, applied in tenths of an ampere. Baselines record no
/// maximum for a current limit. `raisable` when the power-ceiling override
/// raises the maximum of that policy.
const fn current_limit(id: ControlId, role: PowerPolicyRole, raisable: bool) -> FactoryLimit {
    FactoryLimit {
        id,
        role,
        unit: PowerPolicyUnit::Milliampere,
        baseline_max: None,
        step: CURRENT_STEP_MA,
        raisable,
    }
}

/// The limit of the current on the GPU core rail.
const CORE_RAIL_CURRENT_LIMIT: FactoryLimit =
    current_limit(ControlId::CoreRailCurrentLimit, PowerPolicyRole::CoreRail, true);

/// The limit of the current drawn at the board input.
const INPUT_CURRENT_LIMIT: FactoryLimit =
    current_limit(ControlId::InputCurrentLimit, PowerPolicyRole::BoardInputCurrent, true);

/// The limit of the current on the video memory rail. No override raises
/// it: it stays within its factory range.
const MEMORY_RAIL_CURRENT_LIMIT: FactoryLimit =
    current_limit(ControlId::MemoryRailCurrentLimit, PowerPolicyRole::MemoryRail, false);

/// Every limit with a factory maximum that this build knows. A further one
/// is a further entry here.
const FACTORY_LIMITS: [&FactoryLimit; 4] =
    [&POWER_LIMIT, &CORE_RAIL_CURRENT_LIMIT, &INPUT_CURRENT_LIMIT, &MEMORY_RAIL_CURRENT_LIMIT];

fn reading_of(read: &Partial<Vec<ControlReading>>, id: ControlId) -> Option<&ControlReading> {
    read.value.iter().find(|reading| reading.id == id)
}

/// The error recorded under the wire name of `id` that best says why the
/// control, or something about it, could not be read: a read that failed
/// before an answer of "not supported", which a backend also records there
/// for each source that does not exist on the machine.
pub(super) fn own_error(read: &Partial<Vec<ControlReading>>, id: ControlId) -> Option<&GpuError> {
    let own = || read.errors.iter().filter(|e| e.item == id.as_str()).map(|e| &e.error);
    let failed = own().find(|error| !matches!(error, GpuError::NotSupported { .. }));
    failed.or_else(|| own().next())
}

/// As [`own_error`], and when the backend recorded nothing under the
/// control's name, the error of a read that failed as a whole.
fn failure_about(read: &Partial<Vec<ControlReading>>, id: ControlId) -> Option<&GpuError> {
    own_error(read, id).or_else(|| error_about(read, id))
}

/// Whether the map of a firmware image can say anything about what `read`
/// holds: the backend reported a limit with a factory maximum, with its
/// current value, and has a way to write it. Building a map reads the image
/// and asks the backend, so it is built only then.
pub(crate) fn wants_map(read: &Partial<Vec<ControlReading>>) -> bool {
    let usable = |reading: &ControlReading| reading.writable && reading.current.is_some();
    FACTORY_LIMITS.iter().any(|limit| reading_of(read, limit.id).is_some_and(usable))
}

impl FactoryLimit {
    /// The factory maximum (see the module documentation), failing closed:
    ///
    /// - While a ceiling of this app's is in force for the control
    ///   (`known.raised`), the maximum the driver reports, and whatever was
    ///   in force under it, is the raised one. The factory maximum is then
    ///   the one the override journal recorded for the field when the apply
    ///   was planned (`known.raised_factory`), and the lower of that and the
    ///   map's where the map has one. Where the journal records none, a
    ///   confirmed field of the map answers alone; and where nothing
    ///   answers, there is no factory maximum (`None`): the control has no
    ///   range and is read-only, so nothing is applied to it at the `tune`
    ///   level, and every value of it counts as above the factory maximum.
    /// - Otherwise the map answers when its field is confirmed (the driver
    ///   reported that value with no value in the key covering it). A field
    ///   only the image vouches for may hold a raised number: it is never
    ///   the answer above the next source, only a bound on it (the lower of
    ///   the two). The next sources are the reported maximum under a trusted
    ///   baseline, and what was there before; `reading` has a current value,
    ///   so the last one always answers.
    fn factory_max(
        &self,
        reading: &ControlReading,
        known: &Known<'_>,
        map: Option<&PowerMap>,
    ) -> Option<i64> {
        let from_map = || {
            let policy = map.filter(|_| reading.writable)?.policy_with_role(self.role)?;
            let field = policy.max;
            (policy.unit == self.unit).then(|| (i64::from(field.factory), field.confirmed))
        };
        let reported = || {
            let baseline = known.baseline.filter(|baseline| baseline.is_trusted())?;
            let recorded = self.baseline_max.and_then(|name| recorded_max(baseline, name));
            let max = reading.max?;
            Some(recorded.map_or(max, |recorded| max.min(recorded)))
        };
        let there_before = || known.before.or(reading.current);
        if self.raisable && known.raised.is_some() {
            return match (known.raised_factory, from_map()) {
                (Some(recorded), Some((image, _))) => Some(recorded.min(image)),
                (Some(recorded), None) => Some(recorded),
                (None, Some((image, true))) => Some(image),
                (None, _) => None,
            };
        }
        let next = || reported().or_else(there_before);
        match from_map() {
            Some((image, true)) => Some(image),
            Some((image, false)) => Some(next().map_or(image, |next| next.min(image))),
            None => next(),
        }
    }

    /// The ceiling of the control: the maximum a ceiling in force wrote for
    /// its policy (`known.raised`), never more than the maximum the hardware
    /// reports now, and only when that lies above `factory`, the factory
    /// maximum. A reading that reports no maximum has no ceiling (fail
    /// closed).
    fn ceiling(&self, reading: &ControlReading, known: &Known<'_>, factory: i64) -> Option<i64> {
        if !self.raisable {
            return None;
        }
        let capped = known.raised.zip(reading.max).map(|(written, reported)| written.min(reported));
        capped.filter(|&ceiling| ceiling > factory)
    }
}

/// The maximum a trusted baseline recorded under `name` as reported by the
/// hardware.
fn recorded_max(baseline: &Baseline, name: &str) -> Option<i64> {
    baseline.reset_value(&BaselineValueId::new(name)).value()
}

/// What the backend says about a control that is listed only when it says
/// something.
pub(super) enum Reported<'r> {
    /// A reading that holds the current value.
    Read(&'r ControlReading),
    /// The control is there and cannot be read: what clients see of it.
    Unavailable(ControlInfo),
}

/// Looks `id` up in what the backend read. `None` when the backend says
/// nothing about the control: no reading, and no error under its wire name.
///
/// Without a reading the control is `unavailable`. When the error is "not
/// supported", the reason is the backend's own sentence (for example "this
/// machine has no platform power controller"); any other error is a read
/// that failed. A reading without a current value is `unavailable` too:
/// there would be nothing to put back.
pub(super) fn reported(
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
) -> Option<Reported<'_>> {
    let Some(reading) = reading_of(read, id) else {
        let reason = match own_error(read, id)? {
            GpuError::NotSupported { what } if !what.trim().is_empty() => what.clone(),
            error => format!("it could not be read: {error}"),
        };
        return Some(Reported::Unavailable(unavailable(id, reason)));
    };
    if reading.current.is_none() {
        let error = failure_about(read, id);
        let reason = format!("its current value could not be read{}", because(error));
        return Some(Reported::Unavailable(unavailable(id, reason)));
    }
    Some(Reported::Read(reading))
}

impl FactoryLimit {
    /// The limit as the engine sees it, or `None` when the backend says
    /// nothing about it. `map` is the map of the firmware image held for
    /// the GPU, when there is one and it was built for this read.
    ///
    /// The range goes from the reported minimum up to the factory maximum.
    /// The values the hardware reports for the control (minimum, default,
    /// maximum) are accepted whatever the step.
    fn seen(
        &self,
        read: &Partial<Vec<ControlReading>>,
        known: &Known<'_>,
        map: Option<&PowerMap>,
    ) -> Option<Seen> {
        let id = self.id;
        let reading = match reported(read, id)? {
            Reported::Read(reading) => reading,
            Reported::Unavailable(info) => return Some(Seen { info, own: None }),
        };
        let factory = self.factory_max(reading, known, map);
        let range = reading.min.zip(factory);
        let empty_range = match range {
            Some((min, max)) => format!(
                "the lowest value the driver reports, {}, is above the highest that may be set \
                 here, {}",
                show(id, min),
                show(id, max)
            ),
            None => String::new(),
        };
        // `reading` has a current value, so only a ceiling in force without
        // a known factory maximum leaves none.
        let no_range = match factory {
            None if reading.min.is_some() => NO_FACTORY_NOTE.to_owned(),
            _ => format!("{NO_RANGE_NOTE}{}", because(failure_about(read, id))),
        };
        let wording = Wording { no_range, empty_range, no_write_path: NO_WRITE_PATH_NOTE };
        let (state, note) = state_of(reading, range, wording, known);
        // Only a control with a range that holds a value has a ceiling.
        let usable = range.filter(|(min, max)| min <= max);
        let ceiling = usable.and_then(|(_, max)| self.ceiling(reading, known, max));
        let info = ControlInfo {
            id,
            state,
            unit: id.unit(),
            min: reading.min,
            max: factory,
            step: range.map(|_| self.step),
            current: reading.current,
            applied: known.applied,
            reduce_only: id.reduce_only(),
            note,
            ceiling,
            fans: None,
            vf_curve: None,
        };
        // What the hardware itself reports for the control is accepted as
        // it is, and so is the ceiling.
        let off_grid =
            [reading.min, reading.default, reading.max, ceiling].into_iter().flatten().collect();
        let own = range.map(|(min, max)| Own {
            min,
            max,
            step: self.step,
            reported: off_grid,
            ceiling,
            curve: None,
        });
        Some(Seen { info, own })
    }
}

/// Every limit with a factory maximum that the backend says something
/// about, as the engine sees it. `known` gives what the engine knows about
/// each, and `map` is the map of the firmware image held for the GPU, when
/// there is one and it was built for this read.
pub(super) fn factory_limits<'k>(
    read: &Partial<Vec<ControlReading>>,
    known: &impl Fn(ControlId) -> Known<'k>,
    map: Option<&PowerMap>,
) -> Vec<Seen> {
    let seen = |limit: &&FactoryLimit| limit.seen(read, &known(limit.id), map);
    FACTORY_LIMITS.iter().filter_map(seen).collect()
}

/// The platform power budget as the engine sees it, or `None` when the
/// backend says nothing about it.
///
/// The range goes from the minimum the backend reports for it (the
/// platform controller's GPU target) up to the value that was there before
/// this app's first change; both ends are accepted whatever the step. When
/// the backend reports no minimum the control is `read_only` and says so.
/// The power limit's reading plays no part.
pub(super) fn platform_budget(
    read: &Partial<Vec<ControlReading>>,
    known: &Known<'_>,
) -> Option<Seen> {
    let id = ControlId::PlatformEnvelope;
    let reading = match reported(read, id)? {
        Reported::Read(reading) => reading,
        Reported::Unavailable(info) => return Some(Seen { info, own: None }),
    };
    let lowest = reading.min;
    let highest = known.before.or(reading.current);
    let range = lowest.zip(highest);
    let empty_range = match range {
        Some((lowest, highest)) => format!(
            "the lowest platform power budget the platform controller takes, {}, is above the \
             highest that may be set here, {}",
            show(id, lowest),
            show(id, highest)
        ),
        None => String::new(),
    };
    let wording = Wording {
        no_range: no_budget_floor_note(own_error(read, id)),
        empty_range,
        no_write_path: NO_WRITE_PATH_NOTE,
    };
    let (state, note) = state_of(reading, range, wording, known);
    let info = ControlInfo {
        id,
        state,
        unit: id.unit(),
        min: lowest,
        max: highest,
        step: range.map(|_| POWER_STEP_MW),
        current: reading.current,
        applied: known.applied,
        reduce_only: id.reduce_only(),
        note,
        ceiling: None,
        fans: None,
        vf_curve: None,
    };
    // Both ends are accepted as they are: the controller's target and the
    // value from before are whatever the hardware held, off the grid or not.
    let own = range.map(|(min, max)| Own {
        min,
        max,
        step: POWER_STEP_MW,
        reported: vec![min, max],
        ceiling: None,
        curve: None,
    });
    Some(Seen { info, own })
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "limits_current_tests.rs"]
mod current_tests;

#[cfg(test)]
#[path = "limits_ceiling_tests.rs"]
mod ceiling_tests;

#[cfg(test)]
#[path = "limits_factory_tests.rs"]
mod factory_tests;

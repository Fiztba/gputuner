//! The platform controller's GPU target in a raised power limit ("The rule
//! for a raised power limit on a machine with a platform controller" in
//! `docs/ARCHITECTURE.md`).
//!
//! On a machine whose backend reports the controller's GPU target
//! (`read_power` gives `platform.target_mw`), the target is a second limiter
//! with a ceiling of its own: above the board power's factory maximum the
//! policy's own limit is not enough, and the target has to be raised as
//! well. Writing the target clears the policy's own limit, so the target is
//! always written first and the policy's limit after it.
//!
//! - An apply of `power_limit` above the factory maximum writes the target
//!   to the new limit, first. The journal entry records the target there
//!   before (`platform_target_before_mw`), and keeps the first one recorded.
//! - While an entry holds such a value, every write of `power_limit` makes
//!   the target right first: the new limit above the factory maximum, the
//!   recorded value at or below it. A target that already reads the value
//!   wanted is not written again.
//! - Every put-back of such an entry writes the target back to the recorded
//!   value first, and the policy's limit after it.
//!
//! At or below the factory maximum, with nothing recorded, and on a machine
//! without such a target, nothing here writes anything. The decisions are
//! pure ([`plan_for_limit`], [`plan_for_put_back`], [`raise_refused`]); the
//! two calls at the end read and write.

use gt_core::{ControlId, GpuBackend, GpuError, GpuId};

/// What is done with the controller's GPU target for one write of the power
/// limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TargetPlan {
    /// The value the target is written to before the policy's limit, in
    /// milliwatts; `None` when it is not written.
    pub write: Option<u32>,
    /// What the journal entry records as the target there before this
    /// app's first raise of it; `None` when nothing is recorded.
    pub before: Option<u32>,
}

/// Decides what is done with the target when `power_limit` is written as
/// `limit_mw`, with `factory_mw` the factory maximum of the board power,
/// `recorded` the target the journal entry being replaced holds from
/// before, and `now` the target as it reads now (`None`: the machine has no
/// such target, or it could not be read). Pure.
///
/// - Nothing recorded and the limit at or below the factory maximum:
///   nothing is written and nothing recorded.
/// - Nothing recorded, the limit above the factory maximum: the target is
///   written to the limit, and what it reads now is recorded. Without a
///   reading there is nothing to record and nothing is written: the policy
///   alone is written, as on a machine without a controller.
/// - Something recorded: it stays recorded, and the target wanted is the
///   limit above the factory maximum and the recorded value at or below it.
///
/// A target that already reads the value wanted is not written again.
pub(crate) fn plan_for_limit(
    limit_mw: u32,
    factory_mw: u32,
    recorded: Option<u32>,
    now: Option<u32>,
) -> TargetPlan {
    let raise = limit_mw > factory_mw;
    let before = recorded.or(now.filter(|_| raise));
    let Some(before_mw) = before else { return TargetPlan { write: None, before: None } };
    let wanted = if raise { limit_mw } else { before_mw };
    TargetPlan { write: (now != Some(wanted)).then_some(wanted), before }
}

/// The value the target is written back to before a put-back of an entry
/// that records `recorded`, when the target reads `now`: the recorded value
/// when it does not read it already, and `None` (nothing is written) when
/// it does, or when nothing is recorded. Pure.
pub(crate) fn plan_for_put_back(recorded: Option<u32>, now: Option<u32>) -> Option<u32> {
    recorded.filter(|before| now != Some(*before))
}

/// Why the target may not be raised to `wanted_mw`, if it may not: never
/// above the platform power budget (`envelope_mw`), and never above the
/// maximum the driver reports for the power limit now (`reported_max_mw`).
/// One that cannot be read counts as too low (fail closed). Pure.
pub(crate) fn raise_refused(
    wanted_mw: u32,
    envelope_mw: Option<u32>,
    reported_max_mw: Option<i64>,
) -> Option<String> {
    let wanted = show(wanted_mw);
    let Some(envelope) = envelope_mw else {
        return Some(format!(
            "nothing was applied: the power limit of {wanted} needs the platform controller's GPU \
             target raised to it, and the platform power budget, which the target is never \
             written above, could not be read"
        ));
    };
    if wanted_mw > envelope {
        return Some(format!(
            "nothing was applied: the power limit of {wanted} needs the platform controller's GPU \
             target raised to it, and that lies above the platform power budget of {}, which the \
             target is never written above",
            show(envelope)
        ));
    }
    match reported_max_mw {
        Some(max) if i64::from(wanted_mw) <= max => None,
        Some(max) => Some(format!(
            "nothing was applied: the power limit of {wanted} lies above the maximum of {} the \
             driver reports for it now, and the platform controller's GPU target is never \
             written above that",
            ControlId::PowerLimit.unit().format(max)
        )),
        None => Some(format!(
            "nothing was applied: the power limit of {wanted} needs the platform controller's GPU \
             target raised to it, and the maximum the driver reports for the power limit, which \
             the target is never written above, could not be read"
        )),
    }
}

/// A power value as text: `175.0 W`.
pub(crate) fn show(mw: u32) -> String {
    ControlId::PowerLimit.unit().format(i64::from(mw))
}

/// The platform controller's GPU target of `gpu` as it reads now, in
/// milliwatts, or why there is none: the machine has no such target, or it
/// could not be read. Reads only.
pub(crate) fn target_now(backend: &dyn GpuBackend, gpu: &GpuId) -> Result<u32, String> {
    let read = backend.read_power(gpu);
    if let Some(mw) = read.value.platform.and_then(|platform| platform.target_mw) {
        return Ok(mw);
    }
    let error = ["platform_target", "platform"].iter().find_map(|item| read.error_for(item));
    let error = error.or_else(|| read.errors.first().map(|item| &item.error));
    Err(error.map_or_else(
        || "it could not be read (the driver reported no GPU target)".to_owned(),
        |error| format!("it could not be read ({error})"),
    ))
}

/// How a write of the target went wrong.
#[derive(Debug, Clone)]
pub(crate) enum TargetFault {
    /// The backend's call failed; `found` is what the target reads after
    /// it, or why it could not be read.
    Call { wanted: u32, error: GpuError, found: Result<u32, String> },
    /// The target did not read back as written; `found` is what it reads,
    /// or why it could not be read.
    Mismatch { wanted: u32, found: Result<u32, String> },
}

impl std::fmt::Display for TargetFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reads = |found: &Result<u32, String>| match found {
            Ok(mw) => format!("it reads {}", show(*mw)),
            Err(why) => why.clone(),
        };
        match self {
            Self::Call { wanted, error, found } => write!(
                f,
                "the platform controller's GPU target could not be set to {} (the driver did not \
                 accept the write: {error}), and {}",
                show(*wanted),
                reads(found)
            ),
            Self::Mismatch { wanted, found: Ok(found) } => write!(
                f,
                "the platform controller's GPU target was written as {} but reads back as {}",
                show(*wanted),
                show(*found)
            ),
            Self::Mismatch { wanted, found: Err(why) } => write!(
                f,
                "the platform controller's GPU target was written as {} but could not be read \
                 back: {why}",
                show(*wanted)
            ),
        }
    }
}

/// **Writes to the platform controller.** Writes the GPU target of `gpu`
/// as `wanted_mw` and reads it back from `read_power`: it must read exactly
/// that value. The policy's own limit is cleared by such a write, so the
/// caller writes it afterwards.
///
/// Only apply, the put-backs and the hold call this: apply and the
/// put-backs with the journal already written.
pub(crate) fn write_target(
    backend: &dyn GpuBackend,
    gpu: &GpuId,
    wanted_mw: u32,
) -> Result<(), TargetFault> {
    if let Err(error) = backend.write_platform_target(gpu, wanted_mw) {
        let found = target_now(backend, gpu);
        return Err(TargetFault::Call { wanted: wanted_mw, error, found });
    }
    match target_now(backend, gpu) {
        Ok(found) if found == wanted_mw => Ok(()),
        found => Err(TargetFault::Mismatch { wanted: wanted_mw, found }),
    }
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;

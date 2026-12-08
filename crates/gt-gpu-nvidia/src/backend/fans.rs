//! The fans: their control's reading, the read the engine checks a write
//! against, and the write, through NVML's fan calls and no others.
//!
//! - *The control's reading* holds the range a user can set, in percent,
//!   and whether both set calls are exported. It has no present value: the
//!   setting of the fans is not one number. A GPU that reports no fans has
//!   no reading and the reason [`NO_FANS_OF_ITS_OWN`] as an answer
//!   ([`GpuError::NotSupported`]); a count or a range that cannot be read
//!   leaves no reading either, with the error.
//! - *The read* ([`read_fans`]) is the range and every fan's control policy
//!   and target speed: what the engine reads back after a write, what it
//!   watches, and what the present setting is worked out from.
//! - *The write* ([`plan_fan_write`], then [`write_fan_plan`]): `automatic` gives every fan back to the
//!   driver; `fixed` sets every fan to its speed; `max` reads the range and
//!   sets every fan to its top. Everything that can be refused beforehand is
//!   refused before the first fan is touched ([`plan_fan_write`]); a fan
//!   whose call fails then stops a write of a speed, with an error that
//!   names it, while a give-back tries every fan and reports the first
//!   failure. Curves and targets are never written as such: the engine's
//!   loop runs them and writes one speed at a time. Nothing is read back
//!   here: the engine's apply does that, as for every other control.
//! - *The loop's write* ([`write_fan_speed`]): one speed to every fan,
//!   checked against the range read then, every fan tried.
//!
//! Everything goes through [`FanCalls`], which the NVML device implements
//! and the tests fake: no test calls a real set function.

use gt_core::backend::{ItemError, Partial};
use gt_core::control::{ControlId, ControlReading};
use gt_core::error::GpuError;
use gt_core::fans::{FanPolicy, FanRead, FanSetting, FansReading, RUN_BY_THE_LOOP};

use super::NO_FANS_OF_ITS_OWN;
use crate::nvml::{Device, NvmlError, NvmlResult};

/// The most fans read or written: the cap the telemetry and the limits
/// already keep.
pub(super) const MAX_FANS: u32 = 16;

/// Why the fans are not set to a speed where the library does not export
/// the call that sets one.
pub(super) const NO_SPEED_CALL: &str =
    "this graphics driver does not offer the call that sets a fan's speed";
/// Why the fans are not given back to the driver where the library does not
/// export the call that does it.
pub(super) const NO_DEFAULT_CALL: &str =
    "this graphics driver does not offer the call that gives a fan back to the driver";

/// The fan calls. The NVML device implements them; tests fake them.
pub(super) trait FanCalls {
    /// The number of fans.
    fn fan_count(&self) -> NvmlResult<u32>;
    /// The range a user can set, `(min, max)` in percent.
    fn fan_range(&self) -> NvmlResult<(u32, u32)>;
    /// The raw control policy of fan `fan`.
    fn fan_policy(&self, fan: u32) -> NvmlResult<u32>;
    /// The speed fan `fan` is being driven to, in percent.
    fn fan_target(&self, fan: u32) -> NvmlResult<u32>;
    /// Whether the library exports the call that sets a speed. Looks it up;
    /// calls nothing.
    fn can_set_speed(&self) -> bool;
    /// Whether the library exports the call that gives a fan back to the
    /// driver. Looks it up; calls nothing.
    fn can_set_default(&self) -> bool;
    /// Sets fan `fan` to `percent` under manual control. **Writes to the
    /// driver** in the NVML device's implementation.
    fn set_speed(&self, fan: u32, percent: u32) -> NvmlResult<()>;
    /// Gives fan `fan` back to the driver. **Writes to the driver** in the
    /// NVML device's implementation.
    fn set_default(&self, fan: u32) -> NvmlResult<()>;
}

impl FanCalls for Device<'_> {
    fn fan_count(&self) -> NvmlResult<u32> {
        Device::fan_count(self)
    }

    fn fan_range(&self) -> NvmlResult<(u32, u32)> {
        self.fan_speed_range_percent()
    }

    fn fan_policy(&self, fan: u32) -> NvmlResult<u32> {
        self.fan_control_policy(fan)
    }

    fn fan_target(&self, fan: u32) -> NvmlResult<u32> {
        self.fan_target_speed_percent(fan)
    }

    fn can_set_speed(&self) -> bool {
        self.can_set_fan_speed()
    }

    fn can_set_default(&self) -> bool {
        self.can_set_default_fan_speed()
    }

    /// **Writes to the driver**: one fan's speed, and manual control.
    fn set_speed(&self, fan: u32, percent: u32) -> NvmlResult<()> {
        self.set_fan_speed(fan, percent)
    }

    /// **Writes to the driver**: one fan back to the driver's control.
    fn set_default(&self, fan: u32) -> NvmlResult<()> {
        self.set_default_fan_speed(fan)
    }
}

/// The number of fans, refusing a GPU that reports none.
fn count(calls: &impl FanCalls) -> Result<u32, GpuError> {
    match calls.fan_count() {
        Ok(0) => Err(GpuError::not_supported(NO_FANS_OF_ITS_OWN)),
        Ok(count) => Ok(count.min(MAX_FANS)),
        Err(error) => Err(GpuError::from(error)),
    }
}

/// The reading of the control `fans` through `calls`. Get calls only, and a
/// look at whether the two set calls are exported.
pub(super) fn read_fans_control(calls: &impl FanCalls) -> Partial<Vec<ControlReading>> {
    let id = ControlId::Fans;
    let range = count(calls).and_then(|_| calls.fan_range().map_err(GpuError::from));
    match range {
        Ok((min, max)) => Partial::complete(vec![ControlReading {
            id,
            min: Some(i64::from(min)),
            default: None,
            max: Some(i64::from(max)),
            current: None,
            writable: calls.can_set_speed() && calls.can_set_default(),
        }]),
        Err(error) => Partial::with_errors(Vec::new(), vec![ItemError::new(id.as_str(), error)]),
    }
}

/// The range and every fan's control policy and target speed, through
/// `calls`. Get calls only. A GPU that reports no fans, and a count or a
/// range that cannot be read, are errors; a policy or a target speed that
/// cannot be read is kept as that fan's error.
pub(super) fn read_fans(calls: &impl FanCalls) -> Result<FansReading, GpuError> {
    let count = count(calls)?;
    let (min_percent, max_percent) = calls.fan_range().map_err(GpuError::from)?;
    let fans = (0..count)
        .map(|index| FanRead {
            index,
            policy: calls.fan_policy(index).map(FanPolicy::from_raw).map_err(GpuError::from),
            target_percent: calls.fan_target(index).map_err(GpuError::from),
        })
        .collect();
    Ok(FansReading { min_percent, max_percent, fans })
}

/// What a write of the fans will do: give `count` fans back to the driver
/// (`speed` is `None`), or set them all to `speed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FanPlan {
    /// How many fans are written, from fan 0.
    pub count: u32,
    /// The speed every fan is set to, in percent; `None` gives them back to
    /// the driver.
    pub speed: Option<u32>,
}

/// Checks a write of `setting` against what the library offers now: the
/// mode is one this build writes, its set call is exported, the GPU reports
/// fans, and a fixed speed lies within the range read now (`max` takes the
/// top of that range). Get calls only; nothing is set.
pub(super) fn plan_fan_write(
    calls: &impl FanCalls,
    setting: &FanSetting,
) -> Result<FanPlan, GpuError> {
    let wanted = match *setting {
        FanSetting::Curve { .. } | FanSetting::Target { .. } => {
            return Err(GpuError::not_supported(RUN_BY_THE_LOOP));
        }
        FanSetting::Automatic => None,
        FanSetting::Fixed { percent } => Some(Some(percent)),
        FanSetting::Max => Some(None),
    };
    let exported = match wanted {
        None => calls.can_set_default(),
        Some(_) => calls.can_set_speed(),
    };
    if !exported {
        let why = if wanted.is_none() { NO_DEFAULT_CALL } else { NO_SPEED_CALL };
        return Err(GpuError::not_supported(why));
    }
    let count = count(calls)?;
    let Some(fixed) = wanted else {
        return Ok(FanPlan { count, speed: None });
    };
    let (min, max) = calls.fan_range().map_err(GpuError::from)?;
    let speed = fixed.unwrap_or(max);
    if speed < min || speed > max {
        return Err(GpuError::InvalidArgument {
            what: format!(
                "a fan speed of {speed} % is outside the {min} % to {max} % the graphics driver \
                 reports for the fans now, so it was not written"
            ),
        });
    }
    Ok(FanPlan { count, speed: Some(speed) })
}

/// What a failed set call for fan `fan` is reported as: it names the fan
/// and what was asked of it. Pure.
pub(super) fn set_error(fan: u32, speed: Option<u32>, error: NvmlError) -> GpuError {
    let what = match speed {
        Some(percent) => format!("setting fan {fan} to {percent} %"),
        None => format!("giving fan {fan} back to the driver"),
    };
    match error {
        NvmlError::NoPermission => GpuError::AccessDenied {
            what: format!(
                "the graphics driver answered \"no permission\" to {what}, as it does to a \
                 process without administrator rights"
            ),
        },
        NvmlError::FunctionUnavailable(_) => GpuError::not_supported(match speed {
            Some(_) => NO_SPEED_CALL,
            None => NO_DEFAULT_CALL,
        }),
        NvmlError::NotSupported => GpuError::not_supported(format!(
            "the graphics driver answered that {what} is not supported on this GPU"
        )),
        NvmlError::InvalidArgument => GpuError::InvalidArgument {
            what: format!("the graphics driver refused {what}"),
        },
        NvmlError::GpuLost => GpuError::other(format!(
            "{what} failed: the graphics driver answered that the GPU is lost, as it does when the \
             GPU has stopped answering or the adapter is being restarted"
        )),
        other => GpuError::other(format!("{what} failed: {}", GpuError::from(other))),
    }
}

/// Carries out `plan` through `calls`, fan by fan from fan 0. **Writes to
/// the driver** with the NVML device.
///
/// A speed: the first fan whose call fails stops the write ([`set_error`]);
/// the fans before it keep what they were given (the engine's apply puts
/// every fan back after that). A give-back (`speed` `None`) tries every fan,
/// even after one fan's call failed, so that every fan that answers is with
/// the driver again; the first failure is the answer.
pub(super) fn write_fan_plan(calls: &impl FanCalls, plan: FanPlan) -> Result<(), GpuError> {
    let Some(percent) = plan.speed else {
        return every_fan(plan.count, |fan| calls.set_default(fan).map_err(|e| set_error(fan, None, e)));
    };
    for fan in 0..plan.count {
        calls.set_speed(fan, percent).map_err(|error| set_error(fan, Some(percent), error))?;
    }
    Ok(())
}

/// Calls `one` for every fan from fan 0 to `count`, whatever each answers,
/// and answers the first failure.
fn every_fan(count: u32, mut one: impl FnMut(u32) -> Result<(), GpuError>) -> Result<(), GpuError> {
    let mut first = None;
    for fan in 0..count {
        if let Err(error) = one(fan) {
            first.get_or_insert(error);
        }
    }
    first.map_or(Ok(()), Err)
}

/// The fan loop's write ([`gt_core::GpuBackend::set_fan_speed`]): checks
/// `percent` as [`plan_fan_write`] checks a fixed speed (the set call is
/// exported, the GPU reports fans, the speed lies within the range read
/// now), then sets every fan to it. **Writes to the driver** with the NVML
/// device. Every fan is tried, even after one fan's call failed: the guard's
/// write to maximum must reach every fan that answers. The first failure is
/// the answer. Nothing is read back here: the loop does that.
pub(super) fn write_fan_speed(calls: &impl FanCalls, percent: u32) -> Result<(), GpuError> {
    let plan = plan_fan_write(calls, &FanSetting::Fixed { percent })?;
    every_fan(plan.count, |fan| calls.set_speed(fan, percent).map_err(|e| set_error(fan, Some(percent), e)))
}

#[cfg(test)]
#[path = "fans_tests.rs"]
mod tests;

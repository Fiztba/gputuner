//! The controls of an NVIDIA GPU: reading them, and the writes.
//!
//! - *The GPU temperature limit.* Its range and default come from the
//!   thermal policy info and its current value from the thermal policy
//!   limit, both read through NVAPI. It is written through
//!   [`crate::nvapi::tuning`].
//! - *The power limit.* Its range comes from the same sources, in the same
//!   order, as the limits this backend reports ([`power_limits`]). Its one
//!   lever is chosen in [`super::lever`]: NVML where NVML reports a power
//!   management limit (that lever is not built, so the control is then read
//!   and never written), otherwise the `total_board_power` policy's own
//!   limit, written through [`crate::nvapi::power::write`].
//! - *The current limits* of the core rail, the board input and the video
//!   memory rail. Each is read from, and written through, its own power
//!   policy's limit ([`super::currents`]), with the same set call as the
//!   power limit and from the same read of the policy table.
//! - *The platform power budget.* The envelope of the platform controller's
//!   packet, on a machine whose controller answers, written through the
//!   platform controller's client ([`crate::nvapi::platform`]). Its
//!   minimum is the controller's GPU target: the lowest envelope the
//!   controller keeps.
//! - *The V/F curve.* Read with the V/F table's three get calls, its range
//!   with NVML's get call of the graphics clock offset, and written with the
//!   table's set call ([`super::vf`], [`crate::nvapi::vf_write`]). It is
//!   written right after the GPU temperature limit.
//! - *The memory clock offset.* Read with NVML's get call and written with
//!   NVML's set call, for the memory clock at performance state 0
//!   ([`super::mem_clock`], [`crate::nvml::write`]). It is written after
//!   the limits and the platform power budget. The driver takes the V/F
//!   curve's offsets away with that write; they are written again
//!   ([`super::vf::keeping_the_curve`]).
//! - *The fans.* Their range is read with NVML's fan calls, and every fan is
//!   set, or given back to the driver, with NVML's two fan set calls
//!   ([`super::fans`], [`crate::nvml::write`]). They are written last.
//!
//! Those writes and the one in [`crate::nvapi::tuning`] are six of the seven
//! places in this crate that change driver state, and `write_controls` here
//! is the only caller of any of them but one: the fan speed is also set by
//! `set_fan_speed`, for the engine's fan loop alone ([`super::fans`]). The
//! seventh place, the platform controller's GPU target, is no control: it is
//! written for the engine through `write_platform_target` alone
//! ([`super::target`]).

use std::thread::sleep;

use gt_core::backend::{ItemError, Partial};
use gt_core::control::{ControlId, ControlReading, TuningValues};
use gt_core::error::GpuError;

use super::currents::{current_limit_readings, names_a_current, plan_current_writes};
use super::fans::{plan_fan_write, read_fans_control, write_fan_plan};
use super::lever::{plan_policy_write, power_limit_state, PolicyWrite};
use super::mem_clock::{
    mem_clock_reading, plan_mem_clock_write, read_mem_clock, write_mem_clock_offset,
};
use super::power::{
    power_inputs, power_limits, read_platform, read_policies, PlatformUnavailable, PowerInputs,
};
use super::vf::{
    graphics_offsets, keeping_the_curve, offsets_to_write, plan_vf_write, read_vf_control,
    vf_reading, write_vf_curve,
};
use super::{via, NvidiaBackend};
use crate::nvapi::platform::{packet_to_send, PlatformClient};
use crate::nvapi::sensors::ThermalPolicyInfo;
use crate::nvapi::NvapiError;

/// Why the platform power budget is not written on a machine whose platform
/// controller answers through a driver that lacks the set call.
pub(super) const NO_SET_CALL: &str =
    "this graphics driver does not offer the call that sets the platform power controller's values";
/// Why there is no reading of the platform power budget when the
/// controller's packet holds none.
pub(super) const NO_ENVELOPE: &str =
    "the platform power controller reports no platform power budget right now";

/// Builds the reading of the GPU temperature limit from what the two reads
/// came to. A read that failed leaves its values `None` and is explained
/// under the control's wire name. Pure.
pub(super) fn temp_limit_reading(
    info: Result<ThermalPolicyInfo, GpuError>,
    current: Result<i32, GpuError>,
    writable: bool,
) -> Partial<Vec<ControlReading>> {
    let item = ControlId::GpuTempLimit.as_str();
    let mut errors = Vec::new();
    let mut keep = |error: GpuError| errors.push(ItemError::new(item, error));
    let info = info.map_err(&mut keep).ok();
    let current = current.map_err(&mut keep).ok();
    let reading = ControlReading {
        id: ControlId::GpuTempLimit,
        min: info.map(|i| i64::from(i.min_mc)),
        default: info.map(|i| i64::from(i.default_mc)),
        max: info.map(|i| i64::from(i.max_mc)),
        current: current.map(i64::from),
        writable,
    };
    Partial::with_errors(vec![reading], errors)
}

/// Which of the two set calls of the power side the driver offers. Only
/// looked up; nothing is called.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SetCalls {
    /// The call that sets a power policy's limit, on this GPU.
    pub policy: bool,
    /// The platform controller's client is open and offers the call that
    /// sets its packet.
    pub packet: bool,
}

/// Builds the readings of the power limit and of the platform power budget
/// from what every source of the power side answered, and from which set
/// calls the driver offers. Pure.
///
/// *The power limit* always has a reading. Its minimum, default and maximum
/// are those of [`power_limits`]: NVML's, and the `total_board_power`
/// policy's where NVML gives none. What it reads now, and whether it can be
/// written, depend on the lever ([`power_limit_state`]): a writable control
/// reads its lever's own value, the one a read-back has to find; one whose
/// lever's value could not be read reads nothing, and nothing stands in for
/// it; every other reads the limit in force, so that it still shows a value.
///
/// *The platform power budget* has a reading only when the packet read
/// gives an envelope: that envelope, with the GPU target of the same packet
/// as its minimum when the packet gives one (the lowest envelope the
/// controller keeps), no default and no maximum, writable when the client
/// can write.
///
/// Errors come under the two wire names. `power_limit`: what
/// [`power_limits`] records for a value no source gave, and what kept the
/// lever's own value from being read. `platform_envelope`: on a machine
/// that has nothing to read, the reason as [`GpuError::NotSupported`], in
/// the sentence the `platform_power_budget` capability gives; and that a
/// packet which was read holds no envelope. A controller that should have
/// answered and did not (the client could not be opened, or the packet read
/// failed) is an error under both names: its target is a source of the
/// power limit too.
pub(super) fn power_control_readings(
    range: Result<(u32, u32), GpuError>,
    default: Result<u32, GpuError>,
    inputs: &PowerInputs,
    set_calls: SetCalls,
) -> Partial<Vec<ControlReading>> {
    let (power, budget) = (ControlId::PowerLimit, ControlId::PlatformEnvelope);
    let Partial { value: limits, mut errors } = power_limits(range, default, inputs);
    let state = power_limit_state(inputs, set_calls.policy);
    if let Some(unread) = state.unread {
        let unread = ItemError::new(power.as_str(), unread);
        if !errors.contains(&unread) {
            errors.push(unread);
        }
    }
    let mut readings = vec![ControlReading {
        id: power,
        min: limits.min_power_mw.map(i64::from),
        default: limits.default_power_mw.map(i64::from),
        max: limits.max_power_mw.map(i64::from),
        current: state.current_mw.map(i64::from),
        writable: state.writable,
    }];
    match inputs.platform.as_ref() {
        Ok(packet) => match packet.envelope_mw {
            Some(envelope_mw) => readings.push(ControlReading {
                id: budget,
                min: packet.target_mw.map(i64::from),
                default: None,
                max: None,
                current: Some(i64::from(envelope_mw)),
                writable: set_calls.packet,
            }),
            None => errors.push(ItemError::new(budget.as_str(), GpuError::other(NO_ENVELOPE))),
        },
        Err(why) => match why.error() {
            // It should have answered: said for both controls, and once.
            Some(failure) => {
                let for_power = ItemError::new(power.as_str(), failure.clone());
                if !errors.contains(&for_power) {
                    errors.push(for_power);
                }
                errors.push(ItemError::new(budget.as_str(), failure));
            }
            // The machine has nothing to read. That is an answer.
            None => {
                let reason = GpuError::not_supported(why.to_string());
                errors.push(ItemError::new(budget.as_str(), reason));
            }
        },
    }
    Partial::with_errors(readings, errors)
}

/// The platform controller's client when the platform power budget can be
/// written through it, or why it cannot: the reason there is no client, or
/// that its driver does not offer the set call. The refusal is
/// [`GpuError::NotSupported`] with that reason as a plain sentence.
/// `offers_set` says whether a client can write. Pure; it is generic so
/// that it can be tried without a client.
pub(super) fn writable_client<C>(
    platform: Result<C, &PlatformUnavailable>,
    offers_set: impl FnOnce(&C) -> bool,
) -> Result<C, GpuError> {
    match platform {
        Ok(client) if offers_set(&client) => Ok(client),
        Ok(_) => Err(GpuError::not_supported(NO_SET_CALL)),
        Err(why) => Err(GpuError::not_supported(why.to_string())),
    }
}

/// What a failed write of `control` is reported as. The driver's set calls
/// answer "invalid user privilege" (status -137) to a process that is not
/// elevated; that is said in those words. Everything else is reported as
/// for any other NVAPI call. Pure.
pub(super) fn write_error(control: ControlId, error: NvapiError) -> GpuError {
    failed_write(control.label(), error)
}

/// What a failed write of the value named `what` is reported as, by the
/// rule of [`write_error`]: also for a value that is no control, such as
/// the platform controller's GPU target. Pure.
pub(super) fn failed_write(what: &str, error: NvapiError) -> GpuError {
    match error {
        NvapiError::NoPermission => GpuError::AccessDenied {
            what: format!(
                "the graphics driver answered \"invalid user privilege\" to setting {what}, as \
                 it does to a process that is not elevated"
            ),
        },
        other => GpuError::from(other),
    }
}

impl NvidiaBackend {
    /// Reads the controls as they are now. Get calls only, and what was
    /// looked up about the six set calls: nothing is set.
    pub(super) fn read_control_readings(&self) -> Partial<Vec<ControlReading>> {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        let info = via(&gpu, |g| g.thermal_policy_info());
        let current = via(&gpu, |g| g.thermal_policy_limit_mc());
        let writable = gpu.as_ref().is_ok_and(|g| g.can_set_thermal_policy_limit());
        let mut read = temp_limit_reading(info, current, writable);

        // The power range from the sources of `read_all_limits`, in its order.
        let dev = self.nvml_device(&libs);
        let range = via(&dev, |d| d.power_limit_constraints_mw());
        let default = via(&dev, |d| d.power_limit_default_mw());
        let inputs = power_inputs(&libs, &dev, &gpu);
        let set_calls = SetCalls {
            policy: gpu.as_ref().is_ok_and(|g| g.can_set_power_policy_limit()),
            packet: libs.platform.as_ref().is_ok_and(PlatformClient::can_write),
        };
        let power = power_control_readings(range, default, &inputs, set_calls);
        // The same read of the policy table as the power limit's.
        let currents = current_limit_readings(&inputs.policies, set_calls.policy);
        // The memory clock offset, through NVML's get call.
        let mem_clock = match &dev {
            Ok(dev) => read_mem_clock(dev),
            Err(error) => mem_clock_reading(Err(error.clone()), false),
        };
        // The V/F curve: the table's get calls, and NVML's graphics clock
        // offset for its range.
        let range = match &dev {
            Ok(dev) => graphics_offsets(dev),
            Err(error) => Err(error.clone()),
        };
        let vf = match &gpu {
            Ok(gpu) => read_vf_control(gpu, range),
            Err(error) => vf_reading(Err(error.clone()), range, false),
        };
        // The fans' range, through NVML's fan calls.
        let fans = match &dev {
            Ok(dev) => read_fans_control(dev),
            Err(error) => Partial::with_errors(
                Vec::new(),
                vec![ItemError::new(ControlId::Fans.as_str(), error.clone())],
            ),
        };
        read.value.extend(vf.value);
        read.value.extend(power.value);
        read.value.extend(currents.value);
        read.value.extend(mem_clock.value);
        read.value.extend(fans.value);
        // In the order they are written in: the V/F curve after the
        // temperature limit, the current limits between the power limit and
        // the platform power budget, then the memory clock offset, and the
        // fans last. The sort is stable and every control has one reading at
        // most.
        read.value.sort_by_key(|reading| reading.id);
        read.errors.extend(vf.errors);
        read.errors.extend(power.errors);
        read.errors.extend(currents.errors);
        read.errors.extend(mem_clock.errors);
        read.errors.extend(fans.errors);
        read
    }

    /// Writes the controls `values` names, in the fixed order of
    /// `ControlId::ALL`: the GPU temperature limit, the V/F curve, the power
    /// limit, the core rail, input and memory rail current limits, the
    /// platform power budget, the memory clock offset, the fans. **Writes to
    /// the driver and to the platform controller.** Only `write_control`
    /// calls this, for the engine's apply. It is the only caller of the V/F
    /// table's set call, and of NVML's clock offset set call and fan
    /// hand-back.
    ///
    /// The power limit and each current limit go to their policy's own
    /// limit: the policies are read once, at that moment, for all of them,
    /// each write is planned from that read ([`plan_policy_write`],
    /// [`plan_current_writes`]), and the policy's limits buffer is read
    /// again for that one policy right before its set call. The platform
    /// power budget goes to the platform controller's envelope, and nothing
    /// else in its packet is changed.
    ///
    /// Every refusal that can be known beforehand, for every named control,
    /// comes before the first write: no set call for the V/F curve, no range
    /// for it, a shape not made into offsets, points that are not the
    /// curve's changeable points read now, or an offset outside the range
    /// the library reports now (no step is judged here); no lever for the
    /// power limit or for a
    /// current limit, or a value outside the range its policy reports now;
    /// no client that can write the envelope, or an envelope the packet read
    /// now refuses (zero, below the GPU target, or a packet that holds no
    /// value); no NVML set call, or a memory clock offset that is not whole
    /// MHz or lies outside the range the get call answers now; a fan curve
    /// or target (run by the engine's loop, never written as such), no fan
    /// set call, no fans, or a fixed
    /// speed outside the fans' range read now. The library lock is held from
    /// the first read to the last set call, so no other call of this backend
    /// comes between a read and its write.
    ///
    /// The memory clock offset is written after the limits. Its get call is
    /// made once before the first write, for the check, and again
    /// immediately before its set call, whose structure is the one that
    /// second read filled. The fans are written last, fan by fan, from the
    /// plan made before the first write; a fan whose call fails stops the
    /// write with an error that names it.
    pub(super) fn write_controls(&self, values: &TuningValues) -> Result<(), GpuError> {
        // Taken apart field by field, so that a control added to the set
        // later cannot be passed over here without a decision. The current
        // limits are taken apart by `plan_current_writes`.
        let TuningValues {
            gpu_temp_limit_mc,
            vf_curve,
            power_limit_mw,
            core_rail_current_limit_ma: _,
            input_current_limit_ma: _,
            memory_rail_current_limit_ma: _,
            platform_envelope_mw,
            memory_clock_offset_khz,
            fans,
        } = *values;
        let currents_named = names_a_current(values);
        let through_policies = power_limit_mw.is_some() || currents_named;
        let named_through_nvapi = gpu_temp_limit_mc.is_some()
            || vf_curve.is_some()
            || through_policies
            || platform_envelope_mw.is_some();
        if !named_through_nvapi && memory_clock_offset_khz.is_none() && fans.is_none() {
            return Ok(());
        }
        let libs = self.lock();
        // Before anything is written: is there a lever for what is named,
        // and does the value fit what is read now? What needs no call at
        // all is asked first.
        let client = match platform_envelope_mw {
            Some(_) => Some(writable_client(libs.platform.as_ref(), |client| client.can_write())?),
            None => None,
        };
        let gpu = if gpu_temp_limit_mc.is_some() || vf_curve.is_some() || through_policies {
            Some(self.nvapi_gpu(&libs)?)
        } else {
            None
        };
        // The V/F curve: the set call resolves, the range of the graphics
        // clock offset is read now, and the points and offsets fit the curve
        // and that range read now. The tables read for the check are
        // dropped: the write reads them again right before its set call.
        let vf_write = match (vf_curve, &gpu) {
            (Some(setting), Some(gpu)) => {
                let offsets = offsets_to_write(&setting)?;
                let range = graphics_offsets(&self.nvml_device(&libs)?);
                plan_vf_write(gpu, &offsets, &range)?;
                Some(offsets)
            }
            _ => None,
        };
        // One read of the policy table for every policy write of this call.
        let policies = match (&gpu, through_policies) {
            (Some(gpu), true) => Some((read_policies(&Ok(*gpu)), gpu.can_set_power_policy_limit())),
            _ => None,
        };
        let policy_write: Option<PolicyWrite> = match (power_limit_mw, &policies) {
            (Some(limit_mw), Some((policies, offered))) => {
                let management = via(&self.nvml_device(&libs), |d| d.power_limit_mw());
                let target_mw = read_platform(&libs).ok().and_then(|packet| packet.target_mw);
                Some(plan_policy_write(limit_mw, &management, policies, *offered, target_mw)?)
            }
            _ => None,
        };
        let current_writes = match &policies {
            Some((policies, offered)) => plan_current_writes(values, policies, *offered)?,
            None => Vec::new(),
        };
        let envelope = match (platform_envelope_mw, client) {
            (Some(envelope_mw), Some(client)) => {
                // What the write would send, built from a read now and
                // dropped: the write reads the packet again right before
                // its set call.
                let read = client.read_buffer().map_err(GpuError::from)?;
                packet_to_send(read.as_bytes(), envelope_mw).map_err(GpuError::from)?;
                Some((client, envelope_mw))
            }
            _ => None,
        };
        // The memory clock offset: the set call is exported, and the value
        // is whole MHz within the range read now. That read is dropped: the
        // write reads again right before its set call.
        let mem_clock = match memory_clock_offset_khz {
            Some(offset_khz) => {
                let dev = self.nvml_device(&libs)?;
                plan_mem_clock_write(&dev, offset_khz)?;
                Some((dev, offset_khz))
            }
            None => None,
        };
        // The fans: the mode is one this build writes, its set call is
        // exported, the GPU reports fans, and a fixed speed lies within the
        // range read now. The plan is what is carried out, last.
        let fan_plan = match fans {
            Some(setting) => {
                let dev = self.nvml_device(&libs)?;
                let plan = plan_fan_write(&dev, &setting)?;
                Some((dev, plan))
            }
            None => None,
        };

        if let (Some(limit_mc), Some(gpu)) = (gpu_temp_limit_mc, &gpu) {
            gpu.set_thermal_policy_limit_mc(limit_mc)?;
        }
        // The V/F curve, after the temperature limit: its range and its
        // table read again right before its set call, and the table once
        // after it.
        if let (Some(offsets), Some(gpu)) = (vf_write, &gpu) {
            let range = graphics_offsets(&self.nvml_device(&libs)?);
            write_vf_curve(gpu, &offsets, &range)?;
        }
        // The power limit, then the current limits, in the order they are
        // written in.
        if let Some(gpu) = &gpu {
            for write in policy_write.into_iter().chain(current_writes) {
                let PolicyWrite { control, index, policy_type, limit } = write;
                let set = gpu.set_power_policy_limit(index, policy_type, limit);
                set.map_err(|error| write_error(control, error))?;
            }
        }
        if let Some((client, envelope_mw)) = envelope {
            let set = client.write(envelope_mw);
            set.map_err(|error| write_error(ControlId::PlatformEnvelope, error))?;
        }
        // NVML's clock offsets' set call, after its get call; and the V/F
        // curve again, whose offsets the driver takes away with it.
        if let Some((dev, offset_khz)) = mem_clock {
            let curve = self.nvapi_gpu(&libs).ok();
            let write = || write_mem_clock_offset(&dev, offset_khz);
            keeping_the_curve(curve.as_ref(), || graphics_offsets(&dev), sleep, write)?;
        }
        // Last: the fans, fan by fan.
        if let Some((dev, plan)) = fan_plan {
            write_fan_plan(&dev, plan)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_power;

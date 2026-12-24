//! [`TuningValues`] as they are read. Earlier builds wrote the memory clock
//! offset in the vendor library's scale, twice the clock's, under a name of its
//! own: a value under that name is halved, so that the same is applied.

use serde::Deserialize;

use super::TuningValues;
use crate::fans::FanSetting;
use crate::vf::VfSetting;

/// Every field of [`TuningValues`], and the one earlier builds wrote.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnyValues {
    gpu_temp_limit_mc: Option<i32>,
    vf_curve: Option<VfSetting>,
    power_limit_mw: Option<u32>,
    core_rail_current_limit_ma: Option<u32>,
    input_current_limit_ma: Option<u32>,
    memory_rail_current_limit_ma: Option<u32>,
    platform_envelope_mw: Option<u32>,
    memory_clock_offset_khz: Option<i32>,
    fans: Option<FanSetting>,
    /// The memory clock offset in the scale of earlier builds.
    mem_clock_offset_khz: Option<i32>,
}

impl TryFrom<AnyValues> for TuningValues {
    type Error = &'static str;

    fn try_from(read: AnyValues) -> Result<Self, Self::Error> {
        let memory_clock_offset_khz = match (read.memory_clock_offset_khz, read.mem_clock_offset_khz) {
            (Some(_), Some(_)) => return Err("the memory clock offset is named twice"),
            (now, earlier) => now.or(earlier.map(|khz| khz / 2)),
        };
        Ok(Self {
            gpu_temp_limit_mc: read.gpu_temp_limit_mc,
            vf_curve: read.vf_curve,
            power_limit_mw: read.power_limit_mw,
            core_rail_current_limit_ma: read.core_rail_current_limit_ma,
            input_current_limit_ma: read.input_current_limit_ma,
            memory_rail_current_limit_ma: read.memory_rail_current_limit_ma,
            platform_envelope_mw: read.platform_envelope_mw,
            memory_clock_offset_khz,
            fans: read.fans,
        })
    }
}

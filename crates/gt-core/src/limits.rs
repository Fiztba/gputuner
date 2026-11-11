//! Limits and ranges reported by the machine.
//!
//! Nothing here is hardcoded: every value is read from the driver and is
//! `None` when the driver does not report it.

use serde::{Deserialize, Serialize};

/// Board power limit range, in milliwatts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerLimits {
    /// Lowest limit the driver accepts.
    pub min_power_mw: Option<u32>,
    /// Factory default limit.
    pub default_power_mw: Option<u32>,
    /// Highest limit the driver accepts.
    pub max_power_mw: Option<u32>,
    /// Limit in force right now.
    pub current_power_mw: Option<u32>,
}

/// Temperature limit range, in milli-degrees C.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalLimits {
    /// Lowest target the driver accepts.
    pub min_temp_mc: Option<i32>,
    /// Factory default target.
    pub default_temp_mc: Option<i32>,
    /// Highest target the driver accepts.
    pub max_temp_mc: Option<i32>,
    /// Target in force right now.
    pub current_temp_mc: Option<i32>,
}

/// A clock domain that can carry an offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockDomain {
    /// Graphics core clock.
    Core,
    /// Video memory clock.
    Memory,
    /// Shader/processor clock on drivers that expose it separately.
    Processor,
    /// A domain this crate does not name.
    Other,
}

/// Allowed clock offset for one domain, in kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockOffsetRange {
    /// Domain the range applies to.
    pub domain: ClockDomain,
    /// Most negative offset accepted.
    pub min_offset_khz: Option<i32>,
    /// Most positive offset accepted.
    pub max_offset_khz: Option<i32>,
    /// Offset applied right now.
    pub current_offset_khz: Option<i32>,
}

/// Allowed speed range of one fan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanRange {
    /// Zero-based fan index as the driver numbers it.
    pub index: u32,
    /// Lowest duty the driver accepts, percent.
    pub min_percent: Option<u32>,
    /// Highest duty the driver accepts, percent.
    pub max_percent: Option<u32>,
    /// Lowest speed reported, RPM.
    pub min_rpm: Option<u32>,
    /// Highest speed reported, RPM.
    pub max_rpm: Option<u32>,
}

/// What is known about one voltage rail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoltageRailInfo {
    /// Zero-based rail index as the driver numbers it.
    pub index: u32,
    /// Driver-supplied rail name, when there is one.
    pub name: Option<String>,
    /// Voltage measured right now, microvolts.
    pub current_voltage_uv: Option<u32>,
    /// Lowest voltage the rail may be set to, microvolts.
    pub min_voltage_uv: Option<u32>,
    /// Highest voltage the rail may be set to, microvolts.
    pub max_voltage_uv: Option<u32>,
    /// Most negative offset accepted, microvolts.
    pub min_offset_uv: Option<i32>,
    /// Most positive offset accepted, microvolts.
    pub max_offset_uv: Option<i32>,
    /// Offset applied right now, microvolts.
    pub current_offset_uv: Option<i32>,
}

/// Every limit and range reported for one GPU.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuLimits {
    /// Board power limit range, when the driver reports one.
    pub power: Option<PowerLimits>,
    /// Temperature limit range, when the driver reports one.
    pub thermal: Option<ThermalLimits>,
    /// Clock offset ranges, one per reported domain.
    pub clock_offsets: Vec<ClockOffsetRange>,
    /// Fan ranges, one per reported fan.
    pub fans: Vec<FanRange>,
    /// Voltage rails, one per reported rail.
    pub voltage_rails: Vec<VoltageRailInfo>,
}

impl GpuLimits {
    /// Offset range of one clock domain, when reported.
    pub fn clock_offset(&self, domain: ClockDomain) -> Option<&ClockOffsetRange> {
        self.clock_offsets.iter().find(|r| r.domain == domain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_values_serialise_as_null() {
        let json = serde_json::to_value(PowerLimits::default()).unwrap();
        assert!(json["min_power_mw"].is_null());
        assert!(json["current_power_mw"].is_null());
    }

    #[test]
    fn clock_domain_is_a_plain_snake_case_string() {
        assert_eq!(serde_json::to_string(&ClockDomain::Memory).unwrap(), "\"memory\"");
    }

    #[test]
    fn limits_round_trip_and_look_up_by_domain() {
        let limits = GpuLimits {
            thermal: Some(ThermalLimits { max_temp_mc: Some(87_000), ..Default::default() }),
            clock_offsets: vec![ClockOffsetRange {
                domain: ClockDomain::Core,
                min_offset_khz: Some(-500_000),
                max_offset_khz: Some(1_000_000),
                current_offset_khz: None,
            }],
            ..Default::default()
        };
        let text = serde_json::to_string(&limits).unwrap();
        assert_eq!(serde_json::from_str::<GpuLimits>(&text).unwrap(), limits);
        assert_eq!(limits.clock_offset(ClockDomain::Core).unwrap().max_offset_khz, Some(1_000_000));
        assert!(limits.clock_offset(ClockDomain::Memory).is_none());
        assert!(limits.power.is_none());
    }
}

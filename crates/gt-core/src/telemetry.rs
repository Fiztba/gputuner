//! One moment of readings from one GPU.
//!
//! Every reading is an `Option`: a sensor the machine does not expose is
//! `null` on the wire and is shown as "n/a", never as zero.

use serde::{Deserialize, Serialize};

use crate::limiter::LimiterReasons;

/// The state of one fan at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FanReading {
    /// Zero-based fan index as the backend numbers it.
    pub index: u32,
    /// Measured speed in revolutions per minute, if the tachometer is readable.
    #[serde(default)]
    pub speed_rpm: Option<u32>,
    /// Commanded duty in percent (0 to 100), if readable.
    #[serde(default)]
    pub duty_percent: Option<u32>,
}

/// The power budget of a laptop whose platform controller shares one budget
/// between CPU and GPU, where that controller can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlatformPowerBudget {
    /// The budget for CPU and GPU together, in milliwatts.
    #[serde(default)]
    pub envelope_mw: Option<u32>,
    /// What the controller grants the GPU right now, in milliwatts.
    #[serde(default)]
    pub target_mw: Option<u32>,
}

impl PlatformPowerBudget {
    /// True when neither value could be read.
    pub fn is_empty(&self) -> bool {
        self.envelope_mw.is_none() && self.target_mw.is_none()
    }
}

/// Everything read from one GPU in one sampling pass.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TelemetrySample {
    /// When the sample was taken: milliseconds since the Unix epoch by the
    /// machine's clock. The sampler never lets it go backwards: when the
    /// clock is set back, a sample is stamped one millisecond after the one
    /// before it, so later samples always carry later stamps.
    pub timestamp_ms: u64,
    /// True when the pass overran its interval. The readings are still real,
    /// but they are older than `timestamp_ms` suggests.
    #[serde(default)]
    pub late: bool,
    /// How the service treated the GPU in this pass ("The idle GPU" in the
    /// contract). A sample that is not `awake` has no readings: the
    /// vendor's libraries were not asked, so that the GPU can stay switched
    /// off or be switched off. `awake` from an older service.
    #[serde(default)]
    pub state: crate::idle::GpuState,
    /// The service's own work that keeps the GPU awake although nothing
    /// uses it; `None` when it is in use anyway, and when it is not awake.
    #[serde(default)]
    pub kept_awake_by: Option<crate::idle::KeepsAwake>,
    /// Power the GPU is drawing, in milliwatts.
    #[serde(default)]
    pub power_mw: Option<u32>,
    /// Power limit currently in force, in milliwatts.
    #[serde(default)]
    pub power_limit_mw: Option<u32>,
    /// Temperature limit currently in force, in milli-degrees C.
    #[serde(default)]
    pub temp_limit_mc: Option<i32>,
    /// Core (die) temperature, in milli-degrees C.
    #[serde(default)]
    pub core_temp_mc: Option<i32>,
    /// Hottest on-die sensor, in milli-degrees C.
    #[serde(default)]
    pub hotspot_temp_mc: Option<i32>,
    /// Video memory temperature, in milli-degrees C.
    #[serde(default)]
    pub memory_temp_mc: Option<i32>,
    /// Graphics core clock, in kilohertz.
    #[serde(default)]
    pub core_clock_khz: Option<u32>,
    /// Video memory clock, in kilohertz.
    #[serde(default)]
    pub memory_clock_khz: Option<u32>,
    /// Core voltage, in microvolts.
    #[serde(default)]
    pub core_voltage_uv: Option<u32>,
    /// Graphics engine utilisation in percent (0 to 100).
    #[serde(default)]
    pub gpu_util_percent: Option<u32>,
    /// Memory controller utilisation in percent (0 to 100).
    #[serde(default)]
    pub memory_util_percent: Option<u32>,
    /// Video encoder utilisation in percent (0 to 100).
    #[serde(default)]
    pub encoder_util_percent: Option<u32>,
    /// Video decoder utilisation in percent (0 to 100).
    #[serde(default)]
    pub decoder_util_percent: Option<u32>,
    /// Dedicated video memory in use, in bytes.
    #[serde(default)]
    pub memory_used_bytes: Option<u64>,
    /// Dedicated video memory installed, in bytes.
    #[serde(default)]
    pub memory_total_bytes: Option<u64>,
    /// One entry per fan the backend could see. Empty when there are none
    /// or none are readable.
    #[serde(default)]
    pub fans: Vec<FanReading>,
    /// Decoded limiter reasons, if the vendor reports them at all.
    #[serde(default)]
    pub limiter: Option<LimiterReasons>,
    /// The platform controller's power budget, on a laptop that has one.
    #[serde(default)]
    pub platform_power_budget: Option<PlatformPowerBudget>,
}

impl TelemetrySample {
    /// A sample at `timestamp_ms` with every reading absent and `late` false.
    /// Backends start from this and fill in what they can read.
    pub fn empty(timestamp_ms: u64) -> Self {
        Self { timestamp_ms, ..Self::default() }
    }

    /// Fraction of dedicated video memory in use, in percent, when both
    /// figures are known and the total is not zero.
    pub fn memory_used_percent(&self) -> Option<u32> {
        let used = u128::from(self.memory_used_bytes?);
        let total = u128::from(self.memory_total_bytes?);
        if total == 0 {
            return None;
        }
        Some((used * 100 / total).min(100) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limiter::LimiterReason;

    #[test]
    fn empty_sample_has_no_readings() {
        let s = TelemetrySample::empty(42);
        assert_eq!(s.timestamp_ms, 42);
        assert!(!s.late);
        assert!(s.power_mw.is_none() && s.core_temp_mc.is_none());
        assert!(s.fans.is_empty() && s.limiter.is_none());
        assert!(s.platform_power_budget.is_none());
    }

    #[test]
    fn missing_sensors_are_null_not_zero() {
        let v = serde_json::to_value(TelemetrySample::empty(1)).unwrap();
        assert!(v["power_mw"].is_null());
        assert!(v["hotspot_temp_mc"].is_null());
        assert_eq!(v["late"], false);
    }

    #[test]
    fn round_trips_through_json() {
        let mut s = TelemetrySample::empty(1000);
        s.late = true;
        s.power_mw = Some(87_500);
        s.core_temp_mc = Some(-1_500);
        s.fans.push(FanReading { index: 0, speed_rpm: Some(2100), duty_percent: None });
        s.limiter = Some(LimiterReasons::new([LimiterReason::Thermal], 0x2));
        s.platform_power_budget =
            Some(PlatformPowerBudget { envelope_mw: Some(175_000), target_mw: None });
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<TelemetrySample>(&json).unwrap(), s);
    }

    #[test]
    fn sparse_json_fills_with_none() {
        let s: TelemetrySample = serde_json::from_str(r#"{"timestamp_ms":7}"#).unwrap();
        assert_eq!(s, TelemetrySample::empty(7));
    }

    #[test]
    fn memory_percent_needs_both_figures() {
        let mut s = TelemetrySample::empty(0);
        assert_eq!(s.memory_used_percent(), None);
        s.memory_used_bytes = Some(3);
        s.memory_total_bytes = Some(0);
        assert_eq!(s.memory_used_percent(), None);
        s.memory_total_bytes = Some(12);
        assert_eq!(s.memory_used_percent(), Some(25));
        assert!(PlatformPowerBudget::default().is_empty());
    }
}

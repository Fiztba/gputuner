//! One moment of readings from the machine as a whole: mains and battery.
//!
//! This is the read-only part of the adapter power budget. Every reading is an
//! `Option`: a value the machine does not expose is `null` on the wire and is
//! shown as "n/a", never as zero or `false`.

use serde::{Deserialize, Serialize};

/// Everything read about the machine's power in one sampling pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SystemSample {
    /// When the sample was taken: milliseconds since the Unix epoch by the
    /// machine's clock, the same clock as the GPU samples of the same pass.
    /// The sampler never lets it go backwards: when the clock is set back,
    /// a sample is stamped one millisecond after the one before it.
    pub timestamp_ms: u64,
    /// Whether the machine is running from mains power.
    #[serde(default)]
    pub on_ac: Option<bool>,
    /// Whether a battery is fitted.
    #[serde(default)]
    pub battery_present: Option<bool>,
    /// Whether the battery is charging.
    #[serde(default)]
    pub charging: Option<bool>,
    /// Whether the battery is discharging.
    #[serde(default)]
    pub discharging: Option<bool>,
    /// Rate of charge in milliwatts, signed: negative while discharging.
    #[serde(default)]
    pub battery_rate_mw: Option<i32>,
    /// Charge level in percent (0 to 100).
    #[serde(default)]
    pub battery_percent: Option<u32>,
    /// On mains power and discharging anyway: the adapter is being exceeded.
    /// See [`battery_assist`] for the rule.
    #[serde(default)]
    pub battery_assist: Option<bool>,
    /// What the CPU package draws, in milliwatts, summed over the packages
    /// of the machine: from Windows' energy meter. `None` where the machine
    /// has no such meter, or this reading could not be made.
    #[serde(default)]
    pub cpu_package_power_mw: Option<u32>,
    /// The battery's voltage, in millivolts: from Windows' battery interface.
    /// With more than one battery, the lowest. `None` where there is no
    /// battery, the machine does not give it, or the reading could not be
    /// made.
    ///
    /// It is here because some machines let the battery help on mains
    /// without reporting a discharge (`docs/ARCHITECTURE.md`, "The drain
    /// guard, second design"): a fall of the voltage within seconds, as the
    /// draw rises, is then the only early sign.
    #[serde(default)]
    pub battery_voltage_mv: Option<u32>,
    /// The highest speed the cores of each efficiency class ran at, in
    /// megahertz, from Windows' counter `Actual Frequency`: one place per
    /// class, `null` where none was read. Read only while the adapter
    /// power budget is on; `None` (not sent) otherwise, where Windows has no
    /// such counter, and from an older service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_class_mhz: Option<crate::cpu_cap::ClassSpeeds>,
}

impl SystemSample {
    /// A sample at `timestamp_ms` with every reading absent. The platform
    /// reader starts from this and fills in what it can read.
    pub fn empty(timestamp_ms: u64) -> Self {
        Self { timestamp_ms, ..Self::default() }
    }

    /// Sets `battery_assist` from the sample's own `on_ac` and `discharging`
    /// so the flag can never disagree with the readings it is derived from.
    pub fn derive_battery_assist(&mut self) {
        self.battery_assist = battery_assist(self.on_ac, self.discharging);
    }

    /// The same sample with `battery_assist` derived from its readings.
    pub fn with_derived_battery_assist(mut self) -> Self {
        self.derive_battery_assist();
        self
    }
}

/// The battery-assist rule: `Some(true)` only when the machine is on mains
/// power and the battery is discharging, `Some(false)` when both are known and
/// that is not the case, and `None` when either is unknown.
pub fn battery_assist(on_ac: Option<bool>, discharging: Option<bool>) -> Option<bool> {
    match (on_ac, discharging) {
        (Some(on_ac), Some(discharging)) => Some(on_ac && discharging),
        _ => None,
    }
}

/// How much of a run of system samples was spent in battery assist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BatteryAssistStats {
    /// Samples whose `battery_assist` was known. Samples where it was `null`
    /// are not counted, so they neither raise nor lower the share.
    pub samples: u32,
    /// Of those, the samples where `battery_assist` was `true`.
    pub assist_samples: u32,
}

impl BatteryAssistStats {
    /// Counts the samples whose `battery_assist` is known and how many of
    /// them were in battery assist.
    pub fn from_samples<'a>(samples: impl IntoIterator<Item = &'a SystemSample>) -> Self {
        let mut stats = Self::default();
        for sample in samples {
            if let Some(assist) = sample.battery_assist {
                stats.samples = stats.samples.saturating_add(1);
                if assist {
                    stats.assist_samples = stats.assist_samples.saturating_add(1);
                }
            }
        }
        stats
    }

    /// Fraction of the counted samples spent in battery assist, from 0.0 to
    /// 1.0. `None` when no sample was counted: an unknown share, not 0.
    pub fn assist_share(&self) -> Option<f64> {
        if self.samples == 0 {
            return None;
        }
        Some((f64::from(self.assist_samples) / f64::from(self.samples)).min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(assist: Option<bool>) -> SystemSample {
        SystemSample { battery_assist: assist, ..SystemSample::empty(0) }
    }

    #[test]
    fn assist_is_true_only_on_ac_and_discharging() {
        assert_eq!(battery_assist(Some(true), Some(true)), Some(true));
        assert_eq!(battery_assist(Some(true), Some(false)), Some(false));
        assert_eq!(battery_assist(Some(false), Some(true)), Some(false));
        assert_eq!(battery_assist(Some(false), Some(false)), Some(false));
    }

    #[test]
    fn assist_is_unknown_when_either_input_is_unknown() {
        for known in [Some(true), Some(false)] {
            assert_eq!(battery_assist(None, known), None);
            assert_eq!(battery_assist(known, None), None);
        }
        assert_eq!(battery_assist(None, None), None);
    }

    #[test]
    fn sample_derives_its_own_flag() {
        let mut s = SystemSample::empty(5);
        s.derive_battery_assist();
        assert_eq!(s.battery_assist, None);
        s.on_ac = Some(true);
        s.discharging = Some(true);
        // A stale flag is overwritten by the readings.
        s.battery_assist = Some(false);
        assert_eq!(s.with_derived_battery_assist().battery_assist, Some(true));
        s.discharging = Some(false);
        assert_eq!(s.with_derived_battery_assist().battery_assist, Some(false));
        s.on_ac = None;
        assert_eq!(s.with_derived_battery_assist().battery_assist, None);
    }

    #[test]
    fn empty_sample_is_null_not_zero_or_false() {
        let s = SystemSample::empty(42);
        assert_eq!(s.timestamp_ms, 42);
        let v = serde_json::to_value(s).unwrap();
        let object = v.as_object().unwrap();
        let names: Vec<&str> = object.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "battery_assist",
                "battery_percent",
                "battery_present",
                "battery_rate_mw",
                "battery_voltage_mv",
                "charging",
                "cpu_package_power_mw",
                "discharging",
                "on_ac",
                "timestamp_ms"
            ]
        );
        for (name, value) in object {
            assert_eq!(value.is_null(), name != "timestamp_ms", "{name}");
        }
    }

    #[test]
    fn round_trips_with_a_negative_rate_and_fills_sparse_json() {
        let s = SystemSample {
            timestamp_ms: 1000,
            on_ac: Some(true),
            battery_present: Some(true),
            charging: Some(false),
            discharging: Some(true),
            battery_rate_mw: Some(-18_250),
            battery_percent: Some(74),
            battery_assist: Some(true),
            cpu_package_power_mw: None,
            battery_voltage_mv: Some(15_974),
            cpu_class_mhz: Some([Some(3_000), Some(4_500), None]),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""battery_rate_mw":-18250"#));
        assert!(json.contains(r#""cpu_class_mhz":[3000,4500,null]"#), "{json}");
        assert_eq!(serde_json::from_str::<SystemSample>(&json).unwrap(), s);
        let sparse: SystemSample = serde_json::from_str(r#"{"timestamp_ms":7}"#).unwrap();
        assert_eq!(sparse, SystemSample::empty(7));
    }

    #[test]
    fn stats_count_only_samples_with_a_known_flag() {
        let samples =
            [sample(Some(true)), sample(None), sample(Some(false)), sample(Some(true)), sample(None)];
        let stats = BatteryAssistStats::from_samples(&samples);
        assert_eq!(stats, BatteryAssistStats { samples: 3, assist_samples: 2 });
        assert_eq!(stats.assist_share(), Some(2.0 / 3.0));
        let json = serde_json::to_string(&stats).unwrap();
        assert_eq!(json, r#"{"samples":3,"assist_samples":2}"#);
        assert_eq!(serde_json::from_str::<BatteryAssistStats>(&json).unwrap(), stats);
    }

    #[test]
    fn share_is_unknown_without_counted_samples() {
        assert_eq!(BatteryAssistStats::from_samples(&[]).assist_share(), None);
        let unknown = [sample(None), sample(None)];
        let stats = BatteryAssistStats::from_samples(&unknown);
        assert_eq!(stats, BatteryAssistStats::default());
        assert_eq!(stats.assist_share(), None);
        let none = BatteryAssistStats::from_samples(&[sample(Some(false))]);
        assert_eq!(none.assist_share(), Some(0.0));
        let all = BatteryAssistStats::from_samples(&[sample(Some(true))]);
        assert_eq!(all.assist_share(), Some(1.0));
    }
}

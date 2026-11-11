//! Summary statistics over a stream of telemetry samples.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{json, Value};

use crate::render::{limiter_label, scalar, NA};

/// Minimum, mean and maximum of one optional reading.
#[derive(Default)]
struct Stat {
    count: u64,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

impl Stat {
    fn add(&mut self, sample: &Value, key: &str) {
        let Some(v) = sample.get(key).and_then(Value::as_f64) else { return };
        self.count += 1;
        self.sum += v;
        self.min = Some(self.min.map_or(v, |m| m.min(v)));
        self.max = Some(self.max.map_or(v, |m| m.max(v)));
    }

    fn avg(&self) -> Option<f64> {
        // Counts stay far below 2^52, so the conversion is exact.
        #[allow(clippy::cast_precision_loss)]
        (self.count > 0).then(|| (self.sum / self.count as f64).round())
    }
}

/// Everything gathered for one GPU.
#[derive(Default)]
struct GpuStats {
    samples: u64,
    late: u64,
    power: Stat,
    core_temp: Stat,
    hotspot_temp: Stat,
    memory_temp: Stat,
    core_clock: Stat,
    memory_clock: Stat,
    limiter_samples: u64,
    limiter: BTreeMap<String, u64>,
}

/// Everything gathered from the system samples (mains and battery).
#[derive(Default)]
struct SystemStats {
    samples: u64,
    /// Samples whose `battery_assist` was known; unknown ones are left out
    /// so they neither raise nor lower the share.
    assist_known: u64,
    assist: u64,
    battery_rate: Stat,
}

/// Collects samples per GPU, ordered by GPU id, plus the system samples.
#[derive(Default)]
pub struct Monitor {
    gpus: BTreeMap<String, GpuStats>,
    system: SystemStats,
}

impl Monitor {
    pub fn add_system(&mut self, sample: &Value) {
        let s = &mut self.system;
        s.samples += 1;
        if let Some(assist) = sample.get("battery_assist").and_then(Value::as_bool) {
            s.assist_known += 1;
            s.assist += u64::from(assist);
        }
        s.battery_rate.add(sample, "battery_rate_mw");
    }

    pub fn add(&mut self, gpu: &str, sample: &Value) {
        let s = self.gpus.entry(gpu.to_owned()).or_default();
        s.samples += 1;
        s.late += u64::from(sample.get("late").and_then(Value::as_bool) == Some(true));
        s.power.add(sample, "power_mw");
        s.core_temp.add(sample, "core_temp_mc");
        s.hotspot_temp.add(sample, "hotspot_temp_mc");
        s.memory_temp.add(sample, "memory_temp_mc");
        s.core_clock.add(sample, "core_clock_khz");
        s.memory_clock.add(sample, "memory_clock_khz");
        // A sample without limiter data is not counted as "not limited".
        let Some(reasons) = sample.pointer("/limiter/reasons").and_then(Value::as_array) else {
            return;
        };
        s.limiter_samples += 1;
        if reasons.is_empty() {
            *s.limiter.entry("none".to_owned()).or_default() += 1;
        }
        for reason in reasons {
            let name = reason.as_str().map_or_else(|| reason.to_string(), str::to_owned);
            *s.limiter.entry(name).or_default() += 1;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.gpus.is_empty() && self.system.samples == 0
    }

    /// Machine-readable summary; unknown readings are `null`.
    pub fn to_json(&self, seconds: u64, interval_ms: u64, source: &str) -> Value {
        let gpus: Vec<Value> = self.gpus.iter().map(|(id, s)| json!({
            "gpu": id,
            "samples": s.samples,
            "late_samples": s.late,
            "min_power_mw": s.power.min,
            "avg_power_mw": s.power.avg(),
            "peak_power_mw": s.power.max,
            "peak_core_temp_mc": s.core_temp.max,
            "peak_hotspot_temp_mc": s.hotspot_temp.max,
            "peak_memory_temp_mc": s.memory_temp.max,
            "avg_core_clock_khz": s.core_clock.avg(),
            "avg_memory_clock_khz": s.memory_clock.avg(),
            "limiter_samples": s.limiter_samples,
            "limiter_histogram": s.limiter,
        })).collect();
        let sys = &self.system;
        // Counts stay far below 2^52, so the conversions are exact.
        #[allow(clippy::cast_precision_loss)]
        let share =
            (sys.assist_known > 0).then(|| sys.assist as f64 * 100.0 / sys.assist_known as f64);
        let system = json!({
            "samples": sys.samples,
            "battery_assist_known_samples": sys.assist_known,
            "battery_assist_samples": sys.assist,
            "battery_assist_share_percent": share,
            "min_battery_rate_mw": sys.battery_rate.min,
            "max_battery_rate_mw": sys.battery_rate.max,
        });
        json!({
            "source": source,
            "seconds": seconds,
            "interval_ms": interval_ms,
            "gpus": gpus,
            "system": system,
        })
    }
}

/// Human-readable form of [`Monitor::to_json`].
pub fn text(summary: &Value) -> String {
    let mut out = String::new();
    let show = |g: &Value, key: &str| scalar(key, &g[key]);
    for g in summary["gpus"].as_array().map_or(&[][..], Vec::as_slice) {
        let _ = writeln!(out, "GPU {}", scalar("gpu", &g["gpu"]));
        let _ = writeln!(out, "  samples: {} ({} late)", g["samples"], g["late_samples"]);
        let _ = writeln!(
            out,
            "  power: min {} / avg {} / peak {}",
            show(g, "min_power_mw"),
            show(g, "avg_power_mw"),
            show(g, "peak_power_mw")
        );
        let _ = writeln!(
            out,
            "  peak temperature: core {} / hotspot {} / memory {}",
            show(g, "peak_core_temp_mc"),
            show(g, "peak_hotspot_temp_mc"),
            show(g, "peak_memory_temp_mc")
        );
        let _ = writeln!(
            out,
            "  average clock: core {} / memory {}",
            show(g, "avg_core_clock_khz"),
            show(g, "avg_memory_clock_khz")
        );
        let total = g["limiter_samples"].as_u64().unwrap_or(0);
        if total == 0 {
            let _ = writeln!(out, "  limiter reasons: {NA}");
            continue;
        }
        let _ = writeln!(out, "  limiter reasons ({total} samples):");
        for (reason, count) in g["limiter_histogram"].as_object().into_iter().flatten() {
            let count = count.as_u64().unwrap_or(0);
            let bar = "#".repeat(usize::try_from(count * 30 / total).unwrap_or(0));
            let reason = limiter_label(reason);
            let _ = writeln!(out, "    {reason:<38} {count:>5} {:>3}% {bar}", count * 100 / total);
        }
    }
    system_text(&mut out, &summary["system"]);
    out
}

/// The battery lines of the summary. An unknown share or rate is "n/a".
fn system_text(out: &mut String, system: &Value) {
    let samples = system["samples"].as_u64().unwrap_or(0);
    let _ = writeln!(out, "System");
    if samples == 0 {
        let _ = writeln!(out, "  battery: {NA} (no system samples arrived)");
        return;
    }
    let _ = writeln!(out, "  samples: {samples}");
    let known = system["battery_assist_known_samples"].as_u64().unwrap_or(0);
    match system["battery_assist_share_percent"].as_f64() {
        Some(share) => {
            let assist = system["battery_assist_samples"].as_u64().unwrap_or(0);
            let _ = writeln!(
                out,
                "  battery assist (on AC and discharging): {share:.1}% of samples \
                 ({assist} of {known})"
            );
        }
        None => {
            let _ = writeln!(out, "  battery assist (on AC and discharging): {NA}");
        }
    }
    let _ = writeln!(
        out,
        "  battery rate (negative while discharging): min {} / max {}",
        scalar("min_battery_rate_mw", &system["min_battery_rate_mw"]),
        scalar("max_battery_rate_mw", &system["max_battery_rate_mw"])
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarises_power_and_counts_limiter_reasons() {
        let mut m = Monitor::default();
        m.add("a", &json!({ "power_mw": 50000, "limiter": { "reasons": ["power"], "raw_mask": 1 } }));
        m.add("a", &json!({ "power_mw": 70000, "limiter": { "reasons": [], "raw_mask": 0 } }));
        m.add("a", &json!({ "power_mw": null, "late": true }));
        let v = m.to_json(3, 1000, "direct");
        let g = &v["gpus"][0];
        assert_eq!(g["min_power_mw"], json!(50000.0));
        assert_eq!(g["avg_power_mw"], json!(60000.0));
        assert_eq!(g["peak_core_temp_mc"], Value::Null);
        assert_eq!(g["limiter_histogram"], json!({ "none": 1, "power": 1 }));
        let mut boosting = Monitor::default();
        let limiter = json!({ "reasons": ["voltage_reliability", "board_limit"], "raw_mask": 1536 });
        boosting.add("a", &json!({ "limiter": limiter }));
        let boosting = boosting.to_json(1, 1000, "direct");
        // Wire names in the JSON, labels for people.
        assert_eq!(
            boosting["gpus"][0]["limiter_histogram"],
            json!({ "board_limit": 1, "voltage_reliability": 1 })
        );
        let shown = text(&boosting);
        assert!(shown.contains("    voltage reliability limit (full boost)     1 100% "), "{shown}");
        assert!(shown.contains("    board limit                                1 100% "), "{shown}");
        assert_eq!((g["samples"].as_u64(), g["late_samples"].as_u64()), (Some(3), Some(1)));
        let shown = text(&v);
        assert!(shown.contains("power: min 50.0 W / avg 60.0 W / peak 70.0 W"), "{shown}");
        assert!(shown.contains("core n/a"), "{shown}");
        // No system sample arrived: said so, never shown as 0%.
        assert_eq!(v["system"]["battery_assist_share_percent"], Value::Null);
        assert!(shown.contains("battery: n/a (no system samples arrived)"), "{shown}");
    }

    #[test]
    fn battery_assist_share_counts_only_known_samples() {
        let mut m = Monitor::default();
        m.add_system(&json!({ "battery_assist": true, "battery_rate_mw": -18250 }));
        m.add_system(&json!({ "battery_assist": false, "battery_rate_mw": 4100 }));
        m.add_system(&json!({ "battery_assist": false, "battery_rate_mw": null }));
        m.add_system(&json!({ "battery_assist": false, "battery_rate_mw": 0 }));
        m.add_system(&json!({ "battery_assist": null, "battery_rate_mw": -500 }));
        assert!(!m.is_empty());
        let v = m.to_json(5, 1000, "service");
        let s = &v["system"];
        assert_eq!(s["samples"].as_u64(), Some(5));
        assert_eq!(s["battery_assist_known_samples"].as_u64(), Some(4));
        assert_eq!(s["battery_assist_samples"].as_u64(), Some(1));
        assert_eq!(s["battery_assist_share_percent"], json!(25.0));
        assert_eq!(s["min_battery_rate_mw"], json!(-18250.0));
        assert_eq!(s["max_battery_rate_mw"], json!(4100.0));
        let shown = text(&v);
        assert!(shown.contains("discharging): 25.0% of samples (1 of 4)"), "{shown}");
        assert!(shown.contains("min -18.2 W / max 4.1 W"), "{shown}");
    }

    #[test]
    fn unknown_battery_readings_are_na_not_zero() {
        let mut m = Monitor::default();
        m.add_system(&json!({ "battery_assist": null, "battery_rate_mw": null }));
        let v = m.to_json(1, 1000, "direct");
        assert_eq!(v["system"]["battery_assist_share_percent"], Value::Null);
        assert_eq!(v["system"]["min_battery_rate_mw"], Value::Null);
        let shown = text(&v);
        assert!(shown.contains("battery assist (on AC and discharging): n/a\n"), "{shown}");
        assert!(shown.contains("min n/a / max n/a"), "{shown}");
    }
}

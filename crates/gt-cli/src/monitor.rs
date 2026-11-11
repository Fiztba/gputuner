//! Summary statistics over a stream of telemetry samples.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{json, Value};

use crate::render::{scalar, NA};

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

/// Collects samples per GPU, in first-seen order of GPU id.
#[derive(Default)]
pub struct Monitor {
    gpus: BTreeMap<String, GpuStats>,
}

impl Monitor {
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
        self.gpus.is_empty()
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
        json!({ "source": source, "seconds": seconds, "interval_ms": interval_ms, "gpus": gpus })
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
            let _ = writeln!(out, "    {reason:<16} {count:>5} {:>3}% {bar}", count * 100 / total);
        }
    }
    out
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
        assert_eq!((g["samples"].as_u64(), g["late_samples"].as_u64()), (Some(3), Some(1)));
        let shown = text(&v);
        assert!(shown.contains("power: min 50.0 W / avg 60.0 W / peak 70.0 W"), "{shown}");
        assert!(shown.contains("core n/a"), "{shown}");
    }
}

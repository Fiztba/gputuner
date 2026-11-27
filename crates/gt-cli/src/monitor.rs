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
    /// Samples in which the service left the GPU alone because nothing used
    /// it (`resting`), which have no readings.
    resting: u64,
    /// Samples in which Windows had the GPU switched off (`powered_down`).
    powered_down: u64,
    /// Samples of an unused GPU that the service kept awake, by what.
    kept_awake: BTreeMap<String, u64>,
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
    /// The CPU package's draw, over the samples that had one.
    cpu_package: Stat,
    /// The battery's voltage, over the samples that had one.
    battery_voltage: Stat,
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
        // Missing (an older service) and `null` (no meter, or the read
        // failed) are both a sample without a reading.
        s.cpu_package.add(sample, "cpu_package_power_mw");
        s.battery_voltage.add(sample, "battery_voltage_mv");
    }

    pub fn add(&mut self, gpu: &str, sample: &Value) {
        let s = self.gpus.entry(gpu.to_owned()).or_default();
        s.samples += 1;
        s.late += u64::from(sample.get("late").and_then(Value::as_bool) == Some(true));
        // The service's treatment of the GPU in that pass ("The idle GPU");
        // an older service says nothing, which is awake.
        match sample.get("state").and_then(Value::as_str) {
            Some("resting") => s.resting += 1,
            Some("powered_down") => s.powered_down += 1,
            _ => {}
        }
        if let Some(by) = sample.get("kept_awake_by").and_then(Value::as_str) {
            *s.kept_awake.entry(by.to_owned()).or_default() += 1;
        }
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
            "resting_samples": s.resting,
            "powered_down_samples": s.powered_down,
            "kept_awake_samples": s.kept_awake,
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
            "cpu_package_samples": sys.cpu_package.count,
            "cpu_package_missing_samples": sys.samples - sys.cpu_package.count,
            "min_cpu_package_power_mw": sys.cpu_package.min,
            "avg_cpu_package_power_mw": sys.cpu_package.avg(),
            "max_cpu_package_power_mw": sys.cpu_package.max,
            "min_battery_voltage_mv": sys.battery_voltage.min,
            "max_battery_voltage_mv": sys.battery_voltage.max,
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

/// What keeps an unused GPU awake, in words, from its wire name.
pub fn kept_awake_words(by: &str) -> String {
    match by {
        "applied" => "a tuning of GPUTuner's that is applied to it (put it back to let the GPU sleep)".into(),
        "override" => "a power ceiling of GPUTuner's in its driver's key, which is watched while it is there".into(),
        "start_up_apply" => "what was applied at start, which is still being checked".into(),
        "budget" => "the adapter budget, which is switched on and steers by every GPU's draw (gputuner budget off lets the GPU sleep)".into(),
        "calibration" => "a calibration that is under way".into(),
        other => format!("something this version does not know ({other})"),
    }
}

/// What a sample's state says in words, for `status`: `None` for a GPU
/// that is awake and in use, which needs no note.
pub fn state_note(sample: &Value) -> Option<String> {
    match sample.get("state").and_then(Value::as_str) {
        Some("resting") => Some(
            "nothing is using this GPU, so the service is not reading it: that lets Windows \
             switch it off. Its readings come back as soon as something uses it"
                .into(),
        ),
        Some("powered_down") => Some(
            "Windows has switched this GPU off while nothing uses it. The service reads nothing \
             from it, so that it stays off"
                .into(),
        ),
        Some("awake") | None => sample.get("kept_awake_by").and_then(Value::as_str).map(|by| {
            format!("nothing is using this GPU, but GPUTuner keeps it awake: {}", kept_awake_words(by))
        }),
        Some(other) => Some(format!(
            "the service reports a state of this GPU that this version does not know ({other})"
        )),
    }
}

/// The lines of `monitor` about samples that have no readings on purpose,
/// and about an unused GPU that was kept awake; empty when there were none.
fn left_alone_lines(g: &Value) -> String {
    let mut out = String::new();
    let count = |key: &str| g[key].as_u64().unwrap_or(0);
    let (resting, off) = (count("resting_samples"), count("powered_down_samples"));
    if resting > 0 {
        let _ = writeln!(
            out,
            "  not read in {resting} of them: nothing used the GPU, so the service left it alone for \
             Windows to switch off"
        );
    }
    if off > 0 {
        let _ = writeln!(out, "  not read in {off} of them: Windows had the GPU switched off");
    }
    for (by, samples) in g["kept_awake_samples"].as_object().into_iter().flatten() {
        let _ = writeln!(
            out,
            "  unused but kept awake by GPUTuner in {samples} of them: {}",
            kept_awake_words(by)
        );
    }
    out
}

/// Human-readable form of [`Monitor::to_json`].
pub fn text(summary: &Value) -> String {
    let mut out = String::new();
    let show = |g: &Value, key: &str| scalar(key, &g[key]);
    for g in summary["gpus"].as_array().map_or(&[][..], Vec::as_slice) {
        let _ = writeln!(out, "GPU {}", scalar("gpu", &g["gpu"]));
        let _ = writeln!(out, "  samples: {} ({} late)", g["samples"], g["late_samples"]);
        out.push_str(&left_alone_lines(g));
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
        let _ = writeln!(out, "  CPU package: {NA} (no system samples arrived)");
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
    let missing = system["cpu_package_missing_samples"].as_u64().unwrap_or(0);
    let _ = writeln!(
        out,
        "  CPU package: min {} / avg {} / max {} (no reading in {missing} of {samples} samples)",
        scalar("min_cpu_package_power_mw", &system["min_cpu_package_power_mw"]),
        scalar("avg_cpu_package_power_mw", &system["avg_cpu_package_power_mw"]),
        scalar("max_cpu_package_power_mw", &system["max_cpu_package_power_mw"])
    );
    // Said only where a voltage was read: its lowest and highest, since a
    // fall within seconds is what to look for.
    let lowest = crate::commands::volts_text(&system["min_battery_voltage_mv"]);
    let highest = crate::commands::volts_text(&system["max_battery_voltage_mv"]);
    if let (Some(lowest), Some(highest)) = (lowest, highest) {
        let _ = writeln!(out, "  battery voltage: lowest {lowest} / highest {highest}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_of_a_gpu_that_was_left_alone_are_counted_and_said_as_what_they_are() {
        let mut m = Monitor::default();
        m.add("a", &json!({ "state": "awake", "power_mw": 50_000 }));
        m.add("a", &json!({ "state": "awake", "kept_awake_by": "budget", "power_mw": 8_000 }));
        for _ in 0..3 {
            m.add("a", &json!({ "state": "resting" }));
        }
        for _ in 0..5 {
            m.add("a", &json!({ "state": "powered_down" }));
        }
        let v = m.to_json(10, 1000, "service");
        let g = &v["gpus"][0];
        assert_eq!(g["samples"], json!(10));
        assert_eq!((g["resting_samples"].clone(), g["powered_down_samples"].clone()), (json!(3), json!(5)));
        assert_eq!(g["kept_awake_samples"], json!({ "budget": 1 }));
        // The power is over the two samples that had one: never a zero for
        // a GPU that was not read.
        assert_eq!(g["min_power_mw"], json!(8000.0));
        let shown = text(&v);
        for line in [
            "  not read in 3 of them: nothing used the GPU, so the service left it alone for Windows to switch off\n",
            "  not read in 5 of them: Windows had the GPU switched off\n",
            "  unused but kept awake by GPUTuner in 1 of them: the adapter budget, which is switched on and \
             steers by every GPU's draw (gputuner budget off lets the GPU sleep)\n",
        ] {
            assert!(shown.contains(line), "{line:?} missing from:\n{shown}");
        }
    }

    #[test]
    fn the_note_of_a_sample_says_why_it_has_no_readings_or_what_keeps_the_gpu_awake() {
        assert_eq!(state_note(&json!({ "state": "awake" })), None);
        // An older service's sample has no state: awake, and no note.
        assert_eq!(state_note(&json!({ "power_mw": 1 })), None);
        assert_eq!(state_note(&Value::Null), None);
        let resting = state_note(&json!({ "state": "resting" })).unwrap();
        assert!(resting.starts_with("nothing is using this GPU, so the service is not reading it"), "{resting}");
        let off = state_note(&json!({ "state": "powered_down" })).unwrap();
        assert!(off.starts_with("Windows has switched this GPU off while nothing uses it"), "{off}");
        let kept = state_note(&json!({ "state": "awake", "kept_awake_by": "applied" })).unwrap();
        assert_eq!(
            kept,
            "nothing is using this GPU, but GPUTuner keeps it awake: a tuning of GPUTuner's that is \
             applied to it (put it back to let the GPU sleep)"
        );
        // What a newer service may say is said as not known, never hidden.
        assert!(state_note(&json!({ "state": "napping" })).unwrap().contains("does not know (napping)"));
        assert!(kept_awake_words("dreaming").contains("does not know (dreaming)"));
        for by in ["applied", "override", "start_up_apply", "budget", "calibration"] {
            assert!(!kept_awake_words(by).contains("does not know"), "{by}");
        }
    }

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
        // None of those samples was left alone, and nothing is said of it.
        assert_eq!((g["resting_samples"].as_u64(), g["powered_down_samples"].as_u64()), (Some(0), Some(0)));
        assert!(!text(&v).contains("not read in"), "{}", text(&v));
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

    /// The system samples of the `get_system_history` wire example.
    fn example_samples() -> Vec<Value> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/get_system_history.response.json");
        let reply: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        reply["result"]["samples"].as_array().unwrap().clone()
    }

    #[test]
    fn cpu_package_summary_counts_only_samples_with_a_reading() {
        let mut samples = example_samples();
        assert_eq!(samples.len(), 3);
        samples[1]["cpu_package_power_mw"] = json!(26_000);
        // An older service: no field at all. A machine without a meter: null.
        let mut older = samples[0].clone();
        older.as_object_mut().unwrap().remove("cpu_package_power_mw");
        let mut unmetered = samples[0].clone();
        unmetered["cpu_package_power_mw"] = Value::Null;
        samples.extend([older, unmetered]);
        let mut m = Monitor::default();
        for sample in &samples {
            m.add_system(sample);
        }
        let v = m.to_json(5, 1000, "service");
        let s = &v["system"];
        assert_eq!(s["samples"].as_u64(), Some(5));
        assert_eq!(s["cpu_package_samples"].as_u64(), Some(3));
        assert_eq!(s["cpu_package_missing_samples"].as_u64(), Some(2));
        assert_eq!(s["min_cpu_package_power_mw"], json!(26_000.0));
        // (43070 + 26000 + 43070) / 3, to the milliwatt.
        assert_eq!(s["avg_cpu_package_power_mw"], json!(37_380.0));
        assert_eq!(s["max_cpu_package_power_mw"], json!(43_070.0));
        let shown = text(&v);
        assert!(
            shown.contains(
                "  CPU package: min 26.0 W / avg 37.4 W / max 43.1 W (no reading in 2 of 5 samples)\n"
            ),
            "{shown}"
        );
    }

    #[test]
    fn cpu_package_without_any_reading_is_na() {
        let mut m = Monitor::default();
        m.add_system(&json!({ "battery_assist": false }));
        m.add_system(&json!({ "battery_assist": false, "cpu_package_power_mw": null }));
        let v = m.to_json(2, 1000, "direct");
        let s = &v["system"];
        assert_eq!(s["cpu_package_samples"].as_u64(), Some(0));
        assert_eq!(s["cpu_package_missing_samples"].as_u64(), Some(2));
        for key in ["min_cpu_package_power_mw", "avg_cpu_package_power_mw", "max_cpu_package_power_mw"]
        {
            assert_eq!(s[key], Value::Null, "{key}");
        }
        let shown = text(&v);
        assert!(
            shown.contains("  CPU package: min n/a / avg n/a / max n/a (no reading in 2 of 2 samples)\n"),
            "{shown}"
        );
        let none = text(&Monitor::default().to_json(1, 1000, "direct"));
        assert!(none.contains("  CPU package: n/a (no system samples arrived)\n"), "{none}");
    }
}

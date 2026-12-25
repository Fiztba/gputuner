//! `gputuner history`: the highest readings of the last four hours, or of
//! the last thirty minutes, and what held each GPU back ("The history page"
//! in `docs/ARCHITECTURE.md`).

use std::fmt::Write as _;

use gt_core::TrendSpan;
use gt_ipc::methods::{GetTrendParams, GetTrendResult, TrendColumn};
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::usage;

/// Reads the words after `history`.
pub fn parse(words: &[&str]) -> Result<TrendSpan, CliError> {
    match words {
        [] | ["4h"] => Ok(TrendSpan::Long),
        ["30m"] => Ok(TrendSpan::Recent),
        [other] => Err(usage(format!("'{other}' is not a length of time (use: 30m, 4h)"))),
        _ => Err(usage("too many arguments for 'history'")),
    }
}

/// Runs the command.
pub fn run(source: &mut dyn Source, span: TrendSpan, json: bool) -> Result<String, CliError> {
    let system = source.call(Method::GetSystem, json!({}))?;
    let mut gpus = Vec::new();
    for gpu in system["gpus"].as_array().into_iter().flatten() {
        let identity = &gpu["identity"];
        let cannot = |e: serde_json::Error| {
            CliError::Data(format!("the service's answer cannot be read: {e}"))
        };
        let id = serde_json::from_value(identity["id"].clone()).map_err(cannot)?;
        let asked = GetTrendParams { gpu: id, span, since_ms: None };
        let answer = source.call(Method::GetTrend, json!(asked))?;
        let name = identity["name"].as_str().unwrap_or("GPU").to_owned();
        gpus.push((name, serde_json::from_value::<GetTrendResult>(answer).map_err(cannot)?));
    }
    if json {
        let gpus: Vec<Value> =
            gpus.iter().map(|(name, trend)| json!({ "name": name, "trend": trend })).collect();
        return Ok(pretty(&json!({ "gpus": gpus })));
    }
    if gpus.is_empty() {
        return Ok("No GPUs found.\n".into());
    }
    Ok(gpus.iter().map(|(name, trend)| text(name, trend)).collect::<Vec<_>>().join("\n"))
}

fn highest(column: &TrendColumn) -> Option<i32> {
    column.max.iter().flatten().copied().max()
}

/// `value` in units of `unit` of it, rounded.
fn whole(value: i32, unit: i32) -> i32 {
    (value + value.signum() * unit / 2) / unit
}

/// `part` of `all` in whole percent.
fn share(part: u64, all: u64) -> u64 {
    (part * 100 + all / 2) / all.max(1)
}

fn text(name: &str, trend: &GetTrendResult) -> String {
    let mut out = format!("{name}\n");
    let points = trend.from_ms.len() as u64;
    if points == 0 {
        out += "  nothing recorded yet\n";
        return out;
    }
    let minutes = points * trend.step_ms / 60_000;
    let _ = writeln!(out, "  recorded:      {} h {} min", minutes / 60, minutes % 60);
    let rows = [
        ("temperature:", &trend.core_temp_mc, 1_000, "°C"),
        ("power:", &trend.power_mw, 1_000, "W"),
        ("core clock:", &trend.core_clock_khz, 1_000, "MHz"),
        ("GPU use:", &trend.gpu_util_percent, 1, "%"),
        ("fan speed:", &trend.fan_percent, 1, "%"),
        ("fan speed:", &trend.fan_rpm, 1, "rpm"),
    ];
    for (label, column, unit, sign) in rows {
        if let Some(max) = highest(column) {
            let _ = writeln!(out, "  {label:<14} up to {} {sign}", whole(max, unit));
        }
    }
    let used: u64 = trend.used.iter().copied().map(u64::from).sum();
    if used > 0 {
        let held: Vec<String> = trend
            .held_by
            .iter()
            .map(|held| {
                let samples = held.samples.iter().copied().map(u64::from).sum();
                format!("{} {} %", held.by.word(), share(samples, used))
            })
            .collect();
        let held = if held.is_empty() { "nothing".to_owned() } else { held.join(", ") };
        let _ = writeln!(out, "  held back by:  {held}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tune::tests::{Answer, Fake};
    use gt_core::{GpuId, HeldBy, Reading, TrendPoint};

    fn point(minute: u64, mw: i32) -> TrendPoint {
        let mut held = [0; HeldBy::ALL.len()];
        held[2] = 6;
        let same = |value| Some(Reading { avg: value, max: value });
        TrendPoint {
            from_ms: minute * 60_000,
            core_temp_mc: same(78_600),
            power_mw: same(mw),
            used: 10,
            held,
            ..TrendPoint::default()
        }
    }

    fn service(points: &[TrendPoint]) -> Fake {
        let trend = GetTrendResult::of(GpuId::new("g0"), TrendSpan::Long, points, Some(1));
        let mut fake = Fake::service();
        let system = json!({ "gpus": [{ "identity": { "id": "g0", "name": "Some GPU" } }] });
        fake.answer(Method::GetSystem, Answer::Result(system));
        fake.answer(Method::GetTrend, Answer::Result(json!(trend)));
        fake
    }

    #[test]
    fn the_words_are_a_length_of_time_or_none() {
        assert_eq!(parse(&[]).unwrap(), TrendSpan::Long);
        assert_eq!(parse(&["4h"]).unwrap(), TrendSpan::Long);
        assert_eq!(parse(&["30m"]).unwrap(), TrendSpan::Recent);
        assert!(parse(&["5"]).is_err() && parse(&["30m", "4h"]).is_err());
    }

    #[test]
    fn it_says_the_highest_readings_and_what_held_the_gpu_back() {
        let points: Vec<TrendPoint> =
            (0..390).map(|n| point(n, if n == 7 { 114_600 } else { 90_000 })).collect();
        let mut fake = service(&points);
        assert_eq!(
            run(&mut fake, TrendSpan::Long, false).unwrap(),
            "Some GPU\n  recorded:      1 h 5 min\n  temperature:   up to 79 °C\n  \
             power:         up to 115 W\n  held back by:  Power 60 %\n"
        );
        let (_, asked) = fake.calls.last().unwrap();
        assert_eq!(asked, &json!({ "gpu": "g0", "span": "long", "since_ms": null }));
    }

    #[test]
    fn a_gpu_nothing_is_known_of_yet_is_said_in_one_line() {
        let mut fake = service(&[]);
        let text = run(&mut fake, TrendSpan::Long, false).unwrap();
        assert_eq!(text, "Some GPU\n  nothing recorded yet\n");
        let mut fake = service(&[]);
        let json: Value =
            serde_json::from_str(&run(&mut fake, TrendSpan::Long, true).unwrap()).unwrap();
        assert_eq!(json["gpus"][0]["trend"]["step_ms"], 10_000);
    }
}

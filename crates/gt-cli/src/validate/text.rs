//! What `gputuner test` prints.

use std::fmt::Write as _;

use gt_core::validation::{
    lasted_words, Comparison, Difference, StoredTest, TestFigures, TestKind, TestOutcome,
    TestResult, TestState, COMPARISON_ORDER, STABILITY_SECONDS,
};
use gt_core::TuningValues;

use crate::tune::text::values;
use crate::tune::when;

/// What a test does, said before it is started.
pub(crate) fn before_start(kind: TestKind) -> String {
    if kind == TestKind::Comparison {
        return "The comparison measures how much faster what is applied now makes the GPU.\n\
                It warms the GPU up until its speed holds still (1 to 5 min), then switches \
                what is applied\noff and on a few times and measures each (about 3 min). What \
                is applied stays applied.\n\
                The fans will be loud. Save your work first, leave the laptop plugged in, and \
                do not use\nthe GPU for anything else meanwhile.\n\n\
                To start it: gputuner test compare --yes\n"
            .to_owned();
    }
    format!(
        "The stability test keeps the GPU at full load for {} and checks every answer it gives.\n\
         It tests what is applied now, or the GPU's own settings when nothing is.\n\
         If an answer is wrong or the driver stops responding, what is applied is put back.\n\
         The fans will be loud. Save your work first, and leave the laptop plugged in.\n\
         \n\
         To start it: gputuner test stability --yes\n",
        lasted_words(STABILITY_SECONDS)
    )
}

fn outcome_words(outcome: TestOutcome) -> &'static str {
    match outcome {
        TestOutcome::Passed => "passed",
        TestOutcome::Failed => "FAILED",
        TestOutcome::NotFinished => "not finished",
        TestOutcome::Measured => "done",
    }
}

/// A test's name at the start of a sentence.
fn name(kind: TestKind) -> &'static str {
    match kind {
        TestKind::Stability => "Stability test",
        TestKind::Comparison => "Comparison",
    }
}

/// How much faster, in words. Pure.
fn difference(of: Difference) -> String {
    of.in_words().unwrap_or_else(|| "no measurable difference".to_owned())
}

/// What a comparison came to, a line each.
fn compared(out: &mut String, found: &Comparison, indent: &str) {
    let _ = writeln!(out, "{indent}full load:     {}", difference(found.full));
    let _ = writeln!(out, "{indent}highest clock: {}", difference(found.narrow));
    let _ = writeln!(out, "{indent}memory:        {}", difference(found.memory));
    if let (Some(own), Some(tune)) = (found.power_own_mw, found.power_tune_mw) {
        let _ = writeln!(out, "{indent}power: {}, with its own settings {}", watts(tune), watts(own));
    }
    if let (Some(own), Some(tune)) = (found.core_temp_own_mc, found.core_temp_tune_mc) {
        let _ = writeln!(
            out,
            "{indent}temperature: {}, with its own settings {}",
            degrees(tune),
            degrees(own)
        );
    }
    if found.heat_limited {
        let _ = writeln!(out, "{indent}the temperature limit held both back at full load");
    }
    if !found.settled {
        let _ = writeln!(
            out,
            "{indent}the GPU was still changing its speed after 5 min, so a small difference is \
             less certain"
        );
    }
}

fn watts(mw: u32) -> String {
    format!("{} W", (mw + 500) / 1000)
}

fn degrees(mc: i32) -> String {
    format!("{} C", mc.div_euclid(1000))
}

/// The figures worth a line each; none for a test that measured nothing.
fn figures(out: &mut String, figures: &TestFigures, indent: &str) {
    if let (Some(low), Some(high)) = (figures.voltage_min_uv, figures.voltage_max_uv) {
        let _ = writeln!(out, "{indent}core voltage tested: {} to {} mV", low / 1000, high / 1000);
    }
    if let (Some(average), Some(peak)) = (figures.power_avg_mw, figures.power_peak_mw) {
        let _ = writeln!(out, "{indent}power: {} on average, {} at most", watts(average), watts(peak));
    }
    if let Some(core) = figures.core_temp_peak_mc {
        let hotspot = figures.hotspot_temp_peak_mc.map(|mc| format!(", hotspot {}", degrees(mc)));
        let _ = writeln!(out, "{indent}temperature: {} at most{}", degrees(core), hotspot.unwrap_or_default());
    }
}

/// What a result says, below its first line.
fn measured(out: &mut String, result: &TestResult) {
    match &result.comparison {
        Some(found) => compared(out, found, "  "),
        None => {
            let _ = writeln!(out, "  {}", result.detail);
            figures(out, &result.figures, "  ");
        }
    }
}

/// The report of a test that has just ended on `gpu`.
pub(crate) fn report(gpu: &str, result: &TestResult) -> String {
    let mut out = format!("{} of GPU {gpu}: {}\n", name(result.kind), outcome_words(result.outcome));
    measured(&mut out, result);
    out
}

/// What was under test, in words.
fn subject(profile: Option<&str>, tested: Option<&TuningValues>, names: &[(String, String)]) -> String {
    let Some(tested) = tested else { return "the GPU's own settings".to_owned() };
    let shown = serde_json::to_value(tested).map(|set| values(&set)).unwrap_or_default();
    match profile {
        Some(id) => {
            let name = names.iter().find(|(known, _)| known == id).map_or(id, |(_, name)| name.as_str());
            format!("the profile `{name}` ({shown})")
        }
        None => shown,
    }
}

fn stored(out: &mut String, test: &StoredTest, names: &[(String, String)], now_unix_s: u64) {
    let result = &test.result;
    let ago = when::ago(now_unix_s, result.at_unix_s).map(|ago| format!(" ({ago})"));
    let what = subject(test.profile.as_deref(), test.values.as_ref(), names);
    let which = match result.kind {
        TestKind::Stability => "",
        TestKind::Comparison => ", compared with its own settings",
    };
    let _ = writeln!(out, "\nGPU {}, {what}{which}: {}", test.gpu, outcome_words(result.outcome));
    let _ = writeln!(out, "  {}{}", when::utc(result.at_unix_s), ago.unwrap_or_default());
    if let Some(driver) = &result.driver_version {
        let _ = writeln!(out, "  graphics driver: {driver}");
    }
    measured(out, result);
}

/// `gputuner test`: the test under way, and the newest results.
pub(crate) fn show(
    source: &str,
    state: &TestState,
    names: &[(String, String)],
    now_unix_s: u64,
) -> String {
    let mut out = format!("GPUTuner tests (source: {source})\n");
    if let Some(run) = &state.run {
        let what = subject(run.profile.as_deref(), run.values.as_ref(), names);
        let stopping = if run.stopping { ", stopping" } else { "" };
        let (which, far) = match run.kind {
            TestKind::Stability => (
                "the stability test",
                format!("{} of {}", lasted_words(run.lasted_s), lasted_words(run.seconds)),
            ),
            TestKind::Comparison => (
                "the comparison",
                match run.piece {
                    Some(piece) => format!("measuring, {piece} of {}", COMPARISON_ORDER.len()),
                    None => format!("{}, warming up", lasted_words(run.lasted_s)),
                },
            ),
        };
        let _ = writeln!(
            out,
            "\nUnder way on GPU {}: {which} of {what}\n  {far}, no errors{stopping}. \
             To stop it: gputuner test cancel",
            run.gpu,
        );
    }
    for test in &state.results {
        stored(&mut out, test, names, now_unix_s);
    }
    if state.run.is_none() && state.results.is_empty() {
        out.push_str("\nNothing has been tested yet. To test what is applied now: gputuner test stability\n");
    }
    out
}

/// The line a profile's listing has for its stability test, when there is a
/// result.
pub(crate) fn of_profile(tests: &serde_json::Value) -> Option<String> {
    let result: TestResult = serde_json::from_value(tests["stability"].clone()).ok()?;
    let driver = result.driver_version.map(|driver| format!(" with the graphics driver {driver}"));
    Some(format!(
        "{} on {}{}",
        outcome_words(result.outcome),
        when::utc(result.at_unix_s),
        driver.unwrap_or_default()
    ))
}

//! What `gputuner policies` prints for people. Powers are shown in watts and
//! currents in amperes; the `--json` output keeps the raw values of the
//! wire.

use std::fmt::Write as _;

use gt_core::{
    PlatformPowerReading, PowerLimitSource, PowerPolicyEntry, PowerPolicyRole, PowerPolicyUnit,
};
use serde_json::Value;

use super::Shown;
use crate::commands::list;
use crate::render::NA;

/// The line that ends the text: where the rest of each policy is.
pub(crate) const JSON_NOTE: &str = "The type code, channel, kind and id of every policy are in \
                                    the output of: gputuner policies --json";

/// Where the power limit in force was read, in words.
fn source_words(source: PowerLimitSource) -> &'static str {
    match source {
        PowerLimitSource::Management => "the driver's power management limit",
        PowerLimitSource::PlatformController => "the platform controller's GPU target",
        PowerLimitSource::Policy => "the total board power policy",
        PowerLimitSource::Enforced => "the limit the driver enforces",
    }
}

/// A policy's role in words; blank for a policy without one.
pub(crate) fn role_words(role: PowerPolicyRole) -> &'static str {
    match role {
        PowerPolicyRole::TotalBoardPower => "total board power",
        PowerPolicyRole::BoardInputCurrent => "board input current",
        PowerPolicyRole::CoreRail => "core rail",
        PowerPolicyRole::MemoryRail => "memory rail",
        PowerPolicyRole::Other => "",
    }
}

/// Milliwatts as watts with one decimal: `175.0 W`.
pub(crate) fn watts(mw: u32) -> String {
    format!("{:.1} W", f64::from(mw) / 1000.0)
}

/// Milliwatts as watts, or `n/a`.
fn maybe_watts(mw: Option<u32>) -> String {
    mw.map_or_else(|| NA.to_owned(), watts)
}

/// A value in thousandths of `unit`, exactly, with up to three decimals and
/// at least one: 12434 is `12.434`, 189000 is `189.0`, 1 is `0.001`.
fn thousandths(value: u32, unit: &str) -> String {
    let fraction = format!("{:03}", value % 1000);
    let trimmed = fraction.trim_end_matches('0');
    let shown = if trimmed.is_empty() { "0" } else { trimmed };
    format!("{}.{shown} {unit}", value / 1000)
}

/// Milliamperes as amperes with up to three decimals and at least one,
/// exactly: `12.434 A`, `189.0 A`, `0.001 A`.
pub(crate) fn amperes(ma: u32) -> String {
    thousandths(ma, "A")
}

/// A policy's value in milliwatts as watts, exactly: `175.0 W`, and
/// `0.001 W` for a minimum of one milliwatt, which one decimal would show
/// as zero.
pub(crate) fn policy_watts(mw: u32) -> String {
    thousandths(mw, "W")
}

/// A raw policy value in the policy's unit; the raw number for a unit that
/// is not known; `n/a` when there is no value.
pub(crate) fn in_unit(unit: PowerPolicyUnit, raw: Option<u32>) -> String {
    match (unit, raw) {
        (_, None) => NA.to_owned(),
        (PowerPolicyUnit::Milliwatt, Some(mw)) => policy_watts(mw),
        (PowerPolicyUnit::Milliampere, Some(ma)) => amperes(ma),
        (PowerPolicyUnit::Other, Some(raw)) => raw.to_string(),
    }
}

/// `none (reason)`, with the reason the GPU's capability `id` gives, or a
/// note that it gives none or is not listed at all.
fn none_because(capabilities: &Value, id: &str) -> String {
    let found = list(capabilities).iter().find(|capability| capability["id"] == id);
    match found.map(|capability| capability["reason"].as_str()) {
        Some(Some(why)) => format!("none ({why})"),
        Some(None) => format!("none (the {id} capability gives no reason)"),
        None => format!("none (this GPU does not list the {id} capability)"),
    }
}

/// The platform power budget's lines.
fn platform_lines(out: &mut String, platform: Option<&PlatformPowerReading>, caps: &Value) {
    let Some(platform) = platform else {
        let none = none_because(caps, "platform_power_budget");
        let _ = writeln!(out, "  platform power budget: {none}");
        return;
    };
    let _ = writeln!(out, "  platform power budget:");
    let envelope = maybe_watts(platform.envelope_mw);
    let _ = writeln!(out, "    budget for CPU and GPU together (envelope): {envelope}");
    let _ = writeln!(out, "    GPU target: {}", maybe_watts(platform.target_mw));
    if platform.target_low_mw.is_none() && platform.target_high_mw.is_none() {
        let _ = writeln!(out, "    the two values beside the target: {NA}");
        return;
    }
    let (low, high) = (maybe_watts(platform.target_low_mw), maybe_watts(platform.target_high_mw));
    let _ = writeln!(out, "    the two values beside the target: {low} and {high}");
    let _ = writeln!(
        out,
        "      believed to be the bounds the controller keeps the target between; that is not \
         confirmed"
    );
}

/// The rows of the policy table, with a header, as aligned lines.
fn table(out: &mut String, rows: &[&PowerPolicyEntry]) {
    let header = ["index", "role", "minimum", "default", "maximum", "limit in force"];
    let cells: Vec<[String; 6]> = rows
        .iter()
        .map(|policy| {
            let value = |raw| in_unit(policy.unit, raw);
            let in_force = match policy.current_raw {
                None => "none of its own".to_owned(),
                raw => value(raw),
            };
            [
                policy.index.to_string(),
                role_words(policy.role).to_owned(),
                value(policy.min_raw),
                value(policy.default_raw),
                value(policy.max_raw),
                in_force,
            ]
        })
        .collect();
    let mut widths = header.map(str::len);
    for row in &cells {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.len());
        }
    }
    let line = |out: &mut String, row: &[&str]| {
        let padded: Vec<String> =
            row.iter().zip(widths).map(|(cell, width)| format!("{cell:<width$}")).collect();
        let _ = writeln!(out, "    {}", padded.join("  ").trim_end());
    };
    line(out, &header);
    for row in &cells {
        line(out, &row.iter().map(String::as_str).collect::<Vec<_>>());
    }
}

/// The power policies' lines: the table, the placeholders on one line, and
/// a line for each policy whose unit is not known.
fn policy_lines(out: &mut String, policies: &[PowerPolicyEntry], caps: &Value) {
    if policies.is_empty() {
        let _ = writeln!(out, "  power policies: {}", none_because(caps, "power_policies"));
        return;
    }
    let _ = writeln!(out, "  power policies:");
    let real: Vec<&PowerPolicyEntry> = policies.iter().filter(|p| !p.placeholder).collect();
    if real.is_empty() {
        let _ = writeln!(out, "    none but placeholders");
    } else {
        table(out, &real);
    }
    let placeholders: Vec<String> =
        policies.iter().filter(|p| p.placeholder).map(|p| p.index.to_string()).collect();
    if !placeholders.is_empty() {
        let _ = writeln!(out, "    placeholders, meaning no limit: {}", placeholders.join(", "));
    }
    for policy in real.iter().filter(|p| p.unit == PowerPolicyUnit::Other) {
        let _ = writeln!(
            out,
            "    policy {}: the unit is not known, so its values are the driver's raw numbers",
            policy.index
        );
    }
}

/// The lines of one GPU.
fn gpu_lines(out: &mut String, gpu: &Shown) {
    let power = &gpu.result.power;
    let _ = writeln!(out, "\nGPU {}", gpu.label);
    let in_force = match (power.limit_mw, power.limit_source) {
        (Some(mw), Some(source)) => format!("{}, read from {}", watts(mw), source_words(source)),
        (Some(mw), None) => format!("{}, read from a source that is not known", watts(mw)),
        (None, _) => "not known".to_owned(),
    };
    let _ = writeln!(out, "  power limit in force: {in_force}");
    let enforced = maybe_watts(power.enforced_limit_mw);
    let _ = writeln!(out, "  limit the driver enforces now: {enforced}");
    let _ = writeln!(out, "    the limit after every limiter is counted");
    platform_lines(out, power.platform.as_ref(), &gpu.capabilities);
    policy_lines(out, &power.policies, &gpu.capabilities);
    let errors = &gpu.result.errors;
    if errors.is_empty() {
        let _ = writeln!(out, "  could not be read: nothing");
    } else {
        let _ = writeln!(out, "  could not be read:");
    }
    for error in errors {
        let _ = writeln!(out, "    {error}");
    }
}

/// `policies`: every GPU in `gpus`, read through `source`, then where the
/// rest of each policy is.
pub fn show(source: &str, gpus: &[Shown]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power policies (source: {source})");
    if gpus.is_empty() {
        let _ = writeln!(out, "No GPUs found.");
        return out;
    }
    for gpu in gpus {
        gpu_lines(&mut out, gpu);
    }
    let _ = writeln!(out, "\n{JSON_NOTE}");
    out
}

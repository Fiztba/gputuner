//! Plain-text rendering of the JSON the service and engine produce. Field
//! names carry their unit (`power_mw`, `temp_mc`, ...), so one generic walker
//! prints every structure and nothing here knows a hardware value.

use std::fmt::Write as _;

use gt_core::ControlUnit;
use serde_json::Value;

/// Shown wherever a value is unknown.
pub const NA: &str = "n/a";

/// Formats a number according to the unit suffix of its field name.
pub fn scalar(key: &str, value: &Value) -> String {
    let number = value.as_f64();
    let unit = |suffix: &str, divisor: f64, digits: usize, label: &str| {
        number
            .filter(|_| key.ends_with(suffix))
            .map(|n| format!("{:.*} {label}", digits, n / divisor))
    };
    // Milliamperes as amperes, exactly: a current limit is kept to the
    // milliampere.
    if let Some(ma) = value.as_i64().filter(|_| key.ends_with("_ma")) {
        return ControlUnit::Milliamperes.format(ma);
    }
    match value {
        Value::Null => NA.to_owned(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.to_owned(),
        Value::String(s) if s.is_empty() => NA.to_owned(),
        Value::String(s) => s.clone(),
        Value::Number(n) => unit("_mw", 1000.0, 1, "W")
            .or_else(|| unit("_mc", 1000.0, 1, "C"))
            .or_else(|| unit("_khz", 1000.0, 0, "MHz"))
            .or_else(|| unit("_uv", 1000.0, 0, "mV"))
            .or_else(|| unit("_bytes", 1_048_576.0, 0, "MiB"))
            .or_else(|| unit("_percent", 1.0, 0, "%"))
            .or_else(|| unit("_rpm", 1.0, 0, "rpm"))
            .unwrap_or_else(|| n.to_string()),
        other => other.to_string(),
    }
}

/// A limiter reason as shown to people; the wire name with spaces unless it
/// needs more words to be understood.
pub fn limiter_label(reason: &str) -> String {
    match reason {
        "voltage_reliability" => "voltage reliability limit (full boost)".to_owned(),
        other => other.replace('_', " "),
    }
}

/// The label of a field: its name without the unit, in words. A name that
/// would be misread on its own gets a fuller label.
fn field_label(name: &str) -> String {
    match name {
        // Not the rating the user entered (`adapter rating`).
        "adapter_power" => "adapter power reported by the machine".to_owned(),
        other => other.replace('_', " "),
    }
}

fn is_leaf(value: &Value) -> bool {
    match value {
        Value::Object(_) => false,
        Value::Array(items) => items.iter().all(|i| !i.is_object() && !i.is_array()),
        _ => true,
    }
}

fn leaf(key: &str, value: &Value) -> String {
    match value {
        Value::Array(items) if items.is_empty() => "none".to_owned(),
        // The limiter's `reasons`: a list of reason names.
        Value::Array(items) if key == "reasons" => items
            .iter()
            .map(|i| i.as_str().map_or_else(|| scalar(key, i), limiter_label))
            .collect::<Vec<_>>()
            .join(", "),
        Value::Array(items) => {
            items.iter().map(|i| scalar(key, i)).collect::<Vec<_>>().join(", ")
        }
        other => scalar(key, other),
    }
}

/// A field name without its unit suffix: `gpu_temp_limit_mc` is
/// `gpu_temp_limit`. A name that carries no unit comes back as it is.
pub fn without_unit(key: &str) -> &str {
    let units = ["_mw", "_ma", "_mc", "_khz", "_uv", "_bytes", "_percent", "_rpm"];
    units.iter().find_map(|u| key.strip_suffix(u)).unwrap_or(key)
}

/// A baseline's `notes`: findings that prove nothing about the machine as
/// it is now. Each is shown as the service worded it, one line per note
/// with its evidence after it. False, and nothing appended, when `value`
/// is not a list of notes with a description each.
fn notes(out: &mut String, pad: &str, value: &Value) -> bool {
    let Some(items) = value.as_array().filter(|items| !items.is_empty()) else {
        return false;
    };
    let lines: Option<Vec<String>> = items
        .iter()
        .map(|note| {
            let description = note["description"].as_str()?;
            Some(match note["evidence"].as_str().filter(|e| !e.is_empty()) {
                Some(evidence) => format!("{description} (evidence: {evidence})"),
                None => description.to_owned(),
            })
        })
        .collect();
    let Some(lines) = lines else { return false };
    let _ = writeln!(out, "{pad}notes:");
    for line in lines {
        let _ = writeln!(out, "{pad}  {line}");
    }
    true
}

/// Appends `value` as an indented `name: value` tree.
pub fn tree(out: &mut String, indent: usize, key: &str, value: &Value) {
    let pad = "  ".repeat(indent);
    // The unit moves from the name to the value, so drop it from the label.
    let label = field_label(without_unit(key));
    if key == "notes" && notes(out, &pad, value) {
        return;
    }
    if is_leaf(value) {
        let _ = writeln!(out, "{pad}{label}: {}", leaf(key, value));
        return;
    }
    let _ = writeln!(out, "{pad}{label}:");
    match value {
        Value::Object(map) => {
            for (child_key, child) in map {
                tree(out, indent + 1, child_key, child);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                tree(out, indent + 1, &format!("{key} {}", index + 1), item);
            }
        }
        _ => {}
    }
}

/// Appends every field of an object at `indent`, without a heading.
pub fn fields(out: &mut String, indent: usize, value: &Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                tree(out, indent, key, child);
            }
        }
        Value::Null => {
            let _ = writeln!(out, "{}{NA}", "  ".repeat(indent));
        }
        other => tree(out, indent, "value", other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn units_come_from_the_field_name_and_null_is_na() {
        assert_eq!(scalar("power_mw", &json!(81500)), "81.5 W");
        assert_eq!(scalar("core_temp_mc", &json!(64300)), "64.3 C");
        assert_eq!(scalar("core_clock_khz", &json!(2_100_000)), "2100 MHz");
        assert_eq!(scalar("power_mw", &Value::Null), NA);
        assert_eq!(scalar("input_current_limit_ma", &json!(12_434)), "12.434 A");
        assert_eq!(scalar("core_rail_current_limit_ma", &json!(189_000)), "189.0 A");
        assert_eq!(without_unit("core_rail_current_limit_ma"), "core_rail_current_limit");
        let mut out = String::new();
        tree(&mut out, 0, "sample", &json!({ "fans": [], "late": false, "x": { "y_mw": null } }));
        assert_eq!(out, "sample:\n  fans: none\n  late: no\n  x:\n    y: n/a\n");
    }

    #[test]
    fn limiter_reasons_and_the_machines_adapter_power_get_their_labels() {
        assert_eq!(limiter_label("voltage_reliability"), "voltage reliability limit (full boost)");
        assert_eq!(limiter_label("board_limit"), "board limit");
        assert_eq!(limiter_label("thermal_hardware"), "thermal hardware");
        assert_eq!(limiter_label("other"), "other");
        let mut out = String::new();
        let limiter = json!({ "reasons": ["voltage_reliability", "board_limit"], "raw_mask": 1536 });
        tree(&mut out, 0, "limiter", &limiter);
        assert!(out.starts_with("limiter:\n"), "{out}");
        assert!(out.contains("  raw mask: 1536\n"), "{out}");
        assert!(
            out.contains("  reasons: voltage reliability limit (full boost), board limit\n"),
            "{out}"
        );
        let mut out = String::new();
        tree(&mut out, 0, "power_source", &json!({ "kind": "ac", "adapter_power_mw": null }));
        assert!(out.contains("  adapter power reported by the machine: n/a\n"), "{out}");
        assert!(out.contains("  kind: ac\n") && !out.contains("adapter power:"), "{out}");
        let mut out = String::new();
        tree(&mut out, 0, "power_source", &json!({ "adapter_power_mw": 330_000 }));
        assert!(out.contains("  adapter power reported by the machine: 330.0 W\n"), "{out}");
    }
}

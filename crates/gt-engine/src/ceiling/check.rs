//! The check after the driver loaded with this app's override values: from
//! the journal's snapshot of the power policies and a fresh read, did the
//! driver take exactly the planned change and no other? Pure: the caller
//! reads the policies, and nothing here reads or writes anything.
//!
//! The rules ("In force" in "The power-ceiling override" of
//! `docs/ARCHITECTURE.md`, and brief P9-E). Only minimum, default and
//! maximum are compared; a policy's own limit in force is not.
//!
//! - *Passed:* every touched maximum reads the value that was written,
//!   every other minimum, default and maximum of every policy in the
//!   snapshot reads as before, and no policy appeared or went.
//! - *Not moved* (`ineffective`): nothing differs but that one or more
//!   touched maxima still read their factory value (or the value of the
//!   snapshot): the override does not work here.
//! - *Unexpected:* anything else: a touched maximum at some third value,
//!   another field that moved, a policy that appeared or went.

use gt_core::{
    format_policy_value, MapFieldKind, PlannedValue, PlatformPowerReading, PowerPolicyEntry,
    PowerPolicyRole, PowerPolicyUnit,
};

/// What the check came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Exactly the planned change, and no other.
    Passed,
    /// A touched maximum did not move, and nothing else differs.
    NotMoved,
    /// Anything else.
    Unexpected,
}

/// The verdict with its sentences, which state every number that mattered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The verdict.
    pub verdict: Verdict,
    /// What was found, in sentences.
    pub text: String,
}

/// A policy in a sentence: its index and, when it has one, its role.
fn policy_words(policy: &PowerPolicyEntry) -> String {
    let role = match policy.role {
        PowerPolicyRole::TotalBoardPower => "total board power",
        PowerPolicyRole::BoardInputCurrent => "board input current",
        PowerPolicyRole::CoreRail => "core rail",
        PowerPolicyRole::MemoryRail => "memory rail",
        PowerPolicyRole::Other => return format!("policy {}", policy.index),
    };
    format!("policy {} ({role})", policy.index)
}

/// A raw value in its unit, or that there was none. Pure.
fn value_words(unit: PowerPolicyUnit, value: Option<u32>) -> String {
    value.map_or_else(|| "no value".to_owned(), |value| format_policy_value(unit, value))
}

/// The three fields compared, with their raw values in `policy`.
fn fields(policy: &PowerPolicyEntry) -> [(MapFieldKind, Option<u32>); 3] {
    [
        (MapFieldKind::Minimum, policy.min_raw),
        (MapFieldKind::Default, policy.default_raw),
        (MapFieldKind::Maximum, policy.max_raw),
    ]
}

/// Judges the check from the journal's snapshot `before`, the values that
/// were written, and the policies as read now. Pure.
pub fn judge_check(
    before: &[PowerPolicyEntry],
    written: &[PlannedValue],
    now: &[PowerPolicyEntry],
) -> Finding {
    let mut planned = Vec::new();
    let mut not_moved = Vec::new();
    let mut other = Vec::new();
    for old in before {
        let Some(new) = now.iter().find(|policy| policy.index == old.index) else {
            other.push(format!("{} is no longer reported", policy_words(old)));
            continue;
        };
        let unit = old.unit;
        for (field, was) in fields(old) {
            let is = fields(new).into_iter().find(|(kind, _)| *kind == field).and_then(|(_, v)| v);
            let touched = written.iter().find(|value| {
                value.touches.policy == old.index && value.touches.field == field
            });
            let named = format!("the {} of {}", field.label(), policy_words(old));
            match touched {
                Some(value) if is == Some(value.value) => planned.push(format!(
                    "{named} reads {}, as written ({} in the firmware)",
                    format_policy_value(unit, value.value),
                    format_policy_value(unit, value.touches.factory)
                )),
                Some(value) if is == Some(value.touches.factory) || is == was => {
                    not_moved.push(format!(
                        "{named} still reads {}, where {} was written",
                        value_words(unit, is),
                        format_policy_value(unit, value.value)
                    ));
                }
                Some(value) => other.push(format!(
                    "{named} reads {}, where {} was written and {} was there before",
                    value_words(unit, is),
                    format_policy_value(unit, value.value),
                    value_words(unit, was)
                )),
                None if is == was => {}
                None => other.push(format!(
                    "{named} reads {}, where it read {} before",
                    value_words(unit, is),
                    value_words(unit, was)
                )),
            }
        }
    }
    let unknown = |v: &&PlannedValue| !before.iter().any(|old| old.index == v.touches.policy);
    for value in written.iter().filter(unknown) {
        other.push(format!(
            "{} was written for policy {}, which the snapshot taken before the write does not hold",
            value.name, value.touches.policy
        ));
    }
    for new in now.iter().filter(|new| !before.iter().any(|old| old.index == new.index)) {
        other.push(format!("{} is reported, which was not there before", policy_words(new)));
    }
    let (verdict, text) = if !other.is_empty() {
        let mut text = format!(
            "The check after the driver loaded found something that was not planned: {}.",
            other.join("; ")
        );
        if !planned.is_empty() || !not_moved.is_empty() {
            let mut also = planned.clone();
            also.extend(not_moved.iter().cloned());
            text.push_str(&format!(" Also: {}.", also.join("; ")));
        }
        (Verdict::Unexpected, text)
    } else if !not_moved.is_empty() {
        let mut text = format!(
            "The check after the driver loaded found that the override did not take: {}.",
            not_moved.join("; ")
        );
        if !planned.is_empty() {
            text.push_str(&format!(" Moved as written: {}.", planned.join("; ")));
        }
        text.push_str(" Nothing else moved.");
        (Verdict::NotMoved, text)
    } else {
        let text = format!(
            "The check after the driver loaded passed: {}; every other minimum, default and \
             maximum of the {} policies reads as before, and no policy appeared or went.",
            planned.join("; "),
            before.len()
        );
        (Verdict::Passed, text)
    };
    Finding { verdict, text }
}

/// The sentence about the platform controller and the enforced limit at
/// the check: what the controller's values were when the values were
/// written and what they are now. Pure.
pub fn platform_words(
    before: Option<&PlatformPowerReading>,
    after: Option<&PlatformPowerReading>,
    enforced_mw: Option<u32>,
) -> String {
    let mw = |value: Option<u32>| value_words(PowerPolicyUnit::Milliwatt, value);
    let reading = |reading: &PlatformPowerReading| {
        format!(
            "envelope {}, GPU target {}, lower value {}, upper value {}",
            mw(reading.envelope_mw),
            mw(reading.target_mw),
            mw(reading.target_low_mw),
            mw(reading.target_high_mw)
        )
    };
    let platform = match (before, after) {
        (None, None) => "No platform power controller was read, then or now.".to_owned(),
        (Some(before), Some(after)) if before == after => format!(
            "The platform power controller's values are as they were when the override was \
             written: {}.",
            reading(after)
        ),
        (Some(before), Some(after)) => format!(
            "The platform power controller's values were {} when the override was written, and \
             are {} now.",
            reading(before),
            reading(after)
        ),
        (Some(before), None) => format!(
            "The platform power controller's values were {} when the override was written, and \
             could not be read now.",
            reading(before)
        ),
        (None, Some(after)) => format!(
            "The platform power controller was not read when the override was written; its \
             values now are {}.",
            reading(after)
        ),
    };
    match enforced_mw {
        Some(enforced) => format!("{platform} The enforced limit is {} now.", mw(Some(enforced))),
        None => format!("{platform} The enforced limit could not be read now."),
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;

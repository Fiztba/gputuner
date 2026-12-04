//! What the `cpu-cap` commands print for people, rendered from the state
//! the service or the engine answered (`CpuCapState` on the wire). A field
//! that is missing or of another kind is shown as `n/a`, never guessed.

use std::fmt::Write as _;

use serde_json::Value;

use crate::commands::list;
use crate::render::{scalar, NA};
use crate::source::DIRECT;
use crate::tune::when;

/// What the cap is, said once under the heading.
pub(crate) const WHAT_IT_IS: &str = "The cap is a limit on the processor's frequency while the \
                                     machine runs on mains, which lowers what the CPU draws; it is \
                                     not a limit in watts.";

/// Said under the heading when the in-process engine answers.
pub(crate) const DIRECT_NOTE: &str = "The in-process engine stores nothing and sets no cap: \
                                      setting or clearing one needs the installed GPUTuner \
                                      service (to install it: gputuner service install, from an \
                                      administrator terminal).";

/// A number of megahertz from the wire: `3000 MHz`, or `no cap` for 0,
/// Windows' own way of saying there is none.
fn mhz(value: &Value) -> String {
    match value.as_u64() {
        Some(0) => "no cap".to_owned(),
        Some(mhz) => format!("{mhz} MHz"),
        None => scalar("", value),
    }
}

/// The caps of a plan on mains, one per efficiency class, in one phrase:
/// `no cap on any efficiency class` or `3000 MHz on every efficiency class`
/// when they are alike, else each class with its own:
/// `efficiency class 0: no cap, class 1: 2500 MHz, class 2: 4000 MHz`.
/// `n/a` when the field holds none.
///
/// `absent` is the state's `absent_classes`: a class this Windows has no
/// setting for is said to be not on this Windows, never "no cap", and the
/// alike phrase speaks of the classes that are there only: `3000 MHz on
/// every efficiency class this Windows has (class 2: not on this Windows)`.
/// A state of an older service has no list, and every class is there.
pub(crate) fn classes(caps: &Value, absent: &Value) -> String {
    let caps = list(caps);
    let absent: Vec<usize> =
        list(absent).iter().filter_map(Value::as_u64).map(|class| class as usize).collect();
    let there: Vec<&Value> =
        caps.iter().enumerate().filter(|(class, _)| !absent.contains(class)).map(|(_, c)| c).collect();
    let Some(first) = there.first() else { return NA.to_owned() };
    let not_here = |class: usize| format!("class {class}: not on this Windows");
    if there.iter().all(|cap| cap == first) {
        let missing: Vec<String> =
            absent.iter().filter(|&&class| class < caps.len()).map(|&c| not_here(c)).collect();
        let (any, every) = if missing.is_empty() {
            ("any efficiency class".to_owned(), "every efficiency class".to_owned())
        } else {
            let tail = format!("this Windows has ({})", missing.join(", "));
            (format!("any efficiency class {tail}"), format!("every efficiency class {tail}"))
        };
        return match first.as_u64() {
            Some(0) => format!("no cap on {any}"),
            _ => format!("{} on {every}", mhz(first)),
        };
    }
    let each: Vec<String> = caps
        .iter()
        .enumerate()
        .map(|(class, cap)| {
            let said = if absent.contains(&class) { "not on this Windows".to_owned() } else { mhz(cap) };
            match class {
                0 => format!("efficiency class 0: {said}"),
                _ => format!("class {class}: {said}"),
            }
        })
        .collect();
    each.join(", ")
}

/// The line of the range a request may name: from the floor in steps, and
/// up to the highest when the plan already holds a cap, because this app
/// only lowers. A plan that holds a cap below the floor leaves no request.
fn range_line(out: &mut String, state: &Value) {
    let (floor, step) = (mhz(&state["floor_mhz"]), mhz(&state["step_mhz"]));
    let highest = &state["highest_mhz"];
    match (highest.as_u64(), state["floor_mhz"].as_u64()) {
        (None, _) => {
            let _ = writeln!(
                out,
                "  a request may name: {floor} or more, in steps of {step} (a cap above what the \
                 cores reach does nothing)"
            );
        }
        (Some(top), Some(bottom)) if top < bottom => {
            let _ = writeln!(
                out,
                "  a request may name: nothing: the power plan already holds {} on mains, below \
                 the {floor} that GPUTuner sets at the least, and GPUTuner only lowers what is \
                 there",
                mhz(highest)
            );
        }
        (Some(_), _) => {
            let _ = writeln!(
                out,
                "  a request may name: {floor} to {}, in steps of {step}: the power plan already \
                 holds {} on mains, and GPUTuner only lowers what is there",
                mhz(highest),
                mhz(highest)
            );
        }
    }
}

/// The lines of the newest incident: its kind and time, then its sentence.
fn incident_lines(out: &mut String, incident: &Value, now_unix_s: u64) {
    if incident.is_null() {
        let _ = writeln!(out, "  last incident: none");
        return;
    }
    let kind = incident["kind"].as_str().map_or_else(|| NA.to_owned(), |k| k.replace('_', " "));
    let at = when::moment(&incident["at_unix_s"], now_unix_s);
    let _ = writeln!(out, "  last incident: {kind}, {at}");
    let _ = writeln!(out, "    {}", scalar("detail", &incident["detail"]));
}

/// A limit or a plan's value for one group: `4500 MHz`, `no limit` for 0
/// or null.
fn limit(value: &Value) -> String {
    match value.as_u64() {
        None | Some(0) => "no limit".to_owned(),
        Some(mhz) => format!("{mhz} MHz"),
    }
}

/// One line for each group of cores, when the state names them:
/// `Performance cores (8): limit 4500 MHz; the plan held no limit before`,
/// with what holds where a hold is in force.
pub(crate) fn group_lines(out: &mut String, state: &Value) {
    let Some(groups) = state["groups"].as_array() else { return };
    for group in groups {
        let name = group["kind"]
            .as_str()
            .and_then(gt_core::cpu_cap::CoreGroupKind::from_word)
            .map_or_else(|| format!("Class {} cores", scalar("", &group["class"])), |kind| kind.name().to_owned());
        let asked = match group["limit_mhz"].as_u64() {
            None | Some(0) => "no limit".to_owned(),
            Some(mhz) => format!("limit {mhz} MHz"),
        };
        let mut line = format!("  {name} ({}): {asked}", scalar("", &group["cores"]));
        if !group["guard_mhz"].is_null() {
            let _ = write!(line, "; held to {} for now", limit(&group["written_mhz"]));
        }
        if !group["before_mhz"].is_null() {
            let _ = write!(line, "; the plan held {} before", limit(&group["before_mhz"]));
        }
        let _ = writeln!(out, "{line}");
    }
}

/// The lines of a state, under whatever heading the command gave.
pub(crate) fn state_lines(out: &mut String, state: &Value, now_unix_s: u64) {
    let status = state["status"].as_str();
    match status {
        Some("unavailable") => {
            let reason = state["reason"].as_str().unwrap_or(NA);
            let _ = writeln!(out, "  status: unavailable: {reason}");
        }
        Some("none") => {
            let _ = writeln!(out, "  applied by GPUTuner: nothing");
        }
        Some("applied") => {
            let since = when::moment(&state["applied_at_unix_s"], now_unix_s);
            let applied = mhz(&state["applied_mhz"]);
            let _ = writeln!(out, "  applied by GPUTuner: {applied} on mains, since {since}");
        }
        // A status a newer service knows and this build does not.
        _ => {
            let _ = writeln!(out, "  status: {}", scalar("status", &state["status"]));
        }
    }
    let unavailable = status == Some("unavailable");
    // Where the cap cannot be set, the plan is shown only as far as it was read.
    if !unavailable || !state["plan"].is_null() {
        let _ = writeln!(out, "  power plan: {}", scalar("plan", &state["plan"]));
    }
    if !unavailable || !state["mains_mhz"].is_null() {
        let holds = classes(&state["mains_mhz"], &state["absent_classes"]);
        let _ = writeln!(out, "  the plan holds on mains: {holds}");
    }
    if !unavailable || !state["plan"].is_null() {
        group_lines(out, state);
    }
    if status == Some("applied") || !state["before_mhz"].is_null() {
        let _ = writeln!(
            out,
            "  'gputuner cpu-cap clear' puts back: {}",
            classes(&state["before_mhz"], &state["absent_classes"])
        );
    }
    if !unavailable {
        range_line(out, state);
    }
    incident_lines(out, &state["last_incident"], now_unix_s);
}

/// The heading of every text, with what the cap is, and the note of the
/// in-process engine when it answered.
fn heading(out: &mut String, source: &str) {
    let _ = writeln!(out, "GPUTuner processor frequency cap (source: {source})");
    let _ = writeln!(out, "{WHAT_IT_IS}");
    if source == DIRECT {
        let _ = writeln!(out, "{DIRECT_NOTE}");
    }
}

/// `cpu-cap`: the state.
pub fn show(source: &str, state: &Value, now_unix_s: u64) -> String {
    let mut out = String::new();
    heading(&mut out, source);
    state_lines(&mut out, state, now_unix_s);
    out
}

/// `cpu-cap set`: what is applied now and what was there before, as the
/// service answered, then the state.
pub fn set(source: &str, state: &Value, now_unix_s: u64) -> String {
    let mut out = String::new();
    if state["status"] == "applied" {
        let _ = writeln!(out, "cap set, source: {source}");
        let _ = writeln!(out, "  applied now: {} on mains", mhz(&state["applied_mhz"]));
        let _ = writeln!(
            out,
            "  before GPUTuner's first change: {}",
            classes(&state["before_mhz"], &state["absent_classes"])
        );
        let _ = writeln!(out, "To put back what was there before: gputuner cpu-cap clear");
    } else {
        // The service took the request and still says no cap is applied:
        // the state below says why.
        let _ = writeln!(out, "the service answered, but no cap is applied now (source: {source})");
    }
    let _ = writeln!(out);
    heading(&mut out, source);
    state_lines(&mut out, state, now_unix_s);
    out
}

/// `cpu-cap clear`: what was put back, or that nothing was applied, then
/// the state. `before` is the state read just before the clear was sent,
/// when it could be read.
pub fn clear(source: &str, before: Option<&Value>, state: &Value, now_unix_s: u64) -> String {
    let mut out = String::new();
    match before.map(|before| (before["status"].as_str(), before)) {
        Some((Some("applied"), before)) => {
            let _ = writeln!(out, "cap cleared, source: {source}");
            let put = classes(&before["before_mhz"], &before["absent_classes"]);
            let _ = writeln!(out, "  put back: {put}");
            let now = classes(&state["mains_mhz"], &state["absent_classes"]);
            let _ = writeln!(out, "  the plan holds on mains now: {now}");
        }
        Some(_) => {
            let _ = writeln!(out, "no cap was applied by GPUTuner, source: {source}");
            let _ = writeln!(out, "  nothing was changed");
        }
        None => {
            // What was there before could not be read: only the outcome is known.
            let _ = writeln!(out, "clear sent, source: {source}");
            let now = classes(&state["mains_mhz"], &state["absent_classes"]);
            let _ = writeln!(out, "  the plan holds on mains now: {now}");
        }
    }
    let _ = writeln!(out);
    heading(&mut out, source);
    state_lines(&mut out, state, now_unix_s);
    out
}

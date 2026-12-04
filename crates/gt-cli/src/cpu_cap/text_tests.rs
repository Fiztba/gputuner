//! The texts of `cpu-cap` from each wire example in `schemas/`, and from the
//! states the examples do not show: a plan whose classes differ, a cap that
//! cannot be set here, a plan that holds a cap below the floor.

use serde_json::{json, Value};

use super::text::{self, classes, DIRECT_NOTE, WHAT_IT_IS};
use crate::tune::tests::{example, NOW};

const PLAN: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

/// The state in an example's reply, or in the event's data.
pub(super) fn state_of(name: &str) -> Value {
    let example = example(name);
    let state = if example["event"].is_string() {
        &example["data"]["state"]
    } else {
        &example["result"]["state"]
    };
    assert!(state.is_object(), "{name}");
    state.clone()
}

/// The heading every text of the service starts its state with.
fn heading(source: &str) -> String {
    format!("GPUTuner processor frequency cap (source: {source})\n{WHAT_IT_IS}\n")
}

const OPEN_RANGE: &str = "  a request may name: 1000 MHz or more, in steps of 100 MHz (a cap above \
                          what the cores reach does nothing)\n";

/// The examples' three groups, each with `asked` and what the plan held
/// before, one line each (since 2026-12-03).
fn groups(asked: &str, before: &str) -> String {
    [("Performance", 2), ("Middle", 2), ("Efficiency", 4)]
        .iter()
        .map(|(kind, cores)| format!("  {kind} cores ({cores}): {asked}; the plan held {before} before\n"))
        .collect()
}

#[test]
fn nothing_applied_shows_the_plan_the_open_range_and_no_incident() {
    let state = state_of("get_cpu_cap.response.json");
    let expected = format!(
        "{}  applied by GPUTuner: nothing\n  power plan: {PLAN}\n  the plan holds on mains: no \
         cap on any efficiency class\n{}{OPEN_RANGE}  last incident: none\n",
        heading("service"),
        groups("no limit", "no limit")
    );
    assert_eq!(text::show("service", &state, NOW), expected);
}

#[test]
fn an_applied_cap_shows_since_when_and_what_a_put_back_writes() {
    let state = state_of("set_cpu_cap.response.json");
    let expected = format!(
        "{}  applied by GPUTuner: 3000 MHz on mains, since 2025-11-10 16:01:00 UTC (11 min ago)\n  \
         power plan: {PLAN}\n  the plan holds on mains: 3000 MHz on every efficiency class\n{}  \
         'gputuner cpu-cap clear' puts back: no cap on any efficiency class\n{OPEN_RANGE}  last \
         incident: none\n",
        heading("service"),
        groups("limit 3000 MHz", "no limit")
    );
    assert_eq!(text::show("service", &state, NOW), expected);
}

#[test]
fn the_events_state_shows_the_highest_with_only_lowers_and_its_incident() {
    let state = state_of("cpu_cap.event.json");
    let expected = format!(
        "{}  applied by GPUTuner: nothing\n  power plan: {PLAN}\n  the plan holds on mains: 2600 \
         MHz on every efficiency class\n{}  a request may name: 1000 MHz to 2600 MHz, in steps of \
         100 MHz: the power plan already holds 2600 MHz on mains, and GPUTuner only lowers what \
         is there\n  last incident: dropped, 2025-11-10 16:02:00 UTC (10 min ago)\n    the power \
         plan holds 2600 MHz on mains where this app wrote 3000 MHz: somebody else changed it; \
         nothing was put back over their value\n",
        heading("service"),
        groups("limit 3000 MHz", "2600 MHz")
    );
    assert_eq!(text::show("service", &state, NOW), expected);
}

#[test]
fn a_plan_whose_classes_differ_names_each_class() {
    let mut state = state_of("get_cpu_cap.response.json");
    state["mains_mhz"] = json!([0, 2500, 4000]);
    state["highest_mhz"] = json!(2500);
    let text = text::show("service", &state, NOW);
    assert!(
        text.contains(
            "\n  the plan holds on mains: efficiency class 0: no cap, class 1: 2500 MHz, class 2: \
             4000 MHz\n"
        ),
        "{text}"
    );
    assert!(text.contains("\n  a request may name: 1000 MHz to 2500 MHz, in steps of 100 MHz: "));
    // Applied over such a plan: the put-back names each class too.
    let mut applied = state_of("set_cpu_cap.response.json");
    applied["before_mhz"] = json!([0, 2500, 4000]);
    applied["mains_mhz"] = json!([2000, 2000, 2000]);
    let text = text::show("service", &applied, NOW);
    assert!(text.contains("\n  the plan holds on mains: 2000 MHz on every efficiency class\n"));
    assert!(text.contains(
        "\n  'gputuner cpu-cap clear' puts back: efficiency class 0: no cap, class 1: 2500 MHz, \
         class 2: 4000 MHz\n"
    ));
}

#[test]
fn classes_are_one_phrase_when_alike_and_na_when_unknown() {
    let all = Value::Null;
    assert_eq!(classes(&json!([0, 0, 0]), &all), "no cap on any efficiency class");
    assert_eq!(classes(&json!([2600, 2600, 2600]), &all), "2600 MHz on every efficiency class");
    assert_eq!(classes(&json!([3000, 0, 0]), &all), "efficiency class 0: 3000 MHz, class 1: no cap, class 2: no cap");
    assert_eq!(classes(&json!([3000, 0, 0]), &json!([])), "efficiency class 0: 3000 MHz, class 1: no cap, class 2: no cap");
    assert_eq!(classes(&Value::Null, &all), "n/a");
    assert_eq!(classes(&json!([]), &all), "n/a");
}

#[test]
fn a_class_windows_has_no_setting_for_is_not_on_this_windows_never_no_cap() {
    let two = json!([2]);
    assert_eq!(
        classes(&json!([3000, 3000, 0]), &two),
        "3000 MHz on every efficiency class this Windows has (class 2: not on this Windows)"
    );
    assert_eq!(
        classes(&json!([0, 0, 0]), &two),
        "no cap on any efficiency class this Windows has (class 2: not on this Windows)"
    );
    assert_eq!(
        classes(&json!([0, 2500, 0]), &two),
        "efficiency class 0: no cap, class 1: 2500 MHz, class 2: not on this Windows"
    );
    assert_eq!(
        classes(&json!([2000, 0, 0]), &json!([1, 2])),
        "2000 MHz on every efficiency class this Windows has (class 1: not on this Windows, class \
         2: not on this Windows)"
    );
    // The whole state, as the service sends it on such a Windows.
    let mut state = state_of("set_cpu_cap.response.json");
    state["mains_mhz"] = json!([3000, 3000, 0]);
    state["absent_classes"] = two;
    let text = text::show("service", &state, NOW);
    assert!(text.contains("the plan holds on mains: 3000 MHz on every efficiency class this Windows has (class 2: not on this Windows)\n"), "{text}");
    assert!(text.contains("puts back: no cap on any efficiency class this Windows has (class 2: not on this Windows)\n"), "{text}");
    assert!(!text.contains("class 2: no cap"), "{text}");
}

/// A state the service sends where the cap cannot be set.
fn unavailable(plan_read: bool) -> Value {
    let mut state = state_of("get_cpu_cap.response.json");
    state["status"] = json!("unavailable");
    state["reason"] = json!("the cap is not set in Safe Mode");
    if !plan_read {
        state["plan"] = Value::Null;
        state["mains_mhz"] = Value::Null;
    }
    state
}

#[test]
fn unavailable_says_why_and_nothing_about_a_range() {
    let text = text::show("service", &unavailable(true), NOW);
    let expected = format!(
        "{}  status: unavailable: the cap is not set in Safe Mode\n  power plan: {PLAN}\n  the plan \
         holds on mains: no cap on any efficiency class\n{}  last incident: none\n",
        heading("service"),
        groups("no limit", "no limit")
    );
    assert_eq!(text, expected);
    // A plan that could not be read is not shown at all.
    let text = text::show("service", &unavailable(false), NOW);
    let expected = format!(
        "{}  status: unavailable: the cap is not set in Safe Mode\n  last incident: none\n",
        heading("service")
    );
    assert_eq!(text, expected);
    assert!(!text.contains("request") && !text.contains("step"), "{text}");
}

#[test]
fn a_plan_that_holds_a_cap_below_the_floor_leaves_no_request() {
    let mut state = state_of("get_cpu_cap.response.json");
    state["mains_mhz"] = json!([800, 800, 800]);
    state["highest_mhz"] = json!(800);
    let text = text::show("service", &state, NOW);
    assert!(
        text.contains(
            "\n  a request may name: nothing: the power plan already holds 800 MHz on mains, below \
             the 1000 MHz that GPUTuner sets at the least, and GPUTuner only lowers what is there\n"
        ),
        "{text}"
    );
}

#[test]
fn the_in_process_engine_says_it_sets_no_cap() {
    let text = text::show("direct", &unavailable(true), NOW);
    assert!(text.starts_with(&format!("{}{DIRECT_NOTE}\n  status: ", heading("direct"))), "{text}");
    assert!(!text::show("service", &unavailable(true), NOW).contains(DIRECT_NOTE));
}

#[test]
fn what_the_cap_is_is_one_line() {
    assert!(!WHAT_IT_IS.contains('\n') && !WHAT_IT_IS.contains("  "));
    for part in ["processor's frequency", "on mains", "lowers what the CPU draws", "not a limit in watts"] {
        assert!(WHAT_IT_IS.contains(part), "{part:?}");
    }
    assert!(!DIRECT_NOTE.contains('\n') && !DIRECT_NOTE.contains("  "));
}

#[test]
fn a_status_this_build_does_not_know_is_shown_by_its_name() {
    let mut state = state_of("get_cpu_cap.response.json");
    state["status"] = json!("paused");
    let text = text::show("service", &state, NOW);
    assert!(text.contains("\n  status: paused\n  power plan: "), "{text}");
}

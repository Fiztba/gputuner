//! What `budget` prints, from each wire example in `schemas/`: nothing
//! stored, the budget off and on, the guard in each of its states, the
//! newest drain, what is missing, a file that could not be read and the
//! in-process engine. Five things, in short sentences. Pure: nothing here
//! reaches a service.

use gt_core::budget::{BudgetState, CalibrationStep};
use gt_core::guard::GuardStatus;

use super::text::{self, before_start, show, DIRECT_NOTE};
use crate::tune::tests::example;

/// The state of the wire example `name` (a response, or the event).
pub(crate) fn state_of(name: &str) -> BudgetState {
    let example = example(name);
    let raw = if name.ends_with(".event.json") {
        example["data"]["state"].clone()
    } else {
        example["result"]["state"].clone()
    };
    serde_json::from_value(raw).unwrap()
}

/// The examples' moments: 2025-11-10 16:03:20 UTC is 1_762_790_600.
const BEGAN: u64 = 1_762_790_600;

#[test]
fn nothing_stored_says_each_thing_missing_and_how_to_give_it() {
    let state = state_of("get_budget.response.json");
    assert_eq!(
        show("service", &state, BEGAN),
        "Adapter budget (source: service)\n\
         Budget: off.\n\
         Total: needs a rating and a reserve.\n\
         Rating: none. Set it: gputuner adapter set <watts>\n\
         Limit: the rating, once stored.\n\
         Reserve: none. Measure it: gputuner budget calibrate reserve, or gputuner budget reserve <watts>\n\
         Newest drain: none.\n\
         Missing: No adapter rating. No system reserve.\n"
    );
}

#[test]
fn the_budget_off_shows_the_measured_total_and_nothing_missing() {
    let state = state_of("budget.event.json");
    assert_eq!(
        show("service", &state, BEGAN + 300),
        "Adapter budget (source: service)\n\
         Budget: off.\n\
         Total: 42.2 W of 330.0 W. CPU 11.2 W, GPUs 0.0 W, reserve 31.0 W.\n\
         Rating: 330.0 W.\n\
         Limit: 330.0 W, the rating.\n\
         Reserve: 31.0 W, measured.\n\
         Newest drain: none.\n"
    );
}

#[test]
fn the_budget_on_and_watching_and_settling() {
    let state = state_of("set_budget_enabled.response.json");
    let shown = show("service", &state, BEGAN + 300);
    assert!(shown.starts_with("Adapter budget (source: service)\nBudget: on. Guard: watching.\n"), "{shown}");
    assert!(shown.contains("\nTotal: 173.6 W of 330.0 W. CPU 64.1 W, GPUs 78.5 W, reserve 31.0 W.\n"), "{shown}");
    let state = state_of("set_total_draw_limit.response.json");
    let shown = show("service", &state, BEGAN + 200);
    assert!(shown.contains("\nBudget: on. Guard: settling until 16:07 UTC.\n"), "{shown}");
    assert!(shown.contains("\nLimit: 300.0 W, your own.\n"), "{shown}");
    assert!(shown.contains("\nTotal: 173.6 W of 300.0 W."), "{shown}");
}

#[test]
fn a_hold_shows_the_groups_the_wait_and_when_it_rises() {
    let state = state_of("get_budget_holding.response.json");
    assert_eq!(state.guard.status, GuardStatus::Holding);
    assert_eq!(
        show("service", &state, BEGAN + 900),
        "Adapter budget (source: service)\n\
         Budget: on. Guard: holding: performance cores at 3300 MHz, efficiency cores at 2600 MHz. \
         Wait 120 s, rises at 16:17 UTC.\n\
         Total: 264.0 W of 330.0 W. CPU 58.0 W, GPUs 175.0 W, reserve 31.0 W.\n\
         Rating: 330.0 W.\n\
         Limit: 330.0 W, the rating.\n\
         Reserve: 31.0 W, measured.\n\
         Newest drain: a sag at 296.5 W, 2025-11-10 16:13:20 UTC (5 min ago).\n\
         Lowest hold: performance cores at 3300 MHz, efficiency cores at 2600 MHz.\n"
    );
}

#[test]
fn stepping_down_rising_and_cannot_watch_are_each_one_line() {
    let line = |name: &str| show("service", &state_of(name), BEGAN + 900).lines().nth(1).unwrap().to_owned();
    assert_eq!(
        line("get_budget_stepping_down.response.json"),
        "Budget: on. Guard: stepping down: performance cores at 4100 MHz, efficiency cores at 3400 MHz."
    );
    assert_eq!(
        line("get_budget_rising.response.json"),
        "Budget: on. Guard: rising: performance cores at 3600 MHz, efficiency cores at 2900 MHz."
    );
    assert_eq!(line("get_budget_cannot_watch.response.json"), "Budget: on. Guard: cannot watch. The machine runs on battery.");
    // A GPU whose draw is not read leaves the total not known.
    let shown = show("service", &state_of("get_budget_cannot_watch.response.json"), BEGAN);
    assert!(shown.contains("\nTotal: not known of 330.0 W. CPU 18.0 W, GPUs not read, reserve 31.0 W.\n"), "{shown}");
}

#[test]
fn the_newest_drain_says_its_sign_its_total_and_the_lowest_holds() {
    let state = state_of("get_budget_drain.response.json");
    let shown = show("service", &state, 1_762_791_900 + 120);
    assert!(
        shown.contains(
            "\nNewest drain: discharge on mains at 281.0 W, 2025-11-10 16:25:00 UTC (2 min ago).\n\
             Lowest hold: performance cores at 1000 MHz, efficiency cores at 1000 MHz.\n"
        ),
        "{shown}"
    );
    assert!(shown.contains("GPUs 175.0 W (pci-10de-2860-0100 at limit)"), "{shown}");
}

#[test]
fn a_calibration_under_way_shows_its_phase_and_the_seconds_left() {
    let state = state_of("start_calibration.response.json");
    let shown = show("service", &state, BEGAN + 20);
    assert!(shown.contains("\nCalibration: idle, 70 s left.\nNewest drain: none.\n"), "{shown}");
    assert!(show("service", &state, BEGAN + 200).contains("\nCalibration: idle, past its end time.\n"));
}

#[test]
fn a_gpu_counted_into_the_reserve_is_said_in_the_reserves_line() {
    let mut state = state_of("budget.event.json");
    state.reserve.as_mut().unwrap().gpu_uncounted = true;
    let shown = show("service", &state, BEGAN + 300);
    assert!(shown.contains("\nReserve: 31.0 W, measured. Too high: a GPU's draw is counted in.\n"), "{shown}");
}

#[test]
fn every_line_is_short() {
    for name in [
        "get_budget.response.json",
        "budget.event.json",
        "set_budget_enabled.response.json",
        "get_budget_holding.response.json",
        "get_budget_stepping_down.response.json",
        "get_budget_rising.response.json",
        "get_budget_cannot_watch.response.json",
        "get_budget_drain.response.json",
    ] {
        let shown = show("service", &state_of(name), BEGAN + 900);
        assert!(shown.lines().count() <= 8, "{name}:\n{shown}");
        for line in shown.lines() {
            assert!(line.len() <= 120, "{name}: {line}");
        }
    }
}

#[test]
fn the_in_process_engine_says_that_it_changes_nothing() {
    let state = state_of("get_budget.response.json");
    let shown = show("direct", &state, BEGAN);
    assert!(shown.starts_with(&format!("Adapter budget (source: direct)\n{DIRECT_NOTE}\nBudget: off.\n")), "{shown}");
    assert_eq!(DIRECT_NOTE, "The in-process engine changes nothing. Changes need the installed service.");
    assert!(!show("service", &state, BEGAN).contains(DIRECT_NOTE));
}

#[test]
fn before_a_start_the_reserve_says_what_it_does_and_what_to_do_first() {
    assert_eq!(
        before_start(CalibrationStep::Reserve, None),
        "Calibration of the system reserve. Nothing was started.\n\
         On battery, it reads the machine's draw beside the CPU and the GPUs.\n\
         45 s idle, then 45 s with every core busy. The higher figure is kept.\n\
         First: unplug the adapter. The battery needs 30 % or more.\n\
         Start: gputuner budget calibrate reserve --yes (Ctrl+C cancels)\n"
    );
}

#[test]
fn a_numbers_file_that_could_not_be_read_is_said_in_place_of_off() {
    let mut state = state_of("get_budget.response.json");
    state.adapter_rating_mw = Some(330_000);
    state.file_unread = Some("The budget's file cannot be read: it is held by another program".to_owned());
    assert_eq!(
        show("service", &state, BEGAN),
        "Adapter budget (source: service)\n\
         Budget: not known. The budget's file cannot be read: it is held by another program\n\
         It is read again every few seconds. Nothing is lost.\n\
         Rating: 330.0 W.\n"
    );
    // An older service sends no such field: shown as before.
    state.file_unread = None;
    assert!(show("service", &state, BEGAN).contains("Budget: off."));
}

#[test]
fn a_phase_and_its_seconds_left_are_said_in_words() {
    let state = state_of("start_calibration.response.json");
    let run = state.calibration.unwrap();
    assert_eq!(text::left(&run, BEGAN), "90 s left");
    assert_eq!(text::left(&run, BEGAN + 90), "past its end time");
    assert_eq!(text::step_words(CalibrationStep::Reserve), "the system reserve");
}

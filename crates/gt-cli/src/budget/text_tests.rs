//! What `budget` prints, from each wire example in `schemas/`: nothing
//! measured, a calibration under way, a cancelled one, an entered reserve,
//! and both numbers measured. Pure: nothing here reaches a service.

use gt_core::budget::{BudgetState, CalibrationStep, ReserveOrigin};

use super::text::{self, before_start, show, DIRECT_NOTE, WHAT_THEY_ARE_FOR};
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
fn nothing_measured_names_every_missing_number_and_the_command_that_gives_it() {
    let state = state_of("get_budget.response.json");
    let shown = show("service", &state, BEGAN);
    let expected = format!(
        "GPUTuner adapter power budget (source: service)\n\
         {WHAT_THEY_ARE_FOR}\n  \
         budget: off (to switch it on: gputuner budget on; it needs the adapter rating, a system \
         reserve, the CPU's curve and an energy meter)\n  \
         adapter rating: not stored (store it with: gputuner adapter set <watts>)\n  \
         total draw limit: not known until the adapter rating is stored\n  \
         system reserve: not stored\n  \
         CPU minimum: not measured\n  \
         CPU's curve: not measured (measure it on mains with: gputuner budget calibrate \
         cpu-minimum)\n  \
         allowance for the CPU and the GPUs: not known until the adapter rating and the system \
         reserve are stored\n  \
         clamp: off: the budget is switched off and holds nothing down\n  \
         still missing:\n    \
         the adapter rating: store the watts on the adapter's label with 'gputuner adapter set \
         <watts>'\n    \
         the system reserve: measure it on battery with 'gputuner budget calibrate reserve', or \
         enter it with 'gputuner budget reserve <watts>'\n    \
         the CPU's curve: measure it on mains with 'gputuner budget calibrate cpu-minimum' (its \
         first point is the CPU minimum)\n  \
         calibration under way: none\n  \
         newest calibration: none has run\n"
    );
    assert_eq!(shown, expected);
    // What the numbers are for, in one line, and that nothing is limited.
    assert!(WHAT_THEY_ARE_FOR.contains("within what the power adapter gives"));
    assert!(WHAT_THEY_ARE_FOR.contains("the battery does not drain while it is plugged in"));
    assert!(WHAT_THEY_ARE_FOR.ends_with("nothing is limited by them yet."));
}

#[test]
fn a_calibration_under_way_shows_its_step_its_phase_and_the_seconds_left() {
    let state = state_of("start_calibration.response.json");
    let shown = show("service", &state, BEGAN + 20);
    assert!(shown.contains("\n  adapter rating: 330.0 W\n"), "{shown}");
    assert!(
        shown.contains(
            "\n  calibration under way: the system reserve, with the machine idle, 70 s left \
             (began 2025-11-10 16:03:20 UTC, ends 2025-11-10 16:04:50 UTC)\n    to cancel it: \
             gputuner budget cancel\n"
        ),
        "{shown}"
    );
    // The adapter rating is stored, so it is not missing.
    assert!(!shown.contains("the adapter rating: store"), "{shown}");
    // Past its end time, no seconds are made up.
    let late = show("service", &state, BEGAN + 95);
    assert!(late.contains("with the machine idle, its end time has passed (began"), "{late}");
}

#[test]
fn a_cancelled_calibration_says_how_it_ended_in_the_services_sentence() {
    let state = state_of("cancel_calibration.response.json");
    let shown = show("service", &state, BEGAN + 80);
    assert!(
        shown.ends_with(
            "  calibration under way: none\n  newest calibration: the system reserve, ended \
             2025-11-10 16:03:40 UTC (1 min ago); nothing was stored\n    the calibration of the \
             system reserve was cancelled after 20 s; nothing was stored\n"
        ),
        "{shown}"
    );
}

#[test]
fn an_entered_reserve_says_so() {
    let state = state_of("set_system_reserve.response.json");
    assert_eq!(state.reserve.unwrap().origin, ReserveOrigin::Entered);
    let shown = show("service", &state, BEGAN + 160);
    assert!(
        shown.contains(
            "\n  system reserve: 35.0 W, entered by hand 2025-11-10 16:05:00 UTC (1 min ago)\n  \
             CPU minimum: not measured\n"
        ),
        "{shown}"
    );
    assert!(!shown.contains("the system reserve: measure it"), "{shown}");
    assert!(shown.contains("the CPU's curve: measure it on mains"), "{shown}");
    // An entered reserve that replaced a measured one keeps its two figures.
    let mut state = state;
    let reserve = state.reserve.as_mut().unwrap();
    (reserve.idle_mw, reserve.loaded_mw) = (Some(24_000), Some(31_000));
    let shown = show("service", &state, BEGAN + 160);
    assert!(
        shown.contains(
            "entered by hand 2025-11-10 16:05:00 UTC (1 min ago)\n    the calibration before it \
             measured 24.0 W with the machine idle and 31.0 W with every core busy\n"
        ),
        "{shown}"
    );
}

#[test]
fn both_numbers_measured_show_their_figures_and_nothing_is_missing() {
    let state = state_of("budget.event.json");
    let shown = show("service", &state, BEGAN + 300);
    let expected = format!(
        "GPUTuner adapter power budget (source: service)\n\
         {WHAT_THEY_ARE_FOR}\n  \
         budget: off (to switch it on: gputuner budget on; it needs the adapter rating, a system \
         reserve, the CPU's curve and an energy meter)\n  \
         adapter rating: 330.0 W\n  \
         total draw limit: 330.0 W, the adapter's rating (a lower one: gputuner budget limit \
         <watts>)\n  \
         limit in use: 285.0 W, learned by the drain guard on 2025-11-10 16:09:45 UTC while the \
         CPU and the GPUs drew 263.0 W: the battery's voltage sagged under load twice within ten \
         minutes; to forget it: gputuner budget forget\n    \
         the adapter's rating of 330.0 W is higher and does not count while the learned limit \
         stands\n  \
         system reserve: 31.0 W, measured 2025-11-10 16:06:30 UTC (1 min ago)\n    \
         24.0 W with the machine idle and 31.0 W with every core busy; the higher of the two is \
         used\n  \
         CPU minimum: 26.0 W with every core busy and the cap at 1000 MHz, measured 2025-11-10 \
         16:01:40 UTC (6 min ago)\n    \
         without the cap: 153.0 W\n  \
         CPU's curve (the package's draw with every core busy at each cap): 1000 MHz 26.0 W, \
         1500 MHz 34.0 W, 2000 MHz 47.0 W, 2500 MHz 66.0 W, 3000 MHz 87.0 W, 3500 MHz 120.0 W, \
         4000 MHz 152.0 W, 4500 MHz 153.0 W; measured 2025-11-10 16:01:40 UTC (6 min ago); the \
         first of them is the CPU minimum\n  \
         allowance for the CPU and the GPUs: 254.0 W (285.0 W, the limit the drain guard learned, \
         less the reserve of 31.0 W)\n  \
         CPU's share: 79.0 W: the allowance of 254.0 W less 175.0 W, the highest limit the GPUs \
         can be given\n    \
         while the budget is on, the CPU is held to it whether or not the GPU is busy, because \
         the adapter is lost within seconds of being passed\n  \
         standing cap once the budget is on: 2400 MHz, which the curve puts at 62.2 W with every \
         core busy, read as 71.5 W with the margin of 15 %\n  \
         clamp: off: the budget is switched off and holds nothing down\n  \
         sustained limit that would fit beside the GPUs' limits in force: 79.0 W (the allowance \
         less those limits)\n    \
         GPUTuner does not set that limit: the manufacturer's program does, where the machine has \
         one\n  \
         drain guard: off, as the budget is: it watches the battery only while the budget is on\n  \
         newest sag: 2025-11-10 16:09:45 UTC: the battery's voltage fell as far as 0.207 V under \
         its resting value of 16.185 V while the CPU and the GPUs drew 263.0 W; the guard lowered \
         the cap to 3000 MHz; it ended 2025-11-10 16:10:41 UTC\n  \
         newest proof not learned from: 2025-11-10 13:06:40 UTC (3 h 1 min ago), while the CPU \
         and the GPUs drew 61.0 W: the battery was discharging on mains; at so low a draw that \
         points to a weak charger or the firmware's own doing, not to the limit, so nothing was \
         learned\n  \
         still missing: nothing\n  \
         calibration under way: none\n  \
         newest calibration: the system reserve, ended 2025-11-10 16:06:30 UTC (1 min ago); a \
         number was stored\n    \
         the system reserve is 31.0 W: 24.0 W with the machine idle and 31.0 W with every core \
         busy, and the higher of the two is stored\n"
    );
    assert_eq!(shown, expected);
}

#[test]
fn a_gpu_counted_into_the_reserve_is_noted() {
    let mut state = state_of("budget.event.json");
    state.reserve.as_mut().unwrap().gpu_uncounted = true;
    let shown = show("service", &state, BEGAN + 300);
    assert!(
        shown.contains(
            "the higher of the two is used\n    a GPU's draw could not be read during the \
             calibration, so it is counted into the reserve, which is therefore higher than it \
             is\n"
        ),
        "{shown}"
    );
}

#[test]
fn the_in_process_engine_says_that_it_stores_nothing() {
    let state = state_of("get_budget.response.json");
    let shown = show("direct", &state, BEGAN);
    assert!(
        shown.starts_with(&format!(
            "GPUTuner adapter power budget (source: direct)\n{WHAT_THEY_ARE_FOR}\n{DIRECT_NOTE}\n"
        )),
        "{shown}"
    );
    assert!(DIRECT_NOTE.contains("needs the installed GPUTuner service"));
    assert!(!show("service", &state, BEGAN).contains(DIRECT_NOTE));
}

#[test]
fn before_a_start_each_step_says_what_it_does_and_what_to_do_first() {
    let cpu = before_start(CalibrationStep::CpuMinimum, None);
    for part in [
        "Calibration of the CPU's curve: nothing was started.\n",
        "on mains, the service first sets the cap on the processor's frequency to its floor",
        "keeps every core busy and raises the cap step by step",
        "The machine is slow at first and the fans rise.",
        "Then the load is stopped and the cap taken away again.",
        "Measure it in the state in which this machine draws the most",
        "never sets its cap above the point where the curve stopped rising",
        "plug the power adapter in",
        "gputuner cpu-cap clear",
        "To start it: gputuner budget calibrate cpu-minimum --yes",
        "Ctrl+C cancels it",
    ] {
        assert!(cpu.contains(part), "{part:?} missing from:\n{cpu}");
    }
    let reserve = before_start(CalibrationStep::Reserve, None);
    for part in [
        "Calibration of the system reserve: nothing was started.\n",
        "about 45 s with the machine idle and then about 45 s with every core busy",
        "about a minute and a half",
        "The higher of the two figures is stored.",
        "unplug the power adapter; set the screen as you use it; leave the machine alone",
        "at least 30 %",
        "Plug the adapter in again afterwards.",
        "To start it: gputuner budget calibrate reserve --yes",
    ] {
        assert!(reserve.contains(part), "{part:?} missing from:\n{reserve}");
    }
}

#[test]
fn a_numbers_file_that_could_not_be_read_is_said_in_place_of_off_and_not_stored() {
    let mut state = state_of("get_budget.response.json");
    state.adapter_rating_mw = Some(330_000);
    state.file_unread =
        Some("the budget's numbers' file, budget.json, could not be read: it is held by another program".to_owned());
    let shown = show("service", &state, BEGAN);
    let expected = format!(
        "GPUTuner adapter power budget (source: service)\n\
         {WHAT_THEY_ARE_FOR}\n  \
         budget: not known, because the budget's numbers' file, budget.json, could not be read: it \
         is held by another program; the numbers stored in the file are not lost, and the file is \
         read again by itself every few seconds; until then nothing can be switched, entered or measured, so do \
         not enter or measure them again\n  \
         adapter rating: 330.0 W\n"
    );
    assert_eq!(shown, expected);
    assert!(!shown.contains("not stored") && !shown.contains("budget: off"), "{shown}");
    // An older service sends no such field: shown as before.
    state.file_unread = None;
    assert!(show("service", &state, BEGAN).contains("budget: off"));
}

#[test]
fn a_phase_and_its_seconds_left_are_said_in_words() {
    let state = state_of("start_calibration.response.json");
    let run = state.calibration.unwrap();
    assert_eq!(text::left(&run, BEGAN), "90 s left");
    assert_eq!(text::left(&run, BEGAN + 90), "its end time has passed");
    assert_eq!(text::step_words(CalibrationStep::CpuMinimum), "the CPU's curve");
}

//! The standing cap on the command line (`docs/ARCHITECTURE.md`, "The clamp,
//! second design: a standing cap"): the CPU's curve, the CPU's share with
//! its arithmetic and the standing cap, from the wire examples and from
//! states built for no curve, no cap needed, the floor with the share not
//! met, a cap trimmed below the standing one and a GPU's highest limit not
//! known; the calibration's new words, its other name and its watch point
//! by point; and `budget on` refused for a missing curve. Nothing here
//! reaches a service, a power plan or any hardware.

use gt_core::budget::{ClampStatus, CurvePoint};

use super::standing_text::WHY_HELD;
use super::text::{before_start, show};
use super::text_tests::state_of as typed_state;
use super::watch_tests::{under_way, Reply, Script, TestWorld, BEGAN};
use super::*;
use crate::tune::tests::{example, Answer, Fake};

/// The budget switched on and holding, as `set_budget_enabled` answers.
const ON_EXAMPLE: &str = "set_budget_enabled.response.json";

fn shown(state: &BudgetState) -> String {
    show("service", state, BEGAN + 300)
}

/// The line of `shown` that starts with `start`, without its indent.
fn line<'a>(shown: &'a str, start: &str) -> &'a str {
    shown
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no line {start:?} in:\n{shown}"))
}

fn has_line(shown: &str, start: &str) -> bool {
    shown.lines().map(str::trim_start).any(|line| line.starts_with(start))
}

/// The curve of the contract's development laptop.
fn laptop_curve() -> Vec<CurvePoint> {
    [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)]
        .into_iter()
        .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
        .collect()
}

/// The contract's example: a 330 W adapter, a reserve of 27.8 W, a GPU whose
/// highest limit is 175 W, the laptop's curve and the standing cap of
/// 3300 MHz the rule gives for a share of 127.2 W, with its margin.
fn laptop() -> BudgetState {
    let mut state = typed_state(ON_EXAMPLE);
    state.reserve.as_mut().unwrap().mw = 27_800;
    state.cpu_curve = laptop_curve();
    let clamp = &mut state.clamp;
    clamp.allowance_mw = Some(302_200);
    clamp.gpu_limits_mw = Some(175_000);
    clamp.cpu_share_mw = Some(127_200);
    clamp.fitting_sustained_mw = Some(127_200);
    clamp.standing_cap_mhz = Some(3_300);
    clamp.cap_mhz = Some(3_300);
    state
}

#[test]
fn the_wire_example_shows_the_curve_the_share_and_the_standing_cap() {
    let shown = shown(&typed_state(ON_EXAMPLE));
    let expected = "\n  CPU minimum: 26.0 W with every core busy and the cap at 1000 MHz, measured \
                    2025-11-10 16:01:40 UTC (6 min ago)\n    \
                    without the cap: 153.0 W\n  \
                    CPU's curve (the package's draw with every core busy at each cap): 1000 MHz \
                    26.0 W, 1500 MHz 34.0 W, 2000 MHz 47.0 W, 2500 MHz 66.0 W, 3000 MHz 87.0 W, \
                    3500 MHz 120.0 W, 4000 MHz 152.0 W, 4500 MHz 153.0 W; measured 2025-11-10 \
                    16:01:40 UTC (6 min ago); the first of them is the CPU minimum\n  \
                    allowance for the CPU and the GPUs: 299.0 W (330.0 W less the reserve of 31.0 \
                    W)\n  \
                    CPU's share: 124.0 W: the allowance of 299.0 W less 175.0 W, the highest limit \
                    the GPUs can be given\n    \
                    the CPU is held to it whether or not the GPU is busy, because the adapter is \
                    lost within seconds of being passed\n  \
                    standing cap: 3200 MHz, which the curve puts at 100.2 W with every core busy, \
                    read as 115.2 W with the margin of 15 %\n  \
                    clamp: on, and holding";
    assert!(shown.contains(expected), "{shown}");
    // The cap it holds is the standing one: said as before.
    assert_eq!(line(&shown, "cap it holds"), "cap it holds: 3200 MHz on mains");
    // The share's sentence is said once.
    assert_eq!(shown.matches(WHY_HELD).count(), 1, "{shown}");
}

#[test]
fn the_contracts_example_reads_as_the_brief_says_it() {
    let shown = shown(&laptop());
    assert_eq!(
        line(&shown, "CPU's share"),
        "CPU's share: 127.2 W: the allowance of 302.2 W less 175.0 W, the highest limit the GPUs \
         can be given"
    );
    assert_eq!(
        line(&shown, "standing cap"),
        "standing cap: 3300 MHz, which the curve puts at 106.5 W with every core busy, read as \
         122.5 W with the margin of 15 %"
    );
    assert_eq!(
        line(&shown, "CPU's curve"),
        "CPU's curve (the package's draw with every core busy at each cap): 1000 MHz 26.0 W, 1500 \
         MHz 34.0 W, 2000 MHz 47.0 W, 3000 MHz 87.0 W, 4000 MHz 152.0 W; measured 2025-11-10 \
         16:01:40 UTC (6 min ago); the first of them is the CPU minimum"
    );
}

#[test]
fn a_curve_out_of_order_is_said_in_rising_order_and_an_unknown_time_is_said_so() {
    let mut state = laptop();
    state.cpu_curve.reverse();
    state.cpu_minimum = None;
    let shown = shown(&state);
    assert!(
        line(&shown, "CPU's curve").contains(
            "1000 MHz 26.0 W, 1500 MHz 34.0 W, 2000 MHz 47.0 W, 3000 MHz 87.0 W, 4000 MHz 152.0 W; \
             when it was measured is not given; the first of them is the CPU minimum"
        ),
        "{shown}"
    );
    assert_eq!(line(&shown, "standing cap"), line(&self::shown(&laptop()), "standing cap"));
}

#[test]
fn no_curve_says_it_is_not_measured_with_the_command_and_holds_no_standing_cap() {
    let mut state = laptop();
    state.cpu_curve.clear();
    (state.clamp.standing_cap_mhz, state.clamp.cap_mhz) = (None, None);
    state.clamp.status = ClampStatus::Idle;
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "CPU's curve"),
        "CPU's curve: not measured (measure it on mains with: gputuner budget calibrate \
         cpu-minimum)"
    );
    assert_eq!(
        line(&shown, "standing cap"),
        "standing cap: none: the CPU's curve is not measured (gputuner budget calibrate cpu-minimum)"
    );
    assert!(
        shown.contains(
            "\n  still missing:\n    the CPU's curve: measure it on mains with 'gputuner budget \
             calibrate cpu-minimum' (its first point is the CPU minimum)\n"
        ),
        "{shown}"
    );
    // A CPU minimum from before the curve does not stand in for it.
    assert!(state.cpu_minimum.is_some());
}

#[test]
fn a_share_the_curve_never_reaches_is_held_where_the_curve_stops_rising() {
    let mut state = laptop();
    state.clamp.cpu_share_mw = Some(200_000);
    state.clamp.gpu_limits_mw = Some(102_200);
    (state.clamp.standing_cap_mhz, state.clamp.cap_mhz) = (Some(4_000), Some(4_000));
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "standing cap"),
        "standing cap: 4000 MHz, where the curve stops rising, at 152.0 W with every core busy, \
         read as 174.8 W with the margin of 15 %"
    );
    assert!(
        shown.contains(
            "\n    that is within the share; the cap stands all the same, because the machine \
             may draw more in another state than the one the curve was measured in\n"
        ),
        "{shown}"
    );
    // A service that holds none says so plainly.
    (state.clamp.standing_cap_mhz, state.clamp.cap_mhz) = (None, None);
    state.clamp.status = ClampStatus::Idle;
    assert_eq!(
        line(&self::shown(&state), "standing cap"),
        "standing cap: none (the service holds none)"
    );
}

#[test]
fn the_floor_says_by_how_much_the_share_cannot_be_met() {
    let mut state = laptop();
    state.clamp.cpu_share_mw = Some(20_000);
    state.clamp.gpu_limits_mw = Some(282_200);
    (state.clamp.standing_cap_mhz, state.clamp.cap_mhz) = (Some(1_000), Some(1_000));
    state.clamp.status = ClampStatus::AtFloor;
    state.clamp.over_by_mw = Some(7_500);
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "standing cap"),
        "standing cap: 1000 MHz, the floor, where the curve puts the CPU at 26.0 W with every core \
         busy, read as 29.9 W with the margin of 15 %: the share cannot be met, by 9.9 W"
    );
    // The clamp's own sentence still gives the measured figure.
    assert!(line(&shown, "clamp:").contains("over the allowance by 7.5 W"), "{shown}");
    // A floor that only just meets the share.
    state.clamp.cpu_share_mw = Some(31_000);
    assert_eq!(
        line(&self::shown(&state), "standing cap"),
        "standing cap: 1000 MHz, the floor, where the curve puts the CPU at 26.0 W with every core \
         busy, read as 29.9 W with the margin of 15 %: the share is only just met"
    );
}

#[test]
fn a_cap_trimmed_below_the_standing_one_says_both() {
    let mut state = laptop();
    state.clamp.cap_mhz = Some(3_000);
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "cap it holds"),
        "cap it holds: 3000 MHz on mains, trimmed below the standing cap of 3300 MHz because the \
         draw went over the allowance all the same"
    );
    assert!(line(&shown, "standing cap").starts_with("standing cap: 3300 MHz,"), "{shown}");
}

#[test]
fn a_gpus_highest_limit_not_known_leaves_the_share_unknown() {
    let mut state = laptop();
    state.clamp.gpu_limits_mw = None;
    state.clamp.cpu_share_mw = None;
    state.clamp.standing_cap_mhz = None;
    state.clamp.status = ClampStatus::Unavailable;
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "CPU's share"),
        "CPU's share: not known: the highest limit a GPU can be given is not known"
    );
    assert_eq!(line(&shown, "standing cap"), "standing cap: none: the CPU's share is not known");
    assert!(!shown.contains(WHY_HELD), "{shown}");
    // Limits that take the whole allowance.
    let mut state = laptop();
    state.clamp.gpu_limits_mw = Some(310_000);
    state.clamp.cpu_share_mw = None;
    assert_eq!(
        line(&self::shown(&state), "CPU's share"),
        "CPU's share: none: 310.0 W, the highest limit the GPUs can be given, takes the whole \
         allowance of 302.2 W"
    );
}

#[test]
fn while_the_budget_is_off_the_share_is_what_would_hold_and_none_is_made_up() {
    // Without a reserve the service gives no figure, and none is made up.
    let shown_bare = shown(&typed_state("get_budget.response.json"));
    assert!(!has_line(&shown_bare, "CPU's share"), "{shown_bare}");
    assert!(!has_line(&shown_bare, "standing cap"), "{shown_bare}");
    assert!(has_line(&shown_bare, "CPU's curve"), "{shown_bare}");
    // With every number stored it says what would hold, and says that it
    // would, not that it does.
    let shown_ready = shown(&typed_state("budget.event.json"));
    assert!(has_line(&shown_ready, "CPU's share"), "{shown_ready}");
    assert_eq!(
        line(&shown_ready, "standing cap once the budget is on"),
        "standing cap once the budget is on: 2400 MHz, which the curve puts at 62.2 W with every \
         core busy, read as 71.5 W with the margin of 15 %"
    );
    assert!(!shown_ready.contains("\n  standing cap: "), "{shown_ready}");
    // A share the service gave while off is said as what holds once it is on.
    let mut state = laptop();
    state.enabled = false;
    let shown = shown(&state);
    assert!(shown.contains(&format!("\n    while the budget is on, {WHY_HELD}\n")), "{shown}");
}

#[test]
fn the_calibration_says_that_it_measures_the_curve_and_what_to_do_first() {
    let cpu = before_start(CalibrationStep::CpuMinimum, None);
    for part in [
        "Calibration of the CPU's curve: nothing was started.\n",
        "the service first sets the cap on the processor's frequency to its floor",
        "keeps every core busy and raises the cap step by step, 500 MHz at a time",
        "until the cap no longer holds the CPU down or the machine comes near what the adapter gives",
        "(the CPU and the GPUs together no closer to the allowance than 5 % of the total draw limit)",
        "up to about three minutes",
        "The machine is slow at first and the fans rise.",
        "the first of them, at the floor, is the CPU minimum",
        "plug the power adapter in",
        "Close every game and every program that uses the GPU: the calibration is refused while \
         the GPU is busy.",
        "gputuner cpu-cap clear",
        "To start it: gputuner budget calibrate cpu-minimum --yes (or gputuner budget calibrate \
         curve --yes, the same step;",
        "Ctrl+C cancels it",
    ] {
        assert!(cpu.contains(part), "{part:?} missing from:\n{cpu}");
    }
    assert!(!cpu.contains("20 s"), "{cpu}");
    // With a state, the headroom for its limit in use: two bands, 15 W at
    // 300 W and 3.2 W at 65 W.
    let mut state = laptop();
    state.limit_in_use_mw = Some(300_000);
    let at_300 = before_start(CalibrationStep::CpuMinimum, Some(&state));
    let said = "(the CPU and the GPUs together no closer to the allowance than 15.0 W, which is 5 % of \
                the total draw limit in use of 300.0 W)";
    assert!(at_300.contains(said), "{at_300}");
    state.limit_in_use_mw = Some(65_000);
    let at_65 = before_start(CalibrationStep::CpuMinimum, Some(&state));
    assert!(
        at_65.contains(
            "no closer to the allowance than 3.2 W, which is 5 % of the total draw limit in use of 65.0 W"
        ),
        "{at_65}"
    );
    // A state with no limit in use: the rule in words, as without one.
    let mut none = typed_state("get_budget.response.json");
    none.limit_in_use_mw = None;
    none.adapter_rating_mw = None;
    none.total_draw_limit_mw = None;
    assert_eq!(before_start(CalibrationStep::CpuMinimum, Some(&none)), cpu);
}

#[test]
fn curve_is_another_name_for_the_same_step_with_and_without_yes() {
    assert_eq!(
        parse(&["calibrate", "curve"], false).unwrap(),
        Action::Calibrate { step: CalibrationStep::CpuMinimum, yes: false }
    );
    assert_eq!(
        parse(&["calibrate", "curve"], true).unwrap(),
        Action::Calibrate { step: CalibrationStep::CpuMinimum, yes: true }
    );
    let too_many = parse(&["calibrate", "curve", "now"], false).unwrap_err().to_string();
    assert!(too_many.contains("too many arguments for 'budget calibrate curve'"), "{too_many}");
    // Without --yes it says the same as cpu-minimum and sends nothing.
    let mut fake = Fake::service();
    let action = parse(&["calibrate", "curve"], false).unwrap();
    let printed = run_in(&mut fake, action, false, &mut TestWorld(Script::new())).unwrap();
    assert!(fake.calls.is_empty());
    assert_eq!(printed, before_start(CalibrationStep::CpuMinimum, None));
    // With --yes it starts the step the wire calls cpu_minimum.
    let script = Script::new();
    let done = super::watch_tests::ended("cpu_minimum", true, "the curve is stored", BEGAN);
    script.0.borrow_mut().start = Some(Reply::State(done));
    let action = parse(&["calibrate", "curve"], true).unwrap();
    let mut source = script.clone();
    run_in(&mut source, action, false, &mut TestWorld(script.clone())).unwrap();
    assert_eq!(script.0.borrow().calls[0].1, json!({ "step": "cpu_minimum" }));
}

/// A curve calibration under way from `BEGAN` to `BEGAN + ends`, with
/// `curve` as the state's curve.
fn curve_run(ends: u64, curve: &[(u32, u32)]) -> Value {
    let mut state = under_way("cpu_minimum", "loaded", BEGAN + ends);
    state["cpu_curve"] =
        json!(curve.iter().map(|(cap, mw)| json!({ "cap_mhz": cap, "mw": mw })).collect::<Vec<_>>());
    state
}

#[test]
fn a_watch_says_the_seconds_left_at_each_point_when_the_state_names_none() {
    let script = Script::new();
    {
        let mut shared = script.0.borrow_mut();
        shared.start = Some(Reply::State(curve_run(30, &[])));
        for _ in 0..29 {
            shared.budgets.push_back(Reply::State(curve_run(30, &[])));
        }
        let done = super::watch_tests::ended("cpu_minimum", true, "the curve is stored", BEGAN + 30);
        shared.budgets.push_back(Reply::State(done));
    }
    script.run(CalibrationStep::CpuMinimum, false).unwrap();
    let notes = &script.0.borrow().notes;
    assert_eq!(
        notes[1..],
        [
            "calibration of the CPU's curve: with every core busy, 30 s left",
            "calibration of the CPU's curve: with every core busy, 22 s left",
            "calibration of the CPU's curve: with every core busy, 16 s left",
            "calibration of the CPU's curve: with every core busy, 10 s left",
            "calibration of the CPU's curve: with every core busy, 4 s left",
        ]
    );
}

#[test]
fn a_watch_says_each_point_the_state_names() {
    let script = Script::new();
    {
        let mut shared = script.0.borrow_mut();
        shared.start = Some(Reply::State(curve_run(30, &[])));
        let looks: [&[(u32, u32)]; 4] = [
            &[],
            &[(1_000, 26_000)],
            &[(1_000, 26_000)],
            &[(1_000, 26_000), (1_500, 34_000), (2_000, 47_000)],
        ];
        for curve in looks {
            for _ in 0..7 {
                shared.budgets.push_back(Reply::State(curve_run(30, curve)));
            }
        }
        let done = super::watch_tests::ended("cpu_minimum", true, "the curve is stored", BEGAN + 30);
        shared.budgets.push_back(Reply::State(done));
    }
    script.run(CalibrationStep::CpuMinimum, false).unwrap();
    let notes = &script.0.borrow().notes;
    assert_eq!(
        notes[1..],
        [
            "calibration of the CPU's curve: with every core busy, 30 s left",
            "calibration of the CPU's curve: 1000 MHz 26.0 W with every core busy, 22 s left",
            "calibration of the CPU's curve: 1500 MHz 34.0 W with every core busy, 8 s left",
            "calibration of the CPU's curve: 2000 MHz 47.0 W with every core busy, 8 s left",
        ]
    );
    // The reserve's calibration has no points: its watch is as before.
    assert!(notes.iter().all(|note| !note.contains("system reserve")));
}

#[test]
fn budget_on_refused_for_the_missing_curve_names_the_command_that_measures_it() {
    let sentence = "the CPU's curve is not measured: measure it on mains with the calibration, \
                    then switch the budget on";
    let mut fake = Fake::service();
    fake.refuse(Method::SetBudgetEnabled, "not_available", sentence);
    let refused = run_in(&mut fake, Action::Enable(true), false, &mut TestWorld(Script::new()))
        .unwrap_err();
    assert!(matches!(refused, CliError::Refused(_)), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        format!(
            "{sentence}\nTo measure the CPU's curve: gputuner budget calibrate cpu-minimum (on \
             mains, with every game and program that uses the GPU closed; without --yes it says \
             what it does first)"
        )
    );
    assert_eq!(crate::failure_code(&refused), 1);
    // Every other refusal is the service's sentence alone, as before.
    let other = "no system reserve is stored: measure it on battery with the calibration, or \
                 enter it, then switch the budget on";
    let mut fake = Fake::service();
    fake.refuse(Method::SetBudgetEnabled, "not_available", other);
    let refused = run_in(&mut fake, Action::Enable(true), false, &mut TestWorld(Script::new()))
        .unwrap_err();
    assert_eq!(refused.to_string(), other);
    // A sentence that names the command already gets nothing added.
    let named = "the CPU's curve is not measured: gputuner budget calibrate cpu-minimum";
    assert_eq!(explain_switch(CliError::Refused(named.into())).to_string(), named);
}

#[test]
fn json_carries_the_new_fields_as_the_service_sent_them() {
    let mut fake = Fake::service();
    let result = example(ON_EXAMPLE)["result"].clone();
    fake.answer(Method::GetBudget, Answer::Result(result.clone()));
    let printed = run_in(&mut fake, Action::Show, true, &mut TestWorld(Script::new())).unwrap();
    let printed: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(printed["state"]["cpu_curve"], result["state"]["cpu_curve"]);
    assert_eq!(printed["state"]["clamp"]["cpu_share_mw"], 124_000);
    assert_eq!(printed["state"]["clamp"]["gpu_limits_mw"], 175_000);
    assert_eq!(printed["state"]["clamp"]["standing_cap_mhz"], 3_200);
    // A state from a service that knows no curve is said to come from an
    // older service.
    let mut older = result["state"].clone();
    older.as_object_mut().unwrap().remove("cpu_curve");
    let text = state_of(&json!({ "state": older })).unwrap_err().to_string();
    assert!(text.contains("older version than this program"), "{text}");
}

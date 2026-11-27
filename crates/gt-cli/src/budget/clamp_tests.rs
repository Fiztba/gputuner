//! The clamp on the command line: what `budget` says of it for each status
//! (from the wire examples and from states built for the statuses they do
//! not have), the allowance's arithmetic, the fitting sustained limit, and
//! the forms `budget on`, `budget off`, `budget limit <watts>` and `budget
//! limit clear` against a fake source: what is sent, the text, `--json`,
//! each refusal in its words. Nothing here reaches a service, a power plan
//! or any hardware.

use gt_core::budget::{ClampState, ClampStatus, FittingNone};

use super::clamp_text::{self, status_sentence, NOT_SET_HERE};
use super::text::{show, WHAT_THEY_ARE_FOR, WHAT_THEY_DO};
use super::text_tests::state_of as typed_state;
use super::watch_tests::{Script, TestWorld, BEGAN};
use super::*;
use crate::tune::tests::{example, Answer, Fake};

/// The budget switched on and holding, as `set_budget_enabled` answers.
const ON_EXAMPLE: &str = "set_budget_enabled.response.json";
/// The same with a total draw limit of the user's own.
const LIMIT_EXAMPLE: &str = "set_total_draw_limit.response.json";

/// The example's state, with the clamp's status and figures replaced.
fn with_clamp(status: ClampStatus, change: impl FnOnce(&mut ClampState)) -> BudgetState {
    let mut state = typed_state(ON_EXAMPLE);
    state.clamp.status = status;
    change(&mut state.clamp);
    state
}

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

#[test]
fn the_holding_example_shows_every_line_of_the_clamp() {
    let state = typed_state(ON_EXAMPLE);
    let expected = format!(
        "GPUTuner adapter power budget (source: service)\n\
         {WHAT_THEY_DO}\n  \
         budget: on (to switch it off: gputuner budget off)\n  \
         adapter rating: 330.0 W\n  \
         total draw limit: 330.0 W, the adapter's rating (a lower one: gputuner budget limit \
         <watts>)\n  \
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
         allowance for the CPU and the GPUs: 299.0 W (330.0 W less the reserve of 31.0 W)\n  \
         CPU's share: 124.0 W: the allowance of 299.0 W less 175.0 W, the highest limit the GPUs \
         can be given\n    \
         the CPU is held to it whether or not the GPU is busy, because the adapter is lost within \
         seconds of being passed\n  \
         standing cap: 3200 MHz, which the curve puts at 100.2 W with every core busy, read as \
         115.2 W with the margin of 15 %\n  \
         clamp: on, and holding the CPU down with a cap on the processor's frequency; the CPU's \
         share is kept approximately\n  \
         draws it steers by (each the average of the last 3 readings): CPU package 118.0 W, GPUs \
         172.0 W, together 290.0 W\n  \
         cap it holds: 3200 MHz on mains\n  \
         highest CPU package draw seen with the cap at its floor: 26.4 W\n  \
         sustained limit that would fit beside the GPUs' limits in force: 124.0 W (the allowance \
         less those limits)\n    \
         {NOT_SET_HERE}\n  \
         drain guard: settling: the machine came onto mains, or a limit was learned or forgotten, \
         so for a minute the guard gathers the battery's resting voltage and judges nothing, until \
         2025-11-10 16:07:40 UTC\n  \
         still missing: nothing\n  \
         calibration under way: none\n  \
         newest calibration: the system reserve, ended 2025-11-10 16:06:30 UTC (1 min ago); a \
         number was stored\n    \
         the system reserve is 31.0 W: 24.0 W with the machine idle and 31.0 W with every core \
         busy, and the higher of the two is stored\n"
    );
    assert_eq!(shown(&state), expected);
    assert!(NOT_SET_HERE.contains("GPUTuner does not set that limit"));
    assert!(NOT_SET_HERE.contains("the manufacturer's program does, where the machine has one"));
}

#[test]
fn a_limit_of_the_users_own_is_the_one_in_use_and_the_allowance_follows_it() {
    let shown = shown(&typed_state(LIMIT_EXAMPLE));
    assert_eq!(
        line(&shown, "total draw limit:"),
        "total draw limit: 300.0 W, set by hand (the adapter's rating: 330.0 W; to go by the \
         rating: gputuner budget limit clear)"
    );
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: 269.0 W (300.0 W less the reserve of 31.0 W)"
    );
    assert_eq!(
        line(&shown, "sustained limit"),
        "sustained limit that would fit beside the GPUs' limits in force: 94.0 W (the allowance \
         less those limits)"
    );
}

#[test]
fn while_the_budget_is_off_the_allowance_is_still_worked_out_and_nothing_is_limited() {
    // The event's budget is off, with both numbers and the rating stored:
    // the service says what would hold. An older service gave no allowance
    // while off, and the command works it out then.
    let mut state = typed_state("budget.event.json");
    // The event's allowance is worked from the limit the drain guard learned.
    assert_eq!(state.clamp.allowance_mw, Some(254_000));
    state.clamp.allowance_mw = None;
    let shown = shown(&state);
    assert!(shown.contains(&format!("\n{WHAT_THEY_ARE_FOR}\n")), "{shown}");
    assert!(shown.contains("nothing is limited by them yet"), "{shown}");
    assert_eq!(
        line(&shown, "budget:"),
        "budget: off (to switch it on: gputuner budget on; it needs the adapter rating, a system \
         reserve, the CPU's curve and an energy meter)"
    );
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: 254.0 W (285.0 W, the limit the drain guard learned, \
         less the reserve of 31.0 W)"
    );
    assert_eq!(line(&shown, "clamp:"), "clamp: off: the budget is switched off and holds nothing down");
    // No draws and no cap are given while it is off; the fitting limit is,
    // as what would hold.
    for absent in ["draws it steers by", "cap it holds", "highest CPU package draw"] {
        assert!(!shown.contains(absent), "{absent:?} in:\n{shown}");
    }
    // While it is on, nothing says that nothing is limited.
    for name in [ON_EXAMPLE, LIMIT_EXAMPLE] {
        let on = self::shown(&typed_state(name));
        assert!(!on.contains("nothing is limited"), "{on}");
        assert!(on.contains(&format!("\n{WHAT_THEY_DO}\n")), "{on}");
    }
}

#[test]
fn the_allowance_is_named_as_unknown_or_as_nothing_when_it_is() {
    // Nothing stored: neither the limit nor the allowance is known.
    let shown = self::shown(&typed_state("get_budget.response.json"));
    assert_eq!(
        line(&shown, "total draw limit:"),
        "total draw limit: not known until the adapter rating is stored"
    );
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: not known until the adapter rating and the system \
         reserve are stored"
    );
    // A rating and no reserve.
    let mut state = typed_state("budget.event.json");
    state.reserve = None;
    assert!(line(&self::shown(&state), "allowance").contains("not known until"));
    // A limit that leaves nothing beside the reserve.
    let mut state = typed_state("budget.event.json");
    state.total_draw_limit_mw = Some(31_000);
    // The service's limit in use: the user's own, under the learned 285 W.
    state.limit_in_use_mw = Some(31_000);
    state.clamp.allowance_mw = None;
    let shown = self::shown(&state);
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: none: the total draw limit of 31.0 W is not above the \
         reserve of 31.0 W"
    );
    // A limit of the user's own with no rating stored.
    let mut state = typed_state("get_budget.response.json");
    state.total_draw_limit_mw = Some(300_000);
    assert_eq!(
        line(&self::shown(&state), "total draw limit:"),
        "total draw limit: 300.0 W, set by hand (no adapter rating is stored)"
    );
    // The service's figure is the one said, beside the arithmetic.
    let state = with_clamp(ClampStatus::Holding, |clamp| clamp.allowance_mw = Some(299_000));
    assert!(line(&self::shown(&state), "allowance").starts_with("allowance for the CPU and the GPUs: 299.0 W ("));
}

#[test]
fn each_status_is_said_in_one_sentence() {
    let cases = [
        (with_clamp(ClampStatus::Off, |_| {}), "off: the budget is switched off and holds nothing down"),
        (
            with_clamp(ClampStatus::Unavailable, |clamp| {
                clamp.reason = Some("this machine has no energy meter".into());
            }),
            "on, but it cannot act on this machine: this machine has no energy meter",
        ),
        (
            with_clamp(ClampStatus::OnBattery, |_| {}),
            "on, and doing nothing: the machine runs on battery, and the cap on the processor's \
             frequency is a mains value",
        ),
        (
            with_clamp(ClampStatus::Idle, |_| {}),
            "on, and holding nothing down: the draw is within the allowance with no cap",
        ),
        (
            with_clamp(ClampStatus::Holding, |_| {}),
            "on, and holding the CPU down with a cap on the processor's frequency; the CPU's share \
             is kept approximately",
        ),
        (
            with_clamp(ClampStatus::AtFloor, |clamp| clamp.over_by_mw = Some(12_400)),
            "on, with the cap at its floor and the draw still over the allowance by 12.4 W: the \
             budget cannot be met by the CPU alone",
        ),
        (
            with_clamp(ClampStatus::AtFloor, |clamp| clamp.over_by_mw = None),
            "on, with the cap at its floor and the draw still over the allowance by an amount the \
             service did not give: the budget cannot be met by the CPU alone",
        ),
        (
            with_clamp(ClampStatus::LetGo, |clamp| {
                clamp.reason = Some("the CPU package's draw could not be read for 10 s".into());
            }),
            "on, but it has let go: the cap stays where it stands, and nothing is steered until the \
             reading is back: the CPU package's draw could not be read for 10 s",
        ),
        (
            with_clamp(ClampStatus::Unavailable, |clamp| clamp.reason = None),
            "on, but it cannot act on this machine: the service gave no reason",
        ),
    ];
    for (state, sentence) in cases {
        assert_eq!(status_sentence(&state.clamp), sentence);
        let shown = shown(&state);
        assert_eq!(line(&shown, "clamp:"), format!("clamp: {sentence}"), "{shown}");
        // One line each.
        assert_eq!(shown.matches("clamp:").count(), 1, "{shown}");
    }
}

#[test]
fn the_draws_their_sum_and_the_cap_are_said_as_far_as_they_are_known() {
    let state = with_clamp(ClampStatus::Idle, |clamp| {
        (clamp.cpu_mw, clamp.cap_mhz) = (None, None);
    });
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "draws"),
        "draws it steers by (each the average of the last 3 readings): CPU package not read, GPUs \
         172.0 W"
    );
    assert_eq!(line(&shown, "cap it holds"), "cap it holds: none");
    // Neither draw known: no line of draws at all.
    let state = with_clamp(ClampStatus::LetGo, |clamp| {
        (clamp.cpu_mw, clamp.gpus_mw) = (None, None);
    });
    assert!(!shown_has(&state, "draws it steers by"));
    // No floor draw seen: no line of it.
    let mut state = typed_state(ON_EXAMPLE);
    state.floor_draw_seen_mw = None;
    assert!(!shown_has(&state, "highest CPU package draw"));
}

fn shown_has(state: &BudgetState, part: &str) -> bool {
    shown(state).contains(part)
}

#[test]
fn the_fitting_sustained_limit_is_said_also_when_nothing_is_left() {
    let state = with_clamp(ClampStatus::Holding, |clamp| clamp.fitting_sustained_mw = Some(0));
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "sustained limit"),
        "sustained limit that would fit beside the GPUs' limits in force: none: those limits take \
         the whole allowance"
    );
    assert!(!shown.contains(NOT_SET_HERE), "{shown}");
    // The service gives none: the line says that none can be given, and why
    // that may be.
    let state = with_clamp(ClampStatus::Holding, |clamp| clamp.fitting_sustained_mw = None);
    let shown = self::shown(&state);
    assert_eq!(
        line(&shown, "sustained limit"),
        "sustained limit that would fit beside the GPUs' limits in force: none can be given: \
         nothing is left of the allowance beside those limits, or one of them or the allowance is \
         not known"
    );
    assert!(!shown.contains(NOT_SET_HERE), "{shown}");
    // A service of today says which it is.
    for (why, said) in [
        (FittingNone::NothingLeft, "none fits: nothing is left of the allowance beside those limits"),
        (FittingNone::LimitNotKnown, "not known: a GPU's power limit in force could not be read"),
        (FittingNone::AllowanceNotKnown, "not known: the allowance is not known"),
    ] {
        let state = with_clamp(ClampStatus::Holding, |clamp| {
            clamp.fitting_sustained_mw = None;
            clamp.fitting_none = Some(why);
        });
        assert_eq!(
            line(&self::shown(&state), "sustained limit"),
            format!("sustained limit that would fit beside the GPUs' limits in force: {said}")
        );
    }
    // A figure comes with who sets that limit, on the line after it.
    let shown = self::shown(&typed_state(ON_EXAMPLE));
    assert!(
        shown.contains(&format!("those limits)\n    {NOT_SET_HERE}\n")),
        "{shown}"
    );
}

/// A service that answers the budget's methods with their examples.
fn service() -> Fake {
    let mut fake = Fake::service();
    for method in [Method::GetBudget, Method::SetBudgetEnabled, Method::SetTotalDrawLimit] {
        let result = example(&format!("{}.response.json", method.name()))["result"].clone();
        fake.answer(method, Answer::Result(result));
    }
    fake
}

fn run(fake: &mut Fake, action: Action, json: bool) -> Result<String, CliError> {
    run_in(fake, action, json, &mut TestWorld(Script::new()))
}

fn raw_state(name: &str) -> Value {
    example(name)["result"]["state"].clone()
}

const ON: Action = Action::Enable(true);
const OFF: Action = Action::Enable(false);
const LIMIT_300: Action = Action::Limit(Some(300_000));
const LIMIT_CLEAR: Action = Action::Limit(None);

/// The four forms, with the method each sends and what it sends.
fn forms() -> [(Action, Method, Value); 4] {
    [
        (ON, Method::SetBudgetEnabled, json!({ "enabled": true })),
        (OFF, Method::SetBudgetEnabled, json!({ "enabled": false })),
        (LIMIT_300, Method::SetTotalDrawLimit, json!({ "mw": 300_000 })),
        (LIMIT_CLEAR, Method::SetTotalDrawLimit, json!({ "mw": null })),
    ]
}

#[test]
fn each_form_sends_its_method_once_as_the_wire_examples_have_it() {
    for (action, method, params) in forms() {
        let mut fake = service();
        run(&mut fake, action, false).unwrap();
        assert_eq!(fake.calls, vec![(method, params)], "{action:?}");
    }
    assert_eq!(forms()[0].2, example("set_budget_enabled.request.json")["params"]);
    assert_eq!(forms()[2].2, example("set_total_draw_limit.request.json")["params"]);
    // One decimal, sent exactly.
    let mut fake = service();
    run(&mut fake, Action::Limit(Some(299_500)), false).unwrap();
    assert_eq!(fake.calls, vec![(Method::SetTotalDrawLimit, json!({ "mw": 299_500 }))]);
}

#[test]
fn on_and_off_say_what_the_service_answered_then_the_budget() {
    let mut fake = service();
    let printed = run(&mut fake, ON, false).unwrap();
    let after = typed_state(ON_EXAMPLE);
    assert_eq!(
        printed,
        format!("budget switched on, source: service\n\n{}", show("service", &after, BEGAN))
    );
    // Off, answered with a state that is off.
    let mut fake = service();
    let off = json!({ "state": example("budget.event.json")["data"]["state"] });
    fake.answer(Method::SetBudgetEnabled, Answer::Result(off));
    let printed = run(&mut fake, OFF, false).unwrap();
    assert!(printed.starts_with("budget switched off, source: service\n\n"), "{printed}");
    assert!(printed.contains("nothing is limited by them yet"), "{printed}");
    // The reply is the truth, whatever was sent.
    let mut fake = service();
    let printed = run(&mut fake, OFF, false).unwrap();
    assert!(
        printed.starts_with("the service answered, but the budget is still on (source: service)\n"),
        "{printed}"
    );
    let mut fake = service();
    fake.answer(Method::SetBudgetEnabled, Answer::Result(json!({ "state": raw_state("get_budget.response.json") })));
    let printed = run(&mut fake, ON, false).unwrap();
    assert!(
        printed.starts_with("the service answered, but the budget is off (source: service)\n"),
        "{printed}"
    );
    assert_eq!(clamp_text::enabled_set("service", true, &after, BEGAN), {
        let mut fake = service();
        run(&mut fake, ON, false).unwrap()
    });
}

#[test]
fn a_limit_says_what_the_service_stored_then_the_budget() {
    let mut fake = service();
    let printed = run(&mut fake, LIMIT_300, false).unwrap();
    let after = typed_state(LIMIT_EXAMPLE);
    assert_eq!(
        printed,
        format!(
            "total draw limit stored, source: service: 300.0 W\n\n{}",
            show("service", &after, BEGAN)
        )
    );
    // Clear, answered without a limit of the user's own.
    let mut fake = service();
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(json!({ "state": raw_state(ON_EXAMPLE) })));
    let printed = run(&mut fake, LIMIT_CLEAR, false).unwrap();
    assert!(
        printed.starts_with(
            "total draw limit forgotten, source: service: the adapter's rating is used\n\n"
        ),
        "{printed}"
    );
    // The reply is the truth.
    let mut fake = service();
    let printed = run(&mut fake, LIMIT_CLEAR, false).unwrap();
    assert!(
        printed.starts_with(
            "the service answered, but a total draw limit of its own is still stored (source: \
             service)\n"
        ),
        "{printed}"
    );
    let mut fake = service();
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(json!({ "state": raw_state(ON_EXAMPLE) })));
    let printed = run(&mut fake, LIMIT_300, false).unwrap();
    assert!(
        printed.starts_with(
            "the service answered, but no total draw limit of its own is stored (source: service)\n"
        ),
        "{printed}"
    );
}

#[test]
fn json_gives_the_services_state_for_each_new_form() {
    for (action, name, example_name) in [
        (ON, "on", ON_EXAMPLE),
        (OFF, "off", ON_EXAMPLE),
        (LIMIT_300, "limit", LIMIT_EXAMPLE),
        (LIMIT_CLEAR, "limit", LIMIT_EXAMPLE),
    ] {
        let mut fake = service();
        let printed: Value = serde_json::from_str(&run(&mut fake, action, true).unwrap()).unwrap();
        assert_eq!(
            printed,
            json!({ "source": "service", "action": name, "state": raw_state(example_name) }),
            "{action:?}"
        );
        assert_eq!(fake.calls.len(), 1, "{action:?}");
        let state: BudgetState = serde_json::from_value(printed["state"].clone()).unwrap();
        assert_eq!(state, typed_state(example_name));
    }
    // `budget --json` gives the clamp as the service sent it.
    let mut fake = service();
    fake.answer(Method::GetBudget, Answer::Result(json!({ "state": raw_state(ON_EXAMPLE) })));
    let printed: Value = serde_json::from_str(&run(&mut fake, Action::Show, true).unwrap()).unwrap();
    assert_eq!(printed["state"]["clamp"], raw_state(ON_EXAMPLE)["clamp"]);
    assert_eq!(printed["state"]["enabled"], true);
}

#[test]
fn each_refusal_of_a_new_form_is_said_in_the_services_sentence() {
    let sentence = "a total draw limit of 331.0 W is above the adapter's rating of 330.0 W";
    for (action, method, _) in forms() {
        for code in ["out_of_range", "not_available", "unavailable", "invalid_params", "internal"] {
            let mut fake = service();
            fake.refuse(method, code, sentence);
            let refused = run(&mut fake, action, false).unwrap_err();
            assert!(matches!(refused, CliError::Refused(_)), "{code}: {refused:?}");
            assert_eq!(refused.to_string(), sentence, "{code}");
            assert_eq!(crate::failure_code(&refused), 1);
        }
    }
}

#[test]
fn a_lack_of_rights_an_older_service_and_a_lost_connection_are_explained() {
    for (action, method, _) in forms() {
        let what = match action {
            ON => "switching the budget on",
            OFF => "switching the budget off",
            _ => "changing the total draw limit",
        };
        let mut fake = service();
        fake.refuse(method, "access_denied", "this method needs the 'configure' access level");
        let refused = run(&mut fake, action, false).unwrap_err();
        assert!(matches!(refused, CliError::BudgetNotPermitted { .. }), "{refused:?}");
        let text = refused.to_string();
        assert!(text.starts_with(&format!("{what} was not permitted for this Windows account.\n")), "{text}");
        assert!(text.contains("(the service said: this method needs the 'configure' access level)"));
        // As `adapter set` says it: the same number of lines.
        let adapter = CliError::NotPermitted("x".into()).to_string();
        assert_eq!(adapter.lines().count(), text.lines().count());
        assert_eq!(crate::failure_code(&refused), 1);

        let mut fake = service();
        fake.refuse(method, "unknown_method", "unknown method");
        let refused = run(&mut fake, action, false).unwrap_err().to_string();
        assert!(refused.contains(&format!("does not know '{}'", method.name())), "{refused}");

        let mut fake = service();
        fake.refuse(method, "service_not_elevated", "no data folder");
        let refused = run(&mut fake, action, false).unwrap_err();
        assert!(matches!(refused, CliError::BudgetServiceNotElevated), "{refused:?}");

        let mut fake = service();
        fake.answer(method, Answer::Pipe("the pipe broke"));
        let refused = run(&mut fake, action, false).unwrap_err().to_string();
        assert!(
            refused.contains("the pipe broke. Whether the service did it is not known: 'gputuner budget'"),
            "{refused}"
        );

        for result in [json!({}), json!({ "state": { "enabled": "yes" } })] {
            let mut fake = service();
            fake.answer(method, Answer::Result(result));
            let refused = run(&mut fake, action, false).unwrap_err();
            assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
        }
    }
}

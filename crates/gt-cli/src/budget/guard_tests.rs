//! What `budget` prints of the drain guard, from the wire examples in
//! `schemas/` and from states built for each case; `budget forget` against
//! a fake source; and `budget limit` with a lower learned limit standing.
//! Nothing here reaches a service, a power plan or any hardware.

use gt_core::guard::{GuardProof, GuardStatus, LearnedLimit, NotLearned, Sag};

use super::guard_text::{duration_words, proof_words, volts, ONLY_PUTS_BACK};
use super::text::show;
use super::text_tests::state_of as typed_state;
use super::watch_tests::{Script, TestWorld};
use super::*;
use crate::tune::tests::{example, Answer, Fake};

/// The event's newest moment (the sag's end) and five minutes more:
/// 2025-11-10 16:15:41 UTC.
const NOW: u64 = 1_762_791_341;

/// The budget's lines as `budget` prints them at [`NOW`].
fn shown(state: &BudgetState) -> String {
    show("service", state, NOW)
}

/// The one line that starts with `start`, without its indent.
fn line<'a>(shown: &'a str, start: &str) -> &'a str {
    let found: Vec<&str> =
        shown.lines().map(str::trim_start).filter(|line| line.starts_with(start)).collect();
    assert_eq!(found.len(), 1, "{start:?} in:\n{shown}");
    found[0]
}

/// Whether a line starts with `start`.
fn has_line(shown: &str, start: &str) -> bool {
    shown.lines().map(str::trim_start).any(|line| line.starts_with(start))
}

/// The event's learned limit, as the brief gives it.
const LEARNED_LINE: &str = "limit in use: 285.0 W, learned by the drain guard on 2025-11-10 \
                            16:09:45 UTC (5 min ago) while the CPU and the GPUs drew 263.0 W: \
                            the battery's voltage sagged under load twice within ten minutes; to \
                            forget it: gputuner budget forget";

/// The budget on and the guard watching, with nothing learned: the
/// switch-on example once its guard has settled.
fn watching() -> BudgetState {
    let mut state = typed_state("set_budget_enabled.response.json");
    assert!(state.guard.settling_until_unix_s.is_some(), "the example shows the settling");
    state.guard.settling_until_unix_s = None;
    state
}

/// A learned limit of `mw` from a draw of 263 W, learned at the event's
/// moment by `proof`.
fn learned(mw: u32, proof: GuardProof) -> LearnedLimit {
    LearnedLimit { mw, at_unix_s: 1_762_790_985, draw_mw: 263_000, proof }
}

/// A sag at the event's moment that lowered the cap to `trimmed`, and has
/// ended at `ended`.
fn sag(trimmed: Option<u32>, ended: Option<u64>) -> Sag {
    Sag {
        at_unix_s: 1_762_790_985,
        resting_mv: 16_185,
        fall_mv: 207,
        draw_mw: 263_000,
        trimmed_to_mhz: trimmed,
        ended_at_unix_s: ended,
    }
}

#[test]
fn the_events_learned_limit_sag_and_proof_not_learned_from_are_said() {
    let state = typed_state("budget.event.json");
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "total draw limit:"),
        "total draw limit: 330.0 W, the adapter's rating (a lower one: gputuner budget limit \
         <watts>)"
    );
    assert_eq!(line(&shown, "limit in use:"), LEARNED_LINE);
    assert_eq!(
        line(&shown, "the adapter's rating of"),
        "the adapter's rating of 330.0 W is higher and does not count while the learned limit \
         stands"
    );
    // The two lines lie straight under the total draw limit.
    assert!(
        shown.contains(&format!(
            "<watts>)\n  {LEARNED_LINE}\n    the adapter's rating of 330.0 W is higher"
        )),
        "{shown}"
    );
    // The allowance's arithmetic names the limit in use; the share and the
    // standing cap are the service's, worked from it.
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: 254.0 W (285.0 W, the limit the drain guard learned, \
         less the reserve of 31.0 W)"
    );
    assert!(line(&shown, "CPU's share").starts_with("CPU's share: 79.0 W: the allowance of 254.0 W"));
    assert!(line(&shown, "standing cap once").starts_with("standing cap once the budget is on: 2400 MHz"));
    assert_eq!(
        line(&shown, "drain guard:"),
        "drain guard: off, as the budget is: it watches the battery only while the budget is on"
    );
    assert_eq!(
        line(&shown, "newest sag:"),
        "newest sag: 2025-11-10 16:09:45 UTC (5 min ago): the battery's voltage fell as far as \
         0.207 V under its resting value of 16.185 V while the CPU and the GPUs drew 263.0 W; the \
         guard lowered the cap to 3000 MHz; it ended 2025-11-10 16:10:41 UTC (5 min ago)"
    );
    assert_eq!(
        line(&shown, "newest proof not learned from:"),
        "newest proof not learned from: 2025-11-10 13:06:40 UTC (3 h 9 min ago), while the CPU and \
         the GPUs drew 61.0 W: the battery was discharging on mains; at so low a draw that points \
         to a weak charger or the firmware's own doing, not to the limit, so nothing was learned"
    );
    // The guard's lines follow the clamp's, before what is still missing.
    let guard_at = shown.find("\n  drain guard:").unwrap();
    assert!(shown.find("\n  clamp:").unwrap() < guard_at, "{shown}");
    assert!(guard_at < shown.find("\n  still missing:").unwrap(), "{shown}");
}

#[test]
fn the_watching_guard_says_what_it_watches_for_and_that_one_sag_teaches_nothing() {
    let shown = shown(&watching());
    assert_eq!(
        line(&shown, "drain guard:"),
        "drain guard: watching: while the machine runs on mains it watches for the battery \
         helping the adapter (a discharge, or its voltage sagging under load) and learns a lower \
         limit only on proof of it; nothing is learned from a single sag"
    );
    // Nothing learned and nothing seen: nothing said of either.
    for absent in ["limit in use", "learned limit", "newest sag", "newest proof", "budget forget"] {
        assert!(!shown.contains(absent), "{absent:?} in:\n{shown}");
    }
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: 299.0 W (330.0 W less the reserve of 31.0 W)"
    );
}

#[test]
fn a_trimming_guard_says_the_cap_it_holds_and_until_when_while_the_sag_lasts() {
    let mut state = watching();
    state.guard.status = GuardStatus::Trimming;
    state.guard.last_sag = Some(sag(Some(2_700), None));
    state.clamp.cap_mhz = Some(2_700);
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "drain guard:"),
        "drain guard: trimming: the battery's voltage sagged under load, so the guard holds the \
         cap at 2700 MHz, under the standing cap of 3200 MHz, until the battery's voltage has been \
         back for a minute"
    );
    assert!(line(&shown, "newest sag:").ends_with("; the guard lowered the cap to 2700 MHz; it has not ended"));
    // The cap it holds says who trimmed it: the guard, not the governor.
    assert_eq!(
        line(&shown, "cap it holds:"),
        "cap it holds: 2700 MHz on mains, trimmed below the standing cap of 3200 MHz by the drain \
         guard while the battery's voltage sags"
    );
    // A sag that has ended: the hold's end as a moment.
    state.guard.last_sag = Some(sag(Some(2_700), Some(1_762_791_041)));
    let shown = self::shown(&state);
    assert!(
        line(&shown, "drain guard:").ends_with(
            "under the standing cap of 3200 MHz, until 2025-11-10 16:11:41 UTC, a minute after the \
             battery's voltage came back"
        ),
        "{shown}"
    );
}

#[test]
fn a_settling_guard_says_so_and_until_when() {
    let mut state = watching();
    state.guard.settling_until_unix_s = Some(NOW + 42);
    assert_eq!(
        line(&shown(&state), "drain guard:"),
        "drain guard: settling: the machine came onto mains, or a limit was learned or forgotten, \
         so for a minute the guard gathers the battery's resting voltage and judges nothing, until \
         2025-11-10 16:16:23 UTC, in 42 s"
    );
    // Past its end (the state was read a while ago): no time left is said.
    state.guard.settling_until_unix_s = Some(NOW - 5);
    assert!(line(&shown(&state), "drain guard:").ends_with("until 2025-11-10 16:15:36 UTC"));
    // Only a watching guard settles; an older service sends no end.
    state.guard.status = GuardStatus::NotWatching;
    assert!(line(&shown(&state), "drain guard:").starts_with("drain guard: not watching"));
    let state = watching();
    assert!(line(&shown(&state), "drain guard:").starts_with("drain guard: watching:"));
}

#[test]
fn a_setting_aside_for_the_battery_is_one_sentence() {
    let mut state = watching();
    assert!(!has_line(&shown(&state), "set aside for the battery"));
    state.guard.battery_aside = Some(gt_core::guard::BatteryAside {
        at_unix_s: NOW - 300,
        gpus: vec![gt_core::GpuId::new("g0")],
        put_back: true,
    });
    assert_eq!(
        line(&shown(&state), "set aside for the battery:"),
        "set aside for the battery: 2025-11-10 16:10:41 UTC (5 min ago): the drain guard had proof \
         that the battery helps on mains while the CPU's cap was at its floor already, so the \
         safeguard set the limit above its factory maximum on g0 aside; it was put back"
    );
    let aside = state.guard.battery_aside.as_mut().unwrap();
    aside.put_back = false;
    aside.gpus.push(gt_core::GpuId::new("g1"));
    assert!(line(&shown(&state), "set aside for the battery:").ends_with(
        "set the limits above their factory maximum on g0, g1 aside; the put-back has failed so far \
         and is tried again at every pass of the sampler, so they may still be in place"
    ));
}

#[test]
fn a_guard_that_cannot_watch_says_the_services_reason() {
    let mut state = watching();
    state.guard.status = GuardStatus::NotWatching;
    state.guard.reason = Some("the machine runs on battery".to_owned());
    assert_eq!(
        line(&shown(&state), "drain guard:"),
        "drain guard: not watching: the machine runs on battery"
    );
    state.guard.reason = None;
    assert_eq!(
        line(&shown(&state), "drain guard:"),
        "drain guard: not watching: the service gave no reason"
    );
}

#[test]
fn each_proof_is_said_in_its_words() {
    assert_eq!(proof_words(GuardProof::Discharging), "the battery was discharging on mains");
    assert_eq!(
        proof_words(GuardProof::ChargeFell),
        "the battery's voltage sagged under load and its charge fell"
    );
    assert_eq!(
        proof_words(GuardProof::SecondSag),
        "the battery's voltage sagged under load twice within ten minutes"
    );
    for proof in [GuardProof::Discharging, GuardProof::ChargeFell, GuardProof::SecondSag] {
        let mut state = watching();
        state.guard.learned = Some(learned(285_000, proof));
        state.limit_in_use_mw = Some(285_000);
        let shown = shown(&state);
        assert!(
            line(&shown, "limit in use:").contains(&format!("263.0 W: {}; to forget", proof_words(proof))),
            "{shown}"
        );
        // A proof not learned from says the same words.
        let mut state = watching();
        state.guard.not_learned =
            Some(NotLearned { at_unix_s: 1_762_780_000, draw_mw: 61_000, proof });
        let shown = self::shown(&state);
        assert!(line(&shown, "newest proof").contains(&format!("61.0 W: {};", proof_words(proof))));
    }
    assert_eq!(duration_words(60), "a minute");
    assert_eq!(duration_words(600), "ten minutes");
    assert_eq!(duration_words(90), "90 s");
    assert_eq!(duration_words(1_800), "30 minutes");
    assert_eq!((volts(16_185), volts(207), volts(16_005)), ("16.185 V".into(), "0.207 V".into(), "16.005 V".into()));
}

#[test]
fn a_sag_that_lowered_nothing_says_so() {
    let mut state = watching();
    state.guard.last_sag = Some(sag(None, None));
    assert!(line(&shown(&state), "newest sag:").ends_with(
        "; the guard lowered nothing (no cap could be set, or it was at its floor); it has not ended"
    ));
}

#[test]
fn a_learned_limit_above_the_users_own_does_not_count_and_is_not_said_to() {
    let mut state = watching();
    state.total_draw_limit_mw = Some(270_000);
    state.limit_in_use_mw = Some(270_000);
    state.clamp.allowance_mw = Some(239_000);
    state.guard.learned = Some(learned(285_000, GuardProof::SecondSag));
    let shown = shown(&state);
    assert_eq!(
        line(&shown, "learned limit:"),
        "learned limit: 285.0 W, learned by the drain guard on 2025-11-10 16:09:45 UTC (5 min ago) \
         while the CPU and the GPUs drew 263.0 W: the battery's voltage sagged under load twice \
         within ten minutes; it does not count: your own total draw limit of 270.0 W is lower and \
         is the limit in use; to forget it: gputuner budget forget"
    );
    assert!(!has_line(&shown, "limit in use:"), "{shown}");
    assert!(!shown.contains("does not count while the learned limit stands"), "{shown}");
    assert!(!shown.contains("the limit the drain guard learned"), "{shown}");
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: 239.0 W (270.0 W less the reserve of 31.0 W)"
    );
    // The same figure as the user's own changes nothing, and says so.
    state.guard.learned = Some(learned(270_000, GuardProof::Discharging));
    let shown = self::shown(&state);
    assert!(
        line(&shown, "learned limit:").contains(
            "; it is the same as your own total draw limit and changes nothing while both stand;"
        ),
        "{shown}"
    );
    assert!(!shown.contains("the limit the drain guard learned"), "{shown}");
    // A learned limit under the user's own is the one in use, and the
    // user's own is said not to count.
    state.guard.learned = Some(learned(250_000, GuardProof::Discharging));
    state.limit_in_use_mw = Some(250_000);
    state.clamp.allowance_mw = Some(219_000);
    let shown = self::shown(&state);
    assert!(line(&shown, "limit in use:").starts_with("limit in use: 250.0 W, learned by the drain guard"));
    assert_eq!(
        line(&shown, "your own total draw limit of"),
        "your own total draw limit of 270.0 W is higher and does not count while the learned limit \
         stands"
    );
}

#[test]
fn an_older_services_state_says_nothing_of_the_guard_or_the_limit_in_use() {
    let mut raw = example("budget.event.json")["data"]["state"].clone();
    let fields = raw.as_object_mut().unwrap();
    fields.remove("limit_in_use_mw");
    fields.remove("guard");
    // An older service worked the allowance from the rating.
    raw["clamp"]["allowance_mw"] = json!(299_000);
    let state: BudgetState = serde_json::from_value(raw).unwrap();
    let shown = shown(&state);
    for absent in ["drain guard", "limit in use", "learned", "sag", "budget forget", "proof"] {
        assert!(!shown.contains(absent), "{absent:?} in:\n{shown}");
    }
    // The allowance's arithmetic goes by the user's own limit or the rating.
    assert_eq!(
        line(&shown, "allowance"),
        "allowance for the CPU and the GPUs: 299.0 W (330.0 W less the reserve of 31.0 W)"
    );
}

/// A service that answers `get_budget` with the event's state (a limit
/// learned) and `forget_learned_limit` with its example.
fn forgetting() -> Fake {
    let mut fake = Fake::service();
    let before = example("budget.event.json")["data"].clone();
    fake.answer(Method::GetBudget, Answer::Result(before));
    let after = example("forget_learned_limit.response.json")["result"].clone();
    fake.answer(Method::ForgetLearnedLimit, Answer::Result(after));
    fake
}

/// Runs `action` at [`NOW`].
fn run(fake: &mut Fake, action: Action, json: bool) -> Result<String, CliError> {
    let script = Script::new();
    script.0.borrow_mut().now = NOW;
    run_in(fake, action, json, &mut TestWorld(script))
}

#[test]
fn budget_forget_parses_and_needs_the_service() {
    assert_eq!(parse(&["forget"], false).unwrap(), Action::Forget);
    let too_many = parse(&["forget", "now"], false).unwrap_err().to_string();
    assert!(too_many.contains("too many arguments for 'budget forget'"), "{too_many}");
    assert_eq!(parse(&["forget"], true).unwrap_err().to_string(), YES_ONLY);
    let unknown = parse(&["forgot"], false).unwrap_err().to_string();
    assert!(unknown.contains("reserve clear, forget, on, off"), "{unknown}");
    assert!(Action::Forget.changes_something());
    assert_eq!(Action::Forget.command(), FORGET);
    assert_eq!(Method::ForgetLearnedLimit.access(), gt_ipc::Access::Configure);
    let usage = crate::USAGE;
    assert!(
        usage.contains(
            "\n  budget forget      forget the total draw limit the drain guard learned; it only \
             puts back the\n"
        ),
        "{usage}"
    );
    assert!(usage.contains("so it needs no --yes"), "{usage}");
    assert!(usage.lines().all(|line| line.len() <= 100));
}

#[test]
fn budget_forget_sends_the_request_of_the_example_and_says_what_was_forgotten() {
    let mut fake = forgetting();
    let shown = run(&mut fake, Action::Forget, false).unwrap();
    let request = example("forget_learned_limit.request.json")["params"].clone();
    assert_eq!(fake.calls, vec![(Method::GetBudget, json!({})), (Method::ForgetLearnedLimit, request)]);
    let after = typed_state("forget_learned_limit.response.json");
    let expected = format!(
        "learned limit forgotten, source: service: 285.0 W, learned by the drain guard on \
         2025-11-10 16:09:45 UTC (5 min ago) while the CPU and the GPUs drew 263.0 W: the \
         battery's voltage sagged under load twice within ten minutes\n  \
         the limit in use is now 300.0 W, your own total draw limit; the standing cap that follows \
         from it is 3200 MHz\n  \
         {ONLY_PUTS_BACK}\n\n{}",
        show("service", &after, NOW)
    );
    assert_eq!(shown, expected);
    assert!(ONLY_PUTS_BACK.starts_with("Forgetting only puts back the limit you chose"));
    // The answer's state: nothing learned, and the guard settling again, as
    // a forget begins its settling anew.
    assert!(!expected.contains("\n  limit in use:"), "{expected}");
    assert!(expected.contains("\n  drain guard: settling: "), "{expected}");
}

#[test]
fn budget_forget_with_nothing_learned_says_so_and_changes_nothing() {
    let mut fake = forgetting();
    let nothing = example("set_budget_enabled.response.json")["result"].clone();
    fake.answer(Method::GetBudget, Answer::Result(nothing));
    let shown = run(&mut fake, Action::Forget, false).unwrap();
    assert!(
        shown.starts_with(
            "no limit learned by the drain guard was stored, source: service\n  nothing was \
             changed\n\n"
        ),
        "{shown}"
    );
    // (The settling guard's sentence says "learned or forgotten" of what
    // starts a settling; the forget's own line is what must not be there.)
    assert!(!shown.contains("learned limit forgotten"), "{shown}");
    // A read that fails does not hold the forget back.
    let mut fake = forgetting();
    fake.answer(Method::GetBudget, Answer::Pipe("the pipe broke"));
    let shown = run(&mut fake, Action::Forget, false).unwrap();
    assert_eq!(fake.methods(), vec![Method::GetBudget, Method::ForgetLearnedLimit]);
    assert!(
        shown.starts_with(
            "forget sent, source: service; no limit learned by the drain guard is stored now\n  \
             the limit in use is now 300.0 W, your own total draw limit;"
        ),
        "{shown}"
    );
    // A reply that still holds one is the truth.
    let mut fake = forgetting();
    let still = example("budget.event.json")["data"].clone();
    fake.answer(Method::ForgetLearnedLimit, Answer::Result(still));
    let shown = run(&mut fake, Action::Forget, false).unwrap();
    assert!(
        shown.starts_with("the service answered, but a learned limit is still stored (source: service)\n"),
        "{shown}"
    );
}

#[test]
fn budget_forget_as_json_and_its_refusals() {
    let mut fake = forgetting();
    let printed: Value = serde_json::from_str(&run(&mut fake, Action::Forget, true).unwrap()).unwrap();
    let raw = example("forget_learned_limit.response.json")["result"]["state"].clone();
    assert_eq!(printed, json!({ "source": "service", "action": "forget", "state": raw }));
    assert_eq!(fake.methods(), vec![Method::ForgetLearnedLimit]);
    // A refusal is the service's own sentence.
    let sentence = "the learned limit cannot be forgotten while a calibration is under way";
    let mut fake = forgetting();
    fake.refuse(Method::ForgetLearnedLimit, "not_available", sentence);
    let refused = run(&mut fake, Action::Forget, false).unwrap_err();
    assert!(matches!(refused, CliError::Refused(_)), "{refused:?}");
    assert_eq!(refused.to_string(), sentence);
    // Without the rights, as every change of the budget says it.
    let mut fake = forgetting();
    fake.refuse(Method::ForgetLearnedLimit, "access_denied", "needs 'configure'");
    let refused = run(&mut fake, Action::Forget, false).unwrap_err().to_string();
    assert!(refused.starts_with("forgetting the learned limit was not permitted"), "{refused}");
    // An older service.
    let mut fake = forgetting();
    fake.refuse(Method::ForgetLearnedLimit, "unknown_method", "unknown method");
    let refused = run(&mut fake, Action::Forget, false).unwrap_err().to_string();
    assert!(refused.contains("does not know 'forget_learned_limit'"), "{refused}");
}

/// The answer of `set_total_draw_limit` with a learned limit of 285 W
/// standing under what was stored (`own`, or the rating of 330 W).
fn stored_under_a_learned_limit(own: Option<u32>) -> Fake {
    let mut state = example("set_total_draw_limit.response.json")["result"]["state"].clone();
    state["total_draw_limit_mw"] = json!(own);
    state["limit_in_use_mw"] = json!(285_000);
    state["guard"]["learned"] = json!({
        "mw": 285_000, "at_unix_s": 1_762_790_985, "draw_mw": 263_000, "proof": "second_sag"
    });
    let mut fake = Fake::service();
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(json!({ "state": state })));
    fake
}

#[test]
fn budget_limit_says_that_a_lower_learned_limit_still_holds() {
    const STILL: &str = "  the limit the drain guard learned, 285.0 W, is lower and still holds: \
                         it is the limit in use (to forget it: gputuner budget forget)\n";
    let mut fake = stored_under_a_learned_limit(Some(300_000));
    let shown = run(&mut fake, Action::Limit(Some(300_000)), false).unwrap();
    assert!(
        shown.starts_with(&format!("total draw limit stored, source: service: 300.0 W\n{STILL}\n")),
        "{shown}"
    );
    let mut fake = stored_under_a_learned_limit(None);
    let shown = run(&mut fake, Action::Limit(None), false).unwrap();
    assert!(
        shown.starts_with(&format!(
            "total draw limit forgotten, source: service: the adapter's rating is used\n{STILL}\n"
        )),
        "{shown}"
    );
    // A learned limit above what was stored does not hold, and is not said to.
    let mut fake = stored_under_a_learned_limit(Some(270_000));
    let mut state = example("set_total_draw_limit.response.json")["result"]["state"].clone();
    state["total_draw_limit_mw"] = json!(270_000);
    state["limit_in_use_mw"] = json!(270_000);
    state["guard"]["learned"] = json!({
        "mw": 285_000, "at_unix_s": 1_762_790_985, "draw_mw": 263_000, "proof": "second_sag"
    });
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(json!({ "state": state })));
    let shown = run(&mut fake, Action::Limit(Some(270_000)), false).unwrap();
    assert!(!shown.contains("still holds"), "{shown}");
    // Nothing learned: nothing more than before.
    let mut fake = Fake::service();
    let answer = example("set_total_draw_limit.response.json")["result"].clone();
    fake.answer(Method::SetTotalDrawLimit, Answer::Result(answer));
    let shown = run(&mut fake, Action::Limit(Some(300_000)), false).unwrap();
    assert!(shown.starts_with("total draw limit stored, source: service: 300.0 W\n\n"), "{shown}");
}

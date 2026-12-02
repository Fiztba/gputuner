//! Tests of the connection a command that reloads goes through, from the
//! fault of the first live run: the wait ended through the command's old
//! connection, and the next step was sent on it after the service had
//! dropped it. A scripted service answers; nothing here reaches a service,
//! the registry or any hardware.

use gt_core::{OverrideRequest, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::link::{RETRY_LIMIT, RETRY_PAUSE};
use super::script::{before_reload, reload_answer, reload_result, under_way, Script};
use super::wait_tests::{ended, reload_yes, unfinished};
use crate::ceiling::apply::tests::written_state;
use crate::ceiling::{Action, Override};
use crate::failure_code;
use crate::source::CliError;

/// `override apply --proof --now --yes`.
fn proof_now() -> Override {
    Override {
        action: Action::ApplyNow { request: OverrideRequest::proof(), write: true },
        gpu: None,
    }
}

/// The state after the proof's removal, a reload under way when `under`.
fn pending(under: bool) -> gt_core::OverrideState {
    let mut state = under_way();
    state.status = OverrideStatus::RemovalPending;
    state.own = None;
    if !under {
        state.reload_begun_at_unix_s = None;
    }
    state
}

fn removed(state: &gt_core::OverrideState) -> Value {
    json!({ "state": state, "left": [] })
}

/// The proof written and its reload begun on the command's own connection,
/// whose wait ends there at once: the proof passed.
fn proof_passed_on_the_old_connection(script: &Script) {
    script.answer(Method::ApplyOverride, json!({ "state": written_state() }));
    script.answer(Method::ReloadDriver, reload_result());
    script.state(&ended(OverrideStatus::OnTrial, true));
}

/// The rest of the proof, from the removal's answer on.
fn rest_of_the_proof(script: &Script) {
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    script.state(&ended(OverrideStatus::None, true));
}

#[test]
fn after_a_wait_ends_on_the_old_connection_the_next_step_goes_through_a_new_one() {
    let script = Script::one_gpu();
    proof_passed_on_the_old_connection(&script);
    // Were the removal sent on connection 0, the script would fail: a
    // connection is due first.
    script.connects();
    rest_of_the_proof(&script);
    let text = script.run(&proof_now(), false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::ApplyOverride), [0]);
    assert_eq!(script.sent(Method::RemoveOverride), [1], "never the connection the wait ended on");
    assert_eq!(script.sent(Method::ReloadDriver), [0, 1]);
    assert!(text.ends_with(&format!("\n{}\n", super::now::PROOF_DONE)), "{text}");
}

#[test]
fn a_new_connection_dropped_before_it_answers_is_tried_again() {
    let script = Script::one_gpu();
    proof_passed_on_the_old_connection(&script);
    // The same disconnect still reaches the first new connection.
    script.connects().unsent(Method::RemoveOverride);
    script.connects();
    rest_of_the_proof(&script);
    let text = script.run(&proof_now(), false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::RemoveOverride), [1, 2]);
    assert_eq!(script.0.borrow().connections, 2);
    assert!(text.contains("\n3. Removal: Done:"), "{text}");
    // Sent and lost before the answer: a removal is simply sent again.
    let script = Script::one_gpu();
    proof_passed_on_the_old_connection(&script);
    script.connects().disconnect(Method::RemoveOverride).connects();
    rest_of_the_proof(&script);
    script.run(&proof_now(), false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::RemoveOverride), [1, 2]);
}

#[test]
fn a_reload_whose_answer_was_lost_is_not_sent_twice_when_one_is_under_way() {
    let script = Script::reloading();
    script.disconnect(Method::ReloadDriver);
    // On the new connection the state says the reload is under way: the
    // first request arrived.
    script.connects().state(&under_way());
    script.state(&ended(OverrideStatus::OnTrial, true));
    let text = script.run(&reload_yes(), false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::ReloadDriver), [0], "sent once");
    assert!(text.contains("what came of it: the proof passed."), "{text}");
    // --json says that the answer was lost.
    let script = Script::reloading();
    script.unsent(Method::ReloadDriver).connects().state(&under_way());
    script.state(&ended(OverrideStatus::OnTrial, true));
    let out: Value = serde_json::from_str(&script.run(&reload_yes(), true).unwrap()).unwrap();
    assert_eq!(out["steps"][0]["result"]["answer_lost"], true);
    assert_eq!(out["outcome"], "proof_passed");
}

#[test]
fn a_reload_lost_with_none_under_way_is_sent_again_once() {
    let script = Script::reloading();
    script.disconnect(Method::ReloadDriver);
    script.connects().state(&before_reload());
    script.answer(Method::ReloadDriver, reload_result());
    script.state(&ended(OverrideStatus::OnTrial, true));
    script.run(&reload_yes(), false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::ReloadDriver), [0, 1], "sent again once, on the new connection");
    assert_eq!(script.sent(Method::GetOverride), [0, 1, 1], "the read before, the read first, then the wait");

    // The same for the reload of `override remove --now`, after its removal.
    let script = Script::one_gpu();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.unsent(Method::ReloadDriver).connects().state(&pending(false));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    script.state(&ended(OverrideStatus::None, true));
    let remove = Override { action: Action::RemoveNow { yes: true }, gpu: None };
    script.run(&remove, false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::ReloadDriver), [0, 1]);
}

#[test]
fn a_reload_whose_answer_was_lost_and_that_has_ended_since_is_not_asked_for_again() {
    // `override remove --now`: the removal leaves the values pending, the
    // reload is written and its answer lost, and by the time a new
    // connection reads the state the driver has let go of them.
    let script = Script::one_gpu();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.disconnect(Method::ReloadDriver);
    script.connects().state(&ended(OverrideStatus::None, true));
    let remove = Override { action: Action::RemoveNow { yes: true }, gpu: None };
    let out: Value = serde_json::from_str(&script.run(&remove, true).unwrap()).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::ReloadDriver), [0], "asked for once");
    assert_eq!(script.sent(Method::GetOverride), [1], "one read, and no wait after it");
    assert_eq!(out["outcome"], "removed", "{out}");

    // The rule, by itself: only from the two statuses a reload is asked
    // for in, and only when the status has moved on.
    use super::link::reload_ended;
    use OverrideStatus::{Kept, None as Gone, OnTrial, RemovalPending, Written};
    assert!(reload_ended(Written, OnTrial) && reload_ended(RemovalPending, Gone));
    assert!(!reload_ended(Written, Written) && !reload_ended(RemovalPending, RemovalPending));
    assert!(!reload_ended(Kept, Gone) && !reload_ended(Gone, OnTrial));
}

#[test]
fn a_lone_reload_reads_the_state_first_and_is_not_sent_again_after_it_ended() {
    // Brief P45-O, 2: `override reload --yes` by itself. The reload is
    // written and its answer lost; by the time a new connection reads, it
    // has ended with the proof on trial. It is not asked for again.
    // (Still `written` at that read: it never arrived, and it is sent again
    // once: `a_reload_lost_with_none_under_way_is_sent_again_once`.)
    let script = Script::reloading();
    script.disconnect(Method::ReloadDriver);
    script.connects().state(&ended(OverrideStatus::OnTrial, true));
    let text = script.run(&reload_yes(), false).unwrap();
    assert!(script.done());
    assert_eq!(script.sent(Method::ReloadDriver), [0], "asked for once");
    assert_eq!(script.sent(Method::GetOverride), [0, 1], "the read before, and the one after the loss");
    assert!(text.contains("what came of it: the proof passed."), "{text}");
    assert!(text.ends_with(
        "\nWhat came of the reload: the proof passed. The driver loaded the value and reported \
         exactly the planned change, and nothing else moved (on_trial).\n"
    ), "{text}");
    // The same in --json: the answer was lost, and it ended as meant (exit 0).
    let script = Script::reloading();
    script.disconnect(Method::ReloadDriver);
    script.connects().state(&ended(OverrideStatus::OnTrial, true));
    let out: Value = serde_json::from_str(&script.run(&reload_yes(), true).unwrap()).unwrap();
    assert!(script.done());
    assert_eq!(out["steps"][0]["result"]["answer_lost"], true, "{out}");
    assert_eq!(out["outcome"], "proof_passed", "{out}");
    // A read before that fails sends nothing.
    let script = Script::one_gpu();
    script.refuse(Method::GetOverride, "unknown_method", "unknown method 'get_override'");
    assert!(script.run(&reload_yes(), false).is_err());
    assert!(script.done() && script.sent(Method::ReloadDriver).is_empty());
}

#[test]
fn a_step_that_never_gets_through_says_it_did_not_reach_the_service() {
    // The removal after the proof passed: no pipe for the whole time.
    let script = Script::one_gpu();
    proof_passed_on_the_old_connection(&script);
    let tries = (RETRY_LIMIT.as_secs() / RETRY_PAUSE.as_secs() + 1) as usize;
    script.no_pipe(tries);
    let (text, _) = unfinished(script.run(&proof_now(), false));
    assert!(script.done(), "{tries} tries, one a second");
    assert!(script.sent(Method::RemoveOverride).is_empty());
    assert!(text.contains(
        "\nStopped: 'remove_override' did not reach the service (the service's pipe is not \
         there), so nothing was changed by it; 'gputuner override remove' tried again on new \
         connections for 10 s. At the last read the override was on_trial."
    ), "{text}");
    assert!(!text.contains("is not known"), "{text}");
    assert!(text.contains("To take them away: gputuner override remove --now --yes"), "{text}");

    // The lone reload, unsent and then no pipe: exit code 1, and the state
    // read before it is said.
    let script = Script::reloading();
    script.unsent(Method::ReloadDriver).no_pipe(tries - 1);
    let error = script.run(&reload_yes(), false).unwrap_err();
    assert!(script.done());
    assert!(matches!(error, CliError::Undelivered { .. }), "{error:?}");
    assert_eq!(failure_code(&error), 1);
    let text = error.to_string();
    assert!(text.starts_with("'reload_driver' did not reach the service"), "{text}");
    assert!(text.ends_with("At the last read the override was written."), "{text}");

    // Sent, and the connection died before its answer, every time: then
    // whether it was carried out is not known, and that is what is said.
    let script = Script::one_gpu();
    script.disconnect(Method::RemoveOverride).no_pipe(tries - 1);
    let remove = Override { action: Action::RemoveNow { yes: true }, gpu: None };
    let text = script.run(&remove, false).unwrap_err().to_string();
    assert!(script.done());
    assert!(text.contains("Whether 'gputuner override remove' changed the GPU's driver key is \
                           not known"), "{text}");
}

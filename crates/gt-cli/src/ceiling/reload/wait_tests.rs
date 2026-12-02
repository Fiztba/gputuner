//! Tests of `override reload --yes` and its wait, against a scripted service
//! that answers the reload, disconnects, refuses the pipe for a while,
//! answers `starting` and `unavailable`, and then answers states: each
//! ending by name with its line and exit code, the ninety seconds on a clock
//! the test controls, and Windows' `windows_restart_needed`. Nothing here
//! reaches a service, the registry or any hardware.

use std::time::Duration;

use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::Value;

use super::script::{gpu_params, reload_answer, reload_result, under_way, Script};
use super::wait::{POLL, WAIT_LIMIT};
use crate::ceiling::{Action, Override};
use crate::failure_code;
use crate::source::CliError;
use crate::tune::tests::NVIDIA_LABEL;

/// `override reload --yes` on the machine's one GPU.
pub(crate) fn reload_yes() -> Override {
    Override { action: Action::Reload { yes: true }, gpu: None }
}

/// The wire example's state once the reload has ended at `status`: no
/// longer under way. `proof` says whether what was written is the proof.
pub(crate) fn ended(status: OverrideStatus, proof: bool) -> OverrideState {
    let mut state = under_way();
    state.reload_begun_at_unix_s = None;
    state.status = status;
    state.own.as_mut().unwrap().proof = proof;
    state.own.as_mut().unwrap().restart_needed = false;
    if status == OverrideStatus::None {
        state.own = None;
        state.key_values.clear();
    }
    state
}

/// The wire example's state with ceilings written, a reload under way.
pub(crate) fn ceilings_under_way() -> OverrideState {
    let mut state = under_way();
    state.own.as_mut().unwrap().proof = false;
    state
}

/// The text of a command that did not end where it was meant to, with its
/// message; the exit code is checked to be 1.
pub(crate) fn unfinished(result: Result<String, CliError>) -> (String, String) {
    match result {
        Err(error @ CliError::ReloadUnfinished { .. }) => {
            assert_eq!(failure_code(&error), 1);
            let why = error.to_string();
            let CliError::ReloadUnfinished { report, .. } = error else { unreachable!() };
            (report, why)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_wait_rides_out_a_disconnect_a_missing_pipe_starting_and_unavailable() {
    let script = Script::reloading();
    let begun = ceilings_under_way();
    script.answer(Method::ReloadDriver, reload_answer(&begun, "restarting"));
    // The command's own connection first: still under way, then gone.
    script.state(&begun).disconnect(Method::GetOverride);
    // The pipe is not there for three looks, then a new connection.
    script.no_pipe(3).connects();
    script
        .refuse(Method::GetOverride, "starting", "the service is still finding the hardware")
        .refuse(Method::GetOverride, "unavailable", "the graphics adapter is restarting")
        .state(&ended(OverrideStatus::OnTrial, false));
    let text = script.run(&reload_yes(), false).unwrap();
    assert!(script.done(), "every step of the script was taken");

    let on = |n| (n, Method::GetOverride);
    assert_eq!(
        script.methods(),
        [(0, Method::GetSystem), on(0), (0, Method::ReloadDriver), on(0), on(0), on(1), on(1), on(1)]
    );
    let log = script.0.borrow();
    assert_eq!(log.calls[2].2, gpu_params(), "reload_driver as the wire example has it");
    assert!(log.calls[1..].iter().all(|(_, _, params)| *params == gpu_params()));
    assert_eq!(log.connections, 1);
    // One look a second: two on the first connection, three without a
    // pipe, three on the new one.
    assert_eq!(log.slept, vec![POLL; 8]);
    assert_eq!(log.now, Duration::from_secs(8));
    assert_eq!(log.notes.len(), 1, "{:?}", log.notes);
    assert!(log.notes[0].starts_with("waiting for the graphics driver to load again"));

    assert!(text.starts_with("GPUTuner power-ceiling override reload (source: service)\n1. "));
    assert!(text.contains(
        "1. Reload of the graphics driver: the service restarted the display adapter, begun at \
         2025-11-18 12:00:04 UTC; what came of it: the override is in force.\n"
    ), "{text}");
    assert!(text.contains(&format!("\nGPU {NVIDIA_LABEL}\n  what this app has done: on trial")));
    assert!(text.ends_with(
        "\nWhat came of the reload: the override is in force, on trial. The driver loaded the \
         values and reported exactly the planned change, and nothing else moved (on_trial).\n"
    ), "{text}");
    assert!(!text.contains("reload of the graphics driver: begun"), "no longer under way: {text}");
}

/// Runs `override reload --yes` from `begun` to a reload that ends at
/// `end`, the first look already seeing it.
fn reload_to(begun: &OverrideState, end: &OverrideState) -> Result<String, CliError> {
    let script = Script::reloading();
    script.answer(Method::ReloadDriver, reload_answer(begun, "restarting")).state(end);
    let result = script.run(&reload_yes(), false);
    assert!(script.done());
    result
}

#[test]
fn each_ending_is_said_by_name_with_its_line_and_exit_code() {
    let mut pending = under_way();
    pending.status = OverrideStatus::RemovalPending;
    pending.own = None;
    // Endings that are meant: exit code 0.
    for (begun, end, line) in [
        (
            under_way(),
            ended(OverrideStatus::OnTrial, true),
            "What came of the reload: the proof passed. The driver loaded the value and reported \
             exactly the planned change, and nothing else moved (on_trial).",
        ),
        (
            ceilings_under_way(),
            ended(OverrideStatus::OnTrial, false),
            "What came of the reload: the override is in force, on trial.",
        ),
        (
            pending.clone(),
            ended(OverrideStatus::None, false),
            "What came of the reload: the override is removed, and the driver reports the factory \
             values again (none).",
        ),
    ] {
        let text = reload_to(&begun, &end).unwrap();
        assert!(text.contains(&format!("\n{line}")), "{line:?} missing from:\n{text}");
    }
    // Endings that are not: exit code 1, with the take-away.
    for (begun, status, line, outcome, take_away) in [
        (
            under_way(),
            OverrideStatus::Ineffective,
            "What came of the reload: closed as ineffective. The maximum the values set did not \
             move, so the override does not work on this machine; the service deleted the \
             values, and reloaded the driver once more only if it held a part of them \
             (ineffective).",
            "ineffective",
            "The service has already deleted GPUTuner's values",
        ),
        (
            under_way(),
            OverrideStatus::Unexpected,
            "What came of the reload: closed as unexpected. The driver reported a change that was \
             not planned; the service deleted the values and reloaded the driver once more \
             (unexpected).",
            "unexpected",
            "The service has already deleted GPUTuner's values",
        ),
        (
            under_way(),
            OverrideStatus::ReloadFailed,
            "What came of the reload: closed as reload failed. The display adapter did not come \
             back as it should; the service deleted the values and restarted the adapter once \
             more. If the screen or the GPU is still not back, restart Windows (reload_failed).",
            "reload failed",
            "a restart of\nWindows",
        ),
        (
            under_way(),
            OverrideStatus::Written,
            "What came of the reload: still waiting. The driver loaded again but reports the \
             factory values, so the override is written and not in force (written).",
            "still waiting",
            "To take them away: gputuner override remove (from an elevated",
        ),
        (
            pending.clone(),
            OverrideStatus::RemovalPending,
            "What came of the reload: still waiting. The driver loaded again but still reports the \
             values that were deleted, so the removal is still pending (removal_pending).",
            "still waiting",
            "gputuner override reload --yes (from an elevated administrator terminal), or a \
             restart of Windows",
        ),
        (
            pending,
            OverrideStatus::OnTrial,
            "What came of the reload: the override is in force, on trial.",
            "in force",
            "gputuner override remove --now --yes",
        ),
    ] {
        let mut end = ended(status, false);
        if status == OverrideStatus::RemovalPending {
            end.own = None;
        }
        let (text, why) = unfinished(reload_to(&begun, &end));
        assert!(text.contains(&format!("\n{line}")), "{line:?} missing from:\n{text}");
        // The take-away is the last line.
        let take_away = take_away.replace('\n', " ");
        let last = text.lines().last().unwrap();
        assert!(last.contains(&take_away), "{take_away:?}: {text}");
        assert_eq!(
            why,
            format!(
                "'gputuner override reload' did not end where it was meant to ({outcome}); what \
                 holds now is said above"
            )
        );
    }
}

#[test]
fn ninety_seconds_without_an_end_say_so_and_how_to_look_again() {
    // The state stays under way: ninety looks, one a second.
    let script = Script::reloading();
    script.answer(Method::ReloadDriver, reload_result());
    for _ in 0..90 {
        script.state(&under_way());
    }
    let (text, why) = unfinished(script.run(&reload_yes(), false));
    assert!(script.done());
    let log = script.0.borrow();
    assert_eq!(log.now, WAIT_LIMIT);
    assert_eq!(log.slept.len(), 90);
    assert!(text.contains(
        "\nNo end within 90 s: the state still says that the reload begun at 2025-11-18 12:00:04 \
         UTC is under way. The service goes on by itself; to look again: gputuner override\n"
    ), "{text}");
    // The state shown is the last one read: still under way.
    assert!(text.contains("\n  reload of the graphics driver: begun at 2025-11-18 12:00:04 UTC"));
    assert!(why.contains("(timed out)"), "{why}");
    drop(log);

    // The service never comes back: what was seen last is said.
    let script = Script::reloading();
    script.answer(Method::ReloadDriver, reload_result()).disconnect(Method::GetOverride);
    script.no_pipe(89);
    let (text, _) = unfinished(script.run(&reload_yes(), false));
    assert!(script.done());
    assert!(text.contains("\nNo end within 90 s: the service's pipe is not there yet."), "{text}");
    // No state was read after the answer: the one the reload began with.
    assert!(text.contains("  reload of the graphics driver: begun at"), "{text}");
}

#[test]
fn windows_restart_needed_is_said_at_once_with_nothing_to_wait_for() {
    let script = Script::reloading();
    let mut begun = under_way();
    begun.reload_begun_at_unix_s = None;
    script.answer(Method::ReloadDriver, reload_answer(&begun, "windows_restart_needed"));
    let (text, why) = unfinished(script.run(&reload_yes(), false));
    assert!(script.done(), "nothing more was asked");
    assert!(script.0.borrow().slept.is_empty(), "nothing was waited for");
    assert!(text.contains(
        "1. Reload of the graphics driver: Windows answered that it cannot restart the display \
         adapter now, so a restart of Windows is needed (windows_restart_needed).\n"
    ), "{text}");
    assert!(text.contains(
        "\nWindows answered that it cannot restart the display adapter now: this machine needs a \
         restart of Windows for the driver to load again. Nothing else was done, and the override \
         stays written (written).\n"
    ), "{text}");
    assert!(why.contains("(windows restart needed)"), "{why}");
}

#[test]
fn a_pipe_served_by_somebody_else_or_another_refusal_stops_the_wait() {
    let script = Script::reloading();
    script.answer(Method::ReloadDriver, reload_result()).disconnect(Method::GetOverride);
    script.push(super::script::Step::Connect(Err(CliError::UntrustedPipe {
        owner: "S-1-5-21-1-2-3-1002".into(),
        server: "process 4321".into(),
    })));
    let error = script.run(&reload_yes(), false).unwrap_err();
    assert!(matches!(error, CliError::UntrustedPipe { .. }), "{error:?}");
    assert!(script.done());

    let script = Script::reloading();
    script.answer(Method::ReloadDriver, reload_result());
    script.refuse(Method::GetOverride, "unknown_method", "unknown method 'get_override'");
    let error = script.run(&reload_yes(), false).unwrap_err();
    assert!(matches!(error, CliError::OverrideServiceTooOld { .. }), "{error:?}");
}

#[test]
fn json_carries_the_answer_the_ending_and_the_state() {
    let script = Script::reloading();
    let end = ended(OverrideStatus::OnTrial, true);
    script.answer(Method::ReloadDriver, reload_result()).state(&end);
    let printed = script.run(&reload_yes(), true).unwrap();
    let out: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(out["outcome"], "proof_passed");
    assert_eq!(out["state"], serde_json::json!(end));
    let steps = out["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["step"], "reload_driver");
    assert_eq!(steps[0]["result"], reload_result());
    assert_eq!(steps[0]["outcome"], "proof_passed");
    // Not as meant: the same form, and exit code 1.
    let script = Script::reloading();
    script.answer(Method::ReloadDriver, reload_result());
    script.state(&ended(OverrideStatus::Unexpected, true));
    let (printed, _) = unfinished(script.run(&reload_yes(), true));
    let out: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(out["outcome"], "unexpected");
}

#[test]
fn a_refused_reload_is_the_services_sentence_and_waits_for_nothing() {
    let script = Script::reloading();
    let sentence = "there is nothing to reload: the override is none";
    script.refuse(Method::ReloadDriver, "not_available", sentence);
    let error = script.run(&reload_yes(), false).unwrap_err();
    assert!(matches!(&error, CliError::Refused(told) if told == sentence), "{error:?}");
    assert_eq!(failure_code(&error), 1);
    assert!(script.0.borrow().slept.is_empty());
    // The connection lost before the answer: whether it began is not known.
    let script = Script::reloading();
    script.disconnect(Method::ReloadDriver);
    // It is tried again for 10 s, and the service never comes back.
    script.no_pipe(10);
    let text = script.run(&reload_yes(), false).unwrap_err().to_string();
    assert!(
        text.contains("Whether 'gputuner override reload' began a reload of the graphics driver \
                       is not known: 'gputuner override' shows it"),
        "{text}"
    );
    // An older service.
    let script = Script::reloading();
    script.refuse(Method::ReloadDriver, "unknown_method", "unknown method 'reload_driver'");
    let text = script.run(&reload_yes(), false).unwrap_err().to_string();
    assert!(text.contains("does not know 'reload_driver' and cannot reload the graphics driver"));
}

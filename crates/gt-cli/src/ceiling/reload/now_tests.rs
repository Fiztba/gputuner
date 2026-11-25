//! Tests of `--now`: after the write and after the removal, a write or a
//! removal that fails sending no reload, and the proof's chain step by step
//! with each place it can stop. A scripted service answers; nothing here
//! reaches a service, the registry or any hardware.

use gt_core::{OverrideRequest, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::script::{reload_answer, reload_result, under_way, Script};
use super::wait_tests::{ceilings_under_way, ended, unfinished};
use crate::ceiling::apply::tests::written_state;
use crate::ceiling::{Action, Override};
use crate::failure_code;
use crate::source::CliError;
use crate::tune::tests::{example, NVIDIA};

/// `override apply --now --yes` with `request`.
fn apply_now(request: OverrideRequest) -> Override {
    Override { action: Action::ApplyNow { request, write: true }, gpu: None }
}

/// The `apply_override` example's result with `state`.
fn applied(state: &gt_core::OverrideState) -> Value {
    json!({ "state": state })
}

/// A `remove_override` result with `state`, nothing left alone.
fn removed(state: &gt_core::OverrideState) -> Value {
    json!({ "state": state, "left": [] })
}

/// The state after the proof's removal: pending, a reload under way when
/// `under` says so.
fn pending(under: bool) -> gt_core::OverrideState {
    let mut state = under_way();
    state.status = OverrideStatus::RemovalPending;
    state.own = None;
    if !under {
        state.reload_begun_at_unix_s = None;
    }
    state
}

#[test]
fn now_after_the_write_reloads_and_waits_until_the_override_is_in_force() {
    let script = Script::one_gpu();
    let mut written = written_state();
    written.own.as_mut().unwrap().proof = false;
    let request = OverrideRequest { power_ceiling_mw: Some(230_000), ..Default::default() };
    script.answer(Method::ApplyOverride, applied(&written));
    script.answer(Method::ReloadDriver, reload_answer(&ceilings_under_way(), "restarting"));
    script.state(&ended(OverrideStatus::OnTrial, false));
    let text = script.run(&apply_now(request.clone()), false).unwrap();
    assert!(script.done());
    let log = script.0.borrow();
    assert_eq!(log.calls[1].2, json!({ "gpu": NVIDIA, "request": request }));
    assert!(text.starts_with(
        "GPUTuner power-ceiling override apply --now (source: service)\n1. Written to the GPU's \
         driver key: raised ceilings, at 2025-11-18 12:00:00 UTC (written).\n     romOverride00:"
    ), "{text}");
    assert!(text.contains("\n2. Reload of the graphics driver: the service restarted"), "{text}");
    assert!(text.contains("To keep it, run 'gputuner override keep'"), "{text}");
    assert!(text.ends_with("(on_trial).\n"), "{text}");
}

#[test]
fn now_after_the_removal_reloads_and_waits_until_the_factory_values_are_back() {
    let script = Script::one_gpu();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    script.disconnect(Method::GetOverride).connects().state(&ended(OverrideStatus::None, true));
    let remove = Override { action: Action::RemoveNow { yes: true }, gpu: None };
    let text = script.run(&remove, false).unwrap();
    assert!(script.done());
    assert!(text.starts_with(
        "GPUTuner power-ceiling override remove --now (source: service)\n1. Removal: Done: every \
         value that was still as GPUTuner wrote it was deleted from the GPU's driver key. \
         (removal_pending)\n2. Reload of the graphics driver:"
    ), "{text}");
    assert!(text.contains("\n  what this app has done: it has written no power-ceiling override\n"));
    assert!(text.ends_with(
        "\nWhat came of the reload: the override is removed, and the driver reports the factory \
         values again (none).\n"
    ), "{text}");
    // A removal that leaves nothing pending has nothing to reload.
    let script = Script::one_gpu();
    script.answer(Method::RemoveOverride, removed(&ended(OverrideStatus::None, false)));
    let text = script.run(&remove, false).unwrap();
    assert!(script.done(), "no reload was asked");
    assert!(text.ends_with("\nThere is nothing to reload: the driver holds none of GPUTuner's values.\n"));
}

#[test]
fn a_write_or_a_removal_that_fails_sends_no_reload() {
    let sentence = "no proof has passed on this GPU model, firmware version and driver yet";
    let script = Script::one_gpu();
    script.refuse(Method::ApplyOverride, "proof_needed", sentence);
    let ceilings = OverrideRequest { power_ceiling_mw: Some(230_000), ..Default::default() };
    let error = script.run(&apply_now(ceilings), false).unwrap_err();
    assert!(matches!(&error, CliError::Refused(told) if told == sentence), "{error:?}");
    assert!(script.done(), "nothing after the refusal");
    assert!(!script.methods().iter().any(|(_, m)| *m == Method::ReloadDriver));

    let script = Script::one_gpu();
    script.refuse(Method::RemoveOverride, "not_available", "nothing to remove");
    let remove = Override { action: Action::RemoveNow { yes: true }, gpu: None };
    let error = script.run(&remove, false).unwrap_err();
    assert!(matches!(error, CliError::Refused(_)), "{error:?}");
    assert!(script.done());

    // Refused for its rights: exit code 3, nothing reloaded.
    let script = Script::one_gpu();
    script.refuse(Method::ApplyOverride, "access_denied", "this needs the override level");
    let error = script.run(&apply_now(OverrideRequest::proof()), false).unwrap_err();
    assert_eq!(failure_code(&error), 3);
    assert!(script.done());
}

/// The proof's chain as far as its first reload: the write, and the reload
/// answered `restarting`.
fn proof_written(script: &Script) {
    script.answer(Method::ApplyOverride, applied(&written_state()));
    script.answer(Method::ReloadDriver, reload_result());
}

#[test]
fn the_proof_runs_write_reload_check_remove_reload_check() {
    let script = Script::one_gpu();
    proof_written(&script);
    script.disconnect(Method::GetOverride).no_pipe(2).connects();
    script.refuse(Method::GetOverride, "starting", "still starting");
    script.state(&ended(OverrideStatus::OnTrial, true));
    // The removal goes through a connection made after the wait ended.
    script.connects();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    script.state(&pending(true)).disconnect(Method::GetOverride).connects();
    script.state(&ended(OverrideStatus::None, true));
    let text = script.run(&apply_now(OverrideRequest::proof()), false).unwrap();
    assert!(script.done(), "every step was taken");
    let sent: Vec<Method> = script.methods().into_iter().map(|(_, m)| m).collect();
    let order: Vec<Method> = sent.into_iter().filter(|m| *m != Method::GetOverride).collect();
    assert_eq!(
        order,
        [
            Method::GetSystem,
            Method::ApplyOverride,
            Method::ReloadDriver,
            Method::RemoveOverride,
            Method::ReloadDriver,
        ]
    );
    let log = script.0.borrow();
    assert_eq!(log.calls[1].2, example("apply_override.request.json")["params"]);
    assert_eq!(log.connections, 3, "a new connection after each wait, and one in the second");
    drop(log);
    for step in [
        "\n1. Written to the GPU's driver key: the proof, which raises nothing, at 2025-11-18 \
         12:00:00 UTC (written).\n",
        "\n2. Reload of the graphics driver: the service restarted the display adapter, begun at \
         2025-11-18 12:00:04 UTC; what came of it: the proof passed.\n",
        "\n3. Removal: Done: every value that was still as GPUTuner wrote it was deleted from the \
         GPU's driver key. (removal_pending)\n",
        "\n4. Reload of the graphics driver: the service restarted the display adapter, begun at \
         2025-11-18 12:00:04 UTC; what came of it: the driver reports the factory values again.\n",
    ] {
        assert!(text.contains(step), "{step:?} missing from:\n{text}");
    }
    assert!(text.ends_with(&format!("\n{}\n", super::now::PROOF_DONE)), "{text}");

    // --json: the four steps, the end and the state.
    let script = Script::one_gpu();
    proof_written(&script);
    script.state(&ended(OverrideStatus::OnTrial, true));
    // The removal goes through a connection made after the wait ended.
    script.connects();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    script.state(&ended(OverrideStatus::None, true));
    let printed = script.run(&apply_now(OverrideRequest::proof()), true).unwrap();
    let out: Value = serde_json::from_str(&printed).unwrap();
    let steps: Vec<&str> =
        out["steps"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect();
    assert_eq!(steps, ["apply_override", "reload_driver", "remove_override", "reload_driver"]);
    assert_eq!(out["outcome"], "proof_done");
    assert_eq!(out["state"]["status"], "none");
}

#[test]
fn the_proof_stops_where_its_first_reload_does_not_pass() {
    // Windows asks for a restart of Windows: the proof goes the long way.
    let script = Script::one_gpu();
    script.answer(Method::ApplyOverride, applied(&written_state()));
    script.answer(Method::ReloadDriver, reload_answer(&written_state(), "windows_restart_needed"));
    let (text, why) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done(), "nothing was removed");
    assert!(text.contains("\n2. Reload of the graphics driver: Windows answered"), "{text}");
    assert!(text.contains("To take them away: gputuner override remove (from an elevated"));
    assert_eq!(
        why,
        "'gputuner override apply --now' did not end where it was meant to (windows restart \
         needed); what holds now is said above"
    );

    // The check found that the maximum did not move.
    let script = Script::one_gpu();
    proof_written(&script);
    script.state(&ended(OverrideStatus::Ineffective, true));
    let (text, _) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done(), "nothing was removed: the service had deleted the values");
    assert!(text.contains("\nWhat came of the reload: closed as ineffective."), "{text}");
    assert!(text.contains("The service has already deleted GPUTuner's values"), "{text}");

    // Ninety seconds without an end.
    let script = Script::one_gpu();
    proof_written(&script);
    for _ in 0..90 {
        script.state(&under_way());
    }
    let (text, _) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done());
    assert!(text.contains("\nNo end within 90 s:"), "{text}");

    // The reload itself is refused after the write: the write is said, then
    // where it stopped and which command takes the values away.
    let script = Script::one_gpu();
    script.answer(Method::ApplyOverride, applied(&written_state()));
    script.refuse(Method::ReloadDriver, "not_available", "Windows is running in Safe Mode");
    let (text, why) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done());
    assert!(text.starts_with(
        "GPUTuner power-ceiling override apply --now (source: service)\n1. Written"
    ), "{text}");
    assert!(text.contains("\nStopped: Windows is running in Safe Mode. The state above"), "{text}");
    assert!(text.contains("To take them away: gputuner override remove (from an elevated"));
    assert!(why.contains("(stopped)"), "{why}");
}

#[test]
fn the_proof_stops_where_its_removal_or_its_second_reload_does_not_end_as_it_should() {
    // The removal is refused: stopped, with the proof in force.
    let script = Script::one_gpu();
    proof_written(&script);
    script.state(&ended(OverrideStatus::OnTrial, true));
    // The removal goes through a connection made after the wait ended.
    script.connects();
    script.refuse(Method::RemoveOverride, "not_available", "an apply is in progress");
    let (text, _) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done());
    assert!(text.contains("\nStopped: an apply is in progress."), "{text}");
    assert!(text.contains("To take them away: gputuner override remove --now --yes"), "{text}");
    assert!(!text.contains("\n3. "), "{text}");

    // The removal leaves nothing pending.
    let script = Script::one_gpu();
    proof_written(&script);
    script.state(&ended(OverrideStatus::OnTrial, true));
    // The removal goes through a connection made after the wait ended.
    script.connects();
    script.answer(Method::RemoveOverride, removed(&ended(OverrideStatus::OnTrial, true)));
    let (text, _) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done());
    assert!(text.contains(
        "\nThe removal left nothing pending (on_trial), so the driver was not reloaded.\n"
    ), "{text}");

    // The second reload ends with the removal still pending.
    let script = Script::one_gpu();
    proof_written(&script);
    script.state(&ended(OverrideStatus::OnTrial, true));
    // The removal goes through a connection made after the wait ended.
    script.connects();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    script.state(&pending(false));
    let (text, why) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(script.done());
    assert!(text.contains("\n4. Reload of the graphics driver:"), "{text}");
    assert!(text.contains("so the removal is still pending (removal_pending)."), "{text}");
    assert!(text.contains("gputuner override reload --yes (from an elevated"), "{text}");
    assert!(why.contains("(still waiting)"), "{why}");

    // The second reload fails: the service closed it as reload_failed.
    let script = Script::one_gpu();
    proof_written(&script);
    script.state(&ended(OverrideStatus::OnTrial, true));
    // The removal goes through a connection made after the wait ended.
    script.connects();
    script.answer(Method::RemoveOverride, removed(&pending(false)));
    script.answer(Method::ReloadDriver, reload_answer(&pending(true), "restarting"));
    let mut failed = pending(false);
    failed.status = OverrideStatus::ReloadFailed;
    script.state(&failed);
    let (text, _) = unfinished(script.run(&apply_now(OverrideRequest::proof()), false));
    assert!(text.contains("closed as reload failed"), "{text}");
}

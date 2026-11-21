//! Tests of the words: the state while a reload is under way, from the wire
//! example of `reload_driver`; the status `reload_failed`; the new words for
//! waiting on the driver; and how busy the GPU is said to be. No hardware.

use gt_core::OverrideStatus;

use super::script::under_way;
use super::text::{busy_line, take_away, RELOAD_DOES};
use super::Busy;
use crate::ceiling::remove::{removed, PENDING};
use crate::ceiling::text::{restart_words, state_lines, status_words, BOTH_WAYS};
use crate::tune::tests::NVIDIA_LABEL;

#[test]
fn a_reload_under_way_says_when_it_began_from_the_wire_example() {
    let mut out = String::new();
    state_lines(&mut out, NVIDIA_LABEL, &under_way());
    let expected = format!(
        "
GPU {NVIDIA_LABEL}
  what this app has done: written: its override values are in the GPU's driver key, byte for \
byte as it wrote them (written)
  reload of the graphics driver: begun at 2025-11-18 12:00:04 UTC, and under way: the display \
adapter is being restarted, and what came of it is said here once the driver has loaded again
  what was written: the proof, which raises nothing, at 2025-11-18 12:00:00 UTC
    romOverride00: total board power maximum: factory value 140.0 W, new value 139.0 W
      bytes 950625004af4a3080004f81e0200
  load of the driver: still needed: nothing has changed for the GPU yet, because the driver \
reads these values only when it loads; it loads again with gputuner override reload, which reloads \
the graphics driver now (the screen goes black for a moment), or the next restart of Windows
"
    );
    assert!(out.starts_with(&expected), "{out}");
    // Without the time, there is no such line.
    let mut state = under_way();
    state.reload_begun_at_unix_s = None;
    let mut out = String::new();
    state_lines(&mut out, NVIDIA_LABEL, &state);
    assert!(!out.contains("reload of the graphics driver"), "{out}");
}

#[test]
fn reload_failed_is_said_in_words_with_its_wire_name() {
    let mut state = under_way();
    state.status = OverrideStatus::ReloadFailed;
    assert_eq!(
        status_words(&state),
        "reload failed: it restarted the display adapter to load or to unload its override \
         values, and the adapter did not come back as it should; it deleted its values and \
         restarted the adapter once more, and if the GPU is still not back, a restart of Windows \
         brings the factory values back (reload_failed)"
    );
    // The removal's outcome: nothing was left to delete.
    let text = removed("service", NVIDIA_LABEL, &state, &[]);
    assert!(text.contains("\nNothing was left to delete: the service had already deleted"), "{text}");
    assert!(take_away(&state, "").starts_with("The service has already deleted"));
}

#[test]
fn waiting_on_the_driver_gives_both_ways() {
    assert_eq!(
        BOTH_WAYS,
        "gputuner override reload, which reloads the graphics driver now (the screen goes black \
         for a moment), or the next restart of Windows"
    );
    assert!(restart_words(true).ends_with(&format!("it loads again with {BOTH_WAYS}")));
    assert_eq!(restart_words(false), "done: the driver has loaded again since the values were written");
    let mut state = under_way();
    state.status = OverrideStatus::RemovalPending;
    assert_eq!(
        status_words(&state),
        "removal pending: it has deleted its override values, but the driver holds the values it \
         loaded until it loads again: gputuner override reload, which reloads the graphics driver \
         now (the screen goes black for a moment), or the next restart of Windows \
         (removal_pending)"
    );
    assert_eq!(
        PENDING,
        "The removal is pending: the driver holds the values it loaded until it loads again. To be \
         back at the factory values: gputuner override reload, which reloads the graphics driver \
         now (the screen goes black for a moment), or the next restart of Windows."
    );
}

#[test]
fn what_a_reload_does_and_how_busy_the_gpu_is() {
    for part in [
        "restarts the GPU's display adapter",
        "The screen goes black for a moment",
        "a program that is using the GPU at that moment may lose its picture or end",
    ] {
        assert!(RELOAD_DOES.contains(part), "{part:?}");
    }
    let idle = Busy { graphics: Some(0), encoder: Some(0), decoder: None };
    assert_eq!(busy_line(&Ok(idle)), None);
    let busy = Busy { graphics: Some(97), encoder: Some(0), decoder: Some(14) };
    assert_eq!(
        busy_line(&Ok(busy)).unwrap(),
        "The GPU is not idle in the latest telemetry: graphics 97 %, video decoder 14 %. A program \
         is using it."
    );
    let unknown = busy_line(&Err("the service did not answer".into())).unwrap();
    assert_eq!(
        unknown,
        "How busy the GPU is could not be told from the latest telemetry (the service did not \
         answer)."
    );
}

#[test]
fn each_state_says_which_command_takes_the_values_away() {
    let flag = " --gpu g1";
    for (status, part) in [
        (OverrideStatus::None, "Nothing of GPUTuner's is left to take away."),
        (OverrideStatus::Written, "gputuner override remove --gpu g1 (from an elevated"),
        (OverrideStatus::OnTrial, "gputuner override remove --now --yes --gpu g1, or"),
        (OverrideStatus::Kept, "gputuner override remove --now --yes --gpu g1, or"),
        (OverrideStatus::RemovalPending, "gputuner override reload --yes --gpu g1 (from an"),
        (OverrideStatus::Unexpected, "a restart of Windows brings the factory values back"),
        (OverrideStatus::RemovedExternally, "no longer in the GPU's driver key as it wrote them"),
        (OverrideStatus::Unknown, "gputuner override remove --offline"),
    ] {
        let mut state = under_way();
        state.status = status;
        let told = take_away(&state, flag);
        assert!(told.contains(part), "{status:?}: {told}");
    }
}

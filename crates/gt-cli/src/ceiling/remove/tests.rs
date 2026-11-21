//! Tests of what `override remove` prints for people, from the wire example
//! and from states made from it: a removal that leaves nothing, one that is
//! pending, and values left alone because somebody else changed them. No
//! hardware.

use gt_core::{KeyValue, OverrideState, OverrideStatus};

use super::{removed, PENDING};
use crate::ceiling::apply::tests::written_state;
use crate::ceiling::text::JSON_NOTE;
use crate::tune::tests::{example, NVIDIA_LABEL};

/// The state and the values left alone of the `remove_override` example.
fn example_removal() -> (OverrideState, Vec<KeyValue>) {
    let result = example("remove_override.response.json")["result"].clone();
    let state = serde_json::from_value(result["state"].clone()).unwrap();
    let left = serde_json::from_value(result["left"].clone()).unwrap();
    (state, left)
}

#[test]
fn the_wire_example_deleted_everything() {
    let (state, left) = example_removal();
    let text = removed("service", NVIDIA_LABEL, &state, &left);
    let expected = format!(
        "GPUTuner power-ceiling override remove (source: service)
Done: every value that was still as GPUTuner wrote it was deleted from the GPU's driver key.

GPU {NVIDIA_LABEL}
  what this app has done: it has written no power-ceiling override
  firmware image: 262148 bytes, SHA-256 \
5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, taken 2025-11-10 16:00:00 UTC, \
kept in the data folder
  factory values (firmware version 95.06.25.00.4A):
    total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W
    board input current: minimum 1.0 A, default 9.8 A, maximum 9.8 A
    core rail: minimum 0.001 A, default 150.0 A, maximum 150.0 A
  values in the GPU's driver key: none

{JSON_NOTE}
"
    );
    assert_eq!(text, expected);
}

#[test]
fn a_pending_removal_and_values_left_alone_are_said() {
    // What was written, then changed by somebody else: one value left alone.
    let mut left = written_state().key_values;
    left[0].own = false;
    left[0].data_hex = "950625004af4a3080004c0d40100".into();
    left[0].record.as_mut().unwrap().value = 120_000;
    let (mut state, _) = example_removal();
    state.status = OverrideStatus::RemovalPending;
    state.key_values = left.clone();
    let text = removed("service", NVIDIA_LABEL, &state, &left);
    let start = "GPUTuner power-ceiling override remove (source: service)
Done: every value that was still as GPUTuner wrote it was deleted from the GPU's driver key.
Left alone, because somebody else changed them after GPUTuner wrote them; they are not \
GPUTuner's to delete:
  romOverride00: sets the maximum of the total board power policy to 120.0 W; the factory value \
is 140.0 W (only for the firmware version whose bytes are 950625004a)
    bytes 950625004af4a3080004c0d40100
";
    assert!(text.starts_with(&format!("{start}{PENDING}\n\nGPU {NVIDIA_LABEL}\n")), "{text}");
    assert!(text.contains("  what this app has done: removal pending: it has deleted its override"));
    // Not marked as GPUTuner's own in the key.
    assert!(text.contains("\n    romOverride00: sets the maximum"), "{text}");
    assert!(PENDING.contains("the driver holds the values it loaded until it loads again"));
    assert!(PENDING.contains("gputuner override reload") && PENDING.contains("restart of Windows"));
}

#[test]
fn every_status_after_a_removal_has_its_first_line() {
    let (mut state, left) = example_removal();
    for (status, first) in [
        (OverrideStatus::None, "Done: every value"),
        (OverrideStatus::RemovedExternally, "Done: every value"),
        (OverrideStatus::Written, "GPUTuner's override is still written"),
        (OverrideStatus::Unknown, "What the removal did is not known"),
    ] {
        state.status = status;
        let text = removed("service", NVIDIA_LABEL, &state, &left);
        let second = text.lines().nth(1).unwrap();
        assert!(second.starts_with(first), "{status:?}: {text}");
        assert!(!text.contains(PENDING), "{status:?}: {text}");
    }
}

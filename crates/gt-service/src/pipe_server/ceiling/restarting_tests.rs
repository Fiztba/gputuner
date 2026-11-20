//! The wire's answer to a change asked for while a display adapter
//! restarts and the engine in use has closed its hardware: `unavailable`,
//! the "not now" of a stopping service, with the engine's sentence.

use gt_engine::{OverrideError, TuningError};
use gt_ipc::ErrorCode;

use super::super::super::tuning::failure_for;
use super::override_failure;

#[test]
fn a_change_while_the_adapter_restarts_is_answered_unavailable_with_the_engine_sentence() {
    let (code, message) = failure_for(&TuningError::AdapterRestarting, None);
    assert_eq!((code, message.as_str()), (ErrorCode::Unavailable, gt_engine::ADAPTER_RESTARTING));
    let (code, message) = override_failure(&OverrideError::AdapterRestarting);
    assert_eq!((code, message.as_str()), (ErrorCode::Unavailable, gt_engine::ADAPTER_RESTARTING));
    assert!(message.contains("the graphics adapter is restarting"), "{message}");
    assert!(message.contains("try again in a moment"), "{message}");
}

//! A calibration of the adapter power budget, and its clamp, while the
//! service runs, and a calibration when it stops ("The calibration" and "The
//! clamp" in `docs/ARCHITECTURE.md`).
//!
//! - **The passes.** The watch hands the engine in use every sample its
//!   sampler takes ([`feed_calibration`]), in order: each pass's readings
//!   move a calibration under way on, and one may set the cap on the
//!   processor's frequency to its floor (**which writes the power plan**),
//!   start or stop the load, or end the run. So each passes through the gate
//!   for changes to hardware; once the service is stopping, and in Safe
//!   Mode, the samples are let go of unread. A look without a sample ends a
//!   run whose readings stopped coming. Every line is logged: every phase,
//!   every end with its sentence and the client's account.
//! - **The clamp.** With the budget on, the same passes feed the clamp's
//!   governor, through the same gate: a pass may set, move or take away the
//!   budget's cap on the processor's frequency (**which writes the power
//!   plan**, through the cap's own control, journal first), and a look
//!   without a sample lets go when no pass has come for ten seconds. Every
//!   move, with the draws that caused it, and every change of the clamp's
//!   status is logged. A stop and a shutdown put the budget's cap back as
//!   for any cap.
//! - **The stop.** A stop of the service and a shutdown of Windows end a
//!   calibration under way ([`calibration_at_stop`]): the load is stopped
//!   and a cap it set is taken away, before the cap's own put-back.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::Receiver;

use gt_engine::{Engine, SampleEvent};

use super::cpu_cap::stop_words;
use super::Stopping;
use crate::log;
use crate::slot::EngineSlot;

/// Hands the engine in use every sample that has arrived on `samples` since
/// the last call ([`Engine::calibration_sample`]), then gives it one look
/// without a sample ([`Engine::calibration_tick`]), each through the gate
/// for changes to hardware, and logs every line they answer. With no
/// calibration under way each sample costs one look at memory. Returns how
/// many samples were handed on.
///
/// A sample whose handling panics is that sample's loss only; the panic is
/// in the log.
pub fn feed_calibration(
    engine: &Engine,
    slot: &EngineSlot,
    samples: &Receiver<SampleEvent>,
) -> usize {
    let mut fed = 0;
    for event in samples.try_iter() {
        let pass = || slot.change_hardware(|| engine.calibration_sample(&event)).ok();
        if let Some(lines) = catch_unwind(AssertUnwindSafe(pass)).ok().flatten() {
            fed += 1;
            for line in &lines {
                log::line(line);
            }
        }
    }
    let tick = || slot.change_hardware(|| engine.calibration_tick()).ok();
    for line in catch_unwind(AssertUnwindSafe(tick)).ok().flatten().unwrap_or_default() {
        log::line(&line);
    }
    fed
}

/// Ends a calibration under way for a stop of the service or a shutdown of
/// Windows ([`Engine::end_calibration`]): the load is stopped, and a cap it
/// set taken away, which **writes the power plan**. Logs what came of it.
/// Called by the stop once the gate for changes is closed, before the cap's
/// own put-back.
///
/// A panic in it is logged by the panic hook; a cap left in the plan is
/// then the cap's put-back's, and the next start's.
pub(super) fn calibration_at_stop(engine: &Engine, stopping: Stopping) {
    let end = || engine.end_calibration(stop_words(stopping));
    for line in catch_unwind(AssertUnwindSafe(end)).unwrap_or_default() {
        log::line(&format!("stopping: {line}"));
    }
}

/// The line about a calibration under way when a run ends without winding
/// down; `None` when none is. One look at memory
/// ([`Engine::calibration_step_under_way`]): it cannot reach a backend, so
/// it cannot hang on the driver a thread is stuck in. (Until 2026-12-02 it
/// asked for the budget's whole state, which with the budget off reads the
/// GPUs' controls.)
pub(super) fn calibration_left_line(engine: &Engine) -> Option<String> {
    let step = engine.calibration_step_under_way()?;
    let step = serde_json::to_value(step).ok();
    let step = step.as_ref().and_then(serde_json::Value::as_str).unwrap_or("?").to_owned();
    Some(format!(
        "stopping: the calibration ({step}) under way is not ended, because the process is ended \
         without winding down: its load ends with the process, nothing is stored, and a cap it \
         set is put back when the service starts next"
    ))
}

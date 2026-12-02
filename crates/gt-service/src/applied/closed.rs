//! A stop of the service while the engine in use has closed its hardware,
//! because a display adapter restarts ([`super::settle_at_stop`]).

use gt_engine::{Engine, Settle};

use super::{applied_states, applied_text, Stopping};
use crate::log;

/// What a stop does while the engine in use has closed its hardware,
/// because a display adapter is restarting: it writes nothing to hardware
/// and puts nothing back (a closed engine refuses it). The record of a
/// start-up apply is settled as "stopped" as at every orderly stop, which
/// writes the service's own file only, and at a shutdown of Windows so is
/// the record of a first run under an override, in the override journal
/// (`settle_first_runs_at_shutdown`); what is applied stays in the
/// journal, and the next start of the service settles it from what the
/// hardware then holds. **Except, at a shutdown of Windows, a limit above
/// its control's factory maximum** (since 2026-12-02): its entry is
/// closed, with an incident that says that nothing was put back, because
/// the value does not outlive the shutdown and an entry of such a limit
/// found at the next start is the safeguard's sign of a crash, which set
/// a kept profile aside for a shutdown the user made
/// ([`Engine::settle_tuning_at_shutdown_while_closed`]). Not at a stop of
/// the service alone: the adapter that restarts may be another GPU's,
/// and the value is then still in force when the service is gone.
pub(super) fn settle_while_closed(engine: &Engine, stopping: Stopping) {
    if stopping != Stopping::Failed {
        for line in engine.settle_start_up_apply(Settle::Stopped) {
            log::line(&line);
        }
    }
    super::settle_first_runs_at_shutdown(engine, stopping);
    if stopping == Stopping::Shutdown {
        for line in engine.settle_tuning_at_shutdown_while_closed() {
            log::line(&line);
        }
    }
    let applied = applied_states(engine);
    if applied.is_empty() {
        log::line(
            "stopping: the engine has closed its hardware while a display adapter restarts, and \
             nothing is applied, so nothing is written",
        );
    }
    for state in &applied {
        log::line(&format!(
            "stopping: the engine has closed its hardware while a display adapter restarts, so \
             what is applied to GPU {} ({}) is not put back and nothing is written; its journal \
             entry stays, and the next start of the service settles it from what the hardware \
             then holds",
            state.gpu,
            applied_text(state)
        ));
    }
}

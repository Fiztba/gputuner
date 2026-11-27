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
/// hardware then holds.
pub(super) fn settle_while_closed(engine: &Engine, stopping: Stopping) {
    if stopping != Stopping::Failed {
        for line in engine.settle_start_up_apply(Settle::Stopped) {
            log::line(&line);
        }
    }
    super::settle_first_runs_at_shutdown(engine, stopping);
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

//! The cap on the processor's frequency while the service runs and when it
//! stops ("The cap as a control set by hand" in `docs/ARCHITECTURE.md`).
//!
//! - **The watch.** At the pace of the watch over what is applied, the
//!   engine looks at an applied cap ([`cap_look`]): a change of the active
//!   power plan moves the cap to the new plan, and a value somebody else
//!   replaced drops it. Either may **write the power plan**, so the look
//!   passes through the gate for changes to hardware. Every line is logged.
//! - **The stop.** A stop of the service and a shutdown of Windows both put
//!   the cap back ([`cap_at_stop`]), because the setting would otherwise
//!   still be in the plan at the next start; also while the engine has
//!   closed its hardware, because the cap has nothing to do with the GPU.
//!   It is done before anything is asked of the driver, so that a driver
//!   call that hangs cannot keep the cap in the plan.

use std::panic::{catch_unwind, AssertUnwindSafe};

use gt_engine::Engine;

use super::Stopping;
use crate::log;
use crate::slot::EngineSlot;

/// Gives the engine in use one look at an applied cap
/// ([`Engine::check_cpu_cap`]) through the gate for changes to hardware,
/// and logs every line it answers. Once the service is stopping, and in
/// Safe Mode, it does nothing. With no cap applied it costs one look at
/// memory.
///
/// A panic in it is this look's loss only; the panic is in the log.
pub fn cap_look(engine: &Engine, slot: &EngineSlot) {
    let look = || slot.change_hardware(|| engine.check_cpu_cap()).ok();
    let lines = catch_unwind(AssertUnwindSafe(look));
    for line in lines.ok().flatten().unwrap_or_default() {
        log::line(&line);
    }
}

/// The words of the log for why the cap is put back at a stop.
pub(super) fn stop_words(stopping: Stopping) -> &'static str {
    match stopping {
        Stopping::Requested => "for a stop of the service",
        Stopping::Shutdown => "for a shutdown of Windows",
        Stopping::Failed => "for a stop of the service after a failure",
    }
}

/// Puts the cap back for a stop of the service or a shutdown of Windows
/// ([`Engine::put_back_cpu_cap`]), which **writes the power plan** where it
/// still holds this app's cap, and logs what came of it. Called by the stop
/// once the gate for changes is closed, on its own thread.
///
/// A panic in it is logged by the panic hook; the journal then keeps the
/// entry, and the next start of the service puts the cap back.
pub(super) fn cap_at_stop(engine: &Engine, stopping: Stopping) {
    let put_back = || engine.put_back_cpu_cap(stop_words(stopping));
    for line in catch_unwind(AssertUnwindSafe(put_back)).unwrap_or_default() {
        log::line(&format!("stopping: {line}"));
    }
}

/// The line about the cap when a run ends without winding down; `None`
/// when the journal holds no entry. From memory: reads nothing.
pub(super) fn cap_left_line(engine: &Engine) -> Option<String> {
    let entry = engine.cpu_cap_entry()?;
    Some(format!(
        "stopping: the cap of {} MHz on the processor's frequency in the power plan {} is left as \
         it is, because the process is ended without winding down; the next start of the service \
         puts it back",
        entry.applied_mhz, entry.plan
    ))
}

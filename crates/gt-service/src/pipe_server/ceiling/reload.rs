//! `reload_driver`: **restarts the GPU's display adapter**, so that the
//! graphics driver loads again and reads its key ("Without a restart of
//! Windows" in `docs/ARCHITECTURE.md`, "How the sequence is carried out").
//! It needs `override`, passes through the gate for changes to hardware
//! (refused in Safe Mode and once the service has begun to stop), and is
//! `unavailable` while the engine is closed.
//!
//! The request does steps 1 to 5 and is answered as soon as Windows has
//! answered the restart; what comes of the reload is decided by the engine
//! that the adapter's return brings ([`gt_engine::Engine::override_at_start`]),
//! and the supervisor counts the wait for it
//! ([`crate::supervisor::RELOAD_WAIT`]):
//!
//! 0. Inside the gate, the engine the session found must still be the one
//!    in use: one that was replaced while the request waited is refused,
//!    `unavailable`, and nothing is closed or restarted.
//! 1. to 3. The engine checks, puts back what this app has applied, and
//!    records that a reload begins, journal first
//!    ([`gt_engine::Engine::begin_reload`]); the adapter is found among the
//!    present ones as the watch finds it ([`Adapters::adapter_of`]).
//! 4. The engine closes, with the limit the watch uses. A backend that does
//!    not close in time: no restart is made, the record is taken back,
//!    discovery is woken, and the answer is `unavailable`.
//! 5. Windows is asked to restart the adapter, through the watch's seam.
//!    Restarted: `restarting`. A restart of the computer is needed: the
//!    record is taken back, discovery is woken, `windows_restart_needed`.
//!    A failure before Windows was asked (opening the device, setting the
//!    parameters): the same, answered as an error. A call to the class
//!    installer that failed, or whose answer could not be read, may have
//!    restarted the adapter: it is treated as restarting, and the record
//!    stays, so that the adapter's return, or the wait for it, decides.
//!    Whether the restart is known to have happened goes into the record:
//!    Windows' answer "restarted", or the watch seeing the adapter stop, go
//!    or arrive once Windows was asked ([`Adapters::arm_restart`]). Without
//!    it, a driver found at its factory values afterwards is no verdict
//!    (brief P46-F, finding 1).
//!
//! Every step is logged with the client's account.

use std::sync::Arc;

use gt_core::ceiling::ReloadAnswer;
use gt_core::GpuId;
use gt_engine::{Engine, OverrideError, ReloadBegun};
use gt_ipc::methods as m;
use gt_platform::adapter_restart::RestartOutcome;
use serde_json::Value;

use super::super::dispatch::{parse, reply, starting};
use super::super::session::{Failure, Session};
use super::super::tuning::{code_name, logged_on_panic, not_made, shown, SHOWN_ID_CHARS};
use super::super::STARTING_MESSAGE;
use super::write::{override_failure, status_name, OVERRIDE_TEXT_CHARS};
use crate::adapters::Adapters;
use crate::log;
use crate::slot::EngineSlot;

/// What a request came to: the log lines (each ready for the log, without
/// the `override: ` in front) and the answer.
pub type Reloaded = (Vec<String>, Result<m::ReloadDriverResult, Failure>);

impl Session {
    /// Answers `reload_driver`. Reached only by a client found to hold
    /// `override`. **Restarts the GPU's display adapter** through the watch's
    /// seam, once the engine has recorded the reload and closed. Every
    /// request leaves its lines in the log before the answer is sent.
    pub(in super::super) fn reload_driver(&self, params: Value) -> Result<Value, Failure> {
        let call = format!("reload_driver by {}", self.who());
        let Some(engine) = self.engine() else {
            log::line(&format!("override: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let p = match parse::<m::ReloadDriver>(params) {
            Ok(p) => p,
            Err(failure) => {
                log::line(&format!(
                    "override: {call}: refused: {} ({})",
                    shown(&failure.1, OVERRIDE_TEXT_CHARS),
                    code_name(failure.0)
                ));
                return Err(failure);
            }
        };
        let who = self.who().to_owned();
        let (lines, answer) = logged_on_panic(&call, || {
            reload_driver(&self.ctx.slot, &self.ctx.adapters, &engine, &p.gpu, &who)
        });
        for line in lines {
            log::line(&format!("override: {line}"));
        }
        let result = answer?;
        reply::<m::ReloadDriver>(result)
    }
}

/// The request `reload_driver` of the client `who` on `gpu`, on `engine`,
/// the engine in use: see the module documentation. **Restarts the GPU's
/// display adapter** through `adapters` when every step before it held, and
/// **writes to hardware** when something applied is put back first.
pub fn reload_driver(
    slot: &EngineSlot,
    adapters: &Arc<Adapters>,
    engine: &Arc<Engine>,
    gpu: &GpuId,
    who: &str,
) -> Reloaded {
    let asked = format!("reload_driver by {who} on GPU {}", shown(gpu.as_str(), SHOWN_ID_CHARS));
    match slot.change_hardware(|| reload_in_gate(slot, adapters, engine, gpu, who, &asked)) {
        Ok(done) => done,
        Err(why) => {
            let (line, failure) = not_made(&asked, why);
            let line = format!("{line} ({}); nothing was restarted", code_name(failure.0));
            (vec![line], Err(failure))
        }
    }
}

/// What the request is refused with when the engine its session found was
/// replaced while it waited for the gate.
pub const ENGINE_REPLACED: &str = "the engine in use was replaced while this request waited \
    (hardware discovery found more, or a display adapter came back), so nothing was restarted; \
    connect again and ask again";

/// The request, with the gate for changes to hardware held throughout: a
/// stop that begins meanwhile waits for Windows' answer.
///
/// The engine is the one the session found before the gate was had. It
/// must still be the engine in the slot (brief P46-F, finding 3): otherwise
/// the close below would leave the engine in use open, sampling and
/// holding, while Windows restarts the adapter. Inside the gate the slot
/// keeps its engine: an engine is taken into use by the supervisor only
/// after its discovery has had the gate for the recovery, or, during a
/// stop, not at all.
fn reload_in_gate(
    slot: &EngineSlot,
    adapters: &Arc<Adapters>,
    engine: &Arc<Engine>,
    gpu: &GpuId,
    who: &str,
    asked: &str,
) -> Reloaded {
    if !slot.get().is_some_and(|in_use| Arc::ptr_eq(&in_use, engine)) {
        let line = format!("{asked}: not reloaded: {ENGINE_REPLACED} (unavailable)");
        return (vec![line], Err((gt_ipc::ErrorCode::Unavailable, ENGINE_REPLACED.to_owned())));
    }
    let find = |identity: &gt_core::GpuIdentity| adapters.adapter_of(identity);
    let (begun, engine_lines) = engine.begin_reload(gpu, who, &find);
    let mut lines: Vec<String> =
        engine_lines.into_iter().map(|line| format!("{asked}: {line}")).collect();
    let begun = match begun {
        Ok(begun) => begun,
        Err(error) => return refused(lines, asked, &error),
    };
    // 4. The engine closes before Windows is asked anything.
    let report = adapters.close_for_reload(engine, &begun.instance_id);
    lines.push(format!(
        "{asked}: the engine in use was closed before the display adapter {} is restarted ({})",
        begun.instance_id,
        report.summary()
    ));
    if !report.complete() {
        let why = format!(
            "a call in flight did not end within {} s ({}), so no restart was made",
            adapters.close_limit().as_secs_f64(),
            report.summary()
        );
        return not_restarted(lines, adapters, engine, gpu, asked, OverrideError::NotClosed(format!(
            "the graphics driver was not reloaded: {why}; try again in a moment"
        )));
    }
    // 5. Windows is asked. From now on what the watch sees of the adapter
    // stop, go or arrive is evidence that it restarted.
    adapters.arm_restart(gpu, &begun.instance_id, begun.begun_at_unix_s);
    lines.push(format!("{asked}: Windows is asked to restart the display adapter {}", begun.instance_id));
    match adapters.restart(&begun.instance_id) {
        Ok(RestartOutcome::Restarted) => {
            adapters.restart_made(gpu);
            lines.push(format!("{asked}: Windows restarted the display adapter {}", begun.instance_id));
            restarting(lines, adapters, engine, gpu, asked, begun)
        }
        Err(failure) if failure.may_have_restarted => {
            lines.push(format!(
                "{asked}: Windows was asked to restart the display adapter {}, and may have \
                 restarted it although the call did not end as it should ({}); the adapter is \
                 taken to be restarting",
                begun.instance_id, failure.text
            ));
            restarting(lines, adapters, engine, gpu, asked, begun)
        }
        Ok(RestartOutcome::WindowsRestartNeeded) => {
            adapters.disarm(gpu);
            lines.push(format!(
                "{asked}: Windows could not stop the display adapter {} now and asks for a restart \
                 of the computer; nothing was restarted",
                begun.instance_id
            ));
            lines.extend(engine.take_back_reload(
                gpu,
                "Windows asked for a restart of the computer instead",
            ).into_iter().map(|line| format!("{asked}: {line}")));
            wake(&mut lines, adapters, asked);
            let mut state = begun.state;
            state.reload_begun_at_unix_s = None;
            lines.push(format!(
                "{asked}: answered windows_restart_needed; the override stays {}",
                status_name(state.status)
            ));
            (lines, Ok(m::ReloadDriverResult { state, answer: ReloadAnswer::WindowsRestartNeeded }))
        }
        Err(failure) => {
            adapters.disarm(gpu);
            let error = OverrideError::RestartFailed(format!(
                "the graphics driver was not reloaded: Windows could not restart the display \
                 adapter {} ({}); nothing was restarted, and the override stays as it was",
                begun.instance_id, failure.text
            ));
            not_restarted(lines, adapters, engine, gpu, asked, error)
        }
    }
}

/// Windows restarted the adapter, or may have: what is known of the restart
/// so far (Windows' answer, or what the watch saw while the call was made)
/// is written into the record, the supervisor counts the wait for an engine
/// with the GPU from now, and the answer is `restarting` with the state as
/// the reload began. Evidence the watch sees later (the adapter's arrival)
/// is written by the discovery that arrival wakes, before its engine
/// decides.
fn restarting(
    mut lines: Vec<String>,
    adapters: &Adapters,
    engine: &Engine,
    gpu: &GpuId,
    asked: &str,
    begun: ReloadBegun,
) -> Reloaded {
    lines.extend(adapters.record_restarts(engine).into_iter().map(|line| format!("{asked}: {line}")));
    if adapters.restart_seen(gpu).is_none() {
        lines.push(format!(
            "{asked}: nothing says yet that the display adapter {} restarted; a check that finds \
             the driver at its factory values before anything does makes no verdict",
            begun.instance_id
        ));
    }
    adapters.reload_answered(gpu, &begun.instance_id, begun.attempt);
    lines.push(format!(
        "{asked}: answered restarting; the engine the adapter's return brings decides from what the \
         driver reports, and if no engine with the GPU is back within {} s, GPUTuner's values are \
         deleted through the registry alone",
        crate::supervisor::RELOAD_WAIT.as_secs()
    ));
    let state = begun.state;
    (lines, Ok(m::ReloadDriverResult { state, answer: ReloadAnswer::Restarting }))
}

/// No restart was made after the record was written: the record is taken
/// back, discovery is woken so that a working engine returns, and the
/// request is answered with `error`.
fn not_restarted(
    mut lines: Vec<String>,
    adapters: &Adapters,
    engine: &Engine,
    gpu: &GpuId,
    asked: &str,
    error: OverrideError,
) -> Reloaded {
    let why = error.to_string();
    adapters.disarm(gpu);
    lines.extend(engine.take_back_reload(gpu, &why).into_iter().map(|line| format!("{asked}: {line}")));
    wake(&mut lines, adapters, asked);
    refused(lines, asked, &error)
}

/// Wakes discovery, so that an engine that can be used replaces the one
/// closed for the reload.
fn wake(lines: &mut Vec<String>, adapters: &Adapters, asked: &str) {
    adapters.wake(None);
    lines.push(format!(
        "{asked}: hardware discovery runs now, so that a working engine replaces the one closed for \
         the reload"
    ));
}

/// The log line of a request that was refused or could not be carried out,
/// and the answer.
fn refused(mut lines: Vec<String>, asked: &str, error: &OverrideError) -> Reloaded {
    let failure = override_failure(error);
    lines.push(format!(
        "{asked}: not reloaded: {} ({})",
        shown(&error.to_string(), OVERRIDE_TEXT_CHARS),
        code_name(failure.0)
    ));
    (lines, Err(failure))
}

#[cfg(test)]
#[path = "reload_tests.rs"]
mod tests;

//! What the service applied to the hardware: the watch over it while the
//! service runs, and what happens to it when the service stops ("Milestone
//! 2" in `docs/ARCHITECTURE.md`).
//!
//! - **Watching.** While something is applied, the service reads it back
//!   every five seconds ([`Watch`]). Values that are gone (the driver was
//!   reset, or another program changed them) are marked dropped by the
//!   engine. The service logs each such incident once and applies nothing
//!   again by itself.
//! - **Stopping.** When the service is asked to stop, it first puts back
//!   what it applied ([`settle_at_stop`]), so that the GPU is never left
//!   tuned with nobody watching. At a Windows shutdown it writes nothing:
//!   the values go with the driver.
//!
//! Both ask the driver, and a driver call can hang. So both run on threads
//! of their own, where they hold up neither the accept loop nor the stop
//! beyond its limit.

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_core::{format_temp_mc, ControlId, ControlUnit, TuningState, TuningValues};
use gt_engine::Engine;

use crate::log;
use crate::slot::EngineSlot;
use crate::stop::Stop;

/// How often what is applied is read back while the service runs.
pub const CHECK_EVERY: Duration = Duration::from_secs(5);

/// One value of a control as text for the log, in the unit people use.
fn value_text(id: ControlId, value: i64) -> String {
    match id.unit() {
        ControlUnit::MillidegreesC => format_temp_mc(value),
        ControlUnit::Milliwatts => format!("{value} mW"),
        ControlUnit::Kilohertz => format!("{value} kHz"),
        ControlUnit::Percent => format!("{value} %"),
    }
}

/// A set of values as text for the log, like `gpu_temp_limit 80.0 C`; "no
/// values" for a set that names no control. Pure.
pub fn values_text(values: &TuningValues) -> String {
    let named = values.controls().into_iter().filter_map(|id| {
        let value = values.value(id)?;
        Some(format!("{id} {}", value_text(id, value)))
    });
    let text = named.collect::<Vec<_>>().join(", ");
    if text.is_empty() {
        "no values".to_owned()
    } else {
        text
    }
}

/// The values a state says are applied, as text for the log.
fn applied_text(state: &TuningState) -> String {
    state.applied.as_ref().map_or_else(|| "no values".to_owned(), values_text)
}

/// The log line for a GPU whose applied values were found gone. Pure.
pub fn dropped_line(state: &TuningState) -> String {
    let found = state.last_incident.as_ref().map(|incident| incident.detail.as_str());
    format!(
        "tuning: what was applied to GPU {} is gone: {}; nothing was written, and it is not \
         applied again by itself",
        state.gpu,
        found.unwrap_or("the engine recorded no detail")
    )
}

/// Reads back what is applied through `engine`, and logs every GPU whose
/// values were found gone. Each incident is logged once: the engine reports
/// a drop in the one look that finds it and closes its journal entry, so no
/// later look reports it again. Nothing is written to hardware. Returns how
/// many GPUs dropped in this look.
///
/// A look that panics is this look's loss only; the panic is in the log.
pub fn look(engine: &Engine) -> usize {
    let dropped = catch_unwind(AssertUnwindSafe(|| engine.check_applied())).unwrap_or_default();
    for state in &dropped {
        log::line(&dropped_line(state));
    }
    dropped.len()
}

/// The watch over what is applied: a thread that looks at the engine in use
/// at a fixed pace until the service stops.
pub struct Watch {
    /// Where the engine in use is found.
    pub slot: Arc<EngineSlot>,
    /// The service's stop state.
    pub stop: Arc<Stop>,
    /// How often it looks; the service uses [`CHECK_EVERY`].
    pub every: Duration,
    /// How often it wakes up to look at the stop flag.
    pub poll: Duration,
}

impl Watch {
    /// Starts the watch on its own thread. It ends when the service is told
    /// to stop: from then on the stop decides what the hardware holds.
    pub fn spawn(self) -> io::Result<JoinHandle<()>> {
        thread::Builder::new().name("gt-applied-watch".into()).spawn(move || self.run())
    }

    fn run(self) {
        let mut next = Instant::now() + self.every;
        while !self.stop.is_set() {
            if Instant::now() >= next {
                // With nothing applied this is one look at memory.
                if let Some(engine) = self.slot.get() {
                    look(&engine);
                }
                next = Instant::now() + self.every;
            }
            thread::sleep(self.poll.min(self.every));
        }
    }
}

/// The tuning state of every GPU of `engine` that has something applied.
/// From memory: no hardware and no file is read.
fn applied_states(engine: &Engine) -> Vec<TuningState> {
    let states = engine.system().gpus.iter().map(|gpu| engine.tuning_state(&gpu.id));
    states.filter(TuningState::is_applied).collect()
}

/// Puts back what is applied to the GPU of `state` and returns the log line
/// about it. **Writes to hardware**, through the engine's revert.
fn put_back(engine: &Engine, state: &TuningState) -> String {
    let (gpu, was) = (&state.gpu, applied_text(state));
    match engine.revert(gpu) {
        Ok(reverted) if reverted.restored.is_empty() => format!(
            "stopping: nothing was applied to GPU {gpu} any more, so nothing was put back"
        ),
        Ok(reverted) => format!(
            "stopping: what was applied to GPU {gpu} ({was}) was put back: {}",
            values_text(&reverted.restored)
        ),
        Err(error) => format!(
            "stopping: what was applied to GPU {gpu} ({was}) could not be put back: {error}; \
             it is looked at again when the service starts next"
        ),
    }
}

/// What a stop does about the applied values, on the calling thread.
///
/// First the gate for changes to hardware is closed
/// ([`EngineSlot::end_tuning`]): that waits for an apply or revert in
/// flight, and no client changes anything afterwards. Then every GPU with
/// something applied is put back to what was there before this app's first
/// change, read back by the engine, and logged. When Windows is shutting
/// down (`shutdown`) nothing is written: the values go with the driver, the
/// journal keeps its entries, and the next start of the service closes them
/// from what the hardware then holds.
///
/// It can take as long as a driver call, so the stop runs it on a thread of
/// its own ([`spawn_settle`]) and waits for it within a limit.
pub fn settle_at_stop(slot: &EngineSlot, shutdown: bool) {
    slot.end_tuning();
    let Some(engine) = slot.get() else {
        log::line(
            "stopping: the hardware had not been found yet, so nothing was applied in this run",
        );
        return;
    };
    let applied = applied_states(&engine);
    if applied.is_empty() {
        log::line("stopping: the service has nothing applied, so nothing has to be put back");
    }
    for state in &applied {
        if shutdown {
            log::line(&format!(
                "stopping: Windows is shutting down, so what is applied to GPU {} ({}) is left \
                 as it is and nothing is written: the values go with the driver",
                state.gpu,
                applied_text(state)
            ));
        } else {
            log::line(&put_back(&engine, state));
        }
    }
}

/// Runs [`settle_at_stop`] on a thread of its own, so that a driver call
/// that hangs cannot hold up the stop beyond its limit.
pub fn spawn_settle(slot: Arc<EngineSlot>, shutdown: bool) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("gt-stop-put-back".into())
        .spawn(move || settle_at_stop(&slot, shutdown))
}

/// Logs what stays applied when a run ends without winding down (a thread
/// is stuck or unsafe, and the process is about to be ended). Nothing is
/// written to hardware; the journal keeps its entries, and the next start
/// of the service sorts them out. Reads memory only, so it cannot hang.
pub fn note_left_applied(slot: &EngineSlot) {
    let Some(engine) = slot.get() else { return };
    for state in applied_states(&engine) {
        log::line(&format!(
            "stopping: what is applied to GPU {} ({}) is left as it is, because the process is \
             ended without winding down; it is sorted out when the service starts next",
            state.gpu,
            applied_text(&state)
        ));
    }
}

#[cfg(test)]
mod tests;

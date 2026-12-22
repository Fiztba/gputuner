//! What the supervisor does to the hardware on an engine fresh from
//! discovery, before the engine serves anybody: the journal a previous run
//! left behind is sorted out, and, once per run of the service, the profile
//! marked "apply at start" is applied ("After a crash" and "Start-up and the
//! boot guard" in `docs/ARCHITECTURE.md`). Both pass through the gate for
//! changes to hardware, and neither is done once the service is stopping.

use std::sync::Arc;
use std::time::Duration;

use gt_engine::Engine;

use super::Quality;
use crate::log;
use crate::slot::{EngineSlot, Refused};
use crate::stop::Stop;

/// The engine of a finished discovery.
pub(super) enum FoundEngine {
    /// Not in use yet: the supervisor takes it into use or lets it go.
    Fresh(Engine),
    /// The first engine of the run, which its discovery has already put
    /// into the slot, in one step with the start-up apply, so that a stop
    /// finds the engine whose values it has to put back (see
    /// [`start_up_apply`]).
    InUse(Arc<Engine>),
}

/// An engine fresh from discovery.
pub(super) struct Found {
    pub(super) engine: FoundEngine,
    pub(super) quality: Quality,
    /// One line per GPU about its power, read once on the discovery's
    /// thread (see `power`). Empty for an engine that is not taken into use.
    pub(super) power: Vec<String>,
    /// What sorting out the journal of a previous run came to, as lines for
    /// the log. Empty for an engine that is not taken into use.
    pub(super) recovery: Vec<String>,
    /// What the start-up apply came to, as lines for the log. Empty for
    /// every engine but the first of this run.
    pub(super) start_up: Vec<String>,
}

impl Found {
    /// Logs what was done to the hardware and decided on this engine: what
    /// the journal of a previous run came to, and then every decision of
    /// the start-up apply.
    pub(super) fn log_tuning(&self) {
        for line in self.recovery.iter().chain(&self.start_up) {
            log::line(line);
        }
    }

    /// Lets go of an engine nobody waits for any more, because the service
    /// is stopping. What was done on it is logged all the same. An engine
    /// that is not in use gets `limit` to stop its sampler. One that is in
    /// use is left where it is: the stop finds it in the slot, puts back
    /// what it applied and stops it within its own limit.
    pub(super) fn let_go(self, limit: Duration) {
        self.log_tuning();
        if let FoundEngine::Fresh(engine) = self.engine {
            let _ = engine.shutdown_within(limit);
        }
    }
}

/// What the log says when the journal of a previous run is not looked at
/// because the service is already stopping.
pub(super) const RECOVERY_LEFT_FOR_LATER: &str = "tuning recovery: the service is stopping, so \
    what a previous run left in the journal is looked at when the service starts next";

/// Sorts out what a previous run of the service left in the tuning journal
/// and returns the lines for the log. Decided by the engine from what the
/// hardware holds; values that are still applied are put back, **which
/// writes to hardware**.
///
/// Called on the first engine of a run, and again on every engine that
/// replaces another: the engine then looks only at what is still left over
/// from the previous run, so that an entry a degraded discovery could not
/// look at (its GPU was missing, or on a backend without the control) is
/// settled by the engine that can, and what this run applied is never
/// touched.
///
/// It passes through the gate for changes to hardware, like every other
/// write. Once the service is stopping nothing is recovered, so that a
/// Windows shutdown writes nothing; the journal keeps its entries for the
/// next start.
///
/// Beside it, under the same gate, the power-ceiling override's journals
/// are decided on ([`Engine::override_at_start`]): this engine's discovery
/// has finished, so the GPU's backend has answered. Discovery is not taken
/// to have had a minute here; a decision about a GPU that is missing or
/// degraded waits, and the watch makes it once the minute has passed
/// ([`crate::applied::override_tick`]). That may **delete values from the
/// registry**; every decision, and every value deleted, is in the lines.
///
/// The hold ([`Engine::hold_ceilings`]) comes before the decisions and
/// again after them, under the same gate: while the driver holds a raise of
/// this app's and nothing holds the power limit, it is written at the
/// factory maximum, which **writes to hardware**, before the check that a
/// reload of this app's has made at once, and so that the start-up apply
/// after it finds that value there.
///
/// Before all of them, under the same gate, the cap on the processor's
/// frequency is looked at ([`Engine::cpu_cap_at_start`]): an entry another
/// process left is put back where the plan still holds this app's cap,
/// which **writes the power plan**, and an entry of this process (an engine
/// that replaces another) is taken over as it is. Right after it, with the
/// adapter power budget on, the log says that the clamp starts with no cap
/// ([`Engine::budget_at_start`]). That call writes no power plan; since
/// 2026-12-02 it writes the budget's own file when it finds the stamp of a
/// calibration that a run of the service left without an outcome, and
/// records that outcome.
///
/// In Safe Mode none of these is made (the gate refuses them): the lines
/// say so. The override's values were deleted at the service's start
/// ([`crate::safe_mode`]).
pub fn recover_tuning(engine: &Engine, slot: &EngineSlot, stop: &Stop) -> Vec<String> {
    if stop.is_set() {
        return vec![RECOVERY_LEFT_FOR_LATER.to_owned(), OVERRIDE_LEFT_FOR_LATER.to_owned()];
    }
    let done = slot.change_hardware(|| {
        // The cap first: it asks no driver. Then what the clamp does, with
        // the budget on: it starts with no cap.
        let mut lines = engine.cpu_cap_at_start();
        lines.extend(engine.budget_at_start());
        lines.extend(engine.recover_tuning_at_start());
        // A test the machine went down under: its profile is failed before
        // anything is applied at start.
        lines.extend(engine.test_at_start());
        // The hold first, as soon as the GPU answers: a raised maximum is
        // in force as soon as the driver has loaded, and after a reload of
        // this app's the check is made at once.
        lines.extend(engine.hold_ceilings());
        lines.extend(engine.override_at_start(false));
        // Again after the decisions, before anything is applied at start:
        // a removal leaves the raise with the driver until it next loads.
        lines.extend(engine.hold_ceilings());
        lines
    });
    let cap_left = |why: &str| {
        engine.cpu_cap_entry().map(|entry| {
            format!(
                "cap: {why}, so the cap of {} MHz in the power plan {} that the journal holds is \
                 not looked at; it is put back when the service starts next{}",
                entry.applied_mhz,
                entry.plan,
                if why.contains("Safe Mode") { " outside Safe Mode" } else { "" }
            )
        })
    };
    match done {
        Ok(lines) => lines,
        Err(Refused::Stopping) => {
            let mut lines =
                vec![RECOVERY_LEFT_FOR_LATER.to_owned(), OVERRIDE_LEFT_FOR_LATER.to_owned()];
            lines.extend(cap_left("the service is stopping"));
            lines
        }
        Err(Refused::SafeMode) => {
            let mut lines =
                vec![RECOVERY_IN_SAFE_MODE.to_owned(), OVERRIDE_IN_SAFE_MODE.to_owned()];
            lines.extend(cap_left("Windows is running in Safe Mode"));
            lines
        }
    }
}

/// What the log says about the tuning journal in Safe Mode.
pub(super) const RECOVERY_IN_SAFE_MODE: &str = "tuning recovery: Windows is running in Safe \
    Mode, so nothing is put back or written; what a previous run left in the tuning journal is \
    looked at when the service starts next outside Safe Mode";

/// What the log says about the override's decisions and the hold in Safe
/// Mode.
pub(super) const OVERRIDE_IN_SAFE_MODE: &str = "override: Windows is running in Safe Mode, so \
    nothing is decided about the override at start or on the watch and the power limit is not \
    held; GPUTuner's own override values were deleted at the service's start";

/// What the log says when nothing is applied at start in Safe Mode.
pub(super) const START_UP_IN_SAFE_MODE: &str = "start-up apply: Windows is running in Safe \
    Mode, so nothing is applied at start";

/// What the log says when the override's journals are not decided on
/// because the service is already stopping.
pub(super) const OVERRIDE_LEFT_FOR_LATER: &str = "override: the service is stopping, so the \
    power-ceiling override's journals are decided on when the service starts next";

/// What the log says when nothing is applied at start because the service
/// is already stopping.
pub(super) const START_UP_LEFT_OUT: &str = "start-up apply: the service is stopping, so nothing \
    is applied at start";

/// What the log says when the engine decided about no GPU at all: there is
/// a profile marked "apply at start", and no GPU of its model was found.
pub(super) const START_UP_NO_GPU: &str = "start-up apply: none of the GPUs that were found has \
    a profile of its model marked to be applied at start, so nothing was applied";

/// Applies, to each GPU of the first engine of a run, the profile of its
/// model that is marked "apply at start", **which writes to hardware**, and
/// takes the engine into use. Returns the engine and the lines for the log,
/// one per decision. Once per run of the service, after [`recover_tuning`].
///
/// The engine decides everything ("Start-up and the boot guard" in the
/// contract): only a kept profile whose values cannot make the GPU unstable
/// is applied, once per run of Windows, with the record of the attempt
/// written first, and not at all when the boot guard trips or this run of
/// Windows cannot be told from the last. It never waits on a client.
///
/// The apply is made, and the engine then put into the slot, with the gate
/// for changes to hardware held throughout ([`EngineSlot::install_and`]): a
/// stop that begins meanwhile waits and then finds the engine, puts the
/// values back and settles the record; and no client is served before the
/// profile is in force. Once the service is stopping nothing is applied,
/// and the engine comes back as it was.
pub(super) fn start_up_apply(
    engine: Engine,
    slot: &EngineSlot,
    stop: &Stop,
) -> (FoundEngine, Vec<String>) {
    if stop.is_set() {
        return (FoundEngine::Fresh(engine), vec![START_UP_LEFT_OUT.to_owned()]);
    }
    // The engine is taken into use, so that clients can read; nothing is
    // applied.
    if slot.in_safe_mode() {
        let (engine, _) = slot.install(engine);
        return (FoundEngine::InUse(engine), vec![START_UP_IN_SAFE_MODE.to_owned()]);
    }
    match slot.install_and(engine, Engine::start_up_apply) {
        // The engine names no decision when a profile is marked, but for
        // the model of none of the GPUs it found. The log says that too.
        Ok((engine, lines)) if lines.is_empty() => {
            (FoundEngine::InUse(engine), vec![START_UP_NO_GPU.to_owned()])
        }
        Ok((engine, lines)) => (FoundEngine::InUse(engine), lines),
        Err(engine) => (FoundEngine::Fresh(engine), vec![START_UP_LEFT_OUT.to_owned()]),
    }
}

//! The engine's tuning calls: the controls of a GPU, apply, revert, the
//! tuning state, the watch on applied values and recovery at start.
//!
//! These are thin: each hands the GPU and the engine's data folder to
//! [`crate::tuning`], where the rules are. `apply`, `revert` and (only to
//! put back values left applied with nobody watching) recovery are the
//! engine's only calls that write to hardware.

use std::sync::mpsc::Receiver;

use gt_core::{Applied, ControlInfo, GpuId, Reverted, TuningState, TuningValues};

use super::{Engine, EngineGpu};
use crate::events::EngineEvent;
use crate::tuning::{Home, Target, TuningError};

impl Engine {
    fn tuning_home(&self) -> Home<'_> {
        Home {
            store: self.store.as_ref(),
            writes: self.writes,
            memory_reason: self.memory_reason,
            events: &self.events,
        }
    }

    fn tuning_gpu(&self, gpu: &GpuId) -> Result<&EngineGpu, TuningError> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu);
        found.ok_or_else(|| TuningError::UnknownGpu(gpu.clone()))
    }

    /// `found` with its identity as last re-read (a driver update while
    /// running changes the branch) and its baseline. Re-reading asks the
    /// backend.
    fn tuning_target<'a>(&'a self, found: &'a EngineGpu) -> Target<'a> {
        let gpu = &found.identity.id;
        let identity = self.identity(gpu).unwrap_or_else(|| found.identity.clone());
        Target {
            id: gpu,
            pci: identity.pci,
            driver_branch: identity.driver.branch,
            backend: found.backend.as_ref(),
            baseline: self.baseline(gpu),
        }
    }

    /// Every GPU as it was found at start, without asking a backend.
    fn tuning_targets(&self) -> Vec<Target<'_>> {
        fn target(gpu: &EngineGpu) -> Target<'_> {
            Target {
                id: &gpu.identity.id,
                pci: gpu.identity.pci,
                driver_branch: gpu.identity.driver.branch.clone(),
                backend: gpu.backend.as_ref(),
                baseline: None,
            }
        }
        self.gpus.iter().map(target).collect()
    }

    /// The controls of a GPU as clients see them, from a fresh read of the
    /// hardware: for each its state, the range that may be applied, the
    /// step, the current value and the value this app applied. Read-only.
    ///
    /// The only control so far is the GPU temperature limit. Its range goes
    /// from the minimum the hardware reports up to the machine's own factory
    /// value (never the reported maximum: hard rule 6), in whole degrees.
    /// Its state is `unavailable` when it cannot be read (with the reason);
    /// `read_only` when it cannot be changed here (the reason is its note):
    /// no range, no write path, a write that failed or did not read back in
    /// this run, or an engine with no data folder to keep its journal in;
    /// `unverified` until a write has read back correctly on this GPU model
    /// and driver branch; then `available`.
    pub fn controls(&self, gpu: &GpuId) -> Result<Vec<ControlInfo>, TuningError> {
        let target = self.tuning_target(self.tuning_gpu(gpu)?);
        Ok(self.tuning.controls(&self.tuning_home(), &target))
    }

    /// Applies `values` to a GPU. **Writes to hardware.** The one function
    /// that does, for the window, the command line and start-up alike:
    ///
    /// 1. The values are validated against ranges read now, the reduce-only
    ///    rule and each control's state. Nothing is written if any fails.
    /// 2. The present value of every control that will be touched is read.
    /// 3. A journal entry (what is about to be applied, what was there
    ///    before) is written to the data folder and flushed. Without a
    ///    folder that can take it the call fails with
    ///    [`TuningError::NotAvailable`] before anything is read from or
    ///    written to hardware.
    /// 4. The backend writes, and the controls are read back. A call that
    ///    fails, or a value that does not read back as written, is undone:
    ///    what was there before is put back, the journal entry is closed,
    ///    nothing stays applied, the control is read-only for the rest of
    ///    this run, and the error says what happened.
    /// 5. On success the entry is marked applied, a control that was
    ///    `unverified` is recorded as confirmed (and listed in
    ///    `first_confirmed`), and a tuning event is published.
    ///
    /// Applying while something is applied keeps the original "before"
    /// values. One apply or revert runs at a time; the sampler keeps going.
    pub fn apply(&self, gpu: &GpuId, values: &TuningValues) -> Result<Applied, TuningError> {
        let found = self.tuning_gpu(gpu)?;
        // The backend is first asked (for the identity, then the controls)
        // once the journal is known to have a home.
        self.tuning.apply(&self.tuning_home(), || self.tuning_target(found), values)
    }

    /// Puts back what was there before this app's first change to a GPU,
    /// reads it back, clears the journal entry and publishes a tuning
    /// event. **Writes to hardware** when something is applied. With nothing
    /// applied it succeeds, writes nothing and restores nothing
    /// (`restored` is empty). When the write fails or does not read back,
    /// the entry stays, so that the revert can be tried again.
    pub fn revert(&self, gpu: &GpuId) -> Result<Reverted, TuningError> {
        let target = self.tuning_target(self.tuning_gpu(gpu)?);
        self.tuning.revert(&self.tuning_home(), &target)
    }

    /// What is applied to a GPU, and its newest incident. From memory: no
    /// hardware and no file is read. A GPU this engine does not know has
    /// nothing applied.
    pub fn tuning_state(&self, gpu: &GpuId) -> TuningState {
        self.tuning.state(gpu)
    }

    /// Reads back the controls of every GPU that has something applied. A
    /// value that is no longer what was applied (the driver was reset, or
    /// another program changed it) closes the journal entry, records a
    /// `dropped` incident that says what was found and publishes a tuning
    /// event. Nothing is written to hardware, and nothing is applied again
    /// by itself. Returns the new state of every GPU whose values were
    /// found gone in this call, each exactly once, for the log.
    ///
    /// Meant to be called every few seconds. With nothing applied it costs
    /// one look at memory. Otherwise it asks the backend once per GPU with
    /// something applied, holding none of the engine's locks meanwhile;
    /// while an apply or revert is running it looks again at the next call
    /// instead of waiting.
    pub fn check_applied(&self) -> Vec<TuningState> {
        self.tuning.check_applied(&self.tuning_home(), &self.tuning_targets())
    }

    /// Sorts out what a previous run of the service left in the journal,
    /// from what the hardware holds now (the contract's "After a crash"):
    ///
    /// - the applied values are gone (Windows or the driver restarted): the
    ///   entry is closed as lost, and nothing is written;
    /// - they are still there (only the service restarted, so nobody was
    ///   watching them): they are put back, **which writes to hardware**,
    ///   and the incident `reverted_at_start` is recorded;
    /// - anything else: nothing is written, the entry is closed and the
    ///   incident is recorded.
    ///
    /// Returns plain lines for the service log. To be called once by the
    /// service, after discovery, on its first engine; never by an engine
    /// that only reads.
    pub fn recover_tuning_at_start(&self) -> Vec<String> {
        self.tuning.recover_at_start(&self.tuning_home(), &self.tuning_targets())
    }

    /// Receives every sample taken from now on and every change of a GPU's
    /// tuning state, in the order they happen: what [`Engine::subscribe`]
    /// delivers, wrapped in [`EngineEvent::Sample`], plus
    /// [`EngineEvent::Tuning`]. The queue is bounded as for samples; a
    /// listener that falls behind misses events and can ask for the tuning
    /// state instead.
    pub fn subscribe_events(&self) -> Receiver<EngineEvent> {
        self.events.subscribe_events()
    }
}

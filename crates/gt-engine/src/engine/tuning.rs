//! The engine's tuning calls: the controls of a GPU, apply, revert, the
//! tuning state, the watch on applied values and recovery at start.
//!
//! These are thin: each hands the GPU and the engine's data folder to
//! [`crate::tuning`], where the rules are. `apply`, `revert` and (only to
//! put back values left applied with nobody watching) recovery are the
//! engine's only calls here that write to hardware; the fan loop's calls
//! ([`Engine::fan_sample`], and the watch's part for the fans) write the
//! fans of a setting this app holds.

use std::sync::mpsc::Receiver;

use gt_core::{
    Applied, ControlInfo, GpuBackend, GpuId, PowerMap, Reverted, TuningState, TuningValues,
};

use super::{Engine, EngineGpu};
use crate::ceiling::Held;
use crate::events::EngineEvent;
use crate::tuning::{no_map, no_raised, ApplyLevel, Home, Request, Target, TuningError};

impl Engine {
    pub(super) fn tuning_home(&self) -> Home<'_> {
        Home {
            store: self.store.as_ref(),
            writes: self.writes,
            memory_reason: self.memory_reason,
            events: &self.events,
        }
    }

    pub(super) fn tuning_gpu(&self, gpu: &GpuId) -> Result<&EngineGpu, TuningError> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu);
        found.ok_or_else(|| TuningError::UnknownGpu(gpu.clone()))
    }

    /// [`Engine::tuning_gpu`] for a call that writes to hardware: refused
    /// with [`TuningError::AdapterRestarting`] once the engine has closed
    /// its hardware.
    pub(super) fn tuning_gpu_to_write(&self, gpu: &GpuId) -> Result<&EngineGpu, TuningError> {
        let found = self.tuning_gpu(gpu)?;
        if self.is_closed() {
            return Err(TuningError::AdapterRestarting);
        }
        Ok(found)
    }

    /// Builds, now, the map of the firmware image the engine holds for the
    /// model of `found`: the image is read through the trust gate and
    /// checked against its record, and the GPU's backend compares it with a
    /// fresh read of the driver. `None` when no image is held, the stored
    /// one is not used, or the backend builds no map from it. Read-only.
    fn factory_map(&self, found: &EngineGpu) -> Option<PowerMap> {
        let backend: &dyn GpuBackend = found.backend.as_ref();
        match self.images.held(self.store.as_ref(), found.identity.pci.as_ref()) {
            Held::Image { bytes, .. } => backend.build_power_map(&found.identity.id, &bytes).ok(),
            Held::None | Held::NotUsed(_) => None,
        }
    }

    /// `found` with its identity as last re-read (a driver update while
    /// running changes the branch), its baseline, and the way to the map of
    /// its firmware image. Re-reading asks the backend; the map is built
    /// only when the operation asks for it.
    pub(super) fn tuning_target<'a>(&'a self, found: &'a EngineGpu) -> Target<'a> {
        let gpu = &found.identity.id;
        let identity = self.identity(gpu).unwrap_or_else(|| found.identity.clone());
        Target {
            id: gpu,
            pci: identity.pci,
            driver_branch: identity.driver.branch,
            driver_version: identity.driver.version,
            vbios_version: identity.vbios_version,
            backend: found.backend.as_ref(),
            baseline: self.baseline(gpu),
            map: Box::new(move || self.factory_map(found)),
            raised: Box::new(move || self.raised_ceilings(found)),
        }
    }

    /// Every GPU as it was found at start, without asking a backend. For
    /// the operations that only read back, or put back, what a journal
    /// entry names: they need no range, and so no baseline and no map.
    pub(super) fn tuning_targets(&self) -> Vec<Target<'_>> {
        fn target(gpu: &EngineGpu) -> Target<'_> {
            Target {
                id: &gpu.identity.id,
                pci: gpu.identity.pci,
                driver_branch: gpu.identity.driver.branch.clone(),
                driver_version: gpu.identity.driver.version.clone(),
                vbios_version: gpu.identity.vbios_version.clone(),
                backend: gpu.backend.as_ref(),
                baseline: None,
                map: no_map(),
                raised: no_raised(),
            }
        }
        self.gpus.iter().map(target).collect()
    }

    /// The controls of a GPU as clients see them, from a fresh read of the
    /// hardware: for each its state, the range that may be applied, the
    /// step, the current value and the value this app applied. Read-only.
    ///
    /// Every control has the same states: `unavailable` when it cannot be
    /// read (with the reason); `read_only` when it cannot be changed here
    /// (the reason is its note): no range, no write path, a write that
    /// failed or did not read back in this run, or an engine with no data
    /// folder to keep its journal in; `unverified` until a write has read
    /// back correctly on this GPU model and driver branch; then
    /// `available`. The controls, in the order they are written in:
    ///
    /// - The GPU temperature limit, always listed. Its range goes from the
    ///   minimum the hardware reports up to the machine's own factory value
    ///   (never the reported maximum: hard rule 6), in whole degrees.
    /// - The power limit, in whole watts, from the minimum the hardware
    ///   reports up to the factory maximum. That is the first of these that
    ///   is known: the factory maximum in the map of the firmware image the
    ///   engine holds for the GPU (built now, at most once, and only when
    ///   the backend can write a control that uses it); the maximum the
    ///   hardware reports, when the baseline is trusted, and not above the
    ///   maximum that baseline recorded; the value that was there before
    ///   this app's first change.
    /// - The core rail, input and memory rail current limits, in tenths of
    ///   an ampere, by the same rule, each with the factory maximum of its
    ///   own policy in the map. Baselines record no maximum for them, so a
    ///   trusted baseline makes the reported maximum the factory maximum.
    /// - The platform power budget, in whole watts, from the minimum the
    ///   backend reports for it (the platform controller's GPU target, the
    ///   lowest envelope the controller keeps) up to the value that was
    ///   there before this app's first change. Without a reported minimum
    ///   it is `read_only`.
    ///
    /// No control depends on another: no range takes anything from another
    /// control. The minimum, default and maximum the hardware reports for a
    /// limit are accepted whatever the step.
    ///
    /// The power limit, the core rail and the input current limit have a
    /// `ceiling` while a ceiling of this app's is in force for them: the
    /// override journal of the GPU is of ceilings (not the proof), is
    /// `on_trial` or `kept`, and names a value for the maximum of the
    /// control's policy. The ceiling is that value, never more than the
    /// maximum the hardware reports for the control now, and it is there
    /// only when it lies above `max`, which stays the factory maximum. Every
    /// other control, and every control while no such ceiling is in force,
    /// has none. It is worked out from a fresh read of the override journal
    /// and the GPU's driver key, so it is gone as soon as the override is.
    ///
    /// All but the temperature limit are listed when the GPU's backend
    /// reports them: a reading, or the reason there is none. A control the
    /// machine does not have (no platform power controller, no policy for
    /// a current) is `unavailable` with the backend's own sentence.
    pub fn controls(&self, gpu: &GpuId) -> Result<Vec<ControlInfo>, TuningError> {
        let target = self.tuning_target(self.tuning_gpu(gpu)?);
        Ok(self.tuning.controls(&self.tuning_home(), &target))
    }

    /// Applies `values` to a GPU. **Writes to hardware.** The one function
    /// that does, for the window, the command line and start-up alike.
    /// Refused with [`TuningError::AdapterRestarting`] on a closed engine
    /// ([`Engine::close_hardware`]), as every write is:
    ///
    /// 1. The values are validated against ranges read now, the reduce-only
    ///    rule and each control's state, control by control: a request that
    ///    names several controls is checked for each and for nothing else.
    ///    Nothing is written if any check fails.
    /// 2. The present value of every control that will be touched is read.
    /// 3. A journal entry (what is about to be applied, what was there
    ///    before) is written to the data folder and flushed. Without a
    ///    folder that can take it the call fails with
    ///    [`TuningError::NotAvailable`] before anything is read from or
    ///    written to hardware.
    /// 4. The backend writes control by control, and each is read back
    ///    before the next is written: the temperature limit, the power
    ///    limit, the core rail, input and memory rail current limits, the
    ///    platform power budget (the order of [`gt_core::ControlId::ALL`],
    ///    which a put-back keeps as well). A call that fails, or a value
    ///    that does not read back exactly as written, is undone: what was
    ///    there before is put back for every control, the journal entry is
    ///    closed, nothing stays applied, the control is read-only for the
    ///    rest of this run, and the error says what happened. When that
    ///    put-back fails too, the entry stays for what is not back, as after
    ///    a revert that fails, so that it is watched and can be reverted.
    /// 5. On success the entry is marked applied, a control that was
    ///    `unverified` is recorded as confirmed (and listed in
    ///    `first_confirmed`), and a tuning event is published.
    ///
    /// Applying while something is applied keeps the original "before"
    /// values. One apply or revert runs at a time; the sampler keeps going.
    ///
    /// On a GPU whose backend reports a platform controller's GPU target, a
    /// power limit above the factory maximum **also writes the controller's
    /// target**: the journal entry records the target there before (the
    /// first one stays), the target is written to the new limit and read
    /// back, and only then is the policy's own limit written, because the
    /// target's write clears it. While an entry records such a target, every
    /// write of the power limit makes the target right first (the new limit
    /// above the factory maximum, the recorded value at or below it), and
    /// every put-back writes the target back to the recorded value first. A
    /// raise is refused before anything is written when it would lie above
    /// the platform power budget or the maximum the driver reports. At or
    /// below the factory maximum, with nothing recorded, the target is left
    /// alone. A target that fails or reads back otherwise is undone as any
    /// failed write is, and is a [`TuningError::ReadbackMismatch`] naming
    /// the target and both numbers.
    ///
    /// `level` is the access level of the client the apply is made for, as
    /// the service decided it from the client's token. A value above its
    /// control's factory maximum (`max`) is out of range unless the control
    /// has a `ceiling` and the value is at most that and on the step (the
    /// ceiling itself whatever the grid); in range, it needs
    /// [`ApplyLevel::Override`], and a lower level is refused with
    /// [`TuningError::NeedsOverride`] before anything is written. At or
    /// below `max`, [`ApplyLevel::Tune`] is enough.
    ///
    /// The values are named by hand: the source is `manual` and the tuning
    /// state names no profile. Applied on top of a profile's values, they
    /// end that profile's hold on what is applied, and a profile that was
    /// on trial there is untested again. Nothing is applied on top of
    /// values whose fate is not known ([`TuningError::NotAvailable`]).
    pub fn apply(
        &self,
        gpu: &GpuId,
        values: &TuningValues,
        level: ApplyLevel,
    ) -> Result<Applied, TuningError> {
        let found = self.tuning_gpu_to_write(gpu)?;
        // The backend is first asked (for the identity, then the controls)
        // once the journal is known to have a home.
        let request = Request::manual(values, level);
        self.tuning.apply(&self.tuning_home(), || self.tuning_target(found), &request)
    }

    /// Puts back what was there before this app's first change to a GPU,
    /// reads it back, clears the journal entry and publishes a tuning
    /// event. **Writes to hardware** when something is applied. With nothing
    /// applied it succeeds, writes nothing and restores nothing
    /// (`restored` is empty). When the write fails or does not read back,
    /// the entry stays, so that the revert can be tried again. A profile
    /// that was on trial with those values is untested again. A revert also
    /// settles a state that is `unknown` because the journal entry could
    /// not be looked at when the service started.
    pub fn revert(&self, gpu: &GpuId) -> Result<Reverted, TuningError> {
        let target = self.tuning_target(self.tuning_gpu_to_write(gpu)?);
        self.tuning.revert(&self.tuning_home(), &target)
    }

    /// What is applied to a GPU, and its newest incident. From memory: no
    /// hardware and no file is read. A GPU this engine does not know has
    /// nothing applied.
    ///
    /// The state names its source (`manual`, `profile` or `start_up`) and
    /// the id of the profile the values came from. Its status is `unknown`,
    /// never "nothing applied", when the journal cannot be read (for every
    /// GPU, with the incident `journal_unreadable`), and when the journal
    /// holds an entry for this GPU that could not be looked at when the
    /// service started (`unknown_at_start`). The newest incident then says
    /// why, and no values are reported.
    pub fn tuning_state(&self, gpu: &GpuId) -> TuningState {
        self.tuning.state(gpu)
    }

    /// The platform controller's GPU target, in milliwatts, that the apply
    /// in force on a GPU recorded from before it raised the target for a
    /// power limit above the factory maximum: what a put-back writes the
    /// target back to. `None` when nothing is applied, or the apply never
    /// raised a target (at or below the factory maximum, or on a machine
    /// without such a controller). From memory: no hardware and no file is
    /// read.
    pub fn platform_target_before(&self, gpu: &GpuId) -> Option<u32> {
        self.tuning.platform_target_before(gpu)
    }

    /// Reads back the controls of every GPU that has something applied. A
    /// value that is no longer what was applied (the driver was reset, or
    /// another program changed it) closes the journal entry, records a
    /// `dropped` incident that says what was found and publishes a tuning
    /// event. Nothing is written to hardware, and nothing is applied again
    /// by itself. A profile that was on trial with those values is `failed`;
    /// a kept one stays kept. Returns the new state of every GPU whose
    /// values were found gone in this call, each exactly once, for the log.
    ///
    /// While the journal cannot be read, each call tries to read it again;
    /// once it can, the listeners are told the state of every GPU.
    ///
    /// Meant to be called every few seconds. With nothing applied it costs
    /// one look at memory. Otherwise it asks the backend once per GPU with
    /// something applied, holding none of the engine's locks meanwhile;
    /// while an apply or revert is running it looks again at the next call
    /// instead of waiting.
    ///
    /// Exceptions to "nothing is written": an apply that holds a value
    /// above its control's factory maximum, found changed, is set aside by
    /// the safeguard ([`Engine::check_applied_logged`] says how, and gives
    /// the lines for the log); and the fans (brief P61-B): a hand-back the
    /// fan loop owes is tried again, a fan setting of this app's that no
    /// loop runs is handed to the driver, fans still at a setting of this
    /// app's when the rest of their apply drops are handed to the driver,
    /// and a kept fan setting found gone after a waking or an adapter's
    /// restart is applied again, once. A drop that wrote the fans is in the
    /// lines of [`Engine::check_applied_logged`], not among the states.
    pub fn check_applied(&self) -> Vec<TuningState> {
        self.check_applied_logged().0
    }

    /// Writes the state files that are behind what this engine holds in
    /// memory, and returns the lines for the service log: the tuning
    /// journal after a put-back whose record could not be saved, the
    /// profiles after a set aside or an event whose save failed, and the
    /// record of a start-up apply whose values were taken away on purpose.
    /// Writes files only, never hardware, so a closed engine does it too.
    /// To be called at every look of the service's watch (`wait` false:
    /// skipped while an apply or revert runs) and at the end of its stop
    /// (`wait` true).
    pub fn write_what_is_behind(&self, wait: bool) -> Vec<String> {
        self.tuning.catch_up(&self.tuning_home(), wait)
    }

    /// [`Engine::check_applied`], with the lines for the service log of
    /// every limit above the factory maximum that the safeguard set aside in
    /// this call. Such an apply, found changed (a driver reset, or another
    /// program), is put back at once, **which writes to hardware** where
    /// something differs, the platform controller's GPU target first; the
    /// profile it came from is `suspect` and loses its start mark; and the
    /// incident is `set_aside`, not `dropped`. Its new state is among the
    /// states returned.
    ///
    /// A power limit the driver let go of because the machine was unplugged
    /// or plugged in, or runs on battery, is **written again** and is no
    /// loss; one above the factory maximum waits for mains.
    pub fn check_applied_logged(&self) -> (Vec<TuningState>, Vec<String>) {
        // A closed engine reads nothing, and a read that would fail now is
        // not taken for values that dropped.
        if self.is_closed() {
            return (Vec::new(), Vec::new());
        }
        let anew = |gpu: &GpuId| self.shares_power_anew(gpu);
        // One that is left alone is looked at when it is awake again.
        let mut targets = self.tuning_targets();
        targets.retain(|target| self.gpu_state(target.id).may_be_asked());
        self.tuning.check_applied(&self.tuning_home(), &targets, &anew)
    }

    /// Sorts out what a previous run of the service left in the journal,
    /// from what the hardware holds now (the contract's "After a crash"):
    ///
    /// - the applied values are gone (Windows or the driver restarted): the
    ///   entry is closed as lost, and nothing is written; a profile that was
    ///   on trial with them is `failed`;
    /// - they are still there (only the service restarted, so nobody was
    ///   watching them): they are put back, **which writes to hardware**,
    ///   the incident `reverted_at_start` is recorded, and the profile is
    ///   `suspect`;
    /// - something else is there: nothing is written, the entry is closed
    ///   and the incident is recorded;
    /// - the GPU cannot be looked at (it was not found, or the backend that
    ///   serves it cannot read the control, as the generic backend cannot):
    ///   nothing is written, the entry is kept, and the state of that GPU is
    ///   `unknown` until a later call or a revert settles it.
    ///
    /// Returns plain lines for the service log. To be called by the service
    /// after discovery on its first engine, and again on every engine that
    /// replaces it: a later call looks only at what is still left over from
    /// the previous run, so an entry this run applied is never touched, and
    /// one that could not be looked at is looked at again. Never called by
    /// an engine that only reads.
    ///
    /// What is "left over" is what the journal file held when the first
    /// engine of this process was built over the data folder. An engine
    /// that replaces another must therefore be built while the one it
    /// replaces is still alive, as the service does: the two then share one
    /// tuning state, and the new one knows which entries this run wrote.
    ///
    /// The override journals are settled beside it, by
    /// [`Engine::override_at_start`].
    pub fn recover_tuning_at_start(&self) -> Vec<String> {
        if self.is_closed() {
            return Vec::new();
        }
        self.tuning.recover_at_start(&self.tuning_home(), &self.tuning_targets())
    }

    /// Receives every sample taken from now on, every change of a GPU's
    /// tuning state and every change of the stored profiles, in the order
    /// they happen: what [`Engine::subscribe`] delivers, wrapped in
    /// [`EngineEvent::Sample`], plus [`EngineEvent::Tuning`] and
    /// [`EngineEvent::Profiles`]. The queue is bounded as for samples; a
    /// listener that falls behind misses events and can ask for the tuning
    /// state and the profiles instead.
    pub fn subscribe_events(&self) -> Receiver<EngineEvent> {
        self.events.subscribe_events()
    }
}

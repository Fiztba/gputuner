//! The engine slot: where client sessions find the engine in use.
//!
//! The slot is empty until the first hardware discovery has finished; until
//! then every method but `hello` answers `starting`. A later, better
//! discovery replaces the engine in the slot.
//!
//! The machine settings live in the engine's memory and in `settings.json`.
//! An engine reads the file once, when it starts. Changing the settings and
//! replacing the engine therefore take the same lock, and an engine that
//! replaces another reads the file again when the two disagree: without
//! that, a rating stored through the old engine while the new one was
//! starting would be missing from the new engine until the service restarts.
//!
//! The slot also holds the gate for changes to hardware. Everything that
//! writes to hardware on behalf of a client or at start (an apply, a revert,
//! the recovery after discovery, the start-up apply) passes through
//! [`EngineSlot::tune`] or [`EngineSlot::install_and`], one at a time, and
//! so does every change to the stored profiles. A stop closes the gate
//! ([`EngineSlot::end_tuning`]) before it puts back what was applied, so
//! that nothing is applied behind its back and left on the GPU with nobody
//! watching. Before that, without waiting, it marks that it has begun
//! ([`EngineSlot::begin_stop`]): no change begins from then on, and what
//! needs no gate (the cap on the processor's frequency) is put back while a
//! change in flight still holds it.
//!
//! In Safe Mode the gate for changes to hardware stays shut for the whole
//! run ([`EngineSlot::change_hardware`] refuses with [`Refused::SafeMode`]):
//! nothing is applied, put back or held, at start, on the watch or for a
//! client. Whether the run is in Safe Mode is a value given to the slot
//! ([`EngineSlot::with_safe_mode`]), so that it is tested outside Safe Mode.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gt_engine::settings_store::Trust;
use gt_engine::Engine;

/// Makes an engine read the stored machine settings again.
pub type ReloadSettings = dyn Fn(&mut Engine) + Send + Sync;

/// Holds the engine in use, if there is one yet.
#[derive(Default)]
pub struct EngineSlot {
    current: Mutex<Option<Arc<Engine>>>,
    /// Held while the settings are changed and while the engine is replaced.
    settings_gate: Mutex<()>,
    /// How a replacing engine reads the settings again; `None` when the
    /// engines keep their settings in memory only.
    reload: Option<Box<ReloadSettings>>,
    /// Held while hardware is changed for a client or at start. It holds
    /// `true` once the service has begun to stop: no change is made after
    /// that.
    tuning_gate: Mutex<bool>,
    /// Set, without waiting for the gate, once the service has begun to
    /// stop ([`EngineSlot::begin_stop`]): no change begins after that, also
    /// while a change in flight still holds the gate.
    stopping: AtomicBool,
    /// Set for a run in Safe Mode: no change to hardware is made at all.
    safe_mode: bool,
}

/// Why a change to hardware was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The service has begun to stop.
    Stopping,
    /// Windows is running in Safe Mode, where the service changes nothing.
    SafeMode,
}

/// Reads the machine settings again into an engine of the service. Such an
/// engine keeps its settings in the folder it stores baselines in, the data
/// folder, under the machine rule (see `Engine::start`); an engine without
/// a folder keeps its settings in memory and is left alone.
pub fn reload_machine_settings(engine: &mut Engine) {
    if let Some(dir) = engine.store_dir().map(Path::to_path_buf) {
        engine.use_settings_dir(dir, Trust::machine());
    }
}

impl EngineSlot {
    /// An empty slot for engines that keep their settings in memory (tests).
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty slot for engines that keep their settings in a file, which
    /// `reload` reads again.
    pub fn reloading(reload: Box<ReloadSettings>) -> Self {
        let mut slot = Self::default();
        slot.reload = Some(reload);
        slot
    }

    /// The same slot, for a run in Safe Mode when `safe_mode` is true:
    /// [`EngineSlot::change_hardware`] then refuses every change.
    pub fn with_safe_mode(mut self, safe_mode: bool) -> Self {
        self.safe_mode = safe_mode;
        self
    }

    /// Whether this run is in Safe Mode.
    pub fn in_safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// The engine in use; `None` until the first discovery has finished and
    /// after the service has begun to stop.
    pub fn get(&self) -> Option<Arc<Engine>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Puts `engine` into the slot and returns it together with the engine
    /// it replaced, which the caller shuts down. When the settings of the
    /// two differ, the new engine first reads the stored settings again, so
    /// that it holds what was stored last.
    pub fn install(&self, mut engine: Engine) -> (Arc<Engine>, Option<Arc<Engine>>) {
        let _gate = self.settings_gate.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.get();
        if old.as_ref().is_some_and(|old| old.settings() != engine.settings()) {
            if let Some(reload) = &self.reload {
                reload(&mut engine);
            }
        }
        let engine = Arc::new(engine);
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&engine));
        (engine, old)
    }

    /// Empties the slot and returns the engine that was in it. Used once,
    /// when the service stops.
    pub fn take(&self) -> Option<Arc<Engine>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// Empties the slot without waiting for anything: the engine that was in
    /// it is told to stop sampling, and whoever lets go of it last no longer
    /// waits for its sampler either. For a run that ends without winding
    /// down, where a sampler may be stuck in a call that never returns and
    /// the process is about to be ended.
    pub fn abandon(&self) {
        if let Some(engine) = self.take() {
            // With no time to do it in, a sampler that has not ended yet is
            // marked as left behind, which is what makes dropping the engine
            // return at once.
            let _ = engine.shutdown_within(Duration::ZERO);
        }
    }

    /// Runs `change` on the engine in use while no engine can be replaced,
    /// so that a change to the settings is never made on an engine that is
    /// just being retired. `None` when there is no engine yet.
    pub fn change_settings<R>(&self, change: impl FnOnce(&Engine) -> R) -> Option<R> {
        let _gate = self.settings_gate.lock().unwrap_or_else(PoisonError::into_inner);
        self.get().map(|engine| change(&engine))
    }

    /// Runs `change`, which may write to hardware: an apply or a revert for
    /// a client, or the recovery after discovery. One such change runs at a
    /// time. `None` means the service has begun to stop
    /// ([`EngineSlot::end_tuning`]) and `change` was not run: from then on
    /// only the stop itself decides what the hardware holds.
    ///
    /// `change` can take as long as a driver call, so this is never called
    /// from the accept loop.
    pub fn tune<R>(&self, change: impl FnOnce() -> R) -> Option<R> {
        let _gate = self.enter()?;
        Some(change())
    }

    /// Takes the gate for one change, or `None` once the service has begun
    /// to stop. A stop that has begun is seen before the gate is waited for
    /// (a change asked for meanwhile is refused at once, not after the
    /// change in flight) and again once it is had.
    fn enter(&self) -> Option<MutexGuard<'_, bool>> {
        if self.stopping.load(Ordering::SeqCst) {
            return None;
        }
        let ended = self.tuning_gate.lock().unwrap_or_else(PoisonError::into_inner);
        if *ended || self.stopping.load(Ordering::SeqCst) {
            return None;
        }
        Some(ended)
    }

    /// Runs `change`, which writes to hardware or to the registry, through
    /// the gate for changes: an apply, a revert or an override's change for
    /// a client, the recovery and the decisions at start, the watch's tick
    /// and the hold. This is the one place where the service decides
    /// whether such a change may be made at all. One such change runs at a
    /// time, as with [`EngineSlot::tune`]. Refused, and `change` not run,
    /// once the service has begun to stop ([`Refused::Stopping`]) and
    /// throughout a run in Safe Mode ([`Refused::SafeMode`]).
    pub fn change_hardware<R>(&self, change: impl FnOnce() -> R) -> Result<R, Refused> {
        let Some(_gate) = self.enter() else { return Err(Refused::Stopping) };
        if self.safe_mode {
            return Err(Refused::SafeMode);
        }
        Ok(change())
    }

    /// Runs `at_start` on the first engine of a run and then takes the
    /// engine into use, as one change to hardware: `at_start` is the
    /// start-up apply. `Err` gives the engine back untouched when the
    /// service has begun to stop: nothing is applied then.
    ///
    /// The gate is held from before `at_start` runs until the engine is in
    /// the slot. So a stop that begins meanwhile waits, and then finds in
    /// the slot the engine whose values it has to put back and whose record
    /// it has to settle; and no client is served by the engine, or changes
    /// anything through it, before the start-up apply has been made.
    pub fn install_and<R>(
        &self,
        engine: Engine,
        at_start: impl FnOnce(&Engine) -> R,
    ) -> Result<(Arc<Engine>, R), Engine> {
        let Some(_gate) = self.enter() else { return Err(engine) };
        let outcome = at_start(&engine);
        let (engine, _) = self.install(engine);
        Ok((engine, outcome))
    }

    /// Ends tuning for the rest of this run: waits for the change that is
    /// in flight, if there is one, and lets no further one begin. The stop
    /// calls it before it puts back what was applied, on a thread that may
    /// wait as long as a driver call.
    pub fn end_tuning(&self) {
        self.begin_stop();
        *self.tuning_gate.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// Marks that the service has begun to stop, without waiting for the
    /// change in flight: from now on no change begins ([`Refused::Stopping`]),
    /// while one that is already inside the gate goes on until it ends. The
    /// stop calls it first of all, so that it can put back what needs no
    /// gate (the cap on the processor's frequency, a calibration's load)
    /// before it waits for the gate with [`EngineSlot::end_tuning`].
    pub fn begin_stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }
}

impl Drop for EngineSlot {
    /// A slot that goes away with an engine still in it belongs to a run
    /// that did not wind down (the thread that ran the service panicked):
    /// nothing may wait for that engine's sampler then. A run that winds
    /// down has taken the engine out and stopped it within its limit.
    fn drop(&mut self) {
        self.abandon();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::testing;

    #[test]
    fn the_slot_is_empty_until_an_engine_is_installed_and_after_it_is_taken() {
        let slot = EngineSlot::new();
        assert!(slot.get().is_none());
        assert!(slot.change_settings(|_| ()).is_none(), "nothing to change before discovery");
        let (first, replaced) = slot.install(testing::engine_without_gpus());
        assert!(replaced.is_none());
        assert!(Arc::ptr_eq(&slot.get().unwrap(), &first));
        let (second, replaced) = slot.install(testing::engine_without_gpus());
        assert!(Arc::ptr_eq(&replaced.unwrap(), &first));
        assert!(Arc::ptr_eq(&slot.get().unwrap(), &second));
        assert!(Arc::ptr_eq(&slot.take().unwrap(), &second));
        assert!(slot.get().is_none() && slot.take().is_none());
        for engine in [first, second] {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
    }

    /// The race the settings lock closes: a client stores a rating through
    /// the engine in use while a repeated discovery has already started the
    /// engine that will replace it.
    #[test]
    fn a_rating_stored_while_the_next_engine_was_starting_survives_the_replacement() {
        let dir = testing::temp_dir("slot-settings");
        let trust = testing::test_trust();
        let reload = {
            let (dir, trust) = (dir.clone(), trust.clone());
            Box::new(move |engine: &mut Engine| engine.use_settings_dir(dir.clone(), trust.clone()))
        };
        let slot = EngineSlot::reloading(reload);
        let in_use = testing::engine_with_settings(&dir, &trust);
        // Started before the rating was stored: it read "no rating".
        let next = testing::engine_with_settings(&dir, &trust);
        let (in_use, _) = slot.install(in_use);
        let stored = slot.change_settings(|engine| engine.set_adapter_rating(Some(330_000)));
        assert_eq!(stored.unwrap().unwrap().adapter_rating_mw, Some(330_000));
        assert_eq!(next.settings().adapter_rating_mw, None);

        let (next, replaced) = slot.install(next);
        assert!(Arc::ptr_eq(&replaced.unwrap(), &in_use));
        assert_eq!(next.settings().adapter_rating_mw, Some(330_000));
        assert_eq!(slot.get().unwrap().settings().adapter_rating_mw, Some(330_000));
        // A change after the replacement is made on the new engine.
        let cleared = slot.change_settings(|engine| engine.set_adapter_rating(None));
        assert_eq!(cleared.unwrap().unwrap().adapter_rating_mw, None);
        assert_eq!(next.settings().adapter_rating_mw, None);

        for engine in [in_use, next] {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run that ends without winding down must not wait for the sampler
    /// of the engine in use: it may be inside a driver call that does not
    /// return, and nothing else would end the process then.
    #[test]
    fn a_slot_that_is_abandoned_or_let_go_of_never_waits_for_a_stuck_sampler() {
        let gate = testing::Gate::new();
        let stuck = || testing::engine_with_gpus(vec![testing::stuck_gpu("g0", false, &gate)]);

        // Abandoned: the slot is empty, and the engine is let go of at once.
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(stuck());
        testing::wait_for("the sampler to be inside a pass", || gate.reached());
        let begun = Instant::now();
        slot.abandon();
        assert!(slot.get().is_none());
        // This is the last reference: before the engine was abandoned,
        // letting go of it would have waited for the sampler without end.
        drop(engine);

        // Let go of with an engine still inside, as when the thread that
        // runs the service panics.
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(stuck());
        drop(engine);
        drop(slot);
        assert!(begun.elapsed() < Duration::from_secs(2), "took {:?}", begun.elapsed());

        // An engine whose sampler does end is stopped all the same.
        let slot = EngineSlot::new();
        let (engine, _) = slot.install(testing::engine_without_gpus());
        slot.abandon();
        testing::wait_for("the sampler to be told to stop", || engine.last_pass_age().is_none());
        assert!(engine.shutdown_within(Duration::from_secs(5)));
        // The test leaves no thread behind.
        gate.open();
    }

    #[test]
    fn hardware_is_changed_one_change_at_a_time_and_not_at_all_once_the_service_stops() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let slot = Arc::new(EngineSlot::new());
        assert_eq!(slot.tune(|| 7), Some(7));

        // A change is in flight (an apply inside a slow driver call): the
        // stop waits for it before it closes the gate.
        let gate = testing::Gate::new();
        let (held, changing) = (gate.clone(), Arc::clone(&slot));
        let change = std::thread::spawn(move || changing.tune(|| held.wait()));
        testing::wait_for("the change to be in flight", || gate.reached());
        let ended = Arc::new(AtomicBool::new(false));
        let (stopping, done) = (Arc::clone(&slot), Arc::clone(&ended));
        let ending = std::thread::spawn(move || {
            stopping.end_tuning();
            done.store(true, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!ended.load(Ordering::SeqCst), "the stop did not wait for the change in flight");
        gate.open();
        assert_eq!(change.join().unwrap(), Some(()));
        ending.join().unwrap();
        assert!(ended.load(Ordering::SeqCst));

        // From then on nothing is changed, however often it is asked.
        let mut ran = false;
        assert_eq!(slot.tune(|| ran = true), None);
        assert!(!ran, "a change ran after the service had begun to stop");
        slot.end_tuning();
        assert_eq!(slot.tune(|| 7), None);

        // A change that panics neither closes the gate nor jams it.
        let slot = EngineSlot::new();
        let panicking = || slot.tune::<()>(|| panic!("a change that panics (a test)"));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(panicking)).is_err());
        assert_eq!(slot.tune(|| 1), Some(1));
    }

    #[test]
    fn the_first_engine_is_in_use_only_once_what_is_done_on_it_at_start_is_done() {
        use std::sync::atomic::{AtomicBool, Ordering};

        // What is done at start runs before any client can find the engine.
        let slot = EngineSlot::new();
        let taken = slot.install_and(testing::engine_without_gpus(), |_| slot.get().is_none());
        let (first, hidden_meanwhile) = taken.ok().expect("the service is not stopping");
        assert!(hidden_meanwhile, "a client was served before the start-up apply had ended");
        assert!(Arc::ptr_eq(&slot.get().unwrap(), &first));

        // A stop that begins meanwhile waits, and then finds the engine
        // whose values it has to put back.
        let slot = Arc::new(EngineSlot::new());
        let gate = testing::Gate::new();
        let (held, starting) = (gate.clone(), Arc::clone(&slot));
        let start = std::thread::spawn(move || {
            starting.install_and(testing::engine_without_gpus(), |_| held.wait()).is_ok()
        });
        testing::wait_for("the start-up apply to be in flight", || gate.reached());
        let found = Arc::new(AtomicBool::new(false));
        let (stopping, seen) = (Arc::clone(&slot), Arc::clone(&found));
        let ending = std::thread::spawn(move || {
            stopping.end_tuning();
            seen.store(stopping.get().is_some(), Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!ending.is_finished(), "the stop did not wait for the start-up apply");
        assert!(slot.get().is_none());
        gate.open();
        assert!(start.join().unwrap());
        ending.join().unwrap();
        assert!(found.load(Ordering::SeqCst), "the stop did not find the engine");
        let second = slot.take().unwrap();

        // Once the service has begun to stop, nothing is done at start and
        // the engine comes back as it was.
        let mut ran = false;
        let back = slot.install_and(testing::engine_without_gpus(), |_| ran = true);
        let Err(third) = back else { panic!("an engine was taken into use during a stop") };
        assert!(!ran && slot.get().is_none());
        for engine in [first, second, Arc::new(third)] {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
    }

    #[test]
    fn an_engine_without_a_folder_is_left_alone_by_the_machine_reload() {
        let mut engine = testing::engine_without_gpus();
        assert!(engine.store_dir().is_none());
        reload_machine_settings(&mut engine);
        assert!(engine.settings_failures().is_empty());
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }

    #[test]
    fn in_safe_mode_the_gate_refuses_every_change_to_hardware_and_says_why() {
        let slot = EngineSlot::new();
        assert!(!slot.in_safe_mode());
        assert_eq!(slot.change_hardware(|| 7), Ok(7));
        let safe = EngineSlot::new().with_safe_mode(true);
        assert!(safe.in_safe_mode());
        let mut ran = false;
        assert_eq!(safe.change_hardware(|| ran = true), Err(Refused::SafeMode));
        assert!(!ran, "a change ran in Safe Mode");
        // A stop is said as a stop, in Safe Mode too.
        safe.end_tuning();
        assert_eq!(safe.change_hardware(|| ()), Err(Refused::Stopping));
        slot.end_tuning();
        assert_eq!(slot.change_hardware(|| ()), Err(Refused::Stopping));
    }
}

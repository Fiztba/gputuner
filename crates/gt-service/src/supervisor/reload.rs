//! The supervisor's part of the power-ceiling override's reload (brief
//! P18-S, part C, and the one more restart of table B): it counts the wait
//! from Windows' answer to a restart of a display adapter this app asked
//! for, and when no well engine with the GPU (not degraded, its power
//! policies readable) has been taken into use by then, whether none came,
//! the GPU is missing from it or it is unwell, it
//! has the engine delete this app's values through the registry alone,
//! close the override as `reload_failed`, and restarts the adapter once
//! more. After the second restart nothing more is done by itself. An
//! engine that decided after a reload that the driver must let go of what
//! it loaded has its adapter restarted once more here, once it is in use,
//! and one that decides so later (a check that could not read at first)
//! at the supervisor's next turn, not at the end of the wait.
//!
//! **Restarts a display adapter** through the watch's seam
//! ([`crate::adapters::AdapterWatcher::restart`]), after the engine in use
//! was closed for it. A request never causes more than two restarts.

use gt_core::GpuId;
use gt_engine::Engine;
use gt_platform::adapter_restart::RestartOutcome;

use super::Supervisor;
use crate::adapters::Reloading;
use crate::log;

/// The start of every log line about the override on `gpu`, as the engine
/// writes it.
fn on(gpu: &GpuId) -> String {
    format!("override on GPU {gpu}")
}

impl Supervisor {
    /// An engine was taken into use: the restarts of adapters it answers
    /// wait no longer, and the restarts it wants are made.
    pub(super) fn reloads_taken(&self, engine: &Engine) {
        for back in self.adapters.engine_taken(engine) {
            log::line(&format!(
                "{}: a well engine with the GPU was taken into use {} ms after Windows answered \
                 restart {} of the display adapter {}",
                on(&back.gpu),
                back.answered.elapsed().as_millis(),
                back.attempt,
                back.instance_id
            ));
        }
        self.restart_wanted(engine, engine.wanted_reloads());
    }

    /// Restarts once more the adapters of `wanted`, which `engine` decided
    /// to restart after a reload that went wrong.
    fn restart_wanted(&self, engine: &Engine, wanted: Vec<GpuId>) {
        for gpu in wanted {
            let Some(identity) = engine.system().gpu(&gpu).cloned() else { continue };
            match self.adapters.adapter_of(&identity) {
                Ok(instance_id) => self.restart_again(engine, &gpu, &instance_id),
                Err(why) => {
                    let why = format!(
                        "the display adapter is not restarted once more, because it is not found \
                         among the present ones ({why}); a restart of Windows takes the values \
                         away"
                    );
                    log::line(&format!("{}: {why}", on(&gpu)));
                    for line in engine.take_back_reload(&gpu, &why) {
                        log::line(&line);
                    }
                    self.adapters.reload_over(&gpu);
                }
            }
        }
    }

    /// Carries out at once what a check made on the watch decided after
    /// the engine in use was taken: the one more restart it wants is not
    /// left to the end of the wait after Windows' answer, during which the
    /// driver would go on holding what the check found wrong. Called at
    /// every turn of the supervisor's idle loop; it costs one look at a
    /// list in memory when nothing is wanted.
    pub(super) fn restart_wanted_now(&self) {
        let Some(engine) = self.slot.get() else { return };
        let wanted = engine.wanted_reloads();
        if !wanted.is_empty() {
            self.restart_wanted(&engine, wanted);
        }
    }

    /// No engine with the GPU of `due` was taken into use within the wait
    /// after Windows answered its restart.
    pub(super) fn not_back(&self, due: &Reloading) {
        let gpu = &due.gpu;
        let Some(engine) = self.slot.get() else { return };
        // A check after the reload that could not read at first keeps the
        // wait going (`well_for_reload`) and is tried again on the watch;
        // what it decided there is carried out now: the one more restart it
        // wants, or nothing when it settled the reload.
        let wanted = engine.wanted_reloads();
        let this_one = wanted.contains(gpu);
        self.restart_wanted(&engine, wanted);
        if this_one {
            return;
        }
        if !engine.is_closed() && engine.reload_record(gpu).is_none_or(|record| !record.under_way()) {
            log::line(&format!(
                "{}: the reload of the graphics driver was settled within the wait after Windows \
                 answered restart {} of the display adapter {}, by the check made on the watch",
                on(gpu),
                due.attempt,
                due.instance_id
            ));
            return;
        }
        if due.attempt >= 2 {
            let why = format!(
                "the display adapter {} did not come back within {} s after the second restart \
                 either; nothing more is done by itself: Windows has to be restarted",
                due.instance_id,
                self.timing.reload_wait.as_secs()
            );
            log::line(&format!("{}: {why}", on(gpu)));
            for line in engine.take_back_reload(gpu, &why) {
                log::line(&line);
            }
            return;
        }
        log::line(&format!(
            "{}: no well engine with the GPU was taken into use within {} s after Windows answered \
             the restart of the display adapter {}",
            on(gpu),
            self.timing.reload_wait.as_secs(),
            due.instance_id
        ));
        // Through the registry alone: no backend, no vendor library.
        match self.slot.change_hardware(|| engine.reload_not_back(gpu)) {
            Ok(done) => {
                for line in &done.lines {
                    log::line(line);
                }
                if done.restart_again {
                    self.restart_again(&engine, gpu, &due.instance_id);
                }
            }
            Err(why) => log::line(&format!(
                "{}: nothing was deleted, because the service is stopping or in Safe Mode \
                 ({why:?}); the service decides about the values at its next start",
                on(gpu)
            )),
        }
    }

    /// Restarts the display adapter `instance_id` of `gpu` once more
    /// (restart 2 of the request), whose record the engine has written:
    /// the engine in use is closed for it first, as for the request.
    /// **Restarts a display adapter.** When no restart is made, the record
    /// is taken back and discovery is woken.
    fn restart_again(&self, engine: &Engine, gpu: &GpuId, instance_id: &str) {
        let made = self.slot.change_hardware(|| {
            let report = self.adapters.close_for_reload(engine, instance_id);
            log::line(&format!(
                "{}: the engine in use was closed before the display adapter {instance_id} is \
                 restarted once more ({})",
                on(gpu),
                report.summary()
            ));
            if !report.complete() {
                return Err("a call in flight did not end within the limit".to_owned());
            }
            match self.adapters.restart(instance_id) {
                Ok(RestartOutcome::Restarted) => Ok(None),
                Err(failure) if failure.may_have_restarted => Ok(Some(failure.text)),
                Ok(RestartOutcome::WindowsRestartNeeded) => {
                    Err("Windows asked for a restart of the computer instead".to_owned())
                }
                Err(failure) => Err(failure.text),
            }
        });
        let made = made.unwrap_or_else(|why| Err(format!("the service is stopping ({why:?})")));
        match made {
            Ok(unread) => {
                self.adapters.reload_answered(gpu, instance_id, 2);
                let answer = unread.map_or_else(String::new, |why| {
                    format!(
                        " (the call did not end as it should: {why}; it may have restarted it, \
                         and it is taken to be restarting)"
                    )
                });
                log::line(&format!(
                    "{}: Windows restarted the display adapter {instance_id} once more (restart 2 \
                     of the request){answer}",
                    on(gpu)
                ));
            }
            Err(why) => {
                let why = format!(
                    "the display adapter {instance_id} was not restarted once more: {why}; \
                     Windows has to be restarted"
                );
                log::line(&format!("{}: {why}", on(gpu)));
                for line in engine.take_back_reload(gpu, &why) {
                    log::line(&line);
                }
                self.adapters.reload_over(gpu);
                self.adapters.wake(None);
            }
        }
    }
}

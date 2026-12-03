//! What the service's watch over display adapters does for the reload of
//! the power-ceiling override ("Without a restart of Windows" in
//! `docs/ARCHITECTURE.md`): it finds a GPU's adapter among the present
//! ones, closes the engine for that adapter before the restart, asks
//! Windows to restart it through the seam ([`super::AdapterWatcher`]), and
//! keeps each restart that Windows answered until an engine with the GPU
//! has been taken into use ([`Adapters::reload_answered`]). The supervisor
//! counts the wait from Windows' answer, on the clock that only runs while
//! the machine is awake ([`AwakeMoment`]): a lid closed inside the wait
//! does not end it at the wake, before discovery has had its turn (brief
//! P48-V, finding 1). It also looks out for the evidence that a restart it
//! asked for happened ([`Adapters::arm_restart`]), which goes into the
//! reload's record.

use std::time::{Duration, Instant};

use gt_core::{GpuId, GpuIdentity};
use gt_engine::{AwakeMoment, CloseReport, Engine};
use gt_platform::adapter_restart::RestartOutcome;
use gt_platform::adapter_watch::AdapterEvent;

use super::{adapters_of, lock, Adapters, RestartFailure};

/// A restart of a display adapter that this app asked for and Windows
/// answered, waiting for an engine with its GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reloading {
    /// The GPU whose override the reload is for.
    pub gpu: GpuId,
    /// The device instance id of its display adapter.
    pub instance_id: String,
    /// Which restart of the request it is: 1, or 2 for the one more.
    pub attempt: u32,
    /// When Windows answered, on the clock that stands still while the
    /// machine sleeps.
    pub answered: AwakeMoment,
}

impl Reloading {
    /// Whether the restart has waited `wait` of awake time at `now` since
    /// Windows answered. Pure: the clock comes from outside, so that a test
    /// can move it.
    pub fn is_due(&self, now: AwakeMoment, wait: Duration) -> bool {
        now.since(self.answered) >= wait
    }
}

impl Adapters {
    /// The device instance id of the display adapter behind `gpu` among the
    /// adapters present now, as the watch finds it ([`adapters_of`]), or
    /// why there is none. Read-only.
    pub fn adapter_of(&self, gpu: &GpuIdentity) -> Result<String, String> {
        let present = self.watcher.present()?;
        let ids = adapters_of(std::slice::from_ref(gpu), &present)?;
        ids.into_iter().next().ok_or_else(|| format!("the GPU {} matches no display adapter", gpu.id))
    }

    /// The limit the backends get to close, as when Windows is about to
    /// stop an adapter.
    pub fn close_limit(&self) -> Duration {
        self.close_limit
    }

    /// Closes `engine`, and any engine a discovery has built and nobody has
    /// taken into use, within the limit, before the adapter `instance_id`
    /// is restarted. Counted as a close for that adapter, so that the
    /// supervisor waits for it to come back before it repeats discovery.
    pub fn close_for_reload(&self, engine: &Engine, instance_id: &str) -> CloseReport {
        let begun = Instant::now();
        self.count_close(Some(instance_id));
        let report = engine.close_hardware(self.close_limit);
        self.close_the_fresh(begun);
        report
    }

    /// **Restarts the display adapter `instance_id`** through the seam.
    pub fn restart(&self, instance_id: &str) -> Result<RestartOutcome, RestartFailure> {
        self.watcher.restart(instance_id)
    }

    /// Notes that Windows answered a restart of `instance_id`, the adapter
    /// of `gpu`, as restart `attempt` of a request: the supervisor counts
    /// the wait for an engine with the GPU from now.
    pub fn reload_answered(&self, gpu: &GpuId, instance_id: &str, attempt: u32) {
        let mut reloads = lock(&self.reloads);
        reloads.retain(|reload| &reload.gpu != gpu);
        let answered = AwakeMoment::now();
        let (gpu, instance_id) = (gpu.clone(), instance_id.to_owned());
        reloads.push(Reloading { gpu, instance_id, attempt, answered });
    }

    /// The restart of the adapter of `gpu` waits no longer: the one more
    /// restart decided for it was given up, and nothing more is done by
    /// itself.
    pub fn reload_over(&self, gpu: &GpuId) {
        lock(&self.reloads).retain(|reload| &reload.gpu != gpu);
        self.disarm(gpu);
    }

    /// An engine was taken into use: the restarts it answers wait no
    /// longer, those of the GPUs it has and that are well in it
    /// ([`Engine::well_for_reload`]). Returns them. A GPU missing from it,
    /// or unwell in it, keeps waiting, so that the wait decides.
    ///
    /// `well_for_reload` reads the power side, a vendor call that can hang,
    /// and a client inside the gate for changes to hardware takes the same
    /// list to note Windows' answer ([`Adapters::reload_answered`]). So the
    /// list is copied, judged with no lock held, and only the entries that
    /// matched and are still there exactly as they were are taken out: one
    /// answered again meanwhile (a newer restart of the same GPU) waits on,
    /// and one taken out meanwhile (its wait ran out) is not given back
    /// (brief P46-F, finding 5).
    pub fn engine_taken(&self, engine: &Engine) -> Vec<Reloading> {
        let waiting = lock(&self.reloads).clone();
        let well: Vec<Reloading> =
            waiting.into_iter().filter(|reload| engine.well_for_reload(&reload.gpu)).collect();
        if well.is_empty() {
            return Vec::new();
        }
        let back: Vec<Reloading> = {
            let mut reloads = lock(&self.reloads);
            well.into_iter()
                .filter(|reload| match reloads.iter().position(|now| now == reload) {
                    Some(at) => {
                        reloads.remove(at);
                        true
                    }
                    None => false,
                })
                .collect()
        };
        for reload in &back {
            self.disarm(&reload.gpu);
        }
        back
    }

    /// Takes out and returns the restarts that have waited `wait` since
    /// Windows answered, with no engine with their GPU taken into use. The
    /// wait counts only time the machine was awake.
    pub fn reloads_due(&self, wait: Duration) -> Vec<Reloading> {
        self.reloads_due_at(wait, AwakeMoment::now())
    }

    /// [`Adapters::reloads_due`] at the moment `now` of the awake clock.
    pub(crate) fn reloads_due_at(&self, wait: Duration, now: AwakeMoment) -> Vec<Reloading> {
        let due: Vec<Reloading> = {
            let mut reloads = lock(&self.reloads);
            let (due, waiting): (Vec<Reloading>, Vec<Reloading>) =
                reloads.drain(..).partition(|reload| reload.is_due(now, wait));
            *reloads = waiting;
            due
        };
        for reload in &due {
            self.disarm(&reload.gpu);
        }
        due
    }

    /// The restarts waiting for an engine with their GPU, oldest first.
    #[cfg(test)]
    pub fn reloads(&self) -> Vec<Reloading> {
        lock(&self.reloads).clone()
    }
}

/// A restart of a display adapter that this app is about to ask Windows
/// for, or has asked for, and the evidence that it happened, once there is
/// some (brief P46-F, finding 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Armed {
    gpu: GpuId,
    instance_id: String,
    /// When the record of the reload began: it names the record.
    begun_at_unix_s: u64,
    /// How the restart is known to have happened, in a sentence.
    seen: Option<String>,
}

impl Adapters {
    /// The restart of `instance_id`, the adapter of `gpu`, is about to be
    /// asked for, for the record of a reload that began at
    /// `begun_at_unix_s`: from now on, what the watch sees of that adapter
    /// stop, go or arrive is evidence that it restarted. In memory only.
    pub fn arm_restart(&self, gpu: &GpuId, instance_id: &str, begun_at_unix_s: u64) {
        let mut armed = lock(&self.armed);
        armed.retain(|entry| &entry.gpu != gpu);
        let (gpu, instance_id) = (gpu.clone(), instance_id.to_owned());
        armed.push(Armed { gpu, instance_id, begun_at_unix_s, seen: None });
    }

    /// Windows answered that it restarted the adapter of `gpu`.
    pub fn restart_made(&self, gpu: &GpuId) {
        let mut armed = lock(&self.armed);
        if let Some(entry) = armed.iter_mut().find(|entry| &entry.gpu == gpu && entry.seen.is_none()) {
            entry.seen = Some(format!(
                "Windows answered that it restarted the display adapter {}",
                entry.instance_id
            ));
        }
    }

    /// The watch saw `event` about the adapter `id`: for a restart that is
    /// armed, a stop, a removal or an arrival is evidence that it happened;
    /// a stop Windows cancelled is not. Called first by the handler, on
    /// Windows' thread: it takes one lock and touches nothing else.
    pub(super) fn saw(&self, event: AdapterEvent, id: &str) {
        let verb = match event {
            AdapterEvent::Stopping => "stop",
            AdapterEvent::Gone => "go",
            AdapterEvent::Arrived => "arrive",
            AdapterEvent::StopCancelled => return,
        };
        let mut armed = lock(&self.armed);
        for entry in armed.iter_mut().filter(|entry| entry.instance_id.eq_ignore_ascii_case(id)) {
            if entry.seen.is_none() {
                entry.seen = Some(format!(
                    "the adapter watch saw the display adapter {id} {verb} after Windows was asked \
                     to restart it"
                ));
            }
        }
    }

    /// How the restart of `gpu`'s adapter is known to have happened, if it
    /// is.
    pub fn restart_seen(&self, gpu: &GpuId) -> Option<String> {
        lock(&self.armed).iter().find(|entry| &entry.gpu == gpu).and_then(|entry| entry.seen.clone())
    }

    /// Writes, through `engine` (closed or not: it writes the override
    /// journal only), every piece of evidence seen so far into the record
    /// of its reload ([`Engine::reload_restarted`]). The list is copied and
    /// the journal written with no lock of this watch held. Returns the
    /// lines for the log; none when nothing new was written.
    pub fn record_restarts(&self, engine: &Engine) -> Vec<String> {
        let seen: Vec<Armed> = lock(&self.armed).iter().filter(|entry| entry.seen.is_some()).cloned().collect();
        seen.into_iter()
            .filter_map(|entry| {
                let how = entry.seen?;
                engine.reload_restarted(&entry.gpu, entry.begun_at_unix_s, &how)
            })
            .collect()
    }

    /// The restart of `gpu`'s adapter is no longer looked out for: no
    /// restart was made, or what came of it has been decided.
    pub fn disarm(&self, gpu: &GpuId) {
        lock(&self.armed).retain(|entry| &entry.gpu != gpu);
    }
}

#[cfg(test)]
#[path = "reloads_tests.rs"]
mod tests;

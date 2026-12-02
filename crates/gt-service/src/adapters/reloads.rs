//! What the service's watch over display adapters does for the reload of
//! the power-ceiling override ("Without a restart of Windows" in
//! `docs/ARCHITECTURE.md`): it finds a GPU's adapter among the present
//! ones, closes the engine for that adapter before the restart, asks
//! Windows to restart it through the seam ([`super::AdapterWatcher`]), and
//! keeps each restart that Windows answered until an engine with the GPU
//! has been taken into use ([`Adapters::reload_answered`]). The supervisor
//! counts the wait from Windows' answer.

use std::time::{Duration, Instant};

use gt_core::{GpuId, GpuIdentity};
use gt_engine::{CloseReport, Engine};
use gt_platform::adapter_restart::RestartOutcome;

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
    /// When Windows answered.
    pub answered: Instant,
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
        let answered = Instant::now();
        let (gpu, instance_id) = (gpu.clone(), instance_id.to_owned());
        reloads.push(Reloading { gpu, instance_id, attempt, answered });
    }

    /// The restart of the adapter of `gpu` waits no longer: the one more
    /// restart decided for it was given up, and nothing more is done by
    /// itself.
    pub fn reload_over(&self, gpu: &GpuId) {
        lock(&self.reloads).retain(|reload| &reload.gpu != gpu);
    }

    /// An engine was taken into use: the restarts it answers wait no
    /// longer, those of the GPUs it has and that are well in it
    /// ([`Engine::well_for_reload`]). Returns them. A GPU missing from it,
    /// or unwell in it, keeps waiting, so that the wait decides.
    pub fn engine_taken(&self, engine: &Engine) -> Vec<Reloading> {
        let mut reloads = lock(&self.reloads);
        let (back, waiting): (Vec<Reloading>, Vec<Reloading>) =
            reloads.drain(..).partition(|reload| engine.well_for_reload(&reload.gpu));
        *reloads = waiting;
        back
    }

    /// Takes out and returns the restarts that have waited `wait` since
    /// Windows answered, with no engine with their GPU taken into use.
    pub fn reloads_due(&self, wait: Duration) -> Vec<Reloading> {
        let mut reloads = lock(&self.reloads);
        let now = Instant::now();
        let (due, waiting): (Vec<Reloading>, Vec<Reloading>) =
            reloads.drain(..).partition(|reload| now.duration_since(reload.answered) >= wait);
        *reloads = waiting;
        due
    }

    /// The restarts waiting for an engine with their GPU, oldest first.
    #[cfg(test)]
    pub fn reloads(&self) -> Vec<Reloading> {
        lock(&self.reloads).clone()
    }
}

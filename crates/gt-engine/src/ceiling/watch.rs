//! What the engines of one data folder remember, in this process, about
//! the first runs under an override that wait for their check, about
//! decisions at start that wait for discovery to have had a minute, and
//! about how many times in a row the hold has failed on each GPU, and the
//! seam through which Windows says whether a GPU's device reports a
//! problem. In memory only: what matters after a restart is in the override
//! journal.
//!
//! The two minutes are counted in the waits the service reports on its
//! watch, never read from a clock, as for a start-up apply: a laptop that
//! sleeps a minute after it started wakes up to a clock that has moved on
//! by hours and has still run for one minute only under the values.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gt_core::{GpuId, GpuIdentity};

use super::at_start::DeviceProblems;

/// One first run that waits for its check.
#[derive(Debug, Clone)]
struct Waiting {
    gpu: GpuId,
    /// How long it has waited, in the waits reported.
    waited: Duration,
    /// Whether a check that could not read the policies has been logged,
    /// so that it is logged once while it keeps failing.
    unread_told: bool,
}

#[derive(Debug, Default)]
struct Mem {
    first_runs: Vec<Waiting>,
    /// True while a decision at start waits for discovery to have had a
    /// minute.
    decision_waits: bool,
    /// For each GPU whose hold has failed, how many times in a row.
    hold_failures: Vec<(GpuId, u32)>,
    /// The records of reloads whose check passed, each in progress for its
    /// two minutes.
    guards: Vec<Waiting>,
    /// The GPUs whose display adapter an engine decided to restart once
    /// more, which the service has not been told about yet.
    wanted: Vec<GpuId>,
}

/// The first runs waiting for their check, and whether a decision at start
/// waits, for the engines of one data folder.
#[derive(Debug, Default)]
pub(crate) struct Watched {
    mem: Mutex<Mem>,
    /// What Windows says of the GPUs' devices: the seam the service gave
    /// ([`crate::Engine::use_device_status`]); `None` until then.
    device: DeviceSeam,
}

/// The seam for the devices' problems, or none.
#[derive(Default)]
struct DeviceSeam(Mutex<Option<Arc<dyn DeviceProblems>>>);

impl std::fmt::Debug for DeviceSeam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let given = self.0.lock().unwrap_or_else(PoisonError::into_inner).is_some();
        f.debug_tuple("DeviceSeam").field(&given).finish()
    }
}

impl Watched {
    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `seam` as what Windows says of the GPUs' devices.
    pub(crate) fn use_device_status(&self, seam: Arc<dyn DeviceProblems>) {
        *self.device.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(seam);
    }

    /// The problem number Windows reports on the device of `gpu`, through
    /// the seam; `None` without one, and whenever none is known.
    pub(crate) fn device_problem(&self, gpu: &GpuIdentity) -> Option<u32> {
        let seam = self.device.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
        seam.and_then(|seam| seam.problem_of(gpu))
    }

    /// Starts counting for the first run on `gpu`, unless it is counted
    /// already.
    pub(crate) fn watch(&self, gpu: &GpuId) {
        let mut mem = self.mem();
        if !mem.first_runs.iter().any(|one| &one.gpu == gpu) {
            let waiting = Waiting { gpu: gpu.clone(), waited: Duration::ZERO, unread_told: false };
            mem.first_runs.push(waiting);
        }
    }

    /// Stops counting for `gpu`.
    pub(crate) fn forget(&self, gpu: &GpuId) {
        self.mem().first_runs.retain(|one| &one.gpu != gpu);
    }

    /// How many first runs wait for their check.
    pub(crate) fn len(&self) -> usize {
        self.mem().first_runs.len()
    }

    /// Adds `waited` to every first run, and returns those that have waited
    /// at least `after`.
    pub(crate) fn advance(&self, waited: Duration, after: Duration) -> Vec<GpuId> {
        let mut mem = self.mem();
        for one in &mut mem.first_runs {
            one.waited = one.waited.saturating_add(waited);
        }
        mem.first_runs.iter().filter(|one| one.waited >= after).map(|one| one.gpu.clone()).collect()
    }

    /// Notes that a check on `gpu` could not read; true the first time in a
    /// row, when it is to be logged.
    pub(crate) fn unread_first(&self, gpu: &GpuId) -> bool {
        let mut mem = self.mem();
        let Some(one) = mem.first_runs.iter_mut().find(|one| &one.gpu == gpu) else { return true };
        !std::mem::replace(&mut one.unread_told, true)
    }

    /// Says whether a decision at start waits for discovery to have had a
    /// minute.
    pub(crate) fn set_decision_waits(&self, waits: bool) {
        self.mem().decision_waits = waits;
    }

    /// Whether a decision at start waits for discovery to have had a
    /// minute.
    pub(crate) fn decision_waits(&self) -> bool {
        self.mem().decision_waits
    }

    /// Counts one more failure of the hold on `gpu` in a row, and returns
    /// how many there are now.
    pub(crate) fn hold_failed(&self, gpu: &GpuId) -> u32 {
        let mut mem = self.mem();
        if let Some((_, count)) = mem.hold_failures.iter_mut().find(|(one, _)| one == gpu) {
            *count = count.saturating_add(1);
            return *count;
        }
        mem.hold_failures.push((gpu.clone(), 1));
        1
    }

    /// Starts the count of failures of the hold on `gpu` again.
    pub(crate) fn hold_cleared(&self, gpu: &GpuId) {
        self.mem().hold_failures.retain(|(one, _)| one != gpu);
    }

    /// Starts counting the two minutes of the record of a reload on `gpu`
    /// whose check passed, unless they are counted already.
    pub(crate) fn guard(&self, gpu: &GpuId) {
        let mut mem = self.mem();
        if !mem.guards.iter().any(|one| &one.gpu == gpu) {
            let waiting = Waiting { gpu: gpu.clone(), waited: Duration::ZERO, unread_told: false };
            mem.guards.push(waiting);
        }
    }

    /// How many such records are counted.
    pub(crate) fn guards(&self) -> usize {
        self.mem().guards.len()
    }

    /// Adds `waited` to every such record, and takes out and returns those
    /// that have waited at least `after`.
    pub(crate) fn advance_guards(&self, waited: Duration, after: Duration) -> Vec<GpuId> {
        let mut mem = self.mem();
        for one in &mut mem.guards {
            one.waited = one.waited.saturating_add(waited);
        }
        let (due, left): (Vec<Waiting>, Vec<Waiting>) =
            mem.guards.drain(..).partition(|one| one.waited >= after);
        mem.guards = left;
        due.into_iter().map(|one| one.gpu).collect()
    }

    /// Notes that the display adapter of `gpu` is to be restarted once
    /// more, for the service to do.
    pub(crate) fn want_reload(&self, gpu: &GpuId) {
        let mut mem = self.mem();
        if !mem.wanted.contains(gpu) {
            mem.wanted.push(gpu.clone());
        }
    }

    /// Takes the GPUs whose display adapter is to be restarted once more.
    pub(crate) fn take_wanted(&self) -> Vec<GpuId> {
        std::mem::take(&mut self.mem().wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_minutes_are_counted_in_the_waits_reported() {
        let watched = Watched::default();
        let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
        let minute = Duration::from_secs(60);
        watched.watch(&g0);
        watched.watch(&g0);
        assert_eq!(watched.len(), 1, "counted once");
        assert!(watched.advance(minute, 2 * minute).is_empty());
        watched.watch(&g1);
        assert_eq!(watched.advance(minute, 2 * minute), [g0.clone()]);
        assert_eq!(watched.advance(minute, 2 * minute), [g0.clone(), g1.clone()]);
        watched.forget(&g0);
        assert_eq!(watched.len(), 1);
        assert!(watched.unread_first(&g1));
        assert!(!watched.unread_first(&g1), "told once");
        assert!(!watched.decision_waits());
        watched.set_decision_waits(true);
        assert!(watched.decision_waits());
    }

    #[test]
    fn the_failures_of_the_hold_are_counted_per_gpu_until_cleared() {
        let watched = Watched::default();
        let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
        assert_eq!(watched.hold_failed(&g0), 1);
        assert_eq!(watched.hold_failed(&g0), 2);
        assert_eq!(watched.hold_failed(&g1), 1);
        watched.hold_cleared(&g0);
        assert_eq!(watched.hold_failed(&g0), 1);
        assert_eq!(watched.hold_failed(&g1), 2);
    }
}

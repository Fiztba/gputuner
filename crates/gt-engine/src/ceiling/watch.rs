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
    /// How long a guard lasts, as the watch said at its last tick; `None`
    /// before its first.
    guard_after: Option<Duration>,
    /// The GPUs whose check after a reload of this app's could not read
    /// the power policies, to be tried again at the next tick.
    reload_checks: Vec<Waiting>,
    /// The GPUs whose display adapter an engine decided to restart once
    /// more, which the service has not been told about yet.
    wanted: Vec<GpuId>,
    /// The GPUs whose first run could not be recorded in the journal,
    /// each with the failure that was logged, so that it is logged once
    /// for each cause while the decision is tried again.
    unrecorded: Vec<(GpuId, String)>,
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

    /// Notes that the first run on `gpu` could not be recorded, because
    /// of `why`. True when that is news: nothing was said for this GPU
    /// yet, or another cause.
    pub(crate) fn first_run_unrecorded(&self, gpu: &GpuId, why: &str) -> bool {
        let mut mem = self.mem();
        let said = mem.unrecorded.iter().any(|(one, said)| one == gpu && said == why);
        if !said {
            mem.unrecorded.retain(|(one, _)| one != gpu);
            mem.unrecorded.push((gpu.clone(), why.to_owned()));
        }
        !said
    }

    /// The GPUs whose first run could not be recorded yet.
    pub(crate) fn unrecorded(&self) -> Vec<GpuId> {
        self.mem().unrecorded.iter().map(|(gpu, _)| gpu.clone()).collect()
    }

    /// Notes that the first run on `gpu` is recorded. True when a failure
    /// to record it had been logged before.
    pub(crate) fn first_run_recorded(&self, gpu: &GpuId) -> bool {
        let mut mem = self.mem();
        let before = mem.unrecorded.len();
        mem.unrecorded.retain(|(one, _)| one != gpu);
        mem.unrecorded.len() != before
    }

    /// Whether anything about `gpu` is still to be checked or recorded that
    /// asks the GPU: a first run, the two minutes after a reload, a check
    /// after a reload.
    pub(crate) fn waits_for(&self, gpu: &GpuId) -> bool {
        let mem = self.mem();
        let mut waiting = mem.first_runs.iter().chain(&mem.guards).chain(&mem.reload_checks);
        waiting.any(|one| &one.gpu == gpu) || mem.unrecorded.iter().any(|(one, _)| one == gpu)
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

    /// Adds `waited` to every such record, and returns those that have
    /// waited at least `after`. They stay counted until
    /// [`Watched::end_guard`], so that the time left never reads as more
    /// while their record is being settled.
    pub(crate) fn advance_guards(&self, waited: Duration, after: Duration) -> Vec<GpuId> {
        let mut mem = self.mem();
        mem.guard_after = Some(after);
        for one in &mut mem.guards {
            one.waited = one.waited.saturating_add(waited);
        }
        mem.guards.iter().filter(|one| one.waited >= after).map(|one| one.gpu.clone()).collect()
    }

    /// Stops counting the two minutes of the reload's record on `gpu`.
    pub(crate) fn end_guard(&self, gpu: &GpuId) {
        self.mem().guards.retain(|one| &one.gpu != gpu);
    }

    /// How much of the two minutes of the reload's record on `gpu` is left,
    /// in the waits counted so far: `None` when they are not counted in
    /// this process. `after` is the length to assume before the watch's
    /// first tick has said it. Never zero while counted: a guard that is
    /// due is settled at the tick that found it due.
    pub(crate) fn guard_left(&self, gpu: &GpuId, after: Duration) -> Option<Duration> {
        let mem = self.mem();
        let one = mem.guards.iter().find(|one| &one.gpu == gpu)?;
        let after = mem.guard_after.unwrap_or(after);
        Some(after.saturating_sub(one.waited).max(Duration::from_millis(1)))
    }

    /// Notes that the check after a reload on `gpu` could not read the
    /// power policies, so that it is tried again at the next tick; true the
    /// first time in a row, when it is to be logged.
    pub(crate) fn reload_check_owed(&self, gpu: &GpuId) -> bool {
        let mut mem = self.mem();
        if let Some(one) = mem.reload_checks.iter_mut().find(|one| &one.gpu == gpu) {
            return !std::mem::replace(&mut one.unread_told, true);
        }
        let waiting = Waiting { gpu: gpu.clone(), waited: Duration::ZERO, unread_told: true };
        mem.reload_checks.push(waiting);
        true
    }

    /// Whether a check after a reload on `gpu` is owed.
    pub(crate) fn reload_check_is_owed(&self, gpu: &GpuId) -> bool {
        self.mem().reload_checks.iter().any(|one| &one.gpu == gpu)
    }

    /// The GPUs whose check after a reload is owed.
    pub(crate) fn reload_checks(&self) -> Vec<GpuId> {
        self.mem().reload_checks.iter().map(|one| one.gpu.clone()).collect()
    }

    /// The check after a reload on `gpu` is no longer owed.
    pub(crate) fn reload_check_done(&self, gpu: &GpuId) {
        self.mem().reload_checks.retain(|one| &one.gpu != gpu);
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
    fn a_guard_says_what_is_left_and_stays_counted_until_it_is_ended() {
        let watched = Watched::default();
        let g0 = GpuId::new("g0");
        let (minute, two) = (Duration::from_secs(60), Duration::from_secs(120));
        assert_eq!(watched.guard_left(&g0, two), None, "not counted");
        watched.guard(&g0);
        // Before the first tick, the length given.
        assert_eq!(watched.guard_left(&g0, two), Some(two));
        assert!(watched.advance_guards(minute, Duration::from_secs(90)).is_empty());
        // From then on, the length the tick said.
        assert_eq!(watched.guard_left(&g0, two), Some(Duration::from_secs(30)));
        assert_eq!(watched.advance_guards(minute, Duration::from_secs(90)), [g0.clone()]);
        // Due, and still counted until ended: never zero.
        assert_eq!(watched.guard_left(&g0, two), Some(Duration::from_millis(1)));
        assert_eq!(watched.guards(), 1);
        watched.end_guard(&g0);
        assert_eq!((watched.guards(), watched.guard_left(&g0, two)), (0, None));
    }

    #[test]
    fn a_check_after_a_reload_that_is_owed_is_told_once_until_done() {
        let watched = Watched::default();
        let g0 = GpuId::new("g0");
        assert!(!watched.reload_check_is_owed(&g0));
        assert!(watched.reload_check_owed(&g0), "told the first time");
        assert!(!watched.reload_check_owed(&g0), "not again");
        assert!(watched.reload_check_is_owed(&g0));
        assert_eq!(watched.reload_checks(), [g0.clone()]);
        watched.reload_check_done(&g0);
        assert!(!watched.reload_check_is_owed(&g0) && watched.reload_checks().is_empty());
        assert!(watched.reload_check_owed(&g0), "told again after it was done");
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

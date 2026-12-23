//! The fan loop: what runs a fan setting of this app's between two looks of
//! the watch ("The loop." under "The fans: design (2026-12-08)" in
//! `docs/ARCHITECTURE.md`).
//!
//! It is in memory only. After a crash the recovery at the next start has
//! handed the fans back, and an orderly stop puts them back, so there is
//! never a loop to resume. It holds, for each GPU with a fan setting
//! applied in mode `fixed`, `curve` or `target`: the speed last commanded,
//! the guard's state, the curve's held temperature, the target controller's
//! state (all in [`control::Core`]), the temperature limit last read, and
//! its counts of misses and of failed writes.
//!
//! The service hands it every sample ([`Tuning::fan_sample`]), on the
//! thread that already hands the engine every sample, through the gate for
//! changes. One step for each sample:
//!
//! - While an apply, a revert or another operation runs, the step is
//!   skipped. A closed engine does nothing (the engine's call returns
//!   first).
//! - A sample without the GPU's temperature is a miss; three in a row and
//!   the loop lets go.
//! - The speed wanted is the card's maximum while the guard holds, else the
//!   mode's ([`control`]). Only when it differs, in whole percent, from the
//!   speed last commanded is anything written; before every write the fans
//!   are read, and they must still hold what the loop last commanded.
//!   Fans that do not are gone: they are handled as the watch handles them
//!   ([`Tuning::drop_gone`]), never written over. Then the write
//!   ([`gt_core::GpuBackend::set_fan_speed`], **which writes to the
//!   driver**), then the read-back, one percent either way included. A
//!   write that fails or does not read back is a failed write; three in a
//!   row and the loop lets go.
//! - *Letting go* (three misses or three failed writes): the fans are
//!   handed to the driver, the fan setting is dropped from the journal's
//!   entry with the reason in a sentence (the entry is closed when it held
//!   nothing else), and the listeners are told, as for every drop. A
//!   hand-back that fails is owed: it is tried again at every look of the
//!   watch until it works, and clients are shown that the fans could not be
//!   given back yet.
//!
//! It also keeps what the owner's decision of 2026-12-08 on sleep needs: when
//! each fan setting was last seen in place, and whether the machine woke or
//! an adapter restarted since ([`FanLoops::since_seen`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{
    fans_in_place_commanded, Commanded, ControlId, FanSetting, GpuId, IncidentKind, InPlace,
    ProfileEvent, TelemetrySample, TuningState, TuningValues,
};

use super::revert::settled_out;
use super::store::JournalEntry;
use super::watch::{gone, DROPPED_ON_TRIAL};
use super::write::{named, write_and_verify, Failure, Stopped};
use super::{unix_now, Home, Target, Tuning};

mod control;

pub(crate) use control::{Core, GuardEvent};

/// How many samples in a row without a temperature let the loop go.
pub(crate) const MISSES_TO_LET_GO: u32 = 3;
/// How many writes in a row that fail or do not read back let it go.
pub(crate) const FAILED_WRITES_TO_LET_GO: u32 = 3;
/// How much the time suspended must grow, in units of 100 ns, to count as
/// a waking: a second (the two clocks it is read from jitter by a tick).
const WOKE_TICKS: u64 = 10_000_000;

/// Reads how long the machine has been suspended, in units of 100 ns
/// ([`crate::awake::suspended_ticks`] in the service; a test moves its own).
pub(crate) type SuspendClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// What the machine had been through when a fan setting was last seen in
/// place: the adapter restarts the service had seen, and the time
/// suspended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Marks {
    restarts: u64,
    suspended: u64,
}

/// One setting's loop, with its input and output.
struct Running {
    gpu: GpuId,
    core: Core,
    /// The speed last commanded, in percent.
    last: u32,
    /// Whether the last write read back: otherwise the fans may hold any
    /// manual speed, since a write may have stopped part of the way.
    settled: bool,
    /// Samples in a row without a temperature.
    misses: u32,
    /// Writes in a row that failed or did not read back.
    failed: u32,
    /// When the guard last took hold, in seconds since the Unix epoch.
    guard_last_at: Option<u64>,
}

impl Running {
    fn commanded(&self) -> Commanded {
        if self.settled {
            Commanded::Speed(self.last)
        } else {
            Commanded::AnyManual
        }
    }
}

/// A hand-back that failed and is tried again at every look.
struct Owed {
    gpu: GpuId,
    why: String,
}

/// What clients are shown of a loop ([`gt_core::FansInfo`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LoopInfo {
    pub commanded_percent: Option<u32>,
    pub guard_holds: bool,
    pub guard_times: u32,
    pub guard_last_at_unix_s: Option<u64>,
    pub not_given_back: Option<String>,
}

/// The fan loops of one data folder, shared by every engine of it (they
/// share one [`Tuning`]).
pub(crate) struct FanLoops {
    running: Mutex<Vec<Running>>,
    owed: Mutex<Vec<Owed>>,
    seen: Mutex<Vec<(GpuId, Marks)>>,
    /// Raised by every engine of this tuning state whose hardware is closed
    /// for an adapter's restart, at its first close.
    restarts: Arc<AtomicU64>,
    suspended: Mutex<SuspendClock>,
}

impl Default for FanLoops {
    fn default() -> Self {
        Self {
            running: Mutex::default(),
            owed: Mutex::default(),
            seen: Mutex::default(),
            restarts: Arc::new(AtomicU64::new(0)),
            suspended: Mutex::new(Arc::new(crate::awake::suspended_ticks)),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FanLoops {
    /// The count an engine's close raises: shared with [`crate::Engine`]'s
    /// closing.
    pub(crate) fn restarts(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.restarts)
    }

    /// Reads the time suspended from `clock` from now on: for the tests,
    /// which cannot sleep the machine.
    #[cfg(test)]
    pub(crate) fn use_suspend_clock(&self, clock: SuspendClock) {
        *lock(&self.suspended) = clock;
    }

    fn marks(&self) -> Marks {
        let clock = Arc::clone(&lock(&self.suspended));
        Marks { restarts: self.restarts.load(Ordering::SeqCst), suspended: clock() }
    }

    /// Notes that what is applied to `gpu`, a fan setting or anything else,
    /// was seen in place now.
    pub(crate) fn seen(&self, gpu: &GpuId) {
        let marks = self.marks();
        let mut seen = lock(&self.seen);
        seen.retain(|(one, _)| one != gpu);
        seen.push((gpu.clone(), marks));
    }

    /// What the machine went through since what is applied to `gpu` was
    /// last seen in place, as the end of a sentence: the service saw an
    /// adapter come back from a restart, or the machine woke. `None` when
    /// neither, or when it was never seen in place.
    pub(crate) fn since_seen(&self, gpu: &GpuId) -> Option<&'static str> {
        let then = lock(&self.seen).iter().find(|(one, _)| one == gpu).map(|(_, marks)| *marks)?;
        let now = self.marks();
        if now.restarts != then.restarts {
            Some("the graphics adapter came back from a restart")
        } else if now.suspended.saturating_sub(then.suspended) >= WOKE_TICKS {
            Some("the machine woke from sleep")
        } else {
            None
        }
    }

    /// Starts the loop of `core` on `gpu`, at `first` % as the apply wrote
    /// and read it back; a loop that ran there before is gone.
    pub(crate) fn start(&self, gpu: &GpuId, core: Core, first: u32) {
        let mut running = lock(&self.running);
        running.retain(|one| &one.gpu != gpu);
        running.push(Running {
            gpu: gpu.clone(),
            core,
            last: first,
            settled: true,
            misses: 0,
            failed: 0,
            guard_last_at: None,
        });
        lock(&self.owed).retain(|owed| &owed.gpu != gpu);
    }

    /// Ends the loop of `gpu`, if one runs.
    pub(crate) fn stop(&self, gpu: &GpuId) {
        lock(&self.running).retain(|one| &one.gpu != gpu);
    }

    /// Whether a loop runs on `gpu` for `setting`.
    fn runs(&self, gpu: &GpuId, setting: &FanSetting) -> bool {
        lock(&self.running).iter().any(|one| &one.gpu == gpu && one.core.setting() == *setting)
    }

    /// What the fans of `gpu` must hold for `setting` to be in place, when
    /// a loop runs it: the speed last commanded (the card's maximum while
    /// the guard holds), or any manual speed after a write that failed.
    /// `None` when no loop runs that setting there.
    pub(crate) fn commanded(&self, gpu: &GpuId, setting: &FanSetting) -> Option<Commanded> {
        let running = lock(&self.running);
        let one = running.iter().find(|one| &one.gpu == gpu && one.core.setting() == *setting)?;
        Some(one.commanded())
    }

    /// The temperature limit in force on `gpu`, read again by the watch:
    /// the guard is judged against it from the next sample on.
    pub(crate) fn set_limit(&self, gpu: &GpuId, limit_mc: i64) {
        let mut running = lock(&self.running);
        if let Some(one) = running.iter_mut().find(|one| &one.gpu == gpu) {
            one.core.set_limit(limit_mc);
        }
    }

    /// What clients are shown of the loop of `gpu` for `applied`, and of a
    /// hand-back owed there.
    pub(crate) fn info(&self, gpu: &GpuId, applied: Option<&FanSetting>) -> LoopInfo {
        let not_given_back = lock(&self.owed).iter().find(|owed| &owed.gpu == gpu).map(|owed| owed.why.clone());
        let running = lock(&self.running);
        let one = applied.and_then(|setting| running.iter().find(|one| &one.gpu == gpu && one.core.setting() == *setting));
        match one {
            Some(one) => LoopInfo {
                commanded_percent: Some(one.last),
                guard_holds: one.core.guard.holds,
                guard_times: one.core.guard.times,
                guard_last_at_unix_s: one.guard_last_at,
                not_given_back,
            },
            None => LoopInfo { not_given_back, ..LoopInfo::default() },
        }
    }

    /// Notes a hand-back of `gpu` that failed, for the next looks.
    pub(super) fn owe(&self, gpu: &GpuId, why: String) {
        let mut owed = lock(&self.owed);
        owed.retain(|one| &one.gpu != gpu);
        owed.push(Owed { gpu: gpu.clone(), why });
    }

    /// The GPUs whose hand-back is owed.
    fn owed(&self) -> Vec<GpuId> {
        lock(&self.owed).iter().map(|owed| owed.gpu.clone()).collect()
    }

    fn paid(&self, gpu: &GpuId) {
        lock(&self.owed).retain(|owed| &owed.gpu != gpu);
    }

    /// Runs `step` on the loop of `gpu`, if one runs.
    fn with<T>(&self, gpu: &GpuId, step: impl FnOnce(&mut Running) -> T) -> Option<T> {
        let mut running = lock(&self.running);
        running.iter_mut().find(|one| &one.gpu == gpu).map(step)
    }
}

/// What one sample came to for the fans, for the service's log.
#[derive(Debug, Default)]
pub struct FanStep {
    /// The new state of a GPU whose fan setting was found gone in this step
    /// and dropped, as the watch drops it: the service logs it as it logs
    /// the watch's drops.
    pub dropped: Vec<TuningState>,
    /// Every other line for the log: the guard taking hold and letting go,
    /// the loop letting go, a fan setting applied again.
    pub lines: Vec<String>,
}

/// The temperature in words for the log: `83 C`.
fn degrees(mc: i64) -> String {
    gt_core::format_temp_mc(mc).replace(".0 C", " C")
}

impl Tuning {
    /// Starts, ends or keeps the loop of `target`'s GPU after an apply of
    /// `values` read back: a fan setting this app holds (`fixed`, `curve`,
    /// `target`) gets a loop that starts at `first` %, the speed the apply
    /// wrote; `max` and `automatic` need none; values that do not name the
    /// fans leave the loop as it is. `range` is the card's range and
    /// `limit_mc`, `temp_mc` what the apply validated against.
    pub(super) fn fans_applied(
        &self,
        gpu: &GpuId,
        values: &TuningValues,
        first: Option<u32>,
        range: Option<(u32, u32)>,
        (limit_mc, temp_mc): (Option<i64>, Option<i64>),
    ) {
        let Some(setting) = values.fans else { return };
        match (setting.guarded(), first, range, limit_mc) {
            (true, Some(first), Some(range), Some(limit_mc)) => {
                let core = Core::new(setting, range, limit_mc, first, temp_mc);
                self.fan_loops.start(gpu, core, first);
                self.fan_loops.seen(gpu);
            }
            _ => {
                self.fan_loops.stop(gpu);
                self.fan_loops.seen(gpu);
            }
        }
    }

    /// The fan setting applied to `gpu` that a loop should run: the entry
    /// is applied and its fan setting is one the guard watches. From
    /// memory.
    fn looped_entry(&self, gpu: &GpuId) -> Option<JournalEntry> {
        let mem = self.mem();
        if mem.unknown_because(gpu).is_some() {
            return None;
        }
        let journal = mem.journal.as_ref().ok()?;
        let entry = journal.entry(gpu).filter(|entry| mem.in_force(entry))?;
        entry.applied.fans.filter(FanSetting::guarded)?;
        Some(entry.clone())
    }

    /// One sample of `gpu` for its fan loop (see the module documentation).
    /// **Writes to the driver** when the speed wanted changes, when the
    /// loop lets go, and when a fan setting found gone is applied again.
    /// With no loop on that GPU it costs one look at memory.
    pub(crate) fn fan_sample(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        gpu: &GpuId,
        sample: &TelemetrySample,
    ) -> FanStep {
        let mut step = FanStep::default();
        if self.fan_loops.with(gpu, |_| ()).is_none() {
            return step;
        }
        // An apply, a revert or a look that acts runs: skipped.
        let Some(_op) = self.try_begin() else { return step };
        let Some(entry) = self.looped_entry(gpu) else {
            // What the loop ran is no longer applied.
            self.fan_loops.stop(gpu);
            return step;
        };
        let setting = entry.applied.fans.unwrap_or(FanSetting::Automatic);
        if !self.fan_loops.runs(gpu, &setting) {
            self.fan_loops.stop(gpu);
            return step;
        }
        let Some(target) = targets.iter().find(|target| target.id == gpu) else { return step };
        let Some(temp_mc) = sample.core_temp_mc.map(i64::from) else {
            let misses = self.fan_loops.with(gpu, |one| {
                one.core.missed();
                one.misses += 1;
                one.misses
            });
            if misses.is_some_and(|misses| misses >= MISSES_TO_LET_GO) {
                let why = format!(
                    "the GPU's temperature could not be read in {MISSES_TO_LET_GO} samples in a \
                     row, and a speed this app holds has to be watched against it"
                );
                step.lines.extend(self.let_go(home, target, &entry, &why));
            }
            return step;
        };
        let at_unix = unix_now();
        let wanted = self.fan_loops.with(gpu, |one| {
            one.misses = 0;
            let wanted = one.core.step(temp_mc, sample.timestamp_ms);
            if let Some(GuardEvent::TookHold { .. }) = wanted.guard {
                one.guard_last_at = Some(at_unix);
            }
            let write = !one.settled || wanted.percent != one.last;
            (wanted, write, one.commanded(), one.core.max())
        });
        let Some((wanted, write, commanded, max)) = wanted else { return step };
        match wanted.guard {
            Some(GuardEvent::TookHold { temp_mc, limit_mc }) => step.lines.push(format!(
                "fans of GPU {gpu}: the GPU reached {}, within 5 C of its temperature limit of {}, \
                 so the guard sent every fan to its maximum of {max} %",
                degrees(temp_mc),
                degrees(limit_mc)
            )),
            Some(GuardEvent::LetGo { temp_mc, limit_mc }) => step.lines.push(format!(
                "fans of GPU {gpu}: the GPU has been at or below {} for 10 samples ({} now), so the \
                 guard let go and {} goes on",
                degrees(limit_mc - control::GUARD_RELEASE_UNDER_MC),
                degrees(temp_mc),
                setting.text()
            )),
            None => {}
        }
        if !write {
            return step;
        }
        // Before every write: the fans must still hold what the loop last
        // commanded. If they do not, the setting is gone, not written over.
        match target.backend.read_fans(gpu).map(|reading| fans_in_place_commanded(commanded, &reading)) {
            Ok(InPlace::Yes(_)) => self.fan_loops.seen(gpu),
            Ok(InPlace::No(_)) => {
                // Handled as the watch handles it: read again, with every
                // other value of the apply.
                let read = target.backend.read_controls(gpu);
                let found = gone(target, &read, &entry.applied, Some(commanded));
                if found.is_empty() {
                    return step;
                }
                let (state, lines) = self.drop_gone(home, target, &entry, &found);
                step.dropped.extend(state);
                step.lines.extend(lines);
                return step;
            }
            Ok(InPlace::Unread(why)) => {
                let why = format!("the fans could not be read before the write ({why})");
                step.lines.extend(self.failed_write(home, target, &entry, why));
                return step;
            }
            Err(error) => {
                let why = format!("the fans could not be read before the write ({error})");
                step.lines.extend(self.failed_write(home, target, &entry, why));
                return step;
            }
        }
        // The write, then the read-back.
        let written = target.backend.set_fan_speed(gpu, wanted.percent);
        let back = target.backend.read_fans(gpu).map(|reading| fans_in_place_commanded(Commanded::Speed(wanted.percent), &reading));
        // A look that read the fans before this write must not take what it
        // read for a setting that dropped.
        self.bump_generation();
        let why = match (written, back) {
            (Ok(()), Ok(InPlace::Yes(_))) => {
                self.fan_loops.with(gpu, |one| {
                    one.last = wanted.percent;
                    one.settled = true;
                    one.failed = 0;
                });
                self.fan_loops.seen(gpu);
                return step;
            }
            (Err(error), _) => format!("the driver did not accept {} % ({error})", wanted.percent),
            (Ok(()), Ok(InPlace::No(now))) => {
                format!("the fans were set to {} % and read {now} after the write", wanted.percent)
            }
            (Ok(()), Ok(InPlace::Unread(why))) => {
                format!("the fans were set to {} % and could not be read back ({why})", wanted.percent)
            }
            (Ok(()), Err(error)) => {
                format!("the fans were set to {} % and could not be read back ({error})", wanted.percent)
            }
        };
        self.fan_loops.with(gpu, |one| {
            one.last = wanted.percent;
            one.settled = false;
        });
        step.lines.extend(self.failed_write(home, target, &entry, why));
        step
    }

    /// Counts a write of the loop of `target`'s GPU that failed or did not
    /// read back, `why`; the third in a row lets go. Returns the lines for
    /// the log.
    fn failed_write(&self, home: &Home<'_>, target: &Target<'_>, entry: &JournalEntry, why: String) -> Vec<String> {
        let failed = self.fan_loops.with(target.id, |one| {
            one.failed += 1;
            one.failed
        });
        if failed.is_some_and(|failed| failed >= FAILED_WRITES_TO_LET_GO) {
            let reason = format!(
                "{FAILED_WRITES_TO_LET_GO} writes of the fans in a row failed or did not read back, \
                 the last because {why}"
            );
            return self.let_go(home, target, entry, &reason);
        }
        Vec::new()
    }

    /// Lets the loop of `target`'s GPU go, because `why` (the end of a
    /// sentence): the fans are handed to the driver, **which writes to the
    /// driver**, and the fan setting is dropped from `entry` (the entry is
    /// closed when it held nothing else), with an incident `dropped` that
    /// says why, and the listeners are told. A profile on trial with it has
    /// failed. A hand-back that fails is owed. Returns the lines for the
    /// log. The caller holds the operation.
    pub(super) fn let_go(&self, home: &Home<'_>, target: &Target<'_>, entry: &JournalEntry, why: &str) -> Vec<String> {
        let gpu = target.id;
        let setting = entry.applied.fans.unwrap_or(FanSetting::Automatic);
        self.fan_loops.stop(gpu);
        let given = self.give_back(target);
        let back = match &given {
            Ok(()) => "the fans were given back to the driver's own control".to_owned(),
            Err(error) => {
                self.fan_loops.owe(gpu, error.clone());
                format!(
                    "the fans could not be given back to the driver's own control yet ({error}); \
                     that is tried again every few seconds"
                )
            }
        };
        let detail = format!("fan control set to {} was let go of, because {why}: {back}", setting.text());
        // A driver that was reset answers nothing: neither the temperature nor
        // a write of the fans.
        if self.search_lost(gpu, &detail, true) {
            return vec![format!("fans of GPU {gpu}: {detail}")];
        }
        if let Some(profile) = self.profile_of(entry) {
            let trial = Some(DROPPED_ON_TRIAL.to_owned());
            self.profiles.note(home, &profile.id, ProfileEvent::Dropped, trial, unix_now());
        }
        // The entry goes on for what else it holds, as a put-back that
        // settled the fans leaves it.
        let rest = (named(&entry.applied).len() > 1).then(|| settled_out(entry, &[ControlId::Fans]));
        self.incident(home, gpu, IncidentKind::Dropped, detail.clone(), |journal| match rest {
            Some(rest) => journal.set_entry(rest),
            None => {
                journal.close_entry(gpu);
            }
        });
        vec![format!("fans of GPU {gpu}: {detail}")]
    }

    /// Hands every fan of `target`'s GPU to the driver and reads it back.
    /// **Writes to the driver.**
    pub(super) fn give_back(&self, target: &Target<'_>) -> Result<(), String> {
        let values = TuningValues { fans: Some(FanSetting::Automatic), ..TuningValues::default() };
        match write_and_verify(target, &values) {
            Ok(_) => Ok(()),
            // The driver's own words, without a sentence around them.
            Err(Stopped { failure: Failure::Call { error, .. }, .. }) => Err(error.to_string()),
            Err(stopped) => Err(stopped.failure.to_string()),
        }
    }

    /// Tries again every hand-back that failed. **Writes to the driver.**
    /// A GPU whose fans hold a setting of this app's again (a new apply)
    /// owes nothing any more. Returns the lines for the log: one when a
    /// hand-back owed works at last, and with `say_failures` (the service's
    /// stop, the last try of the run) one for each that failed again.
    pub(crate) fn hand_back_owed(&self, targets: &[Target<'_>], say_failures: bool) -> Vec<String> {
        let mut lines = Vec::new();
        for gpu in self.fan_loops.owed() {
            let applied = self.journal().and_then(|journal| journal.entry(&gpu).and_then(|entry| entry.applied.fans));
            if applied.is_some() {
                self.fan_loops.paid(&gpu);
                continue;
            }
            let Some(target) = targets.iter().find(|target| target.id == &gpu) else { continue };
            let Some(_op) = self.try_begin() else { continue };
            match self.give_back(target) {
                Ok(()) => {
                    self.fan_loops.paid(&gpu);
                    lines.push(format!(
                        "fans of GPU {gpu}: the fans were given back to the driver's own control \
                         at a later try"
                    ));
                }
                Err(error) if say_failures => lines.push(format!(
                    "fans of GPU {gpu}: the fans could not be given back to the driver's own \
                     control ({error})"
                )),
                Err(_) => {}
            }
        }
        lines
    }

    /// What clients are shown of the loop of `gpu` for `applied`.
    pub(super) fn fan_loop_info(&self, gpu: &GpuId, applied: Option<&FanSetting>) -> LoopInfo {
        self.fan_loops.info(gpu, applied)
    }

    /// The speed the fans of `gpu` must hold for `values`' fan setting to
    /// be in place, when a loop runs it.
    pub(crate) fn commanded_for(&self, gpu: &GpuId, values: &TuningValues) -> Option<Commanded> {
        values.fans.and_then(|setting| self.fan_loops.commanded(gpu, &setting))
    }

    /// Whether the fan setting of `entry` is one the service applies again
    /// when it is found gone (the owner's decision of 2026-12-08): a kept
    /// fan setting, that is the fan setting of a profile that is `kept` and
    /// still holds it. Settings applied by hand are never kept, and nor is
    /// a profile on trial. `automatic` is never lost to a reset: found
    /// otherwise, another program took the fans.
    pub(super) fn kept_fans(&self, entry: &JournalEntry) -> Option<gt_core::Profile> {
        let setting = entry.applied.fans.filter(|setting| *setting != FanSetting::Automatic)?;
        let profile = self.profiles.get(entry.profile.as_deref()?)?;
        let kept =
            profile.state == gt_core::ProfileState::Kept && profile.values.fans == Some(setting);
        kept.then_some(profile)
    }
}

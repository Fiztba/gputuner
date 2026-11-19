//! Start-up apply and the boot guard.
//!
//! A profile marked "apply at start" is applied when the service starts,
//! once per run of Windows at most, and only when it is `kept`, holds only
//! values that cannot make the GPU unstable, and the boot guard is clear.
//! A profile that holds a value above its control's factory maximum is
//! passed over in this build, whatever its marks say, and the log says
//! why: that comes with the safeguard. The apply at start is made at the
//! `tune` level.
//!
//! The boot guard is a record in the data folder (`start-apply.json`),
//! written and flushed *before* the apply: "in progress", with the run of
//! Windows it was written in. It is settled as "survived" two minutes later
//! when the values are still in place, or as "stopped" when the service
//! stops, Windows shuts down, or the values are taken away on purpose before
//! that. A record that is still "in progress" when Windows has started anew
//! means that the last start-up apply may have brought the machine down:
//! nothing is applied, and the profile becomes `suspect`.
//!
//! A run of Windows is told from the next by the creation time of the
//! Windows System process, never by the clock. When that cannot be read,
//! nothing is applied at start.

use std::sync::{Mutex, PoisonError};

use gt_core::{GpuId, IncidentKind, Profile, ProfileEvent, TuningSource, TuningValues};
use gt_platform::secure_dir::Trust;

use super::rules;
use super::store::{self, StartPhase, StartRecord, StartRecords};
use crate::tuning::store::{self as tuning_store, Phase, TuningStoreError};
use crate::tuning::{
    describe, in_place, plain, unix_now, ApplyLevel, Home, Request, Target, Tuning,
};

/// Why a profile is `suspect` after the boot guard tripped on it.
pub const BOOT_GUARD_TRIPPED: &str = "the last start-up apply of this profile did not end in an \
    orderly way, so the machine may have gone down under it; it has to be applied and kept again";

/// How the service settles the start-up applies of its run
/// ([`crate::Engine::settle_start_up_apply`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settle {
    /// Two minutes have passed since the start-up apply. Only when the
    /// values are still in place is the apply recorded as survived.
    Survived,
    /// A stop request or a Windows shutdown arrived before that. The apply
    /// is recorded as stopped, so that an ordinary shutdown soon after start
    /// is not mistaken for a crash.
    Stopped,
}

/// A start-up apply of this run of the service that is not settled yet.
#[derive(Debug, Clone)]
struct Pending {
    gpu: GpuId,
    /// The id of the profile.
    profile: String,
    /// The values that were applied.
    values: TuningValues,
    /// The run of Windows the record was written in.
    boot_session: u64,
}

/// The start-up applies of this run of the service that are not settled.
#[derive(Default)]
pub(crate) struct StartUp {
    pending: Mutex<Vec<Pending>>,
}

impl StartUp {
    fn push(&self, pending: Pending) {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).push(pending);
    }

    fn take_all(&self) -> Vec<Pending> {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How many start-up applies are waiting to be settled.
    pub(crate) fn len(&self) -> usize {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    fn take(&self, gpu: &GpuId) -> Option<Pending> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let index = pending.iter().position(|one| &one.gpu == gpu)?;
        Some(pending.remove(index))
    }
}

/// A profile as a log line names it.
fn named(profile: &Profile) -> String {
    format!("the profile `{}` ({})", profile.name, profile.id)
}

/// A phase in the words of a log line.
fn in_words(phase: StartPhase) -> &'static str {
    match phase {
        StartPhase::InProgress => "it has not been settled yet",
        StartPhase::Survived => "it survived",
        StartPhase::Stopped => "it ended with a stop",
    }
}

/// Changes the record `pending` stands for to `phase`, when the record is
/// still the one written before that apply. True when it was changed.
fn set_phase(records: &mut StartRecords, pending: &Pending, phase: StartPhase) -> bool {
    let written = |record: &&mut StartRecord| {
        record.gpu == pending.gpu
            && record.profile == pending.profile
            && record.boot_session == pending.boot_session
            && record.phase == StartPhase::InProgress
    };
    match records.records.iter_mut().find(written) {
        Some(record) => {
            record.phase = phase;
            record.at_unix_s = unix_now();
            true
        }
        None => false,
    }
}

/// The folder a start-up apply keeps its record in.
struct Folder<'a> {
    dir: &'a std::path::Path,
    trust: &'a Trust,
}

impl Folder<'_> {
    fn save(&self, records: &StartRecords) -> Result<(), TuningStoreError> {
        tuning_store::ensure_dir(self.dir, self.trust)
            .and_then(|()| store::save_start_records(self.dir, self.trust, records))
    }
}

impl Tuning {
    /// Applies, to each GPU, the profile of its model that is marked "apply
    /// at start", when everything allows it. **Writes to hardware**, through
    /// the one apply, with the source `start_up`. Returns lines for the
    /// service log, one per decision.
    ///
    /// `session` names this run of Windows; `None` when it cannot be told,
    /// and nothing is then applied. `targets` gives the GPUs; it is asked
    /// only when there is a profile to apply.
    ///
    /// In order: a record still "in progress" from another run of Windows
    /// trips the boot guard (nothing is applied to that GPU, its profile
    /// becomes `suspect`, the record is cleared); a record from this run, in
    /// any phase, means the apply was already attempted; otherwise the
    /// record is written "in progress" and flushed, and only then is the
    /// profile applied. An apply that fails clears the record and leaves the
    /// profile kept, with the incident recorded.
    pub(crate) fn start_up_apply<'a>(
        &self,
        home: &Home<'_>,
        session: Option<u64>,
        targets: impl FnOnce() -> Vec<Target<'a>>,
    ) -> Vec<String> {
        const NOTHING: &str = "start-up apply: nothing is applied at start";
        let _op = self.begin();
        let Some((dir, trust)) = home.writable() else {
            return vec![format!("{NOTHING}: {}", home.memory_reason)];
        };
        let folder = Folder { dir, trust };
        self.profiles.reload_if_unreadable(home);
        if let Some(unreadable) = self.profiles.unreadable() {
            let why = unreadable.reason;
            return vec![format!("{NOTHING}, because the stored profiles cannot be read: {why}")];
        }
        let mut records = match store::load_start_records(dir, trust) {
            Ok(records) => records,
            Err(error) => {
                return vec![format!(
                    "{NOTHING}, because the record of start-up applies cannot be read: {error}"
                )]
            }
        };
        let mut lines = Vec::new();
        let tripped = match session {
            Some(session) => self.trip_guard(home, &folder, &mut records, session, &mut lines),
            None => Vec::new(),
        };
        if !self.profiles.list().iter().any(|profile| profile.apply_at_start) {
            lines.push("start-up apply: no profile is marked to be applied at start".to_owned());
            return lines;
        }
        for target in targets() {
            let line = self.start_one(home, &folder, &mut records, session, &tripped, target);
            lines.extend(line);
        }
        lines
    }

    /// The boot guard: every record that is still "in progress" from
    /// another run of Windows marks its profile `suspect` and is cleared.
    /// Returns the GPUs it tripped on; nothing is applied to them in this
    /// start.
    fn trip_guard(
        &self,
        home: &Home<'_>,
        folder: &Folder<'_>,
        records: &mut StartRecords,
        session: u64,
        lines: &mut Vec<String>,
    ) -> Vec<GpuId> {
        let unsettled = |record: &&StartRecord| {
            record.phase == StartPhase::InProgress && record.boot_session != session
        };
        let stale: Vec<StartRecord> = records.records.iter().filter(unsettled).cloned().collect();
        let mut tripped = Vec::new();
        for record in stale {
            let gpu = &record.gpu;
            tripped.push(gpu.clone());
            let why = Some(BOOT_GUARD_TRIPPED.to_owned());
            let event = ProfileEvent::BootGuardTripped;
            let noted = self.profiles.note(home, &record.profile, event, why, unix_now());
            // A profile that was deleted since has no state left to mark.
            let (name, after) = match self.profiles.get(&record.profile) {
                Some(profile) => (
                    named(&profile),
                    ", and the profile is suspect until it has been applied and kept again",
                ),
                None => (format!("the profile {} (no longer stored)", record.profile), ""),
            };
            let detail = format!(
                "{name} was not applied at start: its last start-up apply did not end in an \
                 orderly way, so the machine may have gone down under it. Nothing was \
                 applied{after}"
            );
            self.incident(home, gpu, IncidentKind::SuspectAtStart, detail.clone(), |_| {});
            let mut line = format!("start-up apply for {gpu}: the boot guard tripped: {detail}");
            // The record goes only once the file says that the profile is
            // suspect: otherwise the next start would apply it again.
            if noted.found && !noted.saved {
                line.push_str(
                    "; the profile's new state could not be stored, so the record is kept and \
                     the boot guard trips again at the next start",
                );
            } else {
                records.clear(gpu);
                if let Err(error) = folder.save(records) {
                    line.push_str(&format!("; the record could not be cleared: {error}"));
                }
            }
            lines.push(line);
        }
        tripped
    }

    /// Decides about one GPU at start, applies its profile when everything
    /// allows it, and returns the log line; none for a GPU whose model has
    /// no profile marked "apply at start", or on which the boot guard has
    /// just tripped.
    fn start_one(
        &self,
        home: &Home<'_>,
        folder: &Folder<'_>,
        records: &mut StartRecords,
        session: Option<u64>,
        tripped: &[GpuId],
        target: Target<'_>,
    ) -> Option<String> {
        let gpu = target.id;
        let model = target.pci?;
        if tripped.contains(gpu) {
            return None;
        }
        let list = self.profiles.list();
        let marked = list.iter().find(|p| p.gpu_model == model && p.apply_at_start)?;
        let name = named(marked);
        let skipped = |why: &str| format!("start-up apply for {gpu}: {name} is not applied: {why}");
        // Refused before anything was written, and worth an incident: the
        // user expects this profile to be in force.
        let refused = |why: &str| {
            let detail = format!("{name} was not applied at start: {why}");
            self.incident(home, gpu, IncidentKind::StartApplyRefused, detail, |_| {});
            skipped(why)
        };
        let Some(profile) = rules::applied_at_start(&list, &model) else {
            return Some(skipped(&format!(
                "it is {}, and only a kept profile whose values cannot make the GPU unstable is \
                 applied at start",
                marked.state
            )));
        };
        let Some(session) = session else {
            return Some(refused(
                "this run of Windows cannot be told from the last one, because the start time \
                 of the Windows System process could not be read",
            ));
        };
        if let Some(record) = records.record(gpu).filter(|r| r.boot_session == session) {
            return Some(skipped(&format!(
                "a start-up apply was already made on this GPU in this run of Windows ({})",
                in_words(record.phase)
            )));
        }
        let state = self.state(gpu);
        if state.is_unknown() {
            // Its newest incident already says why, and stays the newest.
            return Some(skipped("what is applied to this GPU is not known"));
        }
        if state.is_applied() {
            return Some(refused("values are already applied to this GPU"));
        }
        // A limit above the factory maximum is not applied at start in this
        // build: that comes with the safeguard. Passed over before the boot
        // guard's record is written, so nothing at all is done.
        let above = self.above_max_now(home, &target, &profile.values);
        if let Some(first) = above.iter().find(|above| above.max.is_some()) {
            return Some(skipped(&format!(
                "it holds {}, and a limit above the factory maximum is not applied at start until \
                 it comes with the safeguard that switches it off when it may be causing trouble; \
                 it can be applied by hand, as an elevated administrator",
                first.words()
            )));
        }
        // The record first, written and flushed before the hardware is
        // touched.
        records.set(StartRecord {
            gpu: gpu.clone(),
            profile: profile.id.clone(),
            boot_session: session,
            phase: StartPhase::InProgress,
            at_unix_s: unix_now(),
        });
        if let Err(error) = folder.save(records) {
            records.clear(gpu);
            return Some(refused(&format!(
                "the record that is written before a start-up apply could not be kept: {error}"
            )));
        }
        let incident_before = state.last_incident;
        // At the `tune` level: whatever came between the look above and the
        // apply, nothing above a factory maximum is written at start.
        let request = Request::of_profile(profile, TuningSource::StartUp, ApplyLevel::Tune);
        let gpu = gpu.clone();
        match self.apply_locked(home, move || target, &request) {
            Ok(applied) => {
                self.start_up.push(Pending {
                    gpu: gpu.clone(),
                    profile: profile.id.clone(),
                    values: profile.values,
                    boot_session: session,
                });
                let before = applied.state.before.as_ref().map_or_else(String::new, plain);
                Some(format!(
                    "start-up apply for {gpu}: {name} was applied: {}; before: {before}",
                    describe(&profile.values)
                ))
            }
            Err(error) => {
                records.clear(&gpu);
                let cleared = folder.save(records);
                // A write that failed has recorded its own incident.
                if self.state(&gpu).last_incident == incident_before {
                    let detail = format!("{name} was not applied at start: {error}");
                    self.incident(home, &gpu, IncidentKind::StartApplyRefused, detail, |_| {});
                }
                let mut line = format!(
                    "start-up apply for {gpu}: {name} was not applied: {error}; the profile \
                     stays kept"
                );
                if let Err(error) = cleared {
                    line.push_str(&format!(
                        "; the record of this attempt could not be cleared ({error}), so the \
                         boot guard will take it for an apply that did not end"
                    ));
                }
                Some(line)
            }
        }
    }

    /// Settles the start-up applies of this run that are not settled yet,
    /// and returns lines for the log; none when there is nothing to settle.
    /// Writes only the record of start-up applies, never hardware. `targets`
    /// are read to see whether the values are still in place.
    pub(crate) fn settle_start_up(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        how: Settle,
    ) -> Vec<String> {
        let _op = self.begin();
        let pending = self.start_up.take_all();
        let Some((dir, trust)) = home.writable().filter(|_| !pending.is_empty()) else {
            return Vec::new();
        };
        let folder = Folder { dir, trust };
        let mut records = match store::load_start_records(dir, trust) {
            Ok(records) => records,
            Err(error) => {
                return vec![format!(
                    "start-up apply: the record of start-up applies cannot be read, so it is \
                     not settled and the boot guard trips at the next start: {error}"
                )]
            }
        };
        let mut lines = Vec::new();
        for one in &pending {
            let gpu = &one.gpu;
            let start = format!("start-up apply for {gpu}: the profile {}", one.profile);
            let line = match how {
                Settle::Stopped if set_phase(&mut records, one, StartPhase::Stopped) => format!(
                    "{start} is recorded as stopped: the service stops before its two minutes \
                     are up, which the boot guard does not take for a crash"
                ),
                Settle::Survived => match self.in_place(targets, gpu, &one.values) {
                    Ok(()) if set_phase(&mut records, one, StartPhase::Survived) => {
                        format!("{start} is recorded as survived: its values are still in place")
                    }
                    Ok(()) => format!("{start}: its record is gone, so there is nothing to settle"),
                    Err(why) => format!(
                        "{start} is not recorded as survived: {why}. Its record stays in \
                         progress, and the boot guard trips at the next start of Windows"
                    ),
                },
                Settle::Stopped => {
                    format!("{start}: its record is gone, so there is nothing to settle")
                }
            };
            lines.push(line);
        }
        if let Err(error) = folder.save(&records) {
            lines.push(format!(
                "start-up apply: the record of start-up applies could not be written, so the \
                 boot guard trips at the next start: {error}"
            ));
        }
        lines
    }

    /// Whether `values`, applied to `gpu` at start, are still in place: the
    /// journal still holds them as applied, and the hardware reads them
    /// back now. `Err` says what is in the way.
    fn in_place(
        &self,
        targets: &[Target<'_>],
        gpu: &GpuId,
        values: &TuningValues,
    ) -> Result<(), String> {
        let journal = self.journal().ok_or("the tuning journal cannot be read")?;
        let entry = journal.entry(gpu).filter(|entry| entry.phase == Phase::Applied);
        let entry = entry.ok_or("its values are no longer applied")?;
        if entry.applied.overlaid_with(values) != entry.applied {
            return Err("other values were applied in their place".to_owned());
        }
        let target = targets.iter().find(|target| target.id == gpu);
        let target = target.ok_or("the GPU is not there to be read")?;
        in_place(target, values)
    }

    /// Notes that what was applied to `gpu` at start was taken away on
    /// purpose (put back, or replaced by another apply) while its two
    /// minutes were still running: the record is settled as stopped. Called
    /// with the operation held.
    pub(crate) fn start_up_released(&self, home: &Home<'_>, gpu: &GpuId) {
        let Some(pending) = self.start_up.take(gpu) else { return };
        let Some((dir, trust)) = home.writable() else { return };
        let Ok(mut records) = store::load_start_records(dir, trust) else { return };
        if set_phase(&mut records, &pending, StartPhase::Stopped) {
            // When this fails the record stays in progress, and the boot
            // guard errs on the side of not applying.
            let _ = Folder { dir, trust }.save(&records);
        }
    }
}

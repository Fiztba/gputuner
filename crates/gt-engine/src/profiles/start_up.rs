//! Start-up apply and the boot guard.
//!
//! A profile marked "apply at start" is applied when the service starts,
//! once per run of Windows at most, and only when it is `kept`, holds only
//! values that cannot make the GPU unstable, and the boot guard is clear.
//! The apply at start is made at the `tune` level, with one exception.
//!
//! A profile that holds a value above its control's factory maximum (a
//! raised limit) is applied at start with the level its mark was made with,
//! which is `override` for such a mark ([`super::ops`]), and only while the
//! power-ceiling override on that GPU is `on_trial` or `kept` at that moment.
//! Otherwise it is passed over with a line in the log, and the profile and
//! its mark stay as they are: the override may simply not have been checked
//! yet in this run, and a later start applies it. The order is the
//! contract's: the override's decisions at start (made by the service before
//! this is called), then the boot guard, then the apply. A raised start-up
//! apply is watched by the safeguard ([`crate::tuning::safeguard`]): the
//! boot guard sets it aside when it did not survive its two minutes, or when
//! its record is found unsettled at a later start of Windows.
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
use crate::tuning::store::{self as tuning_store, RaisedValue, TuningStoreError};
use crate::tuning::{
    describe, plain, raised_words, unix_now, ApplyLevel, Aside, Done, Home, Request,
    Target, Tuning,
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
    /// The values above their control's factory maximum it applied, as the
    /// journal recorded them; empty for an apply at or below it.
    raised: Vec<RaisedValue>,
    /// Its values were taken away on purpose inside its two minutes, and
    /// the record could not be settled as stopped then: it is owed that
    /// settling, as stopped whatever the settling that next comes is for.
    released: bool,
}

/// Whether a power ceiling of this app's is `on_trial` or `kept` on a GPU at
/// this moment: `Err` says why not, as the end of a sentence. The engine
/// judges it from the override journal, the GPU's driver key and the run of
/// Windows.
pub(crate) type CeilingNow<'a> = &'a dyn Fn(&GpuId) -> Result<(), String>;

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

    /// Puts back start-up applies that were taken to be settled and whose
    /// record could not be written: they are owed a settling still.
    fn put_back(&self, owed: Vec<Pending>) {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).extend(owed);
    }

    /// How many start-up applies are waiting to be settled.
    pub(crate) fn len(&self) -> usize {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Whether a start-up apply on `gpu` is waiting to be settled.
    pub(crate) fn has(&self, gpu: &GpuId) -> bool {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.iter().any(|one| &one.gpu == gpu)
    }

    fn take(&self, gpu: &GpuId) -> Option<Pending> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let index = pending.iter().position(|one| &one.gpu == gpu && !one.released)?;
        Some(pending.remove(index))
    }

    /// Takes the start-up applies that are owed a settling as stopped
    /// ([`Pending::released`]).
    fn take_released(&self) -> Vec<Pending> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let (released, rest) = std::mem::take(&mut *pending).into_iter().partition(|one| one.released);
        *pending = rest;
        released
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

/// What a start-up apply knows about the start it is made in.
#[derive(Clone, Copy)]
struct Start<'a, 'h> {
    home: &'a Home<'h>,
    folder: &'a Folder<'a>,
    /// This run of Windows; `None` when it cannot be told.
    session: Option<u64>,
    /// The GPUs the boot guard has just tripped on.
    tripped: &'a [GpuId],
    ceiling_now: CeilingNow<'a>,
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
    ///
    /// A raised profile is applied only while `ceiling_now` says that a
    /// ceiling of this app's is in force on the GPU, and with the `override`
    /// level only when its mark was made with it (see the module
    /// documentation). A tripped record of a raised start-up apply is set
    /// aside by the safeguard.
    pub(crate) fn start_up_apply<'a>(
        &self,
        home: &Home<'_>,
        session: Option<u64>,
        targets: impl FnOnce() -> Vec<Target<'a>>,
        ceiling_now: CeilingNow<'_>,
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
            let at = Start { home, folder: &folder, session, tripped: &tripped, ceiling_now };
            let line = self.start_one(&at, &mut records, target);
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
            if record.raised {
                lines.extend(self.trip_raised(home, folder, records, &record));
                continue;
            }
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

    /// The boot guard on the record of a raised start-up apply that is
    /// still "in progress" from another run of Windows: the safeguard sets
    /// it aside. Nothing is applied at this start, the profile is `suspect`
    /// and loses its start mark, and the incident is `set_aside`. The record
    /// is cleared once the profiles file says so; otherwise it stays, and
    /// the boot guard trips again at the next start. Returns the lines for
    /// the log.
    fn trip_raised(
        &self,
        home: &Home<'_>,
        folder: &Folder<'_>,
        records: &mut StartRecords,
        record: &StartRecord,
    ) -> Vec<String> {
        let gpu = &record.gpu;
        let aside = Aside {
            gpu: gpu.clone(),
            raised: Vec::new(),
            profile: Some(record.profile.clone()),
            seen: "the boot guard found that the start-up apply which brought it at an earlier \
                   start of Windows did not end in an orderly way, so the machine may have gone \
                   down under it"
                .to_owned(),
        };
        let done = Done::Already("nothing was applied at this start".to_owned());
        let mut lines = self.set_aside(home, None, aside, done, |_| {});
        lines.extend(self.settled_aside(folder, records, record));
        lines
    }

    /// Clears the record of a start-up apply the safeguard has set aside,
    /// once the profiles file says that its profile is suspect and unmarked;
    /// returns a line when it cannot be cleared. A record that stays "in
    /// progress" trips the boot guard at the next start, which errs on the
    /// side of applying nothing.
    fn settled_aside(
        &self,
        folder: &Folder<'_>,
        records: &mut StartRecords,
        record: &StartRecord,
    ) -> Option<String> {
        let gpu = &record.gpu;
        if self.profiles.get(&record.profile).is_some() && !self.profiles.saved() {
            return Some(format!(
                "start-up apply for {gpu}: the profile's new state could not be stored, so the \
                 record is kept and the boot guard trips again at the next start"
            ));
        }
        records.clear(gpu);
        folder.save(records).err().map(|error| {
            format!("start-up apply for {gpu}: the record could not be cleared: {error}")
        })
    }

    /// Decides about one GPU at start, applies its profile when everything
    /// allows it, and returns the log line; none for a GPU whose model has
    /// no profile marked "apply at start", or on which the boot guard has
    /// just tripped.
    fn start_one(
        &self,
        at: &Start<'_, '_>,
        records: &mut StartRecords,
        target: Target<'_>,
    ) -> Option<String> {
        let Start { home, folder, session, tripped, ceiling_now } = *at;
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
        // A limit above the factory maximum: applied with the level of its
        // mark, and only while a ceiling of this app's is in force. Passed
        // over before the boot guard's record is written, so that nothing at
        // all is done, and the profile and its mark stay as they are.
        let above = self.above_max_now(home, &target, &profile.values);
        let raised = above.iter().find(|above| above.max.is_some()).copied();
        let level = match raised {
            None => ApplyLevel::Tune,
            Some(first) => {
                if self.profiles.mark_level(&profile.id) < ApplyLevel::Override {
                    return Some(skipped(&format!(
                        "it holds {}, and its mark to be applied at start was not made by an \
                         elevated administrator (the `override` access level), which a limit \
                         above the factory maximum needs; an elevated administrator can mark it \
                         again",
                        first.words()
                    )));
                }
                if let Err(why) = ceiling_now(gpu) {
                    return Some(skipped(&format!(
                        "it holds {}, and a limit above the factory maximum is applied at start \
                         only while a power ceiling of GPUTuner's is on trial or kept on this \
                         GPU: {why}. The profile and its mark stay as they are, and a later start \
                         applies it once the ceiling is in force",
                        first.words()
                    )));
                }
                ApplyLevel::Override
            }
        };
        // The record first, written and flushed before the hardware is
        // touched.
        records.set(StartRecord {
            gpu: gpu.clone(),
            profile: profile.id.clone(),
            boot_session: session,
            phase: StartPhase::InProgress,
            at_unix_s: unix_now(),
            raised: raised.is_some(),
        });
        if let Err(error) = folder.save(records) {
            records.clear(gpu);
            return Some(refused(&format!(
                "the record that is written before a start-up apply could not be kept: {error}"
            )));
        }
        let incident_before = state.last_incident;
        // At the `tune` level, unless the profile holds a limit above the
        // factory maximum whose mark was made with `override`, and a ceiling
        // is in force: whatever came between the look above and the apply,
        // nothing else above a factory maximum is written at start.
        let request = Request::of_profile(profile, TuningSource::StartUp, level);
        let gpu = gpu.clone();
        match self.apply_locked(home, move || target, &request) {
            Ok(applied) => {
                let raised = self.raised_now(&gpu);
                let with = if raised.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; above the factory maximum, with the `override` level its mark was made \
                         with: {}",
                        raised_words(&raised)
                    )
                };
                self.start_up.push(Pending {
                    gpu: gpu.clone(),
                    profile: profile.id.clone(),
                    values: profile.values,
                    boot_session: session,
                    raised,
                    released: false,
                });
                let before = applied.state.before.as_ref().map_or_else(String::new, plain);
                Some(format!(
                    "start-up apply for {gpu}: {name} was applied: {}; before: {before}{with}",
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
}

mod settle;

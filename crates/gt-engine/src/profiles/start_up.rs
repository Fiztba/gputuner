//! Start-up apply and the boot guard.
//!
//! The profile marked for what feeds the machine at that moment is applied
//! when the service starts (what happens when the supply changes later is in
//! [`super::switching`], through the same guarded apply),
//! once per run of Windows at most, and only when it is `kept`, holds only
//! values that cannot make the GPU unstable or passed the stability test, on
//! whatever graphics driver and firmware, and the boot guard is clear.
//! The apply at start is made at the `tune` level, with one exception.
//!
//! A profile that holds a value above its control's factory maximum (a
//! raised limit) is applied at start with the level its mark was made with,
//! which is `override` for such a mark ([`super::ops`]), only once it has
//! passed the stability test, and only while the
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
//! nothing is applied, and the profile becomes `suspect` and loses its marks.
//!
//! A run of Windows is told from the next by the creation time of the
//! Windows System process, never by the clock. When that cannot be read,
//! nothing is applied at start.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use gt_core::{GpuId, IncidentKind, Profile, Supply, TuningSource, TuningValues};
use gt_platform::secure_dir::Trust;

use super::{after_update, rules};
use super::store::{self, StartPhase, StartRecord, StartRecords};
use crate::tuning::store::{self as tuning_store, RaisedValue, TuningStoreError};
use crate::tuning::{
    describe, plain, raised_words, unix_now, ApplyLevel, Aside, Done, Home, Request,
    Target, Tuning,
};

/// Why a profile is `suspect` after the boot guard tripped on it.
pub const BOOT_GUARD_TRIPPED: &str = "the last time it was applied by itself did not end in an \
    orderly way, so the machine may have gone down under it; it has to be applied, kept and marked \
    again";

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

/// An apply of a profile that the service makes by itself, under the boot
/// guard.
pub(super) struct Watched {
    /// Why it is made.
    pub source: TuningSource,
    /// The level it is made with.
    pub level: ApplyLevel,
    /// This run of Windows.
    pub session: u64,
    /// What a refusal is recorded as.
    pub refused: IncidentKind,
    /// When it is made, as the end of "was not applied".
    pub when: String,
}

/// A start-up apply of this run of the service that is not settled yet, or
/// one the service made by itself since (`super::switching`), which is
/// watched and settled the same way.
#[derive(Debug, Clone)]
struct Pending {
    gpu: GpuId,
    source: TuningSource,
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

impl Pending {
    /// It at the head of a line for the log.
    fn title(&self) -> String {
        let what = match self.source {
            TuningSource::PluggedIn => "apply when plugged in",
            TuningSource::OnBattery => "apply on battery",
            TuningSource::AfterUpdate => "apply after the update",
            _ => "start-up apply",
        };
        format!("{what} for {}: the profile {}", self.gpu, self.profile)
    }
}

/// The start-up applies of this run of the service that are not settled.
#[derive(Default)]
pub(crate) struct StartUp {
    pending: Mutex<Vec<Pending>>,
    /// How many applies were ever noted here: each has two minutes of its
    /// own.
    made: AtomicU64,
    /// The GPUs and profiles whose raised journal entry the recovery of the
    /// tuning journal set aside at this start of the service, before the
    /// boot guard looks: one crash is set aside once.
    aside_at_start: Mutex<Vec<(GpuId, String)>>,
    /// The GPUs and profiles whose start-up apply's journal entry the
    /// recovery of the tuning journal found left behind at this start of
    /// the service: the run that made the apply ended with its values still
    /// in its journal.
    found_at_start: Mutex<Vec<(GpuId, String)>>,
}

impl StartUp {
    /// Notes that recovery at this start found the journal entry of a
    /// start-up apply of `profile` on `gpu` left behind.
    pub(crate) fn note_found_at_start(&self, gpu: &GpuId, profile: &str) {
        let mut found = self.found_at_start.lock().unwrap_or_else(PoisonError::into_inner);
        found.push((gpu.clone(), profile.to_owned()));
    }

    fn was_found_at_start(&self, gpu: &GpuId, profile: &str) -> bool {
        let found = self.found_at_start.lock().unwrap_or_else(PoisonError::into_inner);
        found.iter().any(|(one, id)| one == gpu && id == profile)
    }

    /// Notes that recovery at this start set aside the raised entry that
    /// `profile` applied to `gpu`.
    pub(crate) fn note_aside_at_start(&self, gpu: &GpuId, profile: &str) {
        let mut aside = self.aside_at_start.lock().unwrap_or_else(PoisonError::into_inner);
        aside.push((gpu.clone(), profile.to_owned()));
    }

    /// Whether recovery at this start set aside what `profile` applied to
    /// `gpu`.
    fn was_aside_at_start(&self, gpu: &GpuId, profile: &str) -> bool {
        let aside = self.aside_at_start.lock().unwrap_or_else(PoisonError::into_inner);
        aside.iter().any(|(one, id)| one == gpu && id == profile)
    }

    /// Forgets what recovery set aside at this start, once the boot guard
    /// has looked.
    fn forget_aside_at_start(&self) {
        self.aside_at_start.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.found_at_start.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    fn push(&self, pending: Pending) {
        self.made.fetch_add(1, Ordering::SeqCst);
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

    /// How many applies the service made by itself in this run.
    pub(crate) fn made(&self) -> u64 {
        self.made.load(Ordering::SeqCst)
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

/// That the stability test `profile` passed is of another graphics driver or
/// another firmware than those of `target`, or cannot be told to be of these;
/// `None` when it is of these, or there is none. It is said, and keeps
/// nothing from being applied (owner, 2026-12-21: testing again after a
/// driver update is optional). Pure.
fn test_is_old(profile: &Profile, target: &Target<'_>) -> Option<String> {
    let test = profile.tests.stability.as_ref()?;
    let (driver, vbios) = (target.driver_version.as_deref(), target.vbios_version.as_deref());
    if test.counts_on(driver, vbios) {
        return None;
    }
    let known = |version: Option<&str>| version.unwrap_or("a version that is not known").to_owned();
    let what = if test.driver_version.as_deref() != driver || driver.is_none() {
        ("graphics driver", known(test.driver_version.as_deref()), known(driver))
    } else {
        ("GPU firmware", known(test.vbios_version.as_deref()), known(vbios))
    };
    Some(format!(
        "; its stability test was passed on another {} ({}; now {})",
        what.0, what.1, what.2
    ))
}

/// A profile as a log line names it.
pub(super) fn named(profile: &Profile) -> String {
    format!("{NAMED}{}` ({})", profile.name, profile.id)
}

/// How [`named`] begins.
const NAMED: &str = "the profile `";

/// `text` without the names [`named`] wrote into it: "the profile (id)" is
/// left. For what leaves the machine, since a name is the user's own text.
pub(crate) fn without_names(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find(NAMED) {
        let name = &rest[at + NAMED.len()..];
        // The name ends where an id in brackets follows; it may itself hold
        // a backtick.
        let ends = |(end, _): &(usize, &str)| {
            let id = name[end + 3..].split(')').next().unwrap_or_default();
            gt_core::is_profile_id(id)
        };
        let Some((end, _)) = name.match_indices("` (").find(ends) else {
            break;
        };
        out.push_str(&rest[..at]);
        out.push_str("the profile ");
        rest = &name[end + 2..];
    }
    out + rest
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
pub(super) struct Folder<'a> {
    pub(super) dir: &'a std::path::Path,
    pub(super) trust: &'a Trust,
}

impl Folder<'_> {
    fn save(&self, records: &StartRecords) -> Result<(), TuningStoreError> {
        tuning_store::ensure_dir(self.dir, self.trust)
            .and_then(|()| store::save_start_records(self.dir, self.trust, records))
    }
}

/// What a start-up apply knows about the start it is made in.
#[derive(Clone, Copy)]
pub(super) struct Start<'a, 'h> {
    pub(super) home: &'a Home<'h>,
    /// This run of Windows; `None` when it cannot be told.
    session: Option<u64>,
    /// What feeds the machine.
    supply: Supply,
    /// The GPUs the boot guard has just tripped on.
    pub(super) tripped: &'a [GpuId],
    pub(super) ceiling_now: CeilingNow<'a>,
}

impl Tuning {
    /// Applies, to each GPU, the profile of its model that is marked for
    /// `supply`, when everything allows it. **Writes to hardware**, through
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
    /// any phase, means the apply was already attempted (one left "in
    /// progress" by a run of the service that ended inside its two minutes
    /// is first settled or taken up, [`Tuning::take_up_same_run`]); otherwise the
    /// record is written "in progress" and flushed, and only then is the
    /// profile applied. An apply that fails clears the record and leaves the
    /// profile kept, with the incident recorded.
    ///
    /// Before that, when an update has put this service in the place of the
    /// one that ran in the process `replaces`, a GPU gets back what was
    /// applied to it then (`super::after_update`), and is left at that.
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
        supply: Supply,
        replaces: Option<u32>,
        targets: impl FnOnce() -> Vec<Target<'a>>,
        ceiling_now: CeilingNow<'_>,
    ) -> Vec<String> {
        const NOTHING: &str = "start-up apply: nothing is applied at start";
        let _op = self.begin();
        self.switching.begins_on(supply);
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
        if let Some(session) = session {
            self.take_up_same_run(&folder, &mut records, session, &mut lines);
        }
        let tripped = match session {
            Some(session) => self.trip_guard(home, &folder, &mut records, session, &mut lines),
            None => Vec::new(),
        };
        // Set aside by recovery at this start: known to the boot guard
        // above, and for no later start.
        self.start_up.forget_aside_at_start();
        let note = replaces.and_then(|process| self.take_note(&folder, process, session, &mut lines));
        // A plug pulled or put in during the update is a change to follow.
        if let Some(on_mains) = note.as_ref().and_then(|note| note.on_mains) {
            self.switching.begins_on(if on_mains { Supply::Mains } else { Supply::Battery });
        }
        let marked = self.profiles.list().iter().any(|profile| profile.automatic.on(supply));
        if note.is_none() && !marked {
            // The boot guard has said why there is none any more.
            if tripped.is_empty() {
                let nothing = "start-up apply: no profile is marked to be applied at start";
                lines.push(nothing.to_owned());
            }
            return lines;
        }
        let targets = targets();
        if let Some(note) = &note {
            let found: Vec<GpuId> = targets.iter().map(|target| target.id.clone()).collect();
            lines.extend(after_update::not_found(note, &found));
        }
        for target in targets {
            let at = Start { home, session, supply, tripped: &tripped, ceiling_now };
            let left = note.as_ref().and_then(|note| {
                Some((note.boot_session, note.gpus.iter().find(|left| &left.gpu == target.id)?))
            });
            if let Some((session, left)) = left {
                match self.comes_back(&at, left, &target) {
                    Ok(back) => {
                        lines.push(self.put_on_again(home, session, left.source, back, target));
                        continue;
                    }
                    Err(line) => lines.push(line),
                }
            }
            let line = self.start_one(&at, &records, target);
            lines.extend(line);
        }
        lines
    }

    /// Records still "in progress" from **this** run of Windows that no
    /// start-up apply of this run of the service owns: a run of the service
    /// before this one made the apply and ended inside its two minutes
    /// without settling it (killed, crashed, ended by a stuck thread).
    /// Windows ran on, so the machine did not go down under it, and the
    /// boot guard is not to trip on it at the next start of Windows. What
    /// becomes of each depends on what the recovery of the tuning journal
    /// at this start left of its values (it runs before this):
    ///
    /// - recovery found the apply's entry left behind and dealt with it (put
    ///   back as left unwatched, found gone, closed as unaccounted for):
    ///   the record is settled as "stopped", now. When that cannot be
    ///   written, the apply is owed that settling, at every look of the
    ///   watch, as an apply whose values were taken away on purpose is;
    /// - recovery found no entry of it: its values were gone before the
    ///   run that made it ended (dropped inside its two minutes, or not in
    ///   place at their end), which the boot guard is to see at the next
    ///   start of Windows, as before: the record stays in progress;
    /// - the journal still holds its values as applied (their put-back
    ///   failed, or the GPU could not be looked at): it is taken up by this
    ///   run as if the apply had been made now. Its two minutes are counted
    ///   from nothing, and it is settled as every start-up apply of this
    ///   run is: survived when its values are still in place then, stopped
    ///   at a stop or when they are taken away on purpose, left in progress
    ///   when they are gone without that;
    /// - the journal cannot be used: the record stays as it is.
    ///
    /// A record from another run of Windows is the boot guard's, and is not
    /// touched here. Until 2026-12-02 such a record stayed in progress for
    /// the rest of the run of Windows whatever the user did, and the boot
    /// guard tripped at the next start of Windows.
    fn take_up_same_run(
        &self,
        folder: &Folder<'_>,
        records: &mut StartRecords,
        session: u64,
        lines: &mut Vec<String>,
    ) {
        let left = |record: &&StartRecord| {
            record.phase == StartPhase::InProgress
                && record.boot_session == session
                && !self.start_up.has(&record.gpu)
        };
        let left: Vec<StartRecord> = records.records.iter().filter(left).cloned().collect();
        if left.is_empty() {
            return;
        }
        let journal = self.journal();
        let mut stopped: Vec<(Pending, String)> = Vec::new();
        for record in left {
            let gpu = &record.gpu;
            let start = format!("start-up apply for {gpu}: the profile {}", record.profile);
            let ended = "the run of the service that made it ended before its two minutes were up, \
                         in this same run of Windows";
            let Some(journal) = &journal else {
                lines.push(format!(
                    "{start}: {ended}, and its record stays in progress: whether its values are \
                     still applied is not known, because the tuning journal cannot be used"
                ));
                continue;
            };
            let names = |entry: &&crate::tuning::JournalEntry| {
                entry.source.is_automatic()
                    && entry.profile.as_deref() == Some(record.profile.as_str())
            };
            let mut pending = Pending {
                gpu: gpu.clone(),
                source: TuningSource::StartUp,
                profile: record.profile.clone(),
                values: TuningValues::default(),
                boot_session: session,
                raised: Vec::new(),
                released: false,
            };
            if let Some(entry) = journal.entry(gpu).filter(names) {
                pending.values = entry.applied;
                pending.raised = journal.raised_of(gpu);
                self.start_up.push(pending);
                lines.push(format!(
                    "{start} is taken up by this run of the service: its values are still applied \
                     ({ended}), so its two minutes are counted from now, and it is settled as a \
                     start-up apply of this run is"
                ));
                continue;
            }
            // Only an apply whose entry this start's recovery found left
            // behind ended with its values in place. One whose values were
            // gone before that run ended (dropped inside its two minutes,
            // or found gone at its two minutes) stays in progress: that is
            // the boot guard's matter, as it was before.
            if !self.start_up.was_found_at_start(gpu, &record.profile) {
                lines.push(format!(
                    "{start}: {ended}, and its values were gone before that run ended, so its \
                     record stays in progress and the boot guard trips at the next start of \
                     Windows"
                ));
                continue;
            }
            if set_phase(records, &pending, StartPhase::Stopped) {
                let line = format!(
                    "{start} is recorded as stopped: {ended}, which is still running, so the \
                     machine did not go down under it; its values are no longer applied (the \
                     recovery of the tuning journal at this start has dealt with them), and the \
                     boot guard does not take it for a crash"
                );
                stopped.push((pending, line));
            }
        }
        if stopped.is_empty() {
            return;
        }
        match folder.save(records) {
            Ok(()) => lines.extend(stopped.into_iter().map(|(_, line)| line)),
            Err(error) => {
                lines.push(format!(
                    "start-up apply: a record left in progress in this run of Windows could not \
                     be settled as stopped ({error}); it is written again at the next look, and \
                     if it never is, the boot guard trips at the next start"
                ));
                // Owed a settling as stopped, as a start-up apply whose
                // values were taken away on purpose is.
                for (mut pending, _) in stopped {
                    pending.released = true;
                    self.start_up.push(pending);
                }
            }
        }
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
            let why = BOOT_GUARD_TRIPPED.to_owned();
            let noted = self.profiles.set_aside(home, &record.profile, why);
            // A profile that was deleted since has no state left to mark.
            let (name, after) = match self.profiles.get(&record.profile) {
                Some(profile) => (
                    named(&profile),
                    ", and the profile is suspect and not applied by itself until it has been \
                     applied, kept and marked again",
                ),
                None => (format!("the profile {} (no longer stored)", record.profile), ""),
            };
            let detail = format!(
                "{name} was not applied at start: the last time it was applied by itself did not \
                 end in an orderly way, so the machine may have gone down under it. Nothing was \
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
        // The crash this record speaks of left the apply's raised journal
        // entry too, and recovery has set that aside at this start: the
        // profile is suspect and unmarked, and the incident says so. Set
        // aside once (until 2026-12-02 it was set aside a second time here,
        // and this incident written over recovery's).
        if self.start_up.was_aside_at_start(gpu, &record.profile) {
            let name = match self.profiles.get(&record.profile) {
                Some(profile) => named(&profile),
                None => format!("the profile {} (no longer stored)", record.profile),
            };
            let mut lines = vec![format!(
                "start-up apply for {gpu}: the boot guard tripped on the record of {name}, whose \
                 start-up apply at an earlier start of Windows did not end in an orderly way; it \
                 was set aside already at this start, by the recovery of the tuning journal, for \
                 the same crash, so nothing more is recorded and nothing was applied"
            )];
            lines.extend(self.settled_aside(folder, records, record));
            return lines;
        }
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
    /// no profile marked for the supply, or on which the boot guard has
    /// just tripped.
    fn start_one(
        &self,
        at: &Start<'_, '_>,
        records: &StartRecords,
        target: Target<'_>,
    ) -> Option<String> {
        let Start { home, session, supply, tripped, ceiling_now, .. } = *at;
        let gpu = target.id;
        let model = target.pci?;
        if tripped.contains(gpu) {
            return None;
        }
        let list = self.profiles.list();
        let marked = list.iter().find(|p| p.gpu_model == model && p.automatic.on(supply))?;
        let name = named(marked);
        let skipped = |why: &str| format!("start-up apply for {gpu}: {name} is not applied: {why}");
        // Refused before anything was written, and worth an incident: the
        // user expects this profile to be in force.
        let refused = |why: &str| {
            let detail = format!("{name} was not applied at start: {why}");
            self.incident(home, gpu, IncidentKind::StartApplyRefused, detail, |_| {});
            skipped(why)
        };
        let Some(profile) = rules::marked_for(&list, &model, supply) else {
            return Some(skipped(&format!(
                "it is {}, and only a kept profile whose values cannot make the GPU unstable, or \
                 passed the stability test, is applied at start",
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
        let level = match self.level_for(home, &target, profile, ceiling_now) {
            Ok(level) => level,
            Err(why) => return Some(skipped(&why)),
        };
        let watched = Watched {
            source: TuningSource::StartUp,
            level,
            session,
            refused: IncidentKind::StartApplyRefused,
            when: "at start".to_owned(),
        };
        let (gpu, line) = (gpu.clone(), self.apply_watched(home, target, profile, &watched));
        Some(format!("start-up apply for {gpu}: {line}"))
    }

    /// The level `profile` is applied with when nobody asks: `tune`, or for
    /// a limit above the factory maximum that of its mark, and only while a
    /// ceiling of this app's is in force and once it has passed the
    /// stability test. `Err` is why it is not applied. Passed over before
    /// the boot guard's record is written, so that nothing at all is done,
    /// and the profile and its mark stay as they are. Reads only.
    pub(super) fn level_for(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        profile: &Profile,
        ceiling_now: CeilingNow<'_>,
    ) -> Result<ApplyLevel, String> {
        let above = self.above_max_now(home, target, &profile.values);
        let Some(first) = above.iter().find(|above| above.max.is_some()) else {
            return Ok(ApplyLevel::Tune);
        };
        if self.profiles.mark_level(&profile.id) < ApplyLevel::Override {
            return Err(format!(
                "it holds {}, and its mark to be applied at start was not made by an \
                 elevated administrator (the `override` access level), which a limit \
                 above the factory maximum needs; an elevated administrator can mark it \
                 again",
                first.words()
            ));
        }
        // A mark is made only after a pass; one from before that rule waits
        // for it.
        if !profile.tests.stability_passed() {
            return Err(format!(
                "it holds {}, and a profile with a limit above the factory maximum is \
                 applied at start only once it has passed the stability test. The profile \
                 and its mark stay as they are",
                first.words()
            ));
        }
        ceiling_now(target.id).map_err(|why| {
            format!(
                "it holds {}, and a limit above the factory maximum is applied at start \
                 only while a power ceiling of GPUTuner's is on trial or kept on this \
                 GPU: {why}. The profile and its mark stay as they are, and a later start \
                 applies it once the ceiling is in force",
                first.words()
            )
        })?;
        Ok(ApplyLevel::Override)
    }

    /// Applies `profile` to `target` without anybody asking, as `watched`
    /// says, under the boot guard: its record is written "in progress" and
    /// flushed before the hardware is touched, and settled two minutes
    /// later. **Writes to hardware**, through the one apply. Returns the end
    /// of the line for the log. Called with the operation held and nothing
    /// applied to the GPU.
    pub(super) fn apply_watched(
        &self,
        home: &Home<'_>,
        target: Target<'_>,
        profile: &Profile,
        watched: &Watched,
    ) -> String {
        let (gpu, name) = (target.id.clone(), named(profile));
        let old_test = test_is_old(profile, &target).unwrap_or_default();
        let refused = |why: &str| {
            let detail = format!("{name} was not applied {}: {why}", watched.when);
            self.incident(home, &gpu, watched.refused, detail, |_| {});
            format!("{name} is not applied: {why}")
        };
        let Some((dir, trust)) = home.writable() else { return refused(home.memory_reason) };
        let folder = Folder { dir, trust };
        let mut records = match store::load_start_records(dir, trust) {
            Ok(records) => records,
            Err(error) => {
                return refused(&format!("the record of start-up applies cannot be read: {error}"))
            }
        };
        records.set(StartRecord {
            gpu: gpu.clone(),
            profile: profile.id.clone(),
            boot_session: watched.session,
            phase: StartPhase::InProgress,
            at_unix_s: unix_now(),
            raised: watched.level == ApplyLevel::Override,
        });
        if let Err(error) = folder.save(&records) {
            return refused(&format!(
                "the record that is written before a start-up apply could not be kept: {error}"
            ));
        }
        let incident_before = self.state(&gpu).last_incident;
        // At the `tune` level, unless the profile holds a limit above the
        // factory maximum whose mark was made with `override`, and a ceiling
        // is in force: whatever came between the look above and the apply,
        // nothing else above a factory maximum is written.
        let request = Request::of_profile(profile, watched.source, watched.level);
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
                    gpu,
                    source: watched.source,
                    profile: profile.id.clone(),
                    values: profile.values,
                    boot_session: watched.session,
                    raised,
                    released: false,
                });
                let before = applied.state.before.as_ref().map_or_else(String::new, plain);
                format!(
                    "{name} was applied: {}; before: {before}{with}{old_test}",
                    describe(&profile.values)
                )
            }
            Err(error) => {
                records.clear(&gpu);
                let cleared = folder.save(&records);
                // A write that failed has recorded its own incident.
                if self.state(&gpu).last_incident == incident_before {
                    let detail = format!("{name} was not applied {}: {error}", watched.when);
                    self.incident(home, &gpu, watched.refused, detail, |_| {});
                }
                let mut line = format!("{name} was not applied: {error}; the profile stays kept");
                if let Err(error) = cleared {
                    line.push_str(&format!(
                        "; the record of this attempt could not be cleared ({error}), so the \
                         boot guard will take it for an apply that did not end"
                    ));
                }
                line
            }
        }
    }
}

mod settle;

#[cfg(test)]
mod tests {
    use super::without_names;

    #[test]
    fn a_profiles_name_is_left_out_and_its_id_stays() {
        let id = gt_core::profile_id_from(7);
        let text = |name: &str| format!("the profile {name}({id}) was not applied at start: gone");
        for name in ["Quiet", "a `b` (c)", "Quiet` (", "\u{e9}t\u{e9}"] {
            assert_eq!(without_names(&text(&format!("`{name}` "))), text(""), "{name}");
        }
        let two = format!("{}; {}", text("`A` "), text("`B` "));
        assert_eq!(without_names(&two), format!("{}; {}", text(""), text("")));
        // What names no profile is left as it is.
        for plain in ["", "the driver was reset", "the profile `", "the profile `x` (no id)"] {
            assert_eq!(without_names(plain), plain);
        }
    }
}

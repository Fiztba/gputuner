//! What the service decides about the power-ceiling override in the runs of
//! Windows after the write: [`Engine::override_at_start`], at the start of
//! the service, and [`Engine::override_tick`], on its watch, which makes
//! the check two minutes into the first run under the values (that part is
//! in `override_check`). Both **delete values from the registry** when the
//! decision is that they go, through the GPU's backend, only those the
//! override journal says this app wrote and only while they still hold
//! exactly those bytes, and only after the journal says that they are to
//! go. The rules are in [`crate::ceiling::at_start`] and
//! [`crate::ceiling::check`]; this module reads, carries out and logs.
//!
//! The decisions turn on what the driver reports, compared with the
//! journal's snapshot and the planned values, not on the run of Windows
//! (brief P18-S): they are made at every start of the service and on every
//! engine that the return of a display adapter brings, and a reload this
//! app began has its check made at once. A removal whose driver reports the
//! factory values again is closed (`none`).

use std::path::Path;
use std::time::Duration;

use gt_core::{GpuBackend, GpuId, OverrideState, OverrideStatus, OverrideValue};
use gt_platform::secure_dir::Trust;

use super::override_write::values_text;
use super::{unix_now, Engine, EngineGpu};
use super::override_foreign::{foreign_check, FOREIGN_AT_FACTORY};
use crate::ceiling::at_start::{
    decide, decide_foreign_removed, decide_removed, Decision, DeviceProblems, DriverHolds, GpuNow,
    Removed,
};
use crate::ceiling::journal::{
    self, Closing, DeletedAfterLoad, FirstRun, JournalStatus, Owed, OverrideJournal,
};
use crate::ceiling::state::same_session;

/// Who settles a journal at the start of the service, for the journal.
const AT_START: &str = "the service, at start";

/// What the service's watch reports to [`Engine::override_tick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverrideTick {
    /// How long the watch waited since its last tick, counted in its waits
    /// and not read from a clock.
    pub waited: Duration,
    /// How long into the first run under the values the check is made: the
    /// contract's two minutes ([`OVERRIDE_CHECK_AFTER`]).
    pub check_after: Duration,
    /// Whether discovery has had a minute since the service started.
    pub discovery_had_a_minute: bool,
}

/// How long into the first run of Windows under the values the check is
/// made: two minutes.
pub const OVERRIDE_CHECK_AFTER: Duration = Duration::from_secs(120);

/// The start of every log line about the override on `gpu`.
pub(super) fn on(gpu: &GpuId) -> String {
    format!("override on GPU {gpu}")
}

/// The names a journal says were written, for a sentence.
fn names(journal: &OverrideJournal) -> String {
    let names: Vec<&str> = journal.written.iter().map(|value| value.name.as_str()).collect();
    names.join(", ")
}

impl Engine {
    /// Decides, for every override journal in the data folder whose values
    /// are meant to be in the key, what the start of the service in this
    /// run of Windows comes to ([`crate::ceiling::at_start`]), and carries it
    /// out. **Deletes values from the registry** when they are to go.
    /// Returns the lines for the service log, one or more per decision, one
    /// for every value deleted (its name and bytes).
    ///
    /// To be called by the service on every engine it takes into use, once
    /// the GPU's backend has answered (discovery has finished), with
    /// `discovery_had_a_minute` saying whether discovery has had a minute
    /// since the service started. A decision about a GPU that is missing,
    /// degraded, or whose device reports a problem to Windows (through the
    /// seam of [`Engine::use_device_status`]) waits for that minute;
    /// [`Engine::override_tick`] makes it once the minute has passed.
    ///
    /// Also closes, as before, a journal whose values somebody else removed
    /// or changed (`removed_externally`), which writes the journal and
    /// nothing else, and says so for a journal that cannot be read
    /// (`unknown`), which changes nothing. Nothing is done by an engine that
    /// may not write its folder.
    ///
    /// Every decision that changed the override's state on a GPU of this
    /// engine sends the `override` event to the engine's listeners with the
    /// state afterwards. A journal of a GPU that was not found has no state
    /// to send.
    pub fn override_at_start(&self, discovery_had_a_minute: bool) -> Vec<String> {
        if self.is_closed() {
            return Vec::new();
        }
        let Ok((dir, trust)) = self.override_home() else { return Vec::new() };
        let mut lines = Vec::new();
        let mut waits = false;
        for found in &self.gpus {
            // A GPU that is left alone ("The idle GPU") has no journal that
            // keeps it awake, so there is nothing of this app's to decide on
            // it, and nothing is asked of it.
            if !self.idle.may_ask(&found.identity.id) {
                continue;
            }
            let _one = journal::lock();
            waits |= self.decide_on(dir, trust, found, discovery_had_a_minute, &mut lines);
        }
        let known: Vec<GpuId> = self.gpus.iter().map(|found| found.identity.id.clone()).collect();
        match journal::load_others(dir, trust, &known) {
            Err(error) => lines.push(format!(
                "override: the override journals of GPUs that were not found could not be looked \
                 at: {error}"
            )),
            Ok(others) => {
                for (name, read) in others {
                    let _one = journal::lock();
                    let minute = discovery_had_a_minute;
                    waits |= self.decide_missing(dir, trust, &name, read, minute, &mut lines);
                }
            }
        }
        self.tuning.overrides.set_decision_waits(waits);
        lines
    }

    /// What is known of `found` now, for a decision.
    pub(super) fn gpu_now(&self, found: &EngineGpu) -> GpuNow {
        let identity = self.identity(&found.identity.id).unwrap_or_else(|| found.identity.clone());
        let fallback = found.fallback_reason.as_ref().map(|reason| {
            format!(
                "it runs on the generic backend because its vendor backend did not start \
                 ({reason})"
            )
        });
        let degraded = fallback.or_else(|| found.health.degraded_reason().map(str::to_owned));
        let device_problem = self.tuning.overrides.device_problem(&identity);
        GpuNow {
            degraded,
            pci: identity.pci,
            firmware_version: identity.vbios_version,
            device_problem,
        }
    }

    /// Gives the engine what Windows says of its GPUs' devices: the problem
    /// number its configuration manager records on a GPU's display adapter
    /// (the "Code N" of Device Manager), read without asking the device. A
    /// decision at start about an override that is not kept then treats a
    /// known problem as it treats a GPU that is missing or degraded, once
    /// discovery has had a minute ("At start" in the contract). Until this
    /// is called no problem is known, and the decisions are as before; the
    /// command line's direct mode never calls it. Shared by the engines of
    /// the same data folder, like the rest of what the override's watch
    /// remembers.
    pub fn use_device_status(&self, seam: std::sync::Arc<dyn DeviceProblems>) {
        self.tuning.overrides.use_device_status(seam);
    }

    /// Decides about the journal of `found` and carries it out. True when
    /// the decision waits and is made again on the watch: for discovery to
    /// have had a minute, or for a first run whose record could not be
    /// saved.
    fn decide_on(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        had_a_minute: bool,
        lines: &mut Vec<String>,
    ) -> bool {
        let gpu = &found.identity.id;
        let view = self.override_view(found);
        let before = view.state.clone();
        match view.state.status {
            OverrideStatus::Unknown => {
                lines.push(format!(
                    "{}: nothing is decided at start, because what GPUTuner has written is not \
                     known: {}",
                    on(gpu),
                    view.unknown.unwrap_or_default()
                ));
                return false;
            }
            // A deletion that is owed comes first: a removal that failed
            // part-way left it, and what it did not delete yet is still this
            // app's own, not somebody else's. (An open journal whose values
            // are all there has it made by `decide`.)
            _ if view.journal.as_ref().is_some_and(|entry| {
                entry.owed.is_some()
                    && (!entry.is_written() || view.state.status == OverrideStatus::RemovedExternally)
            }) =>
            {
                let Some(entry) = view.journal else { return false };
                let Some(owed) = entry.owed.clone() else { return false };
                self.tuning.overrides.forget(gpu);
                lines.extend(self.delete_and_close(dir, trust, Some(found), entry, owed.how, &owed.reason));
                self.override_after(found, &before);
                return false;
            }
            // Closed as removed externally before, with values of it still in
            // the key: nothing more is done at start. They stay this app's
            // own, and `remove_override` deletes them when the user asks.
            OverrideStatus::RemovedExternally
                if view.journal.as_ref().is_some_and(|entry| !entry.is_written()) =>
            {
                return false;
            }
            OverrideStatus::RemovedExternally => {
                self.tuning.overrides.forget(gpu);
                let line = match self.close_removed_externally(dir, trust, &view, AT_START) {
                    Ok(detail) => format!(
                        "{}: {detail}; the override journal is closed as removed externally, and \
                         GPUTuner does not write these values again by itself",
                        on(gpu)
                    ),
                    Err(error) => format!("{}: {error}", on(gpu)),
                };
                lines.push(line);
                self.override_after(found, &before);
                return false;
            }
            OverrideStatus::Written | OverrideStatus::OnTrial | OverrideStatus::Kept => {}
            _ => {
                self.decide_removed_on(dir, trust, found, view, lines);
                return false;
            }
        }
        let Some(journal) = view.journal else { return false };
        match self.decision_for(found, &journal, had_a_minute) {
            Decision::Nothing(why) => lines.push(format!("{}: nothing is done: {why}", on(gpu))),
            Decision::Wait(why) => {
                lines.push(format!("{}: {why}", on(gpu)));
                return true;
            }
            Decision::BeginFirstRun(session) => {
                if !self.begin_first_run(dir, trust, found, journal, session, &before, lines) {
                    return true;
                }
            }
            Decision::CheckOwed => {
                self.tuning.overrides.watch(gpu);
                lines.push(format!(
                    "{}: the first run of Windows under the values GPUTuner wrote is this one, \
                     and its check has not been made yet; it is made two minutes from now",
                    on(gpu)
                ));
            }
            Decision::Delete { how, reason } => {
                lines.extend(self.delete_and_close(dir, trust, Some(found), journal, how, &reason));
                self.override_after(found, &before);
            }
            Decision::CheckNow => {
                lines.extend(self.check_after_reload(dir, trust, found, journal));
                self.override_after(found, &before);
            }
            Decision::GuardGoesOn => {
                self.tuning.overrides.guard(gpu);
                lines.push(format!(
                    "{}: the check after the reload of the graphics driver passed in this run of \
                     the service, and its record stays in progress until it has lasted two \
                     minutes with the GPU answering",
                    on(gpu)
                ));
            }
        }
        false
    }

    /// What the start comes to for the open `journal` of `found`
    /// ([`decide`]), from the run of Windows, the GPU and the driver now.
    fn decision_for(
        &self,
        found: &EngineGpu,
        journal: &OverrideJournal,
        had_a_minute: bool,
    ) -> Decision {
        // An override on trial needs nothing of the driver to be decided.
        let driver = match journal.on_trial() {
            true => DriverHolds::Unread("not read: the override is on trial".to_owned()),
            false => self.driver_report(found, journal),
        };
        decide(journal, (self.boot_session)(), Some(&self.gpu_now(found)), had_a_minute, &driver)
    }

    /// Records in `journal` that this run of Windows is the first under the
    /// values, and starts counting its two minutes. False when the record
    /// could not be saved: without it a crash under these values would not
    /// be found at the next start, so it is tried again on the watch until
    /// it is written (until 2026-12-02 it was given up for the whole run),
    /// and the failure is logged once for each cause.
    #[allow(clippy::too_many_arguments)]
    fn begin_first_run(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        journal: OverrideJournal,
        session: u64,
        before: &OverrideState,
        lines: &mut Vec<String>,
    ) -> bool {
        let gpu = &found.identity.id;
        let mut entry = journal;
        let began_at_unix_s = unix_now();
        entry.first_run = Some(FirstRun { boot_session: session, began_at_unix_s });
        match journal::save(dir, trust, &entry) {
            Ok(()) => {
                self.tuning.overrides.watch(gpu);
                let late = match self.tuning.overrides.first_run_recorded(gpu) {
                    true => " (it could not be recorded at first)",
                    false => "",
                };
                lines.push(format!(
                    "{}: this is the first run of Windows under the values GPUTuner wrote ({}), \
                     with the GPU answering; it is recorded as in progress{late}, and the check \
                     that the driver took them is made two minutes from now",
                    on(gpu),
                    names(&entry)
                ));
                self.override_after(found, before);
                true
            }
            Err(error) => {
                let why = error.to_string();
                if self.tuning.overrides.first_run_unrecorded(gpu, &why) {
                    lines.push(format!(
                        "{}: this is the first run of Windows under the values GPUTuner wrote, \
                         and it could not be recorded: {why}; it is tried again on the watch, \
                         and until it is recorded a crash under these values would not be found \
                         at the next start",
                        on(gpu)
                    ));
                }
                false
            }
        }
    }

    /// Tries again to record every first run whose record could not be
    /// saved, without waiting for discovery to have had its minute (the
    /// whole decision at start is made again only then). Nothing else is
    /// decided here: a journal that no longer comes to "begin the first
    /// run" is left to that decision.
    pub(super) fn record_first_runs(&self) -> Vec<String> {
        let unrecorded = self.tuning.overrides.unrecorded();
        if unrecorded.is_empty() {
            return Vec::new();
        }
        let Ok((dir, trust)) = self.override_home() else { return Vec::new() };
        let mut lines = Vec::new();
        for found in self.gpus.iter().filter(|found| unrecorded.contains(&found.identity.id)) {
            let _one = journal::lock();
            let view = self.override_view(found);
            let open = matches!(
                view.state.status,
                OverrideStatus::Written | OverrideStatus::OnTrial | OverrideStatus::Kept
            );
            let Some(journal) = view.journal.filter(|_| open) else { continue };
            if let Decision::BeginFirstRun(session) = self.decision_for(found, &journal, false) {
                self.begin_first_run(dir, trust, found, journal, session, &view.state, &mut lines);
            }
        }
        lines
    }

    /// Decides about the journal of `found` whose values this app deleted
    /// while the driver may still hold them (`removal_pending`), or which
    /// is closed and still has a reload record, from what the driver
    /// reports ([`decide_removed`]), and carries it out. Writes the journal
    /// and nothing else.
    fn decide_removed_on(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        view: super::ceiling::OverrideView,
        lines: &mut Vec<String>,
    ) {
        let gpu = &found.identity.id;
        let Some(mut entry) = view.journal else { return };
        let pending = view.state.status == OverrideStatus::RemovalPending;
        if entry.is_written() || (!pending && entry.reload.is_none()) {
            return;
        }
        let before = view.state;
        let decided = match entry.is_foreign_removal() {
            true => decide_foreign_removed(&entry, pending, &self.foreign_holds(found)),
            false => decide_removed(&entry, pending, &self.driver_report(found, &entry)),
        };
        let foreign = entry.is_foreign_removal();
        let line = match decided {
            Removed::Nothing(None) => return,
            Removed::Nothing(Some(why)) => {
                lines.push(format!("{}: nothing is done: {why}", on(gpu)));
                return;
            }
            Removed::Settled => {
                entry.reload = None;
                if let JournalStatus::RemovalPending { removed_by, .. } = &entry.status {
                    let detail = format!(
                        "{removed_by} removed the override, and the driver reports every maximum \
                         it touched at its factory value again"
                    );
                    let (closed_at_unix_s, how) = (unix_now(), Closing::Removed);
                    entry.status = JournalStatus::Closed { closed_at_unix_s, how, detail };
                }
                entry.deleted_after_load = None;
                if foreign {
                    let text = FOREIGN_AT_FACTORY.to_owned();
                    entry.check = Some(foreign_check(true, text.clone()));
                    text
                } else {
                    "the driver reports every maximum the values touched at its factory value: it \
                     holds nothing of GPUTuner's override any more, and the removal is complete"
                        .to_owned()
                }
            }
            Removed::StillHeld(why) => {
                entry.reload = None;
                let what = if foreign { "the removal" } else { "the override" };
                format!(
                    "{why}; {what} stays removal pending, and a restart of Windows is needed \
                     after all"
                )
            }
            Removed::NotChecked(why) => {
                entry.reload = None;
                entry.deleted_after_load = None;
                let text = format!(
                    "the driver loaded again after the override values GPUTuner did not write were \
                     deleted, and whether it reports the factory values cannot be checked: {why}"
                );
                entry.check = Some(foreign_check(false, text.clone()));
                text
            }
        };
        match journal::save(dir, trust, &entry) {
            Ok(()) => {
                let after = self.override_after(found, &before);
                let status = super::override_reload::status_words(after.status);
                lines.push(format!("{}: {line}; the override is {status}", on(gpu)));
            }
            Err(error) => lines.push(format!(
                "{}: {line}, and the override journal could not record it: {error}",
                on(gpu)
            )),
        }
    }

    /// Decides about the journal in the file `name` of a GPU that was not
    /// found, an open one or one with a deletion owed, and carries out what
    /// can be: nothing can be deleted without the GPU, so an owed deletion
    /// is said and stays owed until it is found. True when the decision
    /// waits.
    fn decide_missing(
        &self,
        dir: &Path,
        trust: &Trust,
        name: &str,
        read: Result<Option<OverrideJournal>, crate::TuningStoreError>,
        had_a_minute: bool,
        lines: &mut Vec<String>,
    ) -> bool {
        let journal = match read {
            Err(error) => {
                lines.push(format!(
                    "override: the override journal {name} of a GPU that was not found cannot be \
                     used, and nothing is decided about it: {error}"
                ));
                return false;
            }
            // An open journal, and a closed one with a deletion owed (a
            // removal of what a partly removed override left that failed
            // part way): the owed deletion is decided by the same rule
            // (`decide`: owed first), and waits for the GPU the same way.
            Ok(Some(journal)) if journal.is_written() || journal.owed.is_some() => journal,
            Ok(_) => return false,
        };
        let gpu = journal.gpu.clone();
        let unread = DriverHolds::Unread("the GPU was not found".to_owned());
        match decide(&journal, (self.boot_session)(), None, had_a_minute, &unread) {
            Decision::Nothing(why) => lines.push(format!("{}: nothing is done: {why}", on(&gpu))),
            Decision::Wait(why) => {
                lines.push(format!("{}: {why}", on(&gpu)));
                return true;
            }
            Decision::Delete { how, reason } => {
                lines.extend(self.delete_and_close(dir, trust, None, journal, how, &reason));
            }
            // Only a GPU that is there can begin or owe a first run, or be
            // checked.
            Decision::BeginFirstRun(_)
            | Decision::CheckOwed
            | Decision::CheckNow
            | Decision::GuardGoesOn => {}
        }
        false
    }

    /// Deletes the values `journal` says this app wrote, those that still
    /// hold exactly those bytes, from the key of `found`, and closes the
    /// journal as `how`. **Writes the registry.** Journal first: the
    /// journal records that the deletion is owed, and is flushed, before
    /// the key is touched; a deletion that cannot be made (no GPU, a key
    /// that cannot be read or changed) stays owed and is made at a later
    /// start. Returns the log lines: the decision, every value deleted with
    /// its bytes, and how the journal was closed.
    pub(super) fn delete_and_close(
        &self,
        dir: &Path,
        trust: &Trust,
        found: Option<&EngineGpu>,
        mut entry: OverrideJournal,
        how: Closing,
        reason: &str,
    ) -> Vec<String> {
        let gpu = entry.gpu.clone();
        let head = format!(
            "{}: {reason}, so the values GPUTuner wrote ({}) are deleted and the override journal \
             is closed as {}",
            on(&gpu),
            names(&entry),
            how.words()
        );
        let mut lines = vec![head];
        entry.owed = Some(Owed { how, reason: reason.to_owned() });
        if let Err(error) = journal::save(dir, trust, &entry) {
            lines.push(format!(
                "{}: nothing was deleted, because the override journal could not record the \
                 deletion first: {error}",
                on(&gpu)
            ));
            return lines;
        }
        let later = "; the deletion is owed, and is made at a later start of the service. Until \
                     then the values can be deleted by hand, in the registry editor, under the \
                     display adapter's driver key";
        let Some(found) = found else {
            let gpu = on(&gpu);
            lines.push(format!("{gpu}: nothing was deleted, because the GPU was not found{later}"));
            return lines;
        };
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let key = match backend.read_override_values(&gpu) {
            Ok(key) => key,
            Err(error) => {
                lines.push(format!(
                    "{}: nothing was deleted, because the GPU's driver key could not be read \
                     ({error}){later}",
                    on(&gpu)
                ));
                return lines;
            }
        };
        let ours: Vec<&OverrideValue> =
            key.iter().filter(|value| entry.wrote(&value.name, &value.data_hex)).collect();
        let ours_names: Vec<String> = ours.iter().map(|value| value.name.clone()).collect();
        let deleted = match ours.is_empty() {
            true => Ok(()),
            false => backend.delete_override_values(&gpu, &ours_names),
        };
        let after = backend.read_override_values(&gpu);
        let failure = match (&deleted, &after) {
            (_, Err(error)) => Some(format!("the key could not be read back afterwards ({error})")),
            (Err(error), Ok(_)) => Some(format!("the deletion failed ({error})")),
            (Ok(()), Ok(after)) if after.iter().any(|v| entry.wrote(&v.name, &v.data_hex)) => {
                Some(format!("the deletion did not take; the key holds {}", values_text(after)))
            }
            (Ok(()), Ok(_)) => None,
        };
        if let Some(failure) = failure {
            lines.push(format!("{}: the values were not deleted: {failure}{later}", on(&gpu)));
            return lines;
        }
        for value in &ours {
            lines.push(format!("{}: deleted {} = {}", on(&gpu), value.name, value.data_hex));
        }
        if ours.is_empty() {
            lines.push(format!(
                "{}: nothing was deleted: none of the values GPUTuner wrote was in the key as it \
                 wrote it any more",
                on(&gpu)
            ));
        }
        let now = (self.boot_session)();
        let after_load = self.driver_may_hold(Some(found), &entry, now);
        let deleted_text =
            if ours_names.is_empty() { "nothing".to_owned() } else { ours_names.join(", ") };
        entry.owed = None;
        // A reload under way ends with the deletion.
        entry.reload = None;
        entry.deleted_after_load = after_load.then_some(DeletedAfterLoad { in_session: now });
        entry.status = JournalStatus::Closed {
            closed_at_unix_s: unix_now(),
            how,
            detail: format!("{reason}; {AT_START_OR_CHECK} deleted {deleted_text}"),
        };
        self.tuning.overrides.forget(&gpu);
        let restart = if after_load {
            "; the driver may still hold them until it next loads, so a restart of Windows or \
             a reload of the driver is needed"
        } else {
            ""
        };
        match journal::save(dir, trust, &entry) {
            Ok(()) => lines.push(format!(
                "{}: the override journal is closed as {}{restart}",
                on(&gpu),
                how.words()
            )),
            Err(error) => lines.push(format!(
                "{}: the values were deleted ({deleted_text}), but the override journal could not \
                 be closed: {error}",
                on(&gpu)
            )),
        }
        lines
    }
}

impl Engine {
    /// Whether the driver of `found` may hold the values of `entry`, which
    /// were just deleted from the key: from what it reports when it can be
    /// read (every touched maximum at its factory value: it holds nothing),
    /// otherwise from what is known of a load (the run of Windows, a reload
    /// begun, a first run recorded, a check made). Read-only.
    pub(super) fn driver_may_hold(
        &self,
        found: Option<&EngineGpu>,
        entry: &OverrideJournal,
        now: Option<u64>,
    ) -> bool {
        // A value somebody else holds under one of its names now is not
        // this app's: what the driver reports of its field says nothing
        // about what this app deleted.
        let report = |found: &EngineGpu| {
            let backend: &dyn GpuBackend = found.backend.as_ref();
            match backend.read_override_values(&found.identity.id) {
                Ok(key) => self.driver_report_without_theirs(found, entry, &key),
                Err(_) => self.driver_report_of(found, entry),
            }
        };
        match found.map(report) {
            Some(DriverHolds::Factory) => false,
            Some(DriverHolds::Planned | DriverHolds::Other(_)) => true,
            None | Some(DriverHolds::Unread(_)) => {
                !same_session(entry.boot_session, now)
                    || entry.reload.is_some()
                    || entry.first_run.is_some()
                    || entry.check.is_some()
            }
        }
    }
}

/// Who deleted the values, in the journal's sentence.
const AT_START_OR_CHECK: &str = "the service";

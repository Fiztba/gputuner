//! A reload of the graphics driver that this app makes, so that an override
//! is put in force or taken away without a restart of Windows ("Without a
//! restart of Windows" in `docs/ARCHITECTURE.md`, "How the sequence is
//! carried out"). The service carries the sequence out; the engine does
//! the steps that are its own:
//!
//! - [`Engine::begin_reload`]: the checks, the put-back of what this app
//!   has applied, and the record that a reload begins, written and flushed
//!   before anything else ([`ReloadRecord`]). **Writes to hardware** when
//!   something is applied (the put-back).
//! - [`Engine::take_back_reload`]: the record is taken back when no restart
//!   was made. Writes the override journal only, also on a closed engine.
//! - [`Engine::reload_not_back`]: no engine with the GPU came back within
//!   the wait. **Deletes this app's values from the registry** through the
//!   registry alone (the offline removal: no backend, no vendor library),
//!   closes the override as `reload_failed` and records the one more
//!   restart the service then makes.
//! - [`Engine::wanted_reloads`]: the adapters an engine decided to restart
//!   once more after a reload that went wrong.
//!
//! The engine restarts nothing itself: the service asks Windows through a
//! seam of its own. What the next engine decides after the adapter is back
//! is in `override_after` ([`crate::ceiling::at_start`]).

use std::path::Path;

use gt_core::{GpuId, GpuIdentity, GpuVendor, OverrideState, OverrideStatus, TuningValues};
use gt_platform::secure_dir::Trust;

use super::override_after::on;
use super::{unix_now, Engine, EngineGpu};
use crate::ceiling::at_start::{not_the_journals, not_well};
use crate::ceiling::journal::{
    self, process_token, Closing, JournalStatus, OverrideJournal, ReloadPurpose, ReloadRecord,
};
use crate::ceiling::offline::remove_after_failed_reload;
use crate::ceiling::OverrideError;
use crate::tuning::describe;

/// What a reload that was begun comes to, for the service, which then
/// closes the engine and asks Windows to restart the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReloadBegun {
    /// The override's state once the record was written, with the time the
    /// reload began.
    pub state: OverrideState,
    /// The device instance id of the GPU's display adapter, as the service
    /// found it among the present adapters.
    pub instance_id: String,
    /// Whether the reload is to load the values or to let go of them.
    pub purpose: ReloadPurpose,
    /// Which restart of the request this is: 1.
    pub attempt: u32,
    /// When the record began, in seconds since the Unix epoch: what names
    /// the record when the service writes that the restart is known to have
    /// happened ([`Engine::reload_restarted`]).
    pub begun_at_unix_s: u64,
}

/// What [`Engine::reload_not_back`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotBack {
    /// The lines for the service log.
    pub lines: Vec<String>,
    /// True when the adapter is to be restarted once more: the values are
    /// gone, the override is closed as `reload_failed`, and the record of
    /// the second restart is written.
    pub restart_again: bool,
}

/// The status in the words of a log line: its wire name with spaces.
pub(super) fn status_words(status: OverrideStatus) -> String {
    let name = serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_owned));
    name.unwrap_or_else(|| format!("{status:?}")).replace('_', " ")
}

impl Engine {
    /// Begins a reload of the graphics driver of `gpu`, for the client
    /// `who`: the checks, the put-back, and the record, in this order.
    /// `adapter` finds the device instance id of the GPU's display adapter
    /// among the present ones, or says why it cannot (the service's watch
    /// finds it so). Returns what was begun, or why not, with the lines for
    /// the service log either way. One apply, removal, keep or reload of an
    /// override runs at a time, and no change of tuning beside it.
    ///
    /// 1. *Checks*, nothing changed yet; each refusal is a sentence a user
    ///    can act on: the engine is not closed
    ///    ([`OverrideError::AdapterRestarting`]); it may write its data
    ///    folder ([`OverrideError::NoJournal`]); the override is `written`
    ///    (a load) or `removal_pending` (an unload), otherwise
    ///    [`OverrideError::NothingToReload`] or, while it is `unknown`,
    ///    [`OverrideError::StateUnknown`]; no reload of this app's is under
    ///    way ([`OverrideError::ReloadUnderWay`]); the GPU is the journal's
    ///    ([`OverrideError::NotTheJournalsGpu`]); exactly one NVIDIA GPU
    ///    answers, and it is this one ([`OverrideError::NotOneNvidiaGpu`]);
    ///    its display adapter is found ([`OverrideError::AdapterNotFound`]).
    /// 2. *Put back* whatever this app has applied to the GPU, as a revert
    ///    does. **Writes to hardware** when something is applied. A put-back
    ///    that fails refuses the reload ([`OverrideError::NotPutBack`]), and
    ///    nothing else happens.
    /// 3. *Journal first:* the override journal records that a reload has
    ///    begun (when, the run of Windows, which restart of the request,
    ///    whether to load or to unload, who asked, which process of the
    ///    service), flushed before anything else. When that fails nothing
    ///    else happens ([`OverrideError::NotSaved`]).
    ///
    /// The `override` event then goes out with the state, which names when
    /// the reload began.
    pub fn begin_reload(
        &self,
        gpu: &GpuId,
        who: &str,
        adapter: &dyn Fn(&GpuIdentity) -> Result<String, String>,
    ) -> (Result<ReloadBegun, OverrideError>, Vec<String>) {
        let mut lines = Vec::new();
        let found = match self.override_gpu(gpu) {
            Ok(found) => found,
            Err(error) => return (Err(error), lines),
        };
        let (dir, trust) = match self.override_home() {
            Ok(home) => home,
            Err(error) => return (Err(error), lines),
        };
        // In the hold's order: the tuning operation, then the override's.
        let _op = self.tuning.begin();
        let _one = journal::lock();
        let view = self.override_view(found);
        let before = view.state.clone();
        let (mut entry, instance_id, purpose) = match self.reload_checks(found, view, adapter) {
            Ok(checked) => checked,
            Err(error) => return (Err(error), lines),
        };
        if let Err(error) = self.put_back_for_reload(found, who, &mut lines) {
            return (Err(error), lines);
        }
        let begun_at_unix_s = unix_now();
        let record = ReloadRecord {
            begun_at_unix_s,
            boot_session: (self.boot_session)(),
            attempt: 1,
            purpose,
            who: who.to_owned(),
            process: process_token(),
            checked_at_unix_s: None,
            restarted: None,
        };
        entry.reload = Some(record);
        if let Err(error) = journal::save(dir, trust, &entry) {
            let why = format!(
                "nothing was restarted, because the override journal could not record first that \
                 a reload begins: {error}"
            );
            lines.push(format!("{}: {why}", on(gpu)));
            return (Err(OverrideError::NotSaved(why)), lines);
        }
        lines.push(format!(
            "{}: {who} asked for a reload of the graphics driver {}; the override journal records \
             that the reload begins (restart 1 of the request), before the backends close and \
             before Windows is asked anything",
            on(gpu),
            purpose.words()
        ));
        let state = self.override_after(found, &before);
        (Ok(ReloadBegun { state, instance_id, purpose, attempt: 1, begun_at_unix_s }), lines)
    }

    /// Step 1 of [`Engine::begin_reload`]: the checks, from `view`, read
    /// with both locks held. Returns the journal, the adapter's device
    /// instance id and the purpose.
    fn reload_checks(
        &self,
        found: &EngineGpu,
        view: super::ceiling::OverrideView,
        adapter: &dyn Fn(&GpuIdentity) -> Result<String, String>,
    ) -> Result<(OverrideJournal, String, ReloadPurpose), OverrideError> {
        let purpose = match view.state.status {
            OverrideStatus::Written => ReloadPurpose::Load,
            OverrideStatus::RemovalPending => ReloadPurpose::Unload,
            OverrideStatus::Unknown => {
                return Err(OverrideError::StateUnknown(view.unknown.unwrap_or_default()))
            }
            other => {
                return Err(OverrideError::NothingToReload(format!(
                    "the override on this GPU is {}, and a reload of the graphics driver only \
                     loads values GPUTuner has written and not yet seen loaded, or lets go of \
                     values it has removed; nothing was restarted",
                    status_words(other)
                )))
            }
        };
        let Some(entry) = view.journal else {
            return Err(OverrideError::StateUnknown("the override journal is gone".to_owned()));
        };
        if let Some(record) = entry.reload_under_way() {
            return Err(OverrideError::ReloadUnderWay(format!(
                "a reload of the graphics driver that {} asked for is still under way (it began at \
                 {} seconds since 1970); nothing was restarted. Wait until the override's state no \
                 longer names it",
                record.who, record.begun_at_unix_s
            )));
        }
        if let Some(why) = not_the_journals(&entry, &self.gpu_now(found)) {
            return Err(OverrideError::NotTheJournalsGpu(format!(
                "this GPU is not the one the override journal names: {why}; nothing was restarted"
            )));
        }
        let nvidia: Vec<&EngineGpu> =
            self.gpus.iter().filter(|gpu| gpu.identity.vendor == GpuVendor::Nvidia).collect();
        let this = nvidia.iter().any(|gpu| std::ptr::eq(*gpu, found));
        if nvidia.len() != 1 || !this {
            return Err(OverrideError::NotOneNvidiaGpu(format!(
                "{} NVIDIA GPU(s) answer, and a reload is made only where exactly one does and it \
                 is this one: the platform controller's calls name no GPU; nothing was restarted. \
                 The override takes effect at the next restart of Windows instead",
                nvidia.len()
            )));
        }
        if let Some(why) = self.gpu_now_for_check(found).degraded {
            return Err(OverrideError::NotOneNvidiaGpu(format!(
                "the GPU does not answer as it should ({why}), so no reload is made; nothing was \
                 restarted"
            )));
        }
        let instance_id = adapter(&found.identity).map_err(|why| {
            OverrideError::AdapterNotFound(format!(
                "the GPU's display adapter is not found among the present ones ({why}); nothing \
                 was restarted"
            ))
        })?;
        Ok((entry, instance_id, purpose))
    }

    /// Step 2 of [`Engine::begin_reload`]: puts back whatever this app has
    /// applied to `found`, as a revert does. **Writes to hardware** when
    /// something is applied. Both locks are held.
    fn put_back_for_reload(
        &self,
        found: &EngineGpu,
        who: &str,
        lines: &mut Vec<String>,
    ) -> Result<(), OverrideError> {
        let gpu = &found.identity.id;
        let target = self.tuning_target(found);
        match self.tuning.revert_locked(&self.tuning_home(), &target) {
            Ok(reverted) if reverted.restored == TuningValues::default() => Ok(()),
            Ok(reverted) => {
                lines.push(format!(
                    "{}: {who} asked for a reload of the graphics driver while values were \
                     applied, so they were put back first: {}",
                    on(gpu),
                    describe(&reverted.restored)
                ));
                Ok(())
            }
            Err(error) => {
                let why = format!(
                    "the reload was not begun, and nothing was restarted: what GPUTuner has \
                     applied to this GPU is put back first, and that could not be done: {error}"
                );
                lines.push(format!("{}: {why}", on(gpu)));
                Err(OverrideError::NotPutBack(why))
            }
        }
    }

    /// Takes back the record that a reload of `gpu`'s driver began, because
    /// no restart was made: `why` says why, for the log. Writes the
    /// override journal and nothing else, and reads no hardware, so that a
    /// closed engine can do it. Returns the lines for the service log; none
    /// when no reload is under way. An engine that is not closed sends the
    /// `override` event with the state afterwards.
    pub fn take_back_reload(&self, gpu: &GpuId, why: &str) -> Vec<String> {
        let Ok((dir, trust)) = self.override_home() else { return Vec::new() };
        let _one = journal::lock();
        let mut entry = match journal::load(dir, trust, gpu) {
            Ok(Some(entry)) if entry.reload_under_way().is_some() => entry,
            Ok(_) => return Vec::new(),
            Err(error) => {
                return vec![format!(
                    "{}: the record that a reload began could not be taken back, because the \
                     override journal cannot be used: {error}",
                    on(gpu)
                )]
            }
        };
        entry.reload = None;
        let line = match journal::save(dir, trust, &entry) {
            Ok(()) => format!(
                "{}: the record that a reload of the graphics driver began is taken back: {why}",
                on(gpu)
            ),
            Err(error) => format!(
                "{}: {why}, and the record that a reload began could not be taken back: {error}",
                on(gpu)
            ),
        };
        if !self.is_closed() {
            if let Some(found) = self.gpus.iter().find(|found| &found.identity.id == gpu) {
                let now = self.override_view(found).state;
                self.tell_override(None, &now);
            }
        }
        vec![line]
    }

    /// Records in the record of the reload of `gpu`'s driver that began at
    /// `begun_at_unix_s` that the restart of the display adapter is known
    /// to have happened, `how` saying how it is known (Windows answered
    /// that it restarted the device, or the service's watch saw the device
    /// stop, go or arrive after Windows was asked). Only a record still
    /// under way, begun then and not yet so marked, is written; the first
    /// evidence stays. Writes the override journal and nothing else, and
    /// reads no hardware, so that a closed engine can do it. Returns the
    /// line for the service log, `None` when nothing was to be written.
    ///
    /// Without it, a check after the reload that finds every touched
    /// maximum at its factory value makes no verdict
    /// ([`Engine::override_at_start`]): the driver may never have reloaded.
    pub fn reload_restarted(&self, gpu: &GpuId, begun_at_unix_s: u64, how: &str) -> Option<String> {
        let (dir, trust) = self.override_home().ok()?;
        let _one = journal::lock();
        let mut entry = match journal::load(dir, trust, gpu) {
            Ok(Some(entry)) => entry,
            Ok(None) => return None,
            Err(error) => {
                return Some(format!(
                    "{}: the restart of the display adapter is known to have happened ({how}), and \
                     that could not be recorded, because the override journal cannot be used: \
                     {error}",
                    on(gpu)
                ))
            }
        };
        let record = entry.reload.as_mut().filter(|record| {
            record.under_way() && record.begun_at_unix_s == begun_at_unix_s && record.restarted.is_none()
        })?;
        record.restarted = Some(how.to_owned());
        Some(match journal::save(dir, trust, &entry) {
            Ok(()) => format!("{}: the restart of the display adapter is known to have happened: {how}", on(gpu)),
            Err(error) => format!(
                "{}: the restart of the display adapter is known to have happened ({how}), and that \
                 could not be recorded: {error}; a check that finds the driver at its factory values \
                 makes no verdict",
                on(gpu)
            ),
        })
    }

    /// Whether this engine is one that ends the wait after a reload of
    /// `gpu`'s driver: not closed, with the GPU, the GPU well by the rule
    /// the decisions at start use ([`not_well`]: its backend whole, not
    /// degraded and not the generic one, no problem its display adapter's
    /// device reports to Windows, its firmware version readable), no check
    /// after the reload still owed because it could not read, and its
    /// power policies readable. Read-only: it reads the power policies.
    pub fn well_for_reload(&self, gpu: &GpuId) -> bool {
        if self.is_closed() {
            return false;
        }
        let Some(found) = self.gpus.iter().find(|found| &found.identity.id == gpu) else {
            return false;
        };
        if not_well(&self.gpu_now(found)).is_some() || self.tuning.overrides.reload_check_is_owed(gpu) {
            return false;
        }
        let backend: &dyn gt_core::GpuBackend = found.backend.as_ref();
        !backend.read_power(gpu).value.policies.is_empty()
    }

    /// The record of a reload of `gpu`'s driver while it is open, read now
    /// from the override journal. Read-only.
    pub fn reload_record(&self, gpu: &GpuId) -> Option<ReloadRecord> {
        self.override_journal(gpu).ok().flatten().and_then(|entry| entry.reload)
    }

    /// No well engine with `gpu` ([`Engine::well_for_reload`]) was taken
    /// into use within the wait after
    /// Windows answered the restart of its display adapter (part C of brief
    /// P18-S). For the first restart of a request: **deletes this app's
    /// values from the registry**, through the display class key the engine
    /// was given and the data folder alone (the offline removal: no GPU
    /// backend, no vendor library, so a closed engine can do it); closes the
    /// override as `reload_failed` (an unload, whose values are gone
    /// already, is closed so as well); and records the one more restart,
    /// journal first, for the service to make. When the values cannot all be
    /// deleted, no restart is recorded: the driver would load them again.
    /// For the second restart nothing is done here. Returns the lines for
    /// the service log and whether to restart once more.
    ///
    /// An engine that is not closed and has the GPU (it came back, not
    /// well) sends the `override` event with the state afterwards when it
    /// changed, as every other change of the override's state does
    /// ([`Engine::override_after`]). A closed engine, or one without the
    /// GPU, sends none: the state on the wire is read through the GPU's
    /// backend (the map, the key, what the driver reports), which a closed
    /// engine no longer touches and an engine without the GPU does not
    /// have; the service answers no client from a closed engine, and the
    /// state is read afresh from the engine that comes next.
    pub fn reload_not_back(&self, gpu: &GpuId) -> NotBack {
        let found = match self.is_closed() {
            true => None,
            false => self.gpus.iter().find(|found| &found.identity.id == gpu),
        };
        let before = found.map(|found| self.override_view(found).state);
        let done = self.reload_not_back_inner(gpu);
        if let (Some(found), Some(before)) = (found, before) {
            self.override_after(found, &before);
        }
        done
    }

    /// [`Engine::reload_not_back`] without the event.
    fn reload_not_back_inner(&self, gpu: &GpuId) -> NotBack {
        let not_again = |lines| NotBack { lines, restart_again: false };
        let Ok((dir, trust)) = self.override_home() else { return not_again(Vec::new()) };
        let _one = journal::lock();
        let entry = match journal::load(dir, trust, gpu) {
            Ok(Some(entry)) => entry,
            Ok(None) => return not_again(Vec::new()),
            Err(error) => {
                return not_again(vec![format!(
                    "{}: the display adapter did not come back, and the override journal cannot \
                     be used, so nothing was deleted: {error}",
                    on(gpu)
                )])
            }
        };
        let Some(record) = entry.reload_under_way().cloned() else { return not_again(Vec::new()) };
        if record.attempt >= 2 {
            return not_again(Vec::new());
        }
        let mut lines = vec![format!(
            "{}: no well engine with the GPU came back within the wait after Windows restarted the \
             display adapter, so GPUTuner's values are deleted through the registry alone and the \
             override is closed as reload failed",
            on(gpu)
        )];
        let closed = if entry.is_written() {
            self.delete_not_back(dir, trust, gpu, &mut lines)
        } else {
            self.close_not_back(entry, dir, trust, &mut lines)
        };
        let Some(mut closed) = closed else { return not_again(lines) };
        closed.reload = Some(ReloadRecord {
            begun_at_unix_s: unix_now(),
            boot_session: (self.boot_session)(),
            attempt: 2,
            purpose: ReloadPurpose::Unload,
            who: record.who,
            process: process_token(),
            checked_at_unix_s: None,
            restarted: None,
        });
        if let Err(error) = journal::save(dir, trust, &closed) {
            lines.push(format!(
                "{}: the one more restart of the display adapter is not made, because the \
                 override journal could not record it first: {error}; Windows has to be restarted",
                on(gpu)
            ));
            return not_again(lines);
        }
        lines.push(format!(
            "{}: the display adapter is restarted once more (restart 2 of the request), so that \
             the driver loads without GPUTuner's values",
            on(gpu)
        ));
        NotBack { lines, restart_again: true }
    }

    /// The deletion of [`Engine::reload_not_back`] for a load: the offline
    /// removal of `gpu`'s values. Returns the journal closed as
    /// `reload_failed`, or `None` when not every value is gone.
    fn delete_not_back(
        &self,
        dir: &Path,
        trust: &Trust,
        gpu: &GpuId,
        lines: &mut Vec<String>,
    ) -> Option<OverrideJournal> {
        let Some(class_key) = self.class_key.as_deref() else {
            lines.push(format!(
                "{}: nothing was deleted, because the service has no access to the display class \
                 key; Windows has to be restarted, and the service decides about the values at its \
                 next start",
                on(gpu)
            ));
            return None;
        };
        let report = remove_after_failed_reload(dir, trust, class_key, gpu);
        lines.extend(report.lines().into_iter().map(|line| format!("{}: {line}", on(gpu))));
        match journal::load(dir, trust, gpu) {
            Ok(Some(entry)) if matches!(entry.status, JournalStatus::Closed { how: Closing::ReloadFailed, .. }) => {
                Some(entry)
            }
            _ => {
                lines.push(format!(
                    "{}: not every value could be deleted, so the display adapter is not \
                     restarted once more (the driver would load them again); Windows has to be \
                     restarted, and the service deletes what is left at its next start",
                    on(gpu)
                ));
                None
            }
        }
    }

    /// The closing of [`Engine::reload_not_back`] for an unload, whose
    /// values are gone already. Writes the journal only when it is saved
    /// with the record of the second restart.
    fn close_not_back(
        &self,
        mut entry: OverrideJournal,
        _dir: &Path,
        _trust: &Trust,
        lines: &mut Vec<String>,
    ) -> Option<OverrideJournal> {
        let gpu = entry.gpu.clone();
        let detail = match entry.is_foreign_removal() {
            true => "GPUTuner restarted the display adapter to let go of override values it had \
                     removed and had not written, and the GPU did not come back within the wait",
            false => "GPUTuner restarted the display adapter to let go of the values it had \
                      removed, and the GPU did not come back within the wait",
        };
        entry.status = JournalStatus::Closed {
            closed_at_unix_s: unix_now(),
            how: Closing::ReloadFailed,
            detail: detail.to_owned(),
        };
        lines.push(format!(
            "{}: the values were deleted already; the override journal is closed as reload failed",
            on(&gpu)
        ));
        Some(entry)
    }

    /// The GPUs whose display adapter an engine of this data folder decided
    /// to restart once more after a reload that went wrong, which the
    /// service has not restarted yet; taken, so that each is restarted
    /// once. The record of that restart is in the journal already.
    pub fn wanted_reloads(&self) -> Vec<GpuId> {
        self.tuning.overrides.take_wanted()
    }

    /// Records, journal first, that the display adapter of `gpu` is
    /// restarted once more so that the driver lets go of what it loaded,
    /// after its values were deleted (and the journal closed) for a check
    /// that failed after a reload of this app's; the service makes the
    /// restart ([`Engine::wanted_reloads`]). Nothing is recorded when the
    /// values could not be deleted. Called with the journal's lock held.
    pub(super) fn reload_once_more(
        &self,
        dir: &Path,
        trust: &Trust,
        gpu: &GpuId,
        who: Option<&str>,
    ) -> Vec<String> {
        let mut entry = match journal::load(dir, trust, gpu) {
            Ok(Some(entry)) if !entry.is_written() && entry.owed.is_none() => entry,
            _ => {
                return vec![format!(
                    "{}: the display adapter is not restarted once more, because the values could \
                     not be deleted; the deletion is owed",
                    on(gpu)
                )]
            }
        };
        entry.reload = Some(ReloadRecord {
            begun_at_unix_s: unix_now(),
            boot_session: (self.boot_session)(),
            attempt: 2,
            purpose: ReloadPurpose::Unload,
            who: who.unwrap_or("the service").to_owned(),
            process: process_token(),
            checked_at_unix_s: None,
            restarted: None,
        });
        match journal::save(dir, trust, &entry) {
            Ok(()) => {
                self.tuning.overrides.want_reload(gpu);
                vec![format!(
                    "{}: the display adapter is restarted once more (restart 2 of the request), \
                     so that the driver lets go of what it loaded",
                    on(gpu)
                )]
            }
            Err(error) => vec![format!(
                "{}: the display adapter is not restarted once more, because the override journal \
                 could not record it first: {error}; a restart of Windows takes the values away",
                on(gpu)
            )],
        }
    }
}

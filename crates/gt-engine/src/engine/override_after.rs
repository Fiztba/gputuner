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

use std::path::Path;
use std::time::Duration;

use gt_core::{GpuBackend, GpuId, OverrideStatus, OverrideValue};
use gt_platform::secure_dir::Trust;

use super::override_write::values_text;
use super::{unix_now, Engine, EngineGpu};
use crate::ceiling::at_start::{decide, Decision, GpuNow};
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
    /// since the service started. A decision about a GPU that is missing
    /// or degraded waits for that minute; [`Engine::override_tick`] makes it
    /// once the minute has passed.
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
    fn gpu_now(&self, found: &EngineGpu) -> GpuNow {
        let identity = self.identity(&found.identity.id).unwrap_or_else(|| found.identity.clone());
        let fallback = found.fallback_reason.as_ref().map(|reason| {
            format!(
                "it runs on the generic backend because its vendor backend did not start \
                 ({reason})"
            )
        });
        let degraded = fallback.or_else(|| found.health.degraded_reason().map(str::to_owned));
        GpuNow { degraded, pci: identity.pci, firmware_version: identity.vbios_version }
    }

    /// Decides about the journal of `found` and carries it out. True when
    /// the decision waits for discovery to have had a minute.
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
            _ => return false,
        }
        let Some(journal) = view.journal else { return false };
        let now = (self.boot_session)();
        match decide(&journal, now, Some(&self.gpu_now(found)), had_a_minute) {
            Decision::Nothing(why) => lines.push(format!("{}: nothing is done: {why}", on(gpu))),
            Decision::Wait(why) => {
                lines.push(format!("{}: {why}", on(gpu)));
                return true;
            }
            Decision::BeginFirstRun(session) => {
                let mut entry = journal;
                let began_at_unix_s = unix_now();
                entry.first_run = Some(FirstRun { boot_session: session, began_at_unix_s });
                match journal::save(dir, trust, &entry) {
                    Ok(()) => {
                        self.tuning.overrides.watch(gpu);
                        lines.push(format!(
                            "{}: this is the first run of Windows under the values GPUTuner wrote \
                             ({}), with the GPU answering; it is recorded as in progress, and the \
                             check that the driver took them is made two minutes from now",
                            on(gpu),
                            names(&entry)
                        ));
                        self.override_after(found, &before);
                    }
                    Err(error) => lines.push(format!(
                        "{}: this is the first run of Windows under the values GPUTuner wrote, and \
                         it could not be recorded, so no check is made in this run: {error}",
                        on(gpu)
                    )),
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
        }
        false
    }

    /// Decides about the journal in the file `name` of a GPU that was not
    /// found, and carries out what can be: nothing can be deleted without
    /// the GPU. True when the decision waits.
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
            Ok(Some(journal)) if journal.is_written() => journal,
            Ok(_) => return false,
        };
        let gpu = journal.gpu.clone();
        match decide(&journal, (self.boot_session)(), None, had_a_minute) {
            Decision::Nothing(why) => lines.push(format!("{}: nothing is done: {why}", on(&gpu))),
            Decision::Wait(why) => {
                lines.push(format!("{}: {why}", on(&gpu)));
                return true;
            }
            Decision::Delete { how, reason } => {
                lines.extend(self.delete_and_close(dir, trust, None, journal, how, &reason));
            }
            // Only a GPU that is there can begin or owe a first run.
            Decision::BeginFirstRun(_) | Decision::CheckOwed => {}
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
        let after_load = !same_session(entry.boot_session, now);
        let deleted_text =
            if ours_names.is_empty() { "nothing".to_owned() } else { ours_names.join(", ") };
        entry.owed = None;
        entry.deleted_after_load = after_load.then_some(DeletedAfterLoad { in_session: now });
        entry.status = JournalStatus::Closed {
            closed_at_unix_s: unix_now(),
            how,
            detail: format!("{reason}; {AT_START_OR_CHECK} deleted {deleted_text}"),
        };
        self.tuning.overrides.forget(&gpu);
        let restart = if after_load {
            "; the driver may still hold them until Windows starts again, so a restart of \
             Windows is needed"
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

/// Who deleted the values, in the journal's sentence.
const AT_START_OR_CHECK: &str = "the service";

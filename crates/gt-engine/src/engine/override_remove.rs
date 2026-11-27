//! Removing the power-ceiling override: [`Engine::remove_override`], which
//! **deletes values from the registry** through the GPU's backend
//! ([`gt_core::GpuBackend::delete_override_values`]), only those the
//! override journal says this app wrote and only while they still hold
//! exactly those bytes; and the settling of a journal whose values
//! somebody else removed or changed, which writes the journal and nothing
//! else.

use std::path::Path;

use gt_core::{
    GpuBackend, GpuError, GpuId, KeyValue, OverrideState, OverrideStatus, OverrideValue,
};
use gt_platform::secure_dir::Trust;

use super::ceiling::OverrideView;
use super::override_after::on;
use super::override_write::values_text;
use super::{unix_now, Engine, EngineGpu};
use crate::tuning::{describe, AboveMax};
use crate::ceiling::journal::{self, Closing, DeletedAfterLoad, JournalStatus, OverrideJournal, Owed};
use crate::ceiling::OverrideError;

/// The values `journal` names that are in `key` under their name with
/// other bytes: somebody else's now. Pure.
fn changed<'k>(journal: &OverrideJournal, key: &'k [OverrideValue]) -> Vec<&'k OverrideValue> {
    key.iter()
        .filter(|value| {
            journal.written.iter().any(|w| w.name == value.name)
                && !journal.wrote(&value.name, &value.data_hex)
        })
        .collect()
}

/// What became of the values a journal names, as a sentence: which are
/// gone and which hold other bytes. Pure.
fn what_became(journal: &OverrideJournal, key: &[OverrideValue]) -> String {
    let mut parts = Vec::new();
    for value in &journal.written {
        match key.iter().find(|held| held.name == value.name) {
            None => parts.push(format!("{} is gone", value.name)),
            Some(held) if !journal.wrote(&held.name, &held.data_hex) => {
                parts.push(format!("{} holds other bytes ({})", value.name, held.data_hex))
            }
            Some(_) => parts.push(format!("{} is still as GPUTuner wrote it", value.name)),
        }
    }
    format!(
        "the values GPUTuner wrote are no longer all in the GPU's driver key as it wrote them: {}",
        parts.join("; ")
    )
}

impl Engine {
    /// Closes the journal of `view` as `removed_externally`: somebody else
    /// removed or changed the values this app wrote, and it never writes
    /// them again by itself. Writes the journal and nothing else. Returns
    /// the sentence that says what was found.
    pub(super) fn close_removed_externally(
        &self,
        dir: &Path,
        trust: &Trust,
        view: &OverrideView,
        who: &str,
    ) -> Result<String, OverrideError> {
        let Some(mut entry) = view.journal.clone() else {
            return Err(OverrideError::StateUnknown("the override journal is gone".to_owned()));
        };
        let key = view.key.as_deref().unwrap_or_default();
        let detail = format!("{} (found by {who})", what_became(&entry, key));
        entry.status = JournalStatus::Closed {
            closed_at_unix_s: unix_now(),
            how: Closing::RemovedExternally,
            detail: detail.clone(),
        };
        journal::save(dir, trust, &entry).map_err(|error| {
            OverrideError::NotSaved(format!(
                "nothing was written, because the override journal could not be closed: {error}"
            ))
        })?;
        Ok(detail)
    }

    /// Deletes this app's override values. Returns the state and the values
    /// left alone. **Writes the registry** while the status is `written`.
    /// `who` is the client's account, for the journal and the log. One
    /// apply or removal of an override runs at a time.
    ///
    /// - `written`, `on_trial` and `kept`: the key is read; the values that still equal the
    ///   journal byte for byte are deleted, and a value under one of its
    ///   names that somebody else changed is left alone and returned; the
    ///   key is read back, and the deleted ones must be gone (otherwise
    ///   [`OverrideError::ReadbackMismatch`], and the journal stays open).
    ///   In the run of Windows the values were written in the driver never
    ///   loaded them: the journal is closed and the status is `none`. In a
    ///   later run, or one that cannot be told, it is `removal_pending`
    ///   until Windows starts again; an override `on_trial` or `kept` is
    ///   always in a later run.
    /// - `none`, `removal_pending` and the statuses of a closed journal
    ///   (`ineffective`, `unexpected`, `removed_at_start`,
    ///   `identity_changed`, `removed_in_safe_mode`): nothing to do; the
    ///   state is the answer.
    /// - `removed_externally` (somebody else removed or changed part of the
    ///   override, and the journal is open, or was closed so at start): the
    ///   values in the key that are still, byte for byte, what the journal
    ///   says was written are deleted by the same path as above (put back
    ///   first, journal first, read back), and the journal is closed as
    ///   `removed_externally` with what was found, what was deleted and
    ///   what was left; when the driver may have loaded the deleted values
    ///   in this run of Windows it records so (`deleted_after_load`), and
    ///   the state is `removal_pending` until the driver next loads. The
    ///   values under its names that hold other bytes are left alone and
    ///   returned. With nothing of it left as written, the journal is
    ///   closed and nothing is deleted.
    /// - `unknown`: refused ([`OverrideError::StateUnknown`]).
    ///
    /// Before a value is deleted the journal records that the deletion is
    /// owed, and is flushed: a removal that fails part-way is finished by
    /// the next start of the service ([`Engine::override_at_start`]), which
    /// looks at what is owed before anything else.
    ///
    /// An engine without a data folder it may write refuses whatever would
    /// change the journal ([`OverrideError::NoJournal`]).
    ///
    /// Before anything is deleted, a limit above its control's factory
    /// maximum that is applied is put back: see
    /// [`Engine::remove_override_logged`], which also returns the log lines
    /// of that put-back.
    pub fn remove_override(
        &self,
        gpu: &GpuId,
        who: &str,
    ) -> Result<(OverrideState, Vec<KeyValue>), OverrideError> {
        self.remove_override_logged(gpu, who).0
    }

    /// [`Engine::remove_override`], with the lines for the service log of
    /// what was put back first. **Writes to hardware** then, and **writes
    /// the registry** as `remove_override` does.
    ///
    /// While the status is `written`, `on_trial` or `kept`: when anything
    /// the tuning journal names as applied to the GPU lies above its
    /// control's factory maximum (or that maximum cannot be read now), the
    /// whole apply is put back first, as a revert does, and logged. Only
    /// once that has read back are the values deleted. When the put-back
    /// fails, or the tuning journal cannot be read, nothing is deleted
    /// ([`OverrideError::NotPutBack`]).
    ///
    /// Waits for an apply, revert or other change of tuning in progress,
    /// and holds the next until it is done, as the hold does.
    ///
    /// Whenever the override's state is not what it was before the call,
    /// the `override` event goes to the engine's listeners with the state
    /// afterwards; a removal that had nothing to do sends none.
    pub fn remove_override_logged(
        &self,
        gpu: &GpuId,
        who: &str,
    ) -> (Result<(OverrideState, Vec<KeyValue>), OverrideError>, Vec<String>) {
        let found = match self.override_gpu(gpu) {
            Ok(found) => found,
            Err(error) => return (Err(error), Vec::new()),
        };
        // In the hold's order: the tuning operation, then the override's.
        let _op = self.tuning.begin();
        let _one = journal::lock();
        let mut lines = Vec::new();
        let view = self.override_view(found);
        let before = view.state.clone();
        let removed = self.remove_locked(found, view, who, &mut lines);
        match &removed {
            Ok((state, _)) => self.tell_override(Some(&before), state),
            // Values may have been deleted before it went wrong.
            Err(OverrideError::ReadbackMismatch(_) | OverrideError::NotSaved(_)) => {
                self.override_after(found, &before);
            }
            Err(_) => {}
        }
        (removed, lines)
    }

    /// Puts back a limit above the factory maximum that is applied to
    /// `found`, before its override's values are deleted. Adds the log
    /// lines to `lines`. Both locks are held.
    fn put_back_first(
        &self,
        found: &EngineGpu,
        who: &str,
        lines: &mut Vec<String>,
    ) -> Result<(), OverrideError> {
        let gpu = &found.identity.id;
        let target = self.tuning_target(found);
        match self.tuning.put_back_above_max(&self.tuning_home(), &target) {
            Ok(None) => Ok(()),
            Ok(Some((reverted, above))) => {
                let above: Vec<String> = above.iter().map(AboveMax::words).collect();
                lines.push(format!(
                    "{}: {who} removes the override while {}, is applied, so what is applied is put \
                     back first: {}",
                    on(gpu),
                    above.join(" and "),
                    describe(&reverted.restored)
                ));
                Ok(())
            }
            Err(error) => {
                let why = format!(
                    "the override was not removed, and nothing was deleted: a limit above the \
                     factory maximum is put back before the values are deleted, and that could \
                     not be done: {error}"
                );
                lines.push(format!("{}: {why}", on(gpu)));
                Err(OverrideError::NotPutBack(why))
            }
        }
    }

    /// The removal from `view`, read with both locks held.
    fn remove_locked(
        &self,
        found: &EngineGpu,
        view: OverrideView,
        who: &str,
        lines: &mut Vec<String>,
    ) -> Result<(OverrideState, Vec<KeyValue>), OverrideError> {
        let gpu = &found.identity.id;
        let partly = match view.state.status {
            OverrideStatus::None
            | OverrideStatus::RemovalPending
            | OverrideStatus::Ineffective
            | OverrideStatus::Unexpected
            | OverrideStatus::RemovedAtStart
            | OverrideStatus::IdentityChanged
            | OverrideStatus::ReloadFailed
            | OverrideStatus::RemovedInSafeMode => return Ok((view.state, Vec::new())),
            OverrideStatus::Unknown => {
                return Err(OverrideError::StateUnknown(view.unknown.unwrap_or_default()))
            }
            OverrideStatus::RemovedExternally => true,
            OverrideStatus::Written | OverrideStatus::OnTrial | OverrideStatus::Kept => false,
        };
        let (dir, trust) = self.override_home()?;
        let Some(mut entry) = view.journal.clone() else {
            return Err(OverrideError::StateUnknown("the override journal is gone".to_owned()));
        };
        if partly && !entry.own_left_in(view.key.as_deref().unwrap_or_default()) {
            // Nothing of it is left as GPUTuner wrote it: the journal is
            // closed, and nothing is deleted.
            let left = self.explained(&view, view.key.as_deref().unwrap_or_default());
            if entry.is_written() {
                self.close_removed_externally(dir, trust, &view, who)?;
            }
            return Ok((self.override_view(found).state, left));
        }
        self.put_back_first(found, who, lines)?;
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let key = backend
            .read_override_values(gpu)
            .map_err(|error| OverrideError::KeyUnreadable(error.to_string()))?;
        let ours: Vec<String> = key
            .iter()
            .filter(|value| entry.wrote(&value.name, &value.data_hex))
            .map(|value| value.name.clone())
            .collect();
        // What was found before anything is deleted, for the record of a
        // partly removed override: the sentence of the closing at start, or
        // what the key shows now.
        let found_text = match &entry.status {
            JournalStatus::Closed { detail, .. } => detail.clone(),
            _ => format!("{} (found by {who})", what_became(&entry, &key)),
        };
        // Journal first: the deletion is recorded as owed and flushed before
        // a value is deleted, so that a removal that fails part-way is
        // finished at the next start, not taken for somebody else's.
        if !ours.is_empty() {
            let (how, reason) = if partly {
                let reason = format!(
                    "{who} removed the override after somebody else had removed or changed part of \
                     it: {found_text}"
                );
                (Closing::RemovedExternally, reason)
            } else {
                (Closing::Removed, format!("{who} removed the override"))
            };
            entry.owed = Some(Owed { how, reason });
            journal::save(dir, trust, &entry).map_err(|error| {
                OverrideError::NotSaved(format!(
                    "the override was not removed, and nothing was deleted, because the override \
                     journal could not record the deletion first: {error}"
                ))
            })?;
        }
        let deleted =
            if ours.is_empty() { Ok(()) } else { backend.delete_override_values(gpu, &ours) };
        let after = backend.read_override_values(gpu);
        let still: Vec<&OverrideValue> = match &after {
            Ok(after) => after.iter().filter(|v| entry.wrote(&v.name, &v.data_hex)).collect(),
            Err(_) => Vec::new(),
        };
        let failure = match (&deleted, &after) {
            (_, Err(error)) => Some(format!(
                "the key could not be read back after the deletion ({error}), so it is not known \
                 whether the values are gone"
            )),
            (Err(error), Ok(_)) => Some(format!("the deletion failed ({error})")),
            (Ok(()), Ok(_)) if !still.is_empty() => Some("the deletion did not take".to_owned()),
            (Ok(()), Ok(_)) => None,
        };
        if let Some(failure) = failure {
            let unread = |_: &GpuError| "nothing that could be read".to_owned();
            let now = after.as_ref().map_or_else(unread, |after| values_text(after));
            return Err(OverrideError::ReadbackMismatch(format!(
                "the override was not removed: {failure}. To be deleted: {}. The key now holds \
                 {now}. The override journal still names the values and records that they are to \
                 be deleted, so that the removal can be tried again; otherwise the service deletes \
                 what is left of them at its next start",
                ours.join(", ")
            )));
        }
        let after = after.unwrap_or_default();
        let left = self.explained(&view, &after);
        let session = (self.boot_session)();
        let deleted_text = if ours.is_empty() { "nothing".to_owned() } else { ours.join(", ") };
        entry.owed = None;
        if partly {
            self.close_partly(&mut entry, found, who, &found_text, &deleted_text, &left, session);
            journal::save(dir, trust, &entry).map_err(|error| {
                OverrideError::NotSaved(format!(
                    "the values that were still as GPUTuner wrote them were deleted from the GPU's \
                     driver key ({deleted_text}), but the override journal could not be updated; \
                     it records that they were to be deleted: {error}"
                ))
            })?;
            return Ok((self.override_view(found).state, left));
        }
        // The driver keeps what it loaded until it next loads: from what it
        // reports, or else from the run of Windows and what is known of a
        // reload.
        entry.status = if !self.driver_may_hold(Some(found), &entry, session) {
            JournalStatus::Closed {
                closed_at_unix_s: unix_now(),
                how: Closing::Removed,
                detail: format!(
                    "{who} removed the override before the driver loaded it: deleted \
                     {deleted_text}"
                ),
            }
        } else {
            JournalStatus::RemovalPending {
                removed_at_unix_s: unix_now(),
                removed_in_session: session,
                removed_by: who.to_owned(),
            }
        };
        journal::save(dir, trust, &entry).map_err(|error| {
            OverrideError::NotSaved(format!(
                "the values were deleted from the GPU's driver key ({deleted_text}), but the \
                 override journal could not be updated: {error}"
            ))
        })?;
        Ok((self.override_view(found).state, left))
    }

    /// Closes `entry`, a partly removed override whose values that were
    /// still as this app wrote them are now deleted (`deleted_text`), as
    /// `removed_externally`: the record keeps what was found (`found_text`)
    /// and says what `who` then deleted and what was left (`left`). When
    /// the driver may have loaded the deleted values in this run of Windows
    /// the journal says so (`deleted_after_load`), so that the state is
    /// `removal_pending`, the hold keeps a raised maximum down, and a reload
    /// of the driver or a restart of Windows ends it, as after an ordinary
    /// removal. Changes `entry` only.
    #[allow(clippy::too_many_arguments)]
    fn close_partly(
        &self,
        entry: &mut OverrideJournal,
        found: &EngineGpu,
        who: &str,
        found_text: &str,
        deleted_text: &str,
        left: &[KeyValue],
        session: Option<u64>,
    ) {
        let deleted_any = deleted_text != "nothing";
        if deleted_any && self.driver_may_hold(Some(found), entry, session) {
            entry.deleted_after_load = Some(DeletedAfterLoad { in_session: session });
        }
        let left_text = match left.is_empty() {
            true => String::new(),
            false => {
                let names: Vec<&str> = left.iter().map(|value| value.name.as_str()).collect();
                format!("; left alone, because somebody else changed them: {}", names.join(", "))
            }
        };
        entry.reload = None;
        entry.status = JournalStatus::Closed {
            closed_at_unix_s: unix_now(),
            how: Closing::RemovedExternally,
            detail: format!(
                "{found_text}; then {who} removed the override: deleted {deleted_text}, what was \
                 still as GPUTuner wrote it{left_text}"
            ),
        };
    }

    /// The values under the names the journal of `view` names that hold
    /// other bytes in `key`, explained by the map of `view`. Pure.
    fn explained(&self, view: &OverrideView, key: &[OverrideValue]) -> Vec<KeyValue> {
        let Some(entry) = view.journal.as_ref() else { return Vec::new() };
        let map = view.state.map.as_ref();
        changed(entry, key).into_iter().map(|value| KeyValue::explain(value.clone(), map)).collect()
    }
}

#[cfg(test)]
#[path = "tests_override_partly.rs"]
mod tests_partly;

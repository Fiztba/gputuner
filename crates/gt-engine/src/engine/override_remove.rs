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
use super::override_write::values_text;
use super::{unix_now, Engine};
use crate::ceiling::journal::{self, Closing, JournalStatus, OverrideJournal};
use crate::ceiling::state::same_session;
use crate::ceiling::OverrideError;

/// Who settles a journal at the start of the service, for the journal.
const AT_START: &str = "the service, at start";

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
    /// - `written`: the key is read; the values that still equal the
    ///   journal byte for byte are deleted, and a value under one of its
    ///   names that somebody else changed is left alone and returned; the
    ///   key is read back, and the deleted ones must be gone (otherwise
    ///   [`OverrideError::ReadbackMismatch`], and the journal stays open).
    ///   In the run of Windows the values were written in the driver never
    ///   loaded them: the journal is closed and the status is `none`. In a
    ///   later run, or one that cannot be told, it is `removal_pending`
    ///   until Windows starts again.
    /// - `none` and `removal_pending`: nothing to do; the state is the
    ///   answer.
    /// - `removed_externally`: the journal is closed and nothing is deleted;
    ///   the values under its names that hold other bytes are returned.
    /// - `unknown`: refused ([`OverrideError::StateUnknown`]).
    ///
    /// An engine without a data folder it may write refuses whatever would
    /// change the journal ([`OverrideError::NoJournal`]).
    pub fn remove_override(
        &self,
        gpu: &GpuId,
        who: &str,
    ) -> Result<(OverrideState, Vec<KeyValue>), OverrideError> {
        let found = self.override_gpu(gpu)?;
        let _one = journal::lock();
        let view = self.override_view(found);
        match view.state.status {
            OverrideStatus::None | OverrideStatus::RemovalPending => {
                return Ok((view.state, Vec::new()))
            }
            OverrideStatus::Unknown => {
                return Err(OverrideError::StateUnknown(view.unknown.unwrap_or_default()))
            }
            OverrideStatus::RemovedExternally => {
                let (dir, trust) = self.override_home()?;
                let left = self.explained(&view, view.key.as_deref().unwrap_or_default());
                self.close_removed_externally(dir, trust, &view, who)?;
                return Ok((self.override_view(found).state, left));
            }
            OverrideStatus::Written => {}
        }
        let (dir, trust) = self.override_home()?;
        let Some(mut entry) = view.journal.clone() else {
            return Err(OverrideError::StateUnknown("the override journal is gone".to_owned()));
        };
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let key = backend
            .read_override_values(gpu)
            .map_err(|error| OverrideError::KeyUnreadable(error.to_string()))?;
        let ours: Vec<String> = key
            .iter()
            .filter(|value| entry.wrote(&value.name, &value.data_hex))
            .map(|value| value.name.clone())
            .collect();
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
                 {now}. The override journal still names the values, so that the removal can be \
                 tried again",
                ours.join(", ")
            )));
        }
        let after = after.unwrap_or_default();
        let left = self.explained(&view, &after);
        let session = (self.boot_session)();
        let deleted_text = if ours.is_empty() { "nothing".to_owned() } else { ours.join(", ") };
        entry.status = if same_session(entry.boot_session, session) {
            JournalStatus::Closed {
                closed_at_unix_s: unix_now(),
                how: Closing::Removed,
                detail: format!(
                    "{who} removed the override in the run of Windows it was written in: deleted \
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

    /// The values under the names the journal of `view` names that hold
    /// other bytes in `key`, explained by the map of `view`. Pure.
    fn explained(&self, view: &OverrideView, key: &[OverrideValue]) -> Vec<KeyValue> {
        let Some(entry) = view.journal.as_ref() else { return Vec::new() };
        let map = view.state.map.as_ref();
        changed(entry, key).into_iter().map(|value| KeyValue::explain(value.clone(), map)).collect()
    }

    /// Closes, for every GPU, an override journal whose values somebody
    /// else removed or changed (`removed_externally`): the contract's "At
    /// start". Writes the journal and nothing else; nothing is written to
    /// the registry. Returns the lines for the service log. Nothing is done
    /// by an engine that may not write its folder.
    pub(super) fn settle_overrides_at_start(&self) -> Vec<String> {
        let Ok((dir, trust)) = self.override_home() else { return Vec::new() };
        let mut lines = Vec::new();
        for found in &self.gpus {
            let _one = journal::lock();
            let view = self.override_view(found);
            if view.state.status != OverrideStatus::RemovedExternally {
                continue;
            }
            let gpu = &found.identity.id;
            let line = match self.close_removed_externally(dir, trust, &view, AT_START) {
                Ok(detail) => format!(
                    "override on GPU {gpu}: {detail}; the override journal is closed as removed \
                     externally, and GPUTuner does not write these values again by itself"
                ),
                Err(error) => format!("override on GPU {gpu}: {error}"),
            };
            lines.push(line);
        }
        lines
    }
}

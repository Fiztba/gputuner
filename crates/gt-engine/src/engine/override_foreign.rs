//! Removing the override values in a GPU's driver key that this app did not
//! write: [`Engine::remove_foreign_override`], which **deletes values from
//! the registry** through the display class key, as the offline removal's
//! `--all` does, after saving them to a file in the data folder
//! ([`crate::ceiling::offline`]). This app's own values are left alone.

use std::sync::Arc;

use gt_core::{GpuId, KeyValue, OverrideState, OverrideStatus, OverrideValue};

use super::override_write::values_text;
use super::Engine;
use crate::ceiling::journal::{self, same_bytes};
use crate::ceiling::offline::{delete_foreign, ForeignDeletion};
use crate::ceiling::{OfflineRegistry, OverrideError};

/// What [`Engine::remove_foreign_override`] answers when the engine was not
/// given the display class key ([`Engine::use_class_key`]).
pub const NO_CLASS_KEY: &str = "nothing was deleted: this engine cannot reach the display \
    adapters' driver keys; values GPUTuner did not write are removed through the installed service";

/// What [`Engine::remove_foreign_override`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignRemoval {
    /// The override's state afterwards, as [`Engine::override_state`] gives
    /// it, from a fresh read of the key.
    pub state: OverrideState,
    /// The values that were deleted, as they were in the key (explained by
    /// the map). Empty when the key held none that this app did not write.
    pub removed: Vec<KeyValue>,
    /// The name of the file in the data folder the values were saved to
    /// before the first was deleted; `None` when there was nothing to save.
    pub saved_as: Option<String>,
}

/// `values` as text for a sentence: each name with its bytes. Pure.
fn named(values: &[&KeyValue]) -> String {
    if values.is_empty() {
        return "nothing".to_owned();
    }
    let each: Vec<String> =
        values.iter().map(|value| format!("{} = {}", value.name, value.data_hex)).collect();
    each.join(", ")
}

impl Engine {
    /// Gives the engine the display class key, through which
    /// [`Engine::remove_foreign_override`] deletes. The service gives the
    /// real one ([`crate::PlatformRegistry`], which **writes the
    /// registry**); tests give a fake. Without it that call deletes nothing.
    pub fn use_class_key(&mut self, class_key: Arc<dyn OfflineRegistry + Send + Sync>) {
        self.class_key = Some(class_key);
    }

    /// Deletes the override values in `gpu`'s driver key that this app did
    /// not write. **Writes the registry**, through the display class key
    /// the engine was given ([`Engine::use_class_key`]). Nothing is
    /// journalled: the service logs every value deleted, with the client's
    /// account. One apply, removal or keep of an override runs at a time.
    ///
    /// 1. Refused, with nothing read from the key, by an engine without a
    ///    data folder it may write ([`OverrideError::NoJournal`]) and by one
    ///    without the class key ([`OverrideError::NotRemoved`],
    ///    [`NO_CLASS_KEY`]).
    /// 2. The state is read as [`Engine::override_state`] reads it. While it
    ///    is `unknown` nothing is deleted ([`OverrideError::StateUnknown`]):
    ///    the app's own values could not be told from anybody else's. A key
    ///    that cannot be read is [`OverrideError::KeyUnreadable`].
    /// 3. The values that are not the app's own (`own` false) are the ones
    ///    to go. With none, nothing is deleted, no file is written, and the
    ///    answer is the state with nothing removed.
    /// 4. The GPU's adapter is found under the display class key: the one
    ///    NVIDIA adapter with its vendor and device id that holds every one
    ///    of those values byte for byte. None, or more than one, and nothing
    ///    is deleted ([`OverrideError::NotRemoved`]).
    /// 5. The values are saved to a new file in the data folder, in the form
    ///    and with the name the offline removal's `--all` uses, written and
    ///    flushed. If that fails nothing is deleted
    ///    ([`OverrideError::NotRemoved`]).
    /// 6. Each is deleted from that adapter only, as the offline removal
    ///    deletes, and the class key is read back; then the GPU's key is
    ///    read back through its backend. A value that is not gone in either
    ///    is [`OverrideError::ReadbackMismatch`], whose text names the file,
    ///    every value deleted with its bytes, and every value not deleted
    ///    with why.
    ///
    /// The app's own values are never touched. The answer is the state
    /// afterwards, the values removed and the file's name. Whenever the
    /// state changed, the `override` event goes to the engine's listeners.
    pub fn remove_foreign_override(
        &self,
        gpu: &GpuId,
    ) -> Result<ForeignRemoval, OverrideError> {
        let found = self.override_gpu(gpu)?;
        let (dir, trust) = self.override_home()?;
        let Some(class_key) = self.class_key.as_deref() else {
            return Err(OverrideError::NotRemoved(NO_CLASS_KEY.to_owned()));
        };
        let _one = journal::lock();
        let view = self.override_view(found);
        if view.state.status == OverrideStatus::Unknown {
            return Err(OverrideError::StateUnknown(view.unknown.unwrap_or_default()));
        }
        let key = view.key.as_ref().map_err(|error| OverrideError::KeyUnreadable(error.clone()))?;
        let foreign: Vec<&KeyValue> = view.state.key_values.iter().filter(|v| !v.own).collect();
        if foreign.is_empty() {
            return Ok(ForeignRemoval { state: view.state, removed: Vec::new(), saved_as: None });
        }
        let is_foreign = |value: &OverrideValue| {
            foreign.iter().any(|f| f.name == value.name && same_bytes(&f.data_hex, &value.data_hex))
        };
        let values: Vec<OverrideValue> = key.iter().filter(|v| is_foreign(v)).cloned().collect();
        let identity = self.identity(gpu).unwrap_or_else(|| found.identity.clone());
        let Some(pci) = identity.pci else {
            return Err(OverrideError::NotRemoved(format!(
                "nothing was deleted: the PCI ids of {gpu} are not known, so its driver key cannot \
                 be found under the display class key"
            )));
        };
        let done = delete_foreign(dir, trust, class_key, &pci, &values)
            .map_err(|why| OverrideError::NotRemoved(format!("nothing was deleted: {why}")))?;
        let after = self.override_after(found, &view.state);
        self.foreign_outcome(&foreign, done, after)
    }

    /// The answer of a removal of foreign values once the file was written
    /// and the deletions were made: what went, checked against the key as
    /// the GPU's backend reads it now (`after`).
    fn foreign_outcome(
        &self,
        foreign: &[&KeyValue],
        done: ForeignDeletion,
        after: OverrideState,
    ) -> Result<ForeignRemoval, OverrideError> {
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let still = |value: &KeyValue| {
            after.key_values.iter().any(|held| {
                same(&held.name, &value.name) && same_bytes(&held.data_hex, &value.data_hex)
            })
        };
        let gone_from_class_key =
            |value: &KeyValue| done.deleted.iter().any(|d| same(&d.name, &value.name));
        let removed: Vec<&KeyValue> =
            foreign.iter().copied().filter(|v| gone_from_class_key(v) && !still(v)).collect();
        let mut not_deleted: Vec<String> = done
            .failed
            .iter()
            .map(|not| format!("{} = {} ({})", not.value.name, not.value.data_hex, not.why))
            .collect();
        for value in foreign.iter().filter(|v| gone_from_class_key(v) && still(v)) {
            not_deleted.push(format!(
                "{} = {} (it was gone from the display class key, but the GPU's driver key still \
                 reads it)",
                value.name, value.data_hex
            ));
        }
        if !not_deleted.is_empty() {
            let now: Vec<OverrideValue> = after
                .key_values
                .iter()
                .map(|v| OverrideValue {
                    name: v.name.clone(),
                    data_hex: v.data_hex.clone(),
                    record: v.record.clone(),
                })
                .collect();
            return Err(OverrideError::ReadbackMismatch(format!(
                "not every override value that GPUTuner did not write could be deleted. They were \
                 saved first to {} in the data folder. Deleted: {}. Not deleted: {}. The key now \
                 holds {}",
                done.saved_as,
                named(&removed),
                not_deleted.join("; "),
                values_text(&now)
            )));
        }
        let removed = removed.into_iter().cloned().collect();
        Ok(ForeignRemoval { state: after, removed, saved_as: Some(done.saved_as) })
    }
}

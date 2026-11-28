//! Removing the override values in a GPU's driver key that this app did not
//! write: [`Engine::remove_foreign_override`], which **deletes values from
//! the registry** through the display class key, as the offline removal's
//! `--all` does, after saving them to a file in the data folder
//! ([`crate::ceiling::offline`]). This app's own values are left alone.
//!
//! The driver keeps what it loaded from the deleted values until it next
//! loads. Where it may still hold something of them (it does not report
//! the firmware image's factory values, or that cannot be checked), and no
//! override of this app's stands in the journal beside them, the removal
//! leaves an entry of its own in the override journal
//! ([`Closing::ForeignRemoved`]): it names nothing written, keeps the
//! deleted values in `key_before`, and says that they were deleted after
//! the driver may have loaded them (`deleted_after_load`). The state is
//! then `removal_pending` for the rest of that run of Windows, and
//! `reload_driver` lets go of them as it lets go of this app's own deleted
//! values. After the driver has loaded again, the check is the firmware
//! image's: no override value in the key, and every power policy's
//! minimum, default and maximum as the image holds them
//! ([`crate::ceiling::at_start::decide_foreign_removed`]). Without an image
//! that maps the policies it cannot be checked, and nothing is said to be
//! back at factory.

use std::sync::Arc;

use gt_core::{
    GpuBackend, GpuId, KeyValue, MapError, OverrideCheck, OverrideRequest, OverrideState,
    OverrideStatus, OverrideValue,
};

use super::ceiling::OverrideView;
use super::override_after::on;
use super::override_write::values_text;
use super::{unix_now, Engine, EngineGpu};
use crate::ceiling::at_start::{at_map_factory, AtFactory, ForeignHolds};
use crate::ceiling::journal::{
    self, same_bytes, Closing, DeletedAfterLoad, JournalIdentity, JournalStatus, OverrideJournal,
};
use crate::ceiling::offline::{delete_foreign, ForeignDeletion};
use crate::ceiling::{state, Held, OfflineRegistry, OverrideError, NO_IMAGE};

/// What [`Engine::remove_foreign_override`] answers when the engine was not
/// given the display class key ([`Engine::use_class_key`]).
pub const NO_CLASS_KEY: &str = "nothing was deleted: this engine cannot reach the display \
    adapters' driver keys; values GPUTuner did not write are removed through the installed service";

/// Who removed the values, for the journal, when the caller does not say.
const SOMEBODY: &str = "a client of the service";

/// What is recorded, and said, once the driver has loaded again without
/// the values this app did not write and reports the image's factory
/// values.
pub(super) const FOREIGN_AT_FACTORY: &str = "the GPU's driver key holds no override value, and \
    the driver reports every power policy's minimum, default and maximum as the firmware image \
    holds them: it holds nothing of the values GPUTuner did not write any more, and their removal \
    is complete";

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
    /// True when the driver may still hold what it loaded from the deleted
    /// values: it does not report the firmware image's factory values, or
    /// that cannot be checked. A reload of the driver lets go of it where
    /// the state is `removal_pending`; otherwise a restart of Windows does.
    pub load_needed: bool,
    /// The lines for the service log beyond the values deleted: how the
    /// removal was recorded in the override journal, or why it was not.
    pub lines: Vec<String>,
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

/// The check kept in the entry of a removal of values this app did not
/// write once the driver has loaded again: `passed` when it reports the
/// factory values, not when that could not be checked.
pub(super) fn foreign_check(passed: bool, text: String) -> OverrideCheck {
    OverrideCheck {
        at_unix_s: unix_now(),
        passed,
        text,
        platform_before: None,
        platform_after: None,
        enforced_limit_mw: None,
    }
}

impl Engine {
    /// Gives the engine the display class key, through which
    /// [`Engine::remove_foreign_override`] deletes. The service gives the
    /// real one ([`crate::PlatformRegistry`], which **writes the
    /// registry**); tests give a fake. Without it that call deletes nothing.
    pub fn use_class_key(&mut self, class_key: Arc<dyn OfflineRegistry + Send + Sync>) {
        self.class_key = Some(class_key);
    }

    /// [`Engine::remove_foreign_override_by`] for a client that is not
    /// named.
    pub fn remove_foreign_override(&self, gpu: &GpuId) -> Result<ForeignRemoval, OverrideError> {
        self.remove_foreign_override_by(gpu, SOMEBODY)
    }

    /// Deletes the override values in `gpu`'s driver key that this app did
    /// not write, for the client `who`. **Writes the registry**, through the
    /// display class key the engine was given ([`Engine::use_class_key`]).
    /// The service logs every value deleted, with the client's account. One
    /// apply, removal or keep of an override runs at a time.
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
    /// 7. Whether the driver may still hold what it loaded from them: not
    ///    when the key holds no override value and the driver reports every
    ///    power policy as the firmware image holds it. Where it may, the
    ///    answer says so (`load_needed`), and, when the journal holds no
    ///    override of this app's that is open (`written`, `on_trial`,
    ///    `kept`), partly removed (`removed_externally`), pending, owed or
    ///    under a reload, the removal is recorded in it as an entry of its
    ///    own, closed as [`Closing::ForeignRemoved`] with the time of the
    ///    deletion: the state is then `removal_pending`, and
    ///    [`Engine::begin_reload`] accepts a reload that lets go of them. An
    ///    entry of an earlier such removal is replaced, keeping the names
    ///    it still waits for. A journal that cannot record it changes
    ///    nothing of what was deleted: the answer still says that a load is
    ///    needed, and the lines say why no reload is offered.
    ///
    /// The app's own values are never touched. The answer is the state
    /// afterwards, the values removed and the file's name. Whenever the
    /// state changed, the `override` event goes to the engine's listeners.
    pub fn remove_foreign_override_by(
        &self,
        gpu: &GpuId,
        who: &str,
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
            let state = view.state;
            let (removed, saved_as, lines) = (Vec::new(), None, Vec::new());
            return Ok(ForeignRemoval { state, removed, saved_as, load_needed: false, lines });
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
        // The event goes out once, with the state at the end.
        let after = self.override_view(found).state;
        let mut removal = match self.foreign_outcome(&foreign, done, after) {
            Ok(removal) => removal,
            Err(error) => {
                self.override_after(found, &view.state);
                return Err(error);
            }
        };
        let holds = self.foreign_holds(found);
        removal.load_needed = holds != ForeignHolds::Factory;
        if !removal.load_needed {
            removal.state = self.override_after(found, &view.state);
            return Ok(removal);
        }
        if let Err(why) = self.may_record_foreign(&view) {
            removal.lines.push(format!(
                "{}: the driver may still hold what it loaded from the deleted values until it \
                 next loads; {why}, so a restart of Windows lets go of them",
                on(gpu)
            ));
            removal.state = self.override_after(found, &view.state);
            return Ok(removal);
        }
        let entry = self.foreign_entry(found, &view, &values, &removal, who);
        let saved = journal::save(dir, trust, &entry);
        removal.state = self.override_after(found, &view.state);
        match saved {
            Ok(()) => {
                removal.lines.push(format!(
                    "{}: the driver may still hold what it loaded from the deleted values until it \
                     next loads ({}); the override journal records the removal, so the override \
                     is removal pending and a reload of the graphics driver lets go of them",
                    on(gpu),
                    holds_words(&holds)
                ));
            }
            Err(error) => removal.lines.push(format!(
                "{}: the driver may still hold what it loaded from the deleted values until it \
                 next loads, and the override journal could not record the removal ({error}), so \
                 no reload of the driver is offered for it; a restart of Windows lets go of them",
                on(gpu)
            )),
        }
        Ok(removal)
    }

    /// Whether the removal of values this app did not write may be recorded
    /// in the journal of `view` as an entry of its own: `Err` says why not.
    /// It may where there is no journal, where the journal is closed with
    /// nothing pending, owed or under a reload and nothing of it left in
    /// the key, and where it is the entry of an earlier such removal with
    /// no reload record.
    fn may_record_foreign(&self, view: &OverrideView) -> Result<(), &'static str> {
        let Some(entry) = &view.journal else { return Ok(()) };
        if entry.is_written() || view.state.status == OverrideStatus::RemovedExternally {
            return Err("an override of GPUTuner's stands in the override journal beside them");
        }
        if entry.owed.is_some() || entry.reload.is_some() {
            return Err("the override journal records a deletion or a reload of GPUTuner's that is \
                        not settled");
        }
        let now = (self.boot_session)();
        let pending = entry.deleted_after_load.is_some_and(|d| state::pending(d.in_session, now));
        match (entry.status.clone(), entry.is_foreign_removal()) {
            (_, true) => Ok(()),
            (JournalStatus::Closed { .. }, false) if !pending => Ok(()),
            _ => Err("the override journal records GPUTuner's own removal, which the driver may \
                      still hold, and a reload of the driver lets go of it"),
        }
    }

    /// The entry of a removal of the values `deleted` this app did not
    /// write, by `who`, made after the driver may have loaded them. An
    /// earlier such entry of `view` that still waits for a load keeps its
    /// names. Pure but for the clock and the run of Windows.
    fn foreign_entry(
        &self,
        found: &EngineGpu,
        view: &OverrideView,
        deleted: &[OverrideValue],
        removal: &ForeignRemoval,
        who: &str,
    ) -> OverrideJournal {
        let gpu = &found.identity.id;
        let identity = self.identity(gpu).unwrap_or_else(|| found.identity.clone());
        let session = (self.boot_session)();
        let mut values: Vec<OverrideValue> = match &view.journal {
            Some(old) if old.is_foreign_removal() && view.state.status == OverrideStatus::RemovalPending => {
                old.key_before.clone()
            }
            _ => Vec::new(),
        };
        for value in deleted {
            values.retain(|held| held.name != value.name);
            values.push(value.clone());
        }
        let names: Vec<&str> = deleted.iter().map(|value| value.name.as_str()).collect();
        let saved = removal.saved_as.as_deref().unwrap_or("no file");
        let firmware_version = view
            .state
            .map
            .as_ref()
            .map(|map| map.firmware_version.clone())
            .or_else(|| identity.vbios_version.clone())
            .unwrap_or_default();
        let now = unix_now();
        OverrideJournal {
            gpu: gpu.clone(),
            identity: JournalIdentity {
                pci: identity.pci,
                firmware_version,
                vbios_version: identity.vbios_version.clone(),
                driver_version: identity.driver.version.clone(),
            },
            proof: false,
            request: OverrideRequest::default(),
            written: Vec::new(),
            key_before: values,
            factory: Vec::new(),
            policies: Vec::new(),
            platform: None,
            boot_session: session,
            written_at_unix_s: now,
            who: who.to_owned(),
            status: JournalStatus::Closed {
                closed_at_unix_s: now,
                how: Closing::ForeignRemoved,
                detail: format!(
                    "{who} removed override values GPUTuner did not write ({}), saved first to \
                     {saved} in the data folder, while the driver may have loaded them",
                    names.join(", ")
                ),
            },
            first_run: None,
            check: None,
            owed: None,
            deleted_after_load: Some(DeletedAfterLoad { in_session: session }),
            kept: None,
            reload: None,
            image_sha256: None,
        }
    }

    /// What the driver and the key of `found` come to after override values
    /// this app did not write were deleted, against the map of the firmware
    /// image held for it, built now. Read-only: it reads the key, the power
    /// policies and the image, and asks the backend for the map.
    pub(super) fn foreign_holds(&self, found: &EngineGpu) -> ForeignHolds {
        let gpu = &found.identity.id;
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let key = match backend.read_override_values(gpu) {
            Ok(key) => key,
            Err(error) => {
                return ForeignHolds::NotChecked(format!(
                    "the GPU's driver key could not be read ({error})"
                ))
            }
        };
        if !key.is_empty() {
            return ForeignHolds::Held(format!(
                "the GPU's driver key holds override values again ({})",
                values_text(&key)
            ));
        }
        let power = backend.read_power(gpu);
        if power.value.policies.is_empty() {
            let errors: Vec<String> = power.errors.iter().map(ToString::to_string).collect();
            return ForeignHolds::Unread(match errors.is_empty() {
                true => "the driver reported none".to_owned(),
                false => errors.join("; "),
            });
        }
        let map = match self.images.held(self.store.as_ref(), found.identity.pci.as_ref()) {
            Held::None => return ForeignHolds::NotChecked(format!("{NO_IMAGE}, so there are no factory values to compare with")),
            Held::NotUsed(why) => return ForeignHolds::NotChecked(why),
            Held::Image { bytes, .. } => backend.build_power_map(gpu, &bytes),
        };
        match map {
            Err(MapError::DoesNotReconcile(why)) => ForeignHolds::Held(format!(
                "the driver does not report what the firmware image holds ({why})"
            )),
            Err(other) => ForeignHolds::NotChecked(format!(
                "the firmware image held for this GPU gives no map of its power policies ({other})"
            )),
            Ok(map) => match at_map_factory(&map, &power.value.policies) {
                AtFactory::Yes => ForeignHolds::Factory,
                AtFactory::No(why) => ForeignHolds::Held(why),
                AtFactory::Missing(why) => ForeignHolds::NotChecked(why),
            },
        }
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
        let saved_as = Some(done.saved_as);
        Ok(ForeignRemoval { state: after, removed, saved_as, load_needed: false, lines: Vec::new() })
    }
}

/// What the driver and the key came to, in the words of a log line. Pure.
fn holds_words(holds: &ForeignHolds) -> String {
    match holds {
        ForeignHolds::Factory => "it reports the firmware image's factory values".to_owned(),
        ForeignHolds::Held(why) | ForeignHolds::NotChecked(why) | ForeignHolds::Unread(why) => {
            why.clone()
        }
    }
}

#[cfg(test)]
#[path = "tests_override_foreign_reload.rs"]
mod tests_reload;

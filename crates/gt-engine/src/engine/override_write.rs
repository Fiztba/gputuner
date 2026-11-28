//! Writing the power-ceiling override: [`Engine::apply_override`]. **The
//! only call of the engine that creates values in the registry**, through
//! the GPU's backend ([`gt_core::GpuBackend::write_override_values`]), and
//! only after the override journal has been written and flushed. Removal,
//! and the settling of a journal whose values somebody else removed, are in
//! `override_remove`.

use std::path::Path;

use gt_core::{
    GpuBackend, GpuId, OverrideRequest, OverrideState, OverrideStatus, OverrideValue,
};
use gt_platform::secure_dir::Trust;

use super::{unix_now, Engine, EngineGpu};
use crate::ceiling::journal::{self, Closing, JournalIdentity, JournalStatus, OverrideJournal};
use crate::ceiling::plan::{self, PlanError};
use crate::ceiling::OverrideError;

/// The values of `values` as text for a sentence: each name with its
/// bytes, or that there is none. Pure.
pub(super) fn values_text(values: &[OverrideValue]) -> String {
    if values.is_empty() {
        return "no override value".to_owned();
    }
    let each: Vec<String> =
        values.iter().map(|value| format!("{} = {}", value.name, value.data_hex)).collect();
    each.join(", ")
}

/// Whether `key` holds exactly `values`, byte for byte, and no other
/// value. Pure.
pub(super) fn holds_exactly(key: &[OverrideValue], values: &[OverrideValue]) -> bool {
    let has = |wanted: &OverrideValue| {
        let same = |v: &OverrideValue| {
            v.name == wanted.name && journal::same_bytes(&v.data_hex, &wanted.data_hex)
        };
        key.iter().any(same)
    };
    key.len() == values.len() && values.iter().all(has)
}

impl Engine {
    /// The GPU `gpu`, or the error that says there is none.
    /// The GPU `gpu`, or the error that says there is none. For the calls
    /// that write the registry or the journal (apply, removal, keep and the
    /// removal of another tool's values): refused with
    /// [`OverrideError::AdapterRestarting`] once the engine has closed its
    /// hardware.
    pub(super) fn override_gpu(&self, gpu: &GpuId) -> Result<&EngineGpu, OverrideError> {
        let found = self.ceiling_gpu(gpu).map_err(|_| OverrideError::UnknownGpu(gpu.clone()))?;
        if self.is_closed() {
            return Err(OverrideError::AdapterRestarting);
        }
        Ok(found)
    }

    /// The data folder the override journal is kept in, or why there is
    /// none this engine may write.
    pub(super) fn override_home(&self) -> Result<(&Path, &Trust), OverrideError> {
        self.tuning_home()
            .writable()
            .ok_or_else(|| OverrideError::NoJournal(self.memory_reason.to_owned()))
    }

    /// Writes an override to the GPU's driver key. **Writes the registry.**
    /// `who` is the client's account, for the journal and the log, as
    /// `apply` takes it. One apply or removal of an override runs at a time.
    ///
    /// 1. A request that is neither the proof nor ceilings is refused
    ///    before anything is read ([`OverrideError::Invalid`]). While a
    ///    journal whose values somebody else removed or changed in part still
    ///    has values of its own in the key, byte for byte as written, it is
    ///    [`OverrideError::AlreadyWritten`]: `remove_override` deletes them
    ///    first. With nothing of it left as written, the journal is first
    ///    closed as `removed_externally` (when the engine may write its
    ///    folder).
    ///    While the status is `unknown` it is refused here
    ///    ([`OverrideError::StateUnknown`]): without a journal that can be
    ///    read, the plan could not tell the app's own values from anybody
    ///    else's.
    /// 2. The plan, fresh ([`Engine::plan_override`]'s rules): a request
    ///    that cannot be worked out is refused here.
    /// 3. The status must be `none` or one of a closed journal
    ///    (`ineffective`, `unexpected`, `removed_at_start`,
    ///    `identity_changed`, `removed_in_safe_mode`), whatever the plan found. While the proof or
    ///    any override is `written`, `on_trial` or `kept` it is
    ///    [`OverrideError::AlreadyWritten`] ("remove it first"), while
    ///    `removal_pending` [`OverrideError::RestartNeeded`]. So a ceiling
    ///    takes the proof's place only after the proof was removed and
    ///    Windows restarted.
    /// 4. Anything in the plan's way refuses the apply
    ///    ([`OverrideError::Blocked`]): the error names every blocker, and
    ///    its kind is that of the first. A ceiling needs a proof that passed
    ///    on this GPU model, firmware version and driver (`proof_needed`)
    ///    and "allow unvalidated overrides" switched on
    ///    (`unvalidated_not_allowed`), both read now; a proof that failed
    ///    refuses every request (`proof_failed`).
    /// 5. An engine without a data folder it may write (direct mode)
    ///    refuses: it could keep no journal ([`OverrideError::NoJournal`]).
    /// 6. The power policies are read for the journal's snapshot; without
    ///    them nothing is written ([`OverrideError::NoSnapshot`]).
    /// 7. Journal first: the GPU's identity, whether it is the proof, the
    ///    request, the exact names and bytes about to be written, what was
    ///    in the key, the factory value of every field touched, the
    ///    snapshot of every power policy and of the platform controller, the
    ///    run of Windows, the time and `who`, with the status `written`. It
    ///    is written and flushed; if that fails nothing is written
    ///    ([`OverrideError::NotSaved`]).
    /// 8. The backend writes the values, and the key is read back: it must
    ///    hold exactly the values planned, byte for byte, and no other. If
    ///    the write fails or the read-back differs, the names that were to
    ///    be written are deleted, the key is read again, and the error
    ///    ([`OverrideError::ReadbackMismatch`]) says what was written, what
    ///    was read and what is in the key now. The journal is then closed
    ///    with what happened, unless a value it names is still in the key
    ///    byte for byte: it then stays open, so that the value is the app's
    ///    own and can be removed.
    /// 9. The answer is the state, as [`Engine::override_state`] gives it.
    ///
    /// Whenever the override's state is not what it was before the call,
    /// the `override` event goes to the engine's listeners with the state
    /// afterwards, also when the apply failed after it had changed
    /// something.
    pub fn apply_override(
        &self,
        gpu: &GpuId,
        request: &OverrideRequest,
        who: &str,
    ) -> Result<OverrideState, OverrideError> {
        let found = self.override_gpu(gpu)?;
        request.check_shape().map_err(|error| OverrideError::Invalid(error.to_string()))?;
        let _one = journal::lock();
        let view = self.override_view(found);
        let before = view.state.clone();
        let mut touched = false;
        let applied = self.apply_locked(found, request, who, view, &mut touched);
        match &applied {
            Ok(state) => self.tell_override(Some(&before), state),
            Err(_) if touched => {
                self.override_after(found, &before);
            }
            Err(_) => {}
        }
        applied
    }

    /// The apply, with the journal's lock held, from `view`, read under it.
    /// `touched` is set once the journal or the key may have changed.
    fn apply_locked(
        &self,
        found: &EngineGpu,
        request: &OverrideRequest,
        who: &str,
        mut view: super::ceiling::OverrideView,
        touched: &mut bool,
    ) -> Result<OverrideState, OverrideError> {
        let gpu = &found.identity.id;
        if view.state.status == OverrideStatus::RemovedExternally {
            // Values of it still as GPUTuner wrote them are its own: they are
            // removed first, as any override of GPUTuner's in the key is.
            let key = view.key.as_deref().unwrap_or_default();
            if view.journal.as_ref().is_some_and(|entry| entry.own_left_in(key)) {
                return Err(OverrideError::AlreadyWritten);
            }
            if let Ok((dir, trust)) = self.override_home() {
                self.close_removed_externally(dir, trust, &view, who)?;
                *touched = true;
                view = self.override_view(found);
            }
        }
        // Without a journal that can be read, the plan could not tell the
        // app's own values from anybody else's: refused before it is made.
        if view.state.status == OverrideStatus::Unknown {
            return Err(OverrideError::StateUnknown(view.unknown.unwrap_or_default()));
        }
        let gates = self.plan_gates(gpu);
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let encode =
            |map: &_, changes: &[(u32, u32)]| backend.encode_override_values(gpu, map, changes);
        let (plan, encoded) =
            plan::plan_encoded(&view.state, request, gates, encode).map_err(from_plan)?;
        // Only from `none` or a closed journal, before anything the plan
        // finds: a ceiling in place of the proof needs the proof removed and
        // Windows restarted, whatever else stands in the way.
        match view.state.status {
            OverrideStatus::Written | OverrideStatus::OnTrial | OverrideStatus::Kept => {
                return Err(OverrideError::AlreadyWritten)
            }
            OverrideStatus::RemovalPending => return Err(OverrideError::RestartNeeded),
            OverrideStatus::None
            | OverrideStatus::Ineffective
            | OverrideStatus::Unexpected
            | OverrideStatus::RemovedAtStart
            | OverrideStatus::IdentityChanged
            | OverrideStatus::ReloadFailed
            | OverrideStatus::RemovedInSafeMode
            | OverrideStatus::RemovedExternally
            | OverrideStatus::Unknown => {}
        }
        if let Some(blocked) = OverrideError::blocked(&plan.blockers) {
            return Err(blocked);
        }
        let (dir, trust) = self.override_home()?;
        let (Some(map), false) = (view.state.map.as_ref(), encoded.is_empty()) else {
            return Err(OverrideError::Invalid("the plan holds no value to write".to_owned()));
        };
        let power = backend.read_power(gpu);
        if power.value.policies.is_empty() {
            let errors: Vec<String> = power.errors.iter().map(ToString::to_string).collect();
            let why = if errors.is_empty() {
                "the driver reported none".to_owned()
            } else {
                errors.join("; ")
            };
            return Err(OverrideError::NoSnapshot(why));
        }
        let identity = self.identity(gpu).unwrap_or_else(|| found.identity.clone());
        let entry = OverrideJournal {
            gpu: gpu.clone(),
            identity: JournalIdentity {
                pci: identity.pci,
                firmware_version: map.firmware_version.clone(),
                vbios_version: identity.vbios_version,
                driver_version: identity.driver.version,
            },
            proof: request.proof,
            request: request.clone(),
            factory: plan.values.iter().map(|value| value.touches).collect(),
            written: plan.values,
            key_before: view.key.clone().unwrap_or_default(),
            policies: power.value.policies,
            platform: power.value.platform,
            boot_session: (self.boot_session)(),
            written_at_unix_s: unix_now(),
            who: who.to_owned(),
            status: JournalStatus::Written,
            first_run: None,
            check: None,
            owed: None,
            deleted_after_load: None,
            kept: None,
            reload: None,
            // The image the plan's map was built from: the proof's outcome
            // is recorded for it alone.
            image_sha256: view.state.image.as_ref().map(|image| image.sha256.clone()),
        };
        journal::save(dir, trust, &entry).map_err(|error| {
            OverrideError::NotSaved(format!(
                "nothing was written, because the override journal could not be saved: {error}"
            ))
        })?;
        *touched = true;
        let wrote = backend.write_override_values(gpu, &encoded);
        let after = backend.read_override_values(gpu);
        let problem = match (&wrote, &after) {
            (Err(error), _) => Some(format!("the driver key could not be written ({error})")),
            (Ok(()), Err(error)) => {
                Some(format!("the driver key could not be read back ({error})"))
            }
            (Ok(()), Ok(after)) if !holds_exactly(after, &encoded) => {
                Some("the driver key did not read back as it was written".to_owned())
            }
            (Ok(()), Ok(_)) => None,
        };
        if let Some(problem) = problem {
            return Err(self.undo_write(dir, trust, found, entry, &encoded, &after, &problem));
        }
        Ok(self.override_view(found).state)
    }

    /// After a write that failed or did not read back: deletes the names
    /// that were to be written, reads the key again, closes the journal
    /// with what happened (or keeps it open while a value it names is
    /// still in the key byte for byte), and returns the error that says all
    /// of it. **Writes the registry.**
    #[allow(clippy::too_many_arguments)]
    fn undo_write(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        mut entry: OverrideJournal,
        encoded: &[OverrideValue],
        after: &Result<Vec<OverrideValue>, gt_core::GpuError>,
        problem: &str,
    ) -> OverrideError {
        let gpu = &found.identity.id;
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let names: Vec<String> = encoded.iter().map(|value| value.name.clone()).collect();
        let deleted = backend.delete_override_values(gpu, &names);
        let now = backend.read_override_values(gpu);
        let after_text = match after {
            Ok(after) => values_text(after),
            Err(error) => format!("nothing that could be read ({error})"),
        };
        let mut text = format!(
            "the override was not written as planned: {problem}. What was to be written: {}. What \
             the key held afterwards: {after_text}",
            values_text(encoded)
        );
        let remains = match &now {
            Ok(now) => now.iter().any(|value| entry.wrote(&value.name, &value.data_hex)),
            Err(_) => true,
        };
        match (&deleted, &now) {
            (Ok(()), Ok(now)) if !remains => text.push_str(&format!(
                ". The values that were to be written were deleted again; the key now holds {}",
                values_text(now)
            )),
            (Ok(()), Ok(now)) => text.push_str(&format!(
                ". Deleting the values again did not take; the key now holds {}",
                values_text(now)
            )),
            (Err(error), Ok(now)) => text.push_str(&format!(
                ". Deleting the values again failed ({error}); the key now holds {}",
                values_text(now)
            )),
            (_, Err(error)) => text.push_str(&format!(
                ". The values that were to be written were deleted again{}, and the key could not \
                 be read afterwards ({error})",
                deleted.as_ref().err().map_or_else(String::new, |e| format!(" (which failed: {e})"))
            )),
        }
        if remains {
            text.push_str(
                ". The override journal still names the values, so that they can be removed",
            );
        } else {
            entry.status = JournalStatus::Closed {
                closed_at_unix_s: unix_now(),
                how: Closing::NotWritten,
                detail: text.clone(),
            };
        }
        if let Err(error) = journal::save(dir, trust, &entry) {
            text.push_str(&format!("; the override journal could not be updated: {error}"));
        }
        OverrideError::ReadbackMismatch(text)
    }
}

/// The override error for a request that could not be planned. Pure.
fn from_plan(error: PlanError) -> OverrideError {
    match error {
        PlanError::UnknownGpu(gpu) => OverrideError::UnknownGpu(gpu),
        PlanError::Invalid(why) => OverrideError::Invalid(why),
        PlanError::OutOfRange(why) => OverrideError::OutOfRange(why),
    }
}

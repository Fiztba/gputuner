//! Keeping an override that is on trial: [`Engine::keep_override`]. It
//! writes the override journal and nothing else: nothing is written to the
//! registry or to hardware.

use gt_core::{GpuId, OverrideState, OverrideStatus};

use super::{unix_now, Engine};
use crate::ceiling::journal::{self, KeptBy};
use crate::ceiling::OverrideError;

/// Why the proof is never kept.
pub const PROOF_NOT_KEPT: &str = "the proof is not kept: it has done its work; remove it";

/// Why nothing is kept in `status`, for every status but `on_trial` and
/// `unknown`; `restart_needed` says, for `written`, whether this is still
/// the run of Windows the values were written in. Pure.
fn not_kept(status: OverrideStatus, restart_needed: bool) -> String {
    let closed = |how: &str| {
        format!(
            "the override was closed as {how} and its values were deleted, so there is nothing to \
             keep"
        )
    };
    match status {
        OverrideStatus::None => "there is no override of GPUTuner on this GPU to keep".to_owned(),
        OverrideStatus::Written if restart_needed => "the override is not on trial yet: it takes \
            effect when the driver loads again (a reload of the driver on request, or the next \
            restart of Windows), and can be kept once the check after the driver loaded it has \
            passed"
            .to_owned(),
        OverrideStatus::Written => "the override is not on trial yet: the check after the driver \
            loaded it has not passed; it can be kept once it has"
            .to_owned(),
        OverrideStatus::Kept => "the override is kept already".to_owned(),
        OverrideStatus::RemovalPending => {
            "GPUTuner removed its override from this GPU's driver key, so there is nothing to keep"
                .to_owned()
        }
        OverrideStatus::RemovedExternally => "the values GPUTuner wrote are no longer in the \
            GPU's driver key as it wrote them, so there is nothing to keep"
            .to_owned(),
        OverrideStatus::Ineffective => closed("ineffective"),
        OverrideStatus::Unexpected => closed("unexpected"),
        OverrideStatus::RemovedAtStart => closed("removed at start"),
        OverrideStatus::IdentityChanged => closed("identity changed"),
        OverrideStatus::ReloadFailed => closed("reload failed"),
        OverrideStatus::RemovedInSafeMode => closed("removed in Safe Mode"),
        // The caller answers these two itself.
        OverrideStatus::OnTrial | OverrideStatus::Unknown => String::new(),
    }
}

impl Engine {
    /// Keeps the override on `gpu` that is on trial: it becomes `kept`.
    /// Writes the override journal and nothing else. `who` is the client's
    /// account, recorded in the journal with the time. One apply, removal
    /// or keep of an override runs at a time.
    ///
    /// - `on_trial`, and not the proof: the journal records who kept it and
    ///   when ([`KeptBy`]), and the answer is the state, which says `kept`.
    ///   A kept override stays when, at a later start, the GPU is missing
    ///   or its backend is degraded; one that is not kept is removed then.
    /// - The proof is never kept ([`PROOF_NOT_KEPT`]).
    /// - Every other status is refused with [`OverrideError::NotKept`] and
    ///   a sentence that says why; `unknown` with
    ///   [`OverrideError::StateUnknown`].
    /// - An engine without a data folder it may write refuses
    ///   ([`OverrideError::NoJournal`]); a journal that cannot be saved is
    ///   [`OverrideError::NotSaved`], and nothing is kept.
    ///
    /// Once it is kept, the `override` event goes to the engine's listeners
    /// with the state afterwards.
    pub fn keep_override(&self, gpu: &GpuId, who: &str) -> Result<OverrideState, OverrideError> {
        let found = self.override_gpu(gpu)?;
        let _one = journal::lock();
        let view = self.override_view(found);
        let status = view.state.status;
        let proof = view.journal.as_ref().is_some_and(|journal| journal.proof);
        match status {
            OverrideStatus::Unknown => {
                return Err(OverrideError::StateUnknown(view.unknown.unwrap_or_default()))
            }
            OverrideStatus::Written | OverrideStatus::OnTrial if proof => {
                return Err(OverrideError::NotKept(PROOF_NOT_KEPT.to_owned()))
            }
            OverrideStatus::OnTrial => {}
            other => {
                let restart = view.state.own.as_ref().is_some_and(|own| own.restart_needed);
                return Err(OverrideError::NotKept(not_kept(other, restart)));
            }
        }
        let (dir, trust) = self.override_home()?;
        let Some(mut entry) = view.journal else {
            return Err(OverrideError::StateUnknown("the override journal is gone".to_owned()));
        };
        entry.kept = Some(KeptBy { at_unix_s: unix_now(), by: who.to_owned() });
        journal::save(dir, trust, &entry).map_err(|error| {
            OverrideError::NotSaved(format!(
                "the override was not kept, because the override journal could not be saved: \
                 {error}"
            ))
        })?;
        Ok(self.override_after(found, &view.state))
    }
}

//! Why an override was not written or not removed. Each variant's text is
//! the sentence for the client; the service gives each one a wire code
//! (`gt-service`'s `override_failure`).

use gt_core::{GpuId, PlanBlocker, PlanBlockerId};

/// Why [`crate::Engine::apply_override`], [`crate::Engine::remove_override`],
/// [`crate::Engine::keep_override`] or
/// [`crate::Engine::remove_foreign_override`] did not do what was asked.
/// Unless the
/// text says otherwise, nothing was written to the registry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OverrideError {
    /// There is no GPU with this id. A mistake in the request.
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(GpuId),
    /// The request cannot be worked out on this GPU: its shape, a policy
    /// the map does not hold, no room for a proof, or a backend that could
    /// not encode the values. A mistake in the request.
    #[error("{0}")]
    Invalid(String),
    /// A ceiling is not one that can be written: not above the factory
    /// maximum, or not on the step of its unit.
    #[error("{0}")]
    OutOfRange(String),
    /// Something in the plan stands in the way. `first` is the first
    /// blocker, which gives the error its kind; the text names them all.
    #[error("the override was not written: {text}")]
    Blocked {
        /// The first blocker.
        first: PlanBlockerId,
        /// Every blocker's sentence, in order, joined by semicolons.
        text: String,
    },
    /// This app's override is already in the key.
    #[error(
        "an override of GPUTuner is already written to this GPU's driver key; remove it first"
    )]
    AlreadyWritten,
    /// This app deleted its values after the driver may have loaded them: it
    /// may still hold them until it loads again.
    #[error(
        "GPUTuner removed its override from this GPU's driver key, and the driver may still hold \
         it until it loads again; a reload of the driver or a restart of Windows is needed first"
    )]
    RestartNeeded,
    /// What this app has written is not known: the override journal cannot
    /// be read, or the key cannot be read beside a journal that says the
    /// values are there.
    #[error(
        "what GPUTuner has written to this GPU's driver key is not known, so nothing is written \
         or deleted until that is sorted out: {0}"
    )]
    StateUnknown(String),
    /// The engine has no data folder it may write, so it could keep no
    /// journal (direct mode).
    #[error(
        "an override cannot be written or removed here: {0}. It needs the installed service, or \
         a foreground run of it with administrator rights"
    )]
    NoJournal(String),
    /// The journal could not be saved. The text says whether anything was
    /// written to the registry before.
    #[error("{0}")]
    NotSaved(String),
    /// The power policies could not be read for the journal's snapshot.
    #[error(
        "nothing was written, because the power policies could not be read for the override \
         journal: {0}"
    )]
    NoSnapshot(String),
    /// The key could not be read just before the deletion.
    #[error("nothing was deleted, because the GPU's driver key could not be read: {0}")]
    KeyUnreadable(String),
    /// The write or the deletion failed, or the key did not read back as
    /// it should. The text says what was written, what was read, and what
    /// was done about it.
    #[error("{0}")]
    ReadbackMismatch(String),
    /// [`crate::Engine::keep_override`] kept nothing: the override is not
    /// on trial, or it is the proof. The text says why. Nothing was
    /// written.
    #[error("{0}")]
    NotKept(String),
    /// [`crate::Engine::remove_override`] deleted nothing: a limit above
    /// the factory maximum is applied, and putting it back first failed, or
    /// whether one is applied is not known because the tuning journal
    /// cannot be read. The text says which.
    #[error("{0}")]
    NotPutBack(String),
    /// [`crate::Engine::remove_foreign_override`] deleted nothing: the
    /// engine cannot reach the display class key, the GPU's adapter cannot
    /// be found there or told apart from another, or the values could not
    /// be saved to a file first. The text says which.
    #[error("{0}")]
    NotRemoved(String),
    /// The engine has closed its hardware, because Windows is restarting
    /// the graphics adapter: a "not now". Nothing was read or written.
    #[error("{}", crate::ADAPTER_RESTARTING)]
    AdapterRestarting,
    /// [`crate::Engine::begin_reload`]: the override on the GPU is neither
    /// `written` nor `removal_pending`, so a reload would load or unload
    /// nothing. The text says what it is. Nothing was changed.
    #[error("{0}")]
    NothingToReload(String),
    /// [`crate::Engine::begin_reload`]: a reload this app began on the GPU
    /// is still under way. Nothing was changed.
    #[error("{0}")]
    ReloadUnderWay(String),
    /// [`crate::Engine::begin_reload`]: the GPU is not the one the override
    /// journal names (another firmware version or model). Nothing was
    /// changed.
    #[error("{0}")]
    NotTheJournalsGpu(String),
    /// [`crate::Engine::begin_reload`]: not exactly one NVIDIA GPU answers,
    /// or the one that does is not this one. Nothing was changed.
    #[error("{0}")]
    NotOneNvidiaGpu(String),
    /// [`crate::Engine::begin_reload`]: the GPU's display adapter is not
    /// found among the present ones. Nothing was changed.
    #[error("{0}")]
    AdapterNotFound(String),
    /// A reload: a backend did not close within the limit, so no restart
    /// was made and the record of the reload was taken back.
    #[error("{0}")]
    NotClosed(String),
    /// A reload: Windows could not be asked to restart the display adapter,
    /// or refused; nothing was restarted, and the record of the reload was
    /// taken back.
    #[error("{0}")]
    RestartFailed(String),
}

impl OverrideError {
    /// The error for a plan that cannot be applied: its kind is that of the
    /// first blocker, and its text names every one. `None` when nothing
    /// stands in the way. Pure.
    pub fn blocked(blockers: &[PlanBlocker]) -> Option<Self> {
        let first = blockers.first()?.id;
        let texts: Vec<&str> = blockers.iter().map(|blocker| blocker.text.as_str()).collect();
        Some(Self::Blocked { first, text: texts.join("; ") })
    }
}

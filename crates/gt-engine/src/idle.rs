//! Leaving an idle GPU alone ("The idle GPU" in `docs/ARCHITECTURE.md`).
//!
//! The engine asks a backend about a GPU on its own, without a client's
//! request, only while that GPU is awake. Whether it is, is worked out anew
//! in every pass of the sampler from two kinds of knowledge:
//!
//! - what Windows says of the GPU without asking the device, through the
//!   seam [`WindowsGpuFacts`] that the service gives the engine
//!   ([`crate::Engine::use_windows_facts`]): whether its device is on,
//!   whether its engines are in use, whether a display is attached. An
//!   engine that was given none knows nothing, and every GPU stays awake,
//!   as before (the command line's direct mode, and every test that does
//!   not ask for it);
//! - what the engine alone knows: for how long the GPU has been unused,
//!   and whether it is watched, that is, whether this app has work on it
//!   that must not be left ([`keeps_awake`]).
//!
//! The rule itself is [`gt_core::idle::gpu_state`]; [`gate`] holds the
//! newest state of each GPU, which the sampler and every other periodic
//! look at a GPU ask before they call its backend, and the log's lines
//! about each change.

use std::path::PathBuf;
use std::sync::Arc;

use gt_core::idle::KeepsAwake;
use gt_core::{GpuId, GpuIdentity, GpuState, TuningStatus};

use crate::ceiling::journal::{self, JournalStatus, OverrideJournal};
use crate::settings_store::Trust;
use crate::tuning::Tuning;

pub(crate) mod gate;
pub mod platform;
pub(crate) use gate::Gate;

/// What Windows says of one GPU in one pass, without asking the device or
/// a vendor library. `None` is "cannot be told", which the rule takes for
/// the answer that changes nothing: on, in use, a display attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowsSays {
    /// Whether the GPU's device is on (D0), by the configuration manager's
    /// record of its most recent power state.
    pub device_on: Option<bool>,
    /// Whether any of its engines was at [`gt_core::idle::IN_USE_PERCENT`]
    /// or more in the last interval, by Windows' own counters.
    pub in_use: Option<bool>,
    /// Whether a display is attached to it.
    pub has_display: Option<bool>,
}

/// The seam through which the engine learns what Windows says of its GPUs.
/// The service gives the engine the real one; tests give a fake.
///
/// It is asked once per pass of the sampler, for every GPU at once, and it
/// must never ask a vendor library or the device itself: that is what it
/// is for. It answers quickly; a pass waits for it.
pub trait WindowsGpuFacts: Send + Sync {
    /// One answer for each GPU of `gpus`, in the same order. An answer
    /// missing at the end counts as "cannot be told".
    fn read(&self, gpus: &[GpuIdentity]) -> Vec<WindowsSays>;
}

/// Whether the service has work of its own on a GPU that must not be
/// left. Asked by the gate only for a GPU that would otherwise be left
/// alone, so it may read a file.
pub(crate) trait Watch: Send + Sync {
    /// What keeps `gpu` awake, if anything does.
    fn watched(&self, gpu: &GpuId) -> Option<KeepsAwake>;
}

/// What the engine knows of its own work on a GPU, for [`keeps_awake`].
pub(crate) struct Reasons<'a> {
    /// A start-up apply on the GPU is still being settled.
    pub start_up: bool,
    /// A tuning of this app's is applied to it, or what is applied is not
    /// known (the journal cannot be read, or an entry could not be looked
    /// at): that counts as applied.
    pub applied: bool,
    /// Whether an override of this app's is in its driver key, by the
    /// override journal alone; asked last, as it reads a file.
    pub override_in_key: &'a dyn Fn() -> bool,
    /// A calibration is under way.
    pub calibration: bool,
    /// The adapter power budget is switched on.
    pub budget: bool,
}

/// The first of the reasons that holds, in this order: a start-up apply
/// being settled (the most particular case of an applied tuning), an
/// applied tuning, an override in the key, a calibration under way, the
/// budget switched on. `None` when none holds. Pure but for the one call
/// it makes.
pub(crate) fn keeps_awake(reasons: &Reasons<'_>) -> Option<KeepsAwake> {
    if reasons.start_up {
        Some(KeepsAwake::StartUpApply)
    } else if reasons.applied {
        Some(KeepsAwake::Applied)
    } else if (reasons.override_in_key)() {
        Some(KeepsAwake::Override)
    } else if reasons.calibration {
        Some(KeepsAwake::Calibration)
    } else if reasons.budget {
        Some(KeepsAwake::Budget)
    } else {
        None
    }
}

/// Whether an override journal says that something of this app's may be
/// in the GPU's driver key: its values are meant to be there (`written`,
/// which `on_trial` and `kept` are as well), or were deleted while the
/// driver may still hold them (`removal_pending`), or a deletion is owed,
/// or a reload is under way. Only a journal closed with nothing owed lets
/// the GPU go. Pure.
pub(crate) fn journal_keeps_awake(journal: &OverrideJournal) -> bool {
    !matches!(journal.status, JournalStatus::Closed { .. })
        || journal.owed.is_some()
        || journal.reload_under_way().is_some()
}

/// The engine's [`Watch`]: its tuning state (what is applied, the start-up
/// applies, the budget and its calibration) from memory, and the override
/// journal of the GPU from its data folder.
pub(crate) struct EngineWatch {
    tuning: Arc<Tuning>,
    store: Option<(PathBuf, Trust)>,
}

impl EngineWatch {
    pub(crate) fn new(tuning: Arc<Tuning>, store: Option<(PathBuf, Trust)>) -> Self {
        Self { tuning, store }
    }

    /// Whether the override journal of `gpu` keeps it awake. A journal
    /// that cannot be read does: what this app wrote is then not known.
    /// No folder, no journal. Reads the journal file, never the registry
    /// or the backend.
    fn override_in_key(&self, gpu: &GpuId) -> bool {
        let Some((dir, trust)) = &self.store else { return false };
        match journal::load(dir, trust, gpu) {
            Ok(None) => false,
            Ok(Some(journal)) => journal_keeps_awake(&journal),
            Err(_) => true,
        }
    }
}

impl Watch for EngineWatch {
    fn watched(&self, gpu: &GpuId) -> Option<KeepsAwake> {
        let tuning = &self.tuning;
        keeps_awake(&Reasons {
            start_up: tuning.start_up.has(gpu),
            applied: tuning.state(gpu).status != TuningStatus::None,
            override_in_key: &|| self.override_in_key(gpu),
            calibration: tuning.budget.under_way(),
            budget: tuning.budget.enabled(),
        })
    }
}

/// What keeps a GPU awake, in the words of the log, with what lets it go.
pub fn kept_words(why: KeepsAwake) -> (&'static str, &'static str) {
    match why {
        KeepsAwake::Applied => (
            "a tuning of GPUTuner's that is applied to it",
            "putting the tuning back lets it rest",
        ),
        KeepsAwake::Override => (
            "an override of GPUTuner's in its driver key",
            "removing the override lets it rest",
        ),
        KeepsAwake::StartUpApply => (
            "a start-up apply on it that is still being settled",
            "it may rest once the start-up apply is settled",
        ),
        KeepsAwake::Budget => (
            "the adapter power budget, which is switched on",
            "switching the budget off lets it rest",
        ),
        KeepsAwake::Calibration => (
            "a calibration that is under way",
            "it may rest once the calibration has ended",
        ),
    }
}

/// What Windows said, in the words of the log: "Windows says its device is
/// on, its engines have been unused for 10 s, and no display is attached".
/// `unused_for_s` is the count the engine keeps. Pure.
pub fn says_words(says: &WindowsSays, unused_for_s: u32) -> String {
    let device = match says.device_on {
        Some(true) => "its device is on".to_owned(),
        Some(false) => "its device is off".to_owned(),
        None => "its device's power state cannot be read".to_owned(),
    };
    let used = match says.in_use {
        Some(true) => "its engines are in use".to_owned(),
        Some(false) => format!("its engines have been unused for {unused_for_s} s"),
        None => "its engines' use cannot be read".to_owned(),
    };
    let display = match says.has_display {
        Some(true) => "a display is attached",
        Some(false) => "no display is attached",
        None => "whether a display is attached cannot be told",
    };
    format!("Windows says {device}, {used}, and {display}")
}

/// The log's line about a GPU whose state is now `state`, kept awake by
/// `kept` where something of this app's does so; `changes` is how many
/// times its state changed since the line before about it (1 for a line
/// written as the change happens). Pure.
pub fn change_line(
    gpu: &GpuId,
    state: GpuState,
    kept: Option<KeepsAwake>,
    says: &WindowsSays,
    unused_for_s: u32,
    changes: u32,
) -> String {
    let said = says_words(says, unused_for_s);
    let mut line = match (state, kept) {
        (GpuState::PoweredDown, _) => format!(
            "idle GPU: GPU {gpu} is switched off ({said}): nothing asks its vendor's libraries \
             about it until it is on and in use again"
        ),
        (GpuState::Resting, _) => format!(
            "idle GPU: GPU {gpu} rests ({said}): it is not sampled, so that Windows can switch it \
             off, until it is in use again"
        ),
        (GpuState::Awake, Some(why)) => {
            let (what, let_go) = kept_words(why);
            format!(
                "idle GPU: GPU {gpu} is kept awake by {what} ({said}): it is sampled and watched \
                 as before; {let_go}"
            )
        }
        (GpuState::Awake, None) => {
            format!("idle GPU: GPU {gpu} is awake ({said}): it is sampled as before")
        }
    };
    if changes > 1 {
        line.push_str(&format!(
            " (its state changed {changes} times since the line before about it, which the log \
             holds back for {} s)",
            gate::QUIET_MS / 1_000
        ));
    }
    line
}

#[cfg(test)]
mod tests;

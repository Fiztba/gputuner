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
//!   that must not be left ([`keeps_awake`]). What is applied and has
//!   settled may be left ([`EngineWatch`]).
//!
//! The rule itself is [`gt_core::idle::gpu_state`]; [`gate`] holds the
//! newest state of each GPU, which the sampler and every other periodic
//! look at a GPU ask before they call its backend, and the log's lines
//! about each change.

use std::path::PathBuf;
use std::sync::Arc;

use gt_core::idle::KeepsAwake;
use gt_core::{FanSetting, GpuId, GpuIdentity, GpuState, TuningStatus};

use crate::ceiling::journal::{self, OverrideJournal};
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
    /// What keeps `gpu` awake, if anything does. `device_on` is what Windows
    /// says of its device.
    fn watched(&self, gpu: &GpuId, device_on: Option<bool>) -> Option<KeepsAwake>;

    /// `gpu` was left alone and is awake again from this pass on.
    fn woke(&self, _gpu: &GpuId) {}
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
    /// A calibration or a test is under way.
    pub calibration: bool,
}

/// The first of the reasons that holds, in this order: a start-up apply
/// being settled (the most particular case of an applied tuning), an
/// applied tuning, an override in the key, a calibration under way. `None`
/// when none holds. Pure but for the one call it makes. (The adapter budget
/// was one until 2026-12-22: its guard goes by the battery and asks nothing
/// of a GPU. `KeepsAwake::Budget` is what an older service may still say.)
pub(crate) fn keeps_awake(reasons: &Reasons<'_>) -> Option<KeepsAwake> {
    if reasons.start_up {
        Some(KeepsAwake::StartUpApply)
    } else if reasons.applied {
        Some(KeepsAwake::Applied)
    } else if (reasons.override_in_key)() {
        Some(KeepsAwake::Override)
    } else if reasons.calibration {
        Some(KeepsAwake::Calibration)
    } else {
        None
    }
}

/// Whether an override journal says that all is done that asks the GPU: the
/// values are in the key and the check of them has passed, or they are
/// removed, with nothing owed and no reload under way. Pure.
pub(crate) fn journal_at_rest(journal: &OverrideJournal) -> bool {
    (journal.on_trial() || !journal.is_written())
        && journal.owed.is_none()
        && journal.reload_under_way().is_none()
}

/// The engine's [`Watch`]: its tuning state (what is applied, the start-up
/// applies, the budget and its calibration) from memory, and the override
/// journal of the GPU from its data folder.
///
/// What is applied and an override that has been checked may be left ("The
/// GPU's sleep" in the contract): the settings stay with the driver, and the
/// watch looks at them when the GPU is in use again. What is still being
/// settled is not left: an automatic apply inside its two minutes, a change
/// of the supply that the profiles have yet to follow (unless the GPU is off
/// already: it is not woken for it), an override before its check, a test.
/// Nor is a fan setting this app has to watch.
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
            Ok(Some(journal)) => {
                !journal_at_rest(&journal) || self.tuning.overrides.waits_for(gpu)
            }
            Err(_) => true,
        }
    }

    /// Whether what is applied to `gpu` keeps it awake.
    fn applied(&self, gpu: &GpuId) -> bool {
        let state = self.tuning.state(gpu);
        match state.status {
            TuningStatus::None => false,
            TuningStatus::Applied => state
                .applied
                .is_none_or(|values| values.fans.is_some_and(|fans| fans != FanSetting::Automatic)),
            TuningStatus::Unknown => true,
        }
    }
}

impl Watch for EngineWatch {
    fn watched(&self, gpu: &GpuId, device_on: Option<bool>) -> Option<KeepsAwake> {
        let tuning = &self.tuning;
        let to_follow = device_on != Some(false)
            && (tuning.sharing.just_changed(tuning.awake_ms()) || tuning.switching.owes(gpu));
        keeps_awake(&Reasons {
            start_up: tuning.start_up.has(gpu) || to_follow,
            applied: self.applied(gpu),
            override_in_key: &|| self.override_in_key(gpu),
            calibration: tuning.budget.under_way()
                || tuning.validation.under_way()
                || tuning.search.under_way(),
        })
    }

    fn woke(&self, gpu: &GpuId) {
        self.tuning.sharing.woke(gpu, self.tuning.awake_ms());
    }
}

/// What keeps a GPU awake, in the words of the log, with what lets it go.
pub fn kept_words(why: KeepsAwake) -> (&'static str, &'static str) {
    match why {
        KeepsAwake::Applied => (
            "a tuning of GPUTuner's on it that has to be watched",
            "putting the tuning back lets it rest",
        ),
        KeepsAwake::Override => (
            "an override of GPUTuner's in its driver key that is still being checked",
            "it may rest once the check has passed",
        ),
        KeepsAwake::StartUpApply => (
            "an automatic apply on it that is still being settled",
            "it may rest once that apply is settled",
        ),
        KeepsAwake::Budget => (
            "the adapter power budget, which is switched on",
            "switching the budget off lets it rest",
        ),
        KeepsAwake::Calibration => (
            "a calibration or a test that is under way",
            "it may rest once that has ended",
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

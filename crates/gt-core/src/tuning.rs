//! What is applied to a GPU, and what happened to it: the state clients see.
//!
//! Plain data. The engine keeps it, the journal in the data folder backs it,
//! and the `tuning` event carries it on every change.

use serde::{Deserialize, Serialize};

use crate::control::{ControlId, TuningValues};
use crate::identity::GpuId;

/// Whether this app has values applied to a GPU. Serialised as a plain
/// `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuningStatus {
    /// Nothing is applied.
    None,
    /// Values are applied, read back, and watched.
    Applied,
    /// What is applied is not known: the journal cannot be read, or the GPU
    /// could not be looked at when the service started over a journal entry
    /// for it. The newest incident says why. Nothing is applied on top of it
    /// until it is sorted out.
    Unknown,
}

/// Who asked for what is applied. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuningSource {
    /// A client asked for these values directly.
    Manual,
    /// A client asked for a profile to be applied.
    Profile,
    /// The service applied a profile marked for the supply of that moment
    /// when it started.
    StartUp,
    /// The machine was plugged in, and the service applied the profile
    /// marked for that.
    PluggedIn,
    /// The machine was unplugged, and the service applied the profile
    /// marked for the battery.
    OnBattery,
    /// An update replaced the service, and the new one applied the profile
    /// a client had applied before it.
    AfterUpdate,
}

impl TuningSource {
    /// Whether the service applied it by itself: such an apply is watched by
    /// the boot guard for its first two minutes.
    pub const fn is_automatic(self) -> bool {
        !matches!(self, TuningSource::Manual | TuningSource::Profile)
    }
}

/// What kind of thing happened to applied values, or to an attempt to apply
/// them. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentKind {
    /// The applied values were found gone while the service was watching
    /// them: the driver was reset, or another program changed them. Nothing
    /// was written, and they are not applied again by themselves.
    Dropped,
    /// At start, the values a journal entry names were gone: Windows or the
    /// driver had restarted. The entry was closed and nothing was written.
    Lost,
    /// At start, the applied values were still there with nobody watching
    /// them (only the service had restarted). They were put back.
    RevertedAtStart,
    /// At start, what the hardware held was neither the applied values nor
    /// what was there before, or the GPU with that id had become another
    /// model. Nothing was written and the entry was closed. (A GPU that
    /// could not be looked at is [`IncidentKind::UnknownAtStart`].)
    UnresolvedAtStart,
    /// An apply failed: a write was refused or did not read back. What had
    /// been written was put back and nothing stays applied.
    ApplyFailed,
    /// Values could not be put back: the write was refused or did not read
    /// back. The detail says what the hardware holds.
    PutBackFailed,
    /// At start, the GPU a journal entry names could not be looked at: it
    /// was not found, or the backend that serves it could not read the
    /// control. Nothing was written and the entry is kept; the state is
    /// `unknown` until a later look, or a revert, sorts it out.
    UnknownAtStart,
    /// The tuning journal cannot be read, so what is applied is not known.
    /// The detail is the reason. Not stored: it is reported for as long as
    /// the journal stays unreadable.
    JournalUnreadable,
    /// At start, the profile marked "apply at start" was not applied: the
    /// boot session could not be told, or the apply was refused before
    /// anything was written. The detail says why.
    StartApplyRefused,
    /// The supply changed, and the profile marked for the new one was not
    /// applied.
    SwitchRefused,
    /// At start, the boot guard found that the last start-up apply did not
    /// end in an orderly way: the machine may have gone down under it.
    /// Nothing was applied and the profile was marked `suspect`.
    SuspectAtStart,
    /// The safeguard set a limit above the factory maximum aside, because
    /// it may have been causing trouble: it was put back where it was still
    /// applied, and its profile, when it came from one, was marked
    /// `suspect` and is not applied at start again. The detail says what
    /// was seen.
    SetAside,
    /// A test of what was applied failed: an answer was wrong, or the driver
    /// was lost under it. What was still applied was put back, and its
    /// profile, when it came from one, is `failed` and is not applied at
    /// start again. The detail says what the test saw.
    TestFailed,
}

/// The newest incident of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuningIncident {
    /// When it was noticed, in seconds since the Unix epoch.
    pub at_unix_s: u64,
    /// What kind of incident it is.
    pub kind: IncidentKind,
    /// What was found, as a plain sentence.
    pub detail: String,
}

/// What is applied to one GPU. Every field that has nothing to say is
/// `null` on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuningState {
    /// The GPU this is about.
    pub gpu: GpuId,
    /// Whether values are applied.
    pub status: TuningStatus,
    /// The values this app applied; `None` when nothing is applied.
    pub applied: Option<TuningValues>,
    /// What was there before this app's first change, which a revert puts
    /// back; `None` when nothing is applied.
    pub before: Option<TuningValues>,
    /// When the values were applied, in seconds since the Unix epoch.
    pub applied_at_unix_s: Option<u64>,
    /// Who asked for them.
    pub source: Option<TuningSource>,
    /// The id of the profile the applied values belong to, when they were
    /// applied from one. Left out on the wire when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The newest incident, kept until the next one.
    pub last_incident: Option<TuningIncident>,
}

impl TuningState {
    /// The state of a GPU with nothing applied and no incident.
    pub fn none(gpu: GpuId) -> Self {
        Self {
            gpu,
            status: TuningStatus::None,
            applied: None,
            before: None,
            applied_at_unix_s: None,
            source: None,
            profile: None,
            last_incident: None,
        }
    }

    /// True when what is applied is not known (see
    /// [`TuningStatus::Unknown`]).
    pub fn is_unknown(&self) -> bool {
        self.status == TuningStatus::Unknown
    }

    /// True when values are applied.
    pub fn is_applied(&self) -> bool {
        self.status == TuningStatus::Applied
    }
}

/// The outcome of an apply that succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    /// The state after the apply.
    pub state: TuningState,
    /// The controls this apply confirmed for the first time on this GPU
    /// model and driver branch: its write was their test.
    pub first_confirmed: Vec<ControlId>,
    /// Lines for the service's log about this apply that change nothing of
    /// its outcome, such as a fan speed read back one percent off. Not on
    /// the wire.
    #[serde(skip)]
    pub notes: Vec<String>,
}

/// The outcome of a revert that succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reverted {
    /// The state after the revert.
    pub state: TuningState,
    /// The values that were put back. Empty when nothing was applied, and
    /// nothing was then written.
    pub restored: TuningValues,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_with_nothing_applied_is_all_nulls() {
        let state = TuningState::none(GpuId::new("g0"));
        assert!(!state.is_applied());
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "gpu": "g0", "status": "none", "applied": null, "before": null,
                "applied_at_unix_s": null, "source": null, "last_incident": null
            }),
            "the slice 1 shape: no `profile` field when there is no profile"
        );
        assert_eq!(serde_json::from_value::<TuningState>(json).unwrap(), state);
    }

    #[test]
    fn an_applied_state_and_its_incident_round_trip() {
        let state = TuningState {
            gpu: GpuId::new("g0"),
            status: TuningStatus::Applied,
            applied: Some(TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() }),
            before: Some(TuningValues { gpu_temp_limit_mc: Some(87_000), ..TuningValues::default() }),
            applied_at_unix_s: Some(1_762_790_401),
            source: Some(TuningSource::Manual),
            profile: None,
            last_incident: Some(TuningIncident {
                at_unix_s: 1_762_790_000,
                kind: IncidentKind::Dropped,
                detail: "it was gone".into(),
            }),
        };
        assert!(state.is_applied());
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["status"], "applied");
        assert_eq!(json["applied"], serde_json::json!({"gpu_temp_limit_mc": 80000}));
        assert_eq!(json["source"], "manual");
        assert_eq!(json["last_incident"]["kind"], "dropped");
        // Applied by hand: no profile, and the field is left out.
        assert!(json.get("profile").is_none());
        assert_eq!(serde_json::from_value::<TuningState>(json).unwrap(), state);
    }

    #[test]
    fn a_state_names_its_profile_and_source_and_can_be_unknown() {
        let mut state = TuningState::none(GpuId::new("g0"));
        state.status = TuningStatus::Applied;
        state.source = Some(TuningSource::Profile);
        state.profile = Some("p-3f9a1c0e5b7d2a41".into());
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["source"], "profile");
        assert_eq!(json["profile"], "p-3f9a1c0e5b7d2a41");
        assert_eq!(serde_json::from_value::<TuningState>(json).unwrap(), state);
        let name = |source: TuningSource| serde_json::to_value(source).unwrap();
        assert_eq!(name(TuningSource::Manual), "manual");
        assert_eq!(name(TuningSource::StartUp), "start_up");

        // Unknown is neither applied nor nothing.
        let mut unknown = TuningState::none(GpuId::new("g0"));
        unknown.status = TuningStatus::Unknown;
        assert!(unknown.is_unknown() && !unknown.is_applied());
        assert!(!TuningState::none(GpuId::new("g0")).is_unknown());
        let json = serde_json::to_value(&unknown).unwrap();
        assert_eq!(json["status"], "unknown");
        assert_eq!(serde_json::from_value::<TuningState>(json).unwrap(), unknown);
    }

    #[test]
    fn incident_kinds_are_snake_case_strings() {
        let name = |kind: IncidentKind| serde_json::to_value(kind).unwrap();
        assert_eq!(name(IncidentKind::Dropped), "dropped");
        assert_eq!(name(IncidentKind::Lost), "lost");
        assert_eq!(name(IncidentKind::RevertedAtStart), "reverted_at_start");
        assert_eq!(name(IncidentKind::UnresolvedAtStart), "unresolved_at_start");
        assert_eq!(name(IncidentKind::ApplyFailed), "apply_failed");
        assert_eq!(name(IncidentKind::PutBackFailed), "put_back_failed");
        assert_eq!(name(IncidentKind::UnknownAtStart), "unknown_at_start");
        assert_eq!(name(IncidentKind::JournalUnreadable), "journal_unreadable");
        assert_eq!(name(IncidentKind::StartApplyRefused), "start_apply_refused");
        assert_eq!(name(IncidentKind::SetAside), "set_aside");
        assert_eq!(name(IncidentKind::TestFailed), "test_failed");
        assert_eq!(name(IncidentKind::SuspectAtStart), "suspect_at_start");
    }

    #[test]
    fn outcomes_have_the_wire_shape() {
        let applied = Applied {
            state: TuningState::none(GpuId::new("g0")),
            first_confirmed: vec![ControlId::GpuTempLimit],
            notes: Vec::new(),
        };
        let json = serde_json::to_value(&applied).unwrap();
        assert_eq!(json["first_confirmed"], serde_json::json!(["gpu_temp_limit"]));
        assert!(json.get("notes").is_none(), "the log's notes are not on the wire");
        assert_eq!(serde_json::from_value::<Applied>(json).unwrap(), applied);
        let reverted = Reverted {
            state: TuningState::none(GpuId::new("g0")),
            restored: TuningValues::default(),
        };
        let json = serde_json::to_value(&reverted).unwrap();
        assert_eq!(json["restored"], serde_json::json!({}));
        assert_eq!(serde_json::from_value::<Reverted>(json).unwrap(), reverted);
    }
}

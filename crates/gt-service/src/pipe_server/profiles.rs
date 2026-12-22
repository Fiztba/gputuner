//! The profile methods: `list_profiles`, which only reads, and
//! `put_profile`, `delete_profile` and `keep`, which change the profiles the
//! service stores ("Profiles" in "Milestone 2" of `docs/ARCHITECTURE.md`).
//!
//! None of them writes to hardware: a profile reaches the hardware through
//! `apply` with the profile's id (see `tuning`). The service adds no rule of
//! its own to the engine's. It decides who may ask (`tune` for the three
//! changes, see [`crate::access`]), hands the request to the engine, turns
//! the engine's refusal into the wire's ([`profile_failure`]), and writes one
//! log line for every profile stored, deleted and kept: the client's
//! account, the profile's name and id, and what came of it.
//!
//! The three changes pass through the same gate as an apply
//! ([`crate::slot::EngineSlot::tune`]): once the service has begun to stop,
//! no client changes anything any more, the stored profiles included.

use gt_core::{Profile, ProfileState};
use gt_engine::{Engine, ProfileError, ProfilesUnreadable, TuningError};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use gt_platform::token::TokenFacts;
use serde_json::Value;

use super::dispatch::{parse, reply};
use super::session::{Failure, Session};
use super::tuning::{
    failed, shown, stopping, unread, unsent, Written, SHOWN_ID_CHARS, SHOWN_TEXT_CHARS,
};
use crate::access;
use crate::applied::values_text;
use crate::log::Throttle;

/// What a client is told when the service cannot read the stored profiles
/// because the service process itself lacks administrator rights (sent with
/// [`ErrorCode::ServiceNotElevated`]). The technical cause goes to the
/// service log only.
pub const PROFILES_NEED_RIGHTS: &str = "the service is not running with administrator rights, so \
    it cannot read the stored profiles";

/// A stored profile as a log line names it: its name and its id. Pure.
pub fn profile_text(profile: &Profile) -> String {
    format!("the profile `{}` ({})", shown(&profile.name, SHOWN_ID_CHARS), profile.id)
}

/// The profile a client named by `id`, as a log line names it: with its
/// name when it is stored, and otherwise with the id as far as it is shown.
/// From the engine's memory.
pub(super) fn stored_text(engine: &Engine, id: &str) -> String {
    match engine.profiles().iter().find(|profile| profile.id == id) {
        Some(profile) => profile_text(profile),
        None => format!("the profile {}, which is not stored", shown(id, SHOWN_ID_CHARS)),
    }
}

/// A profile's state in the words of a log line. Pure.
pub fn state_words(state: ProfileState) -> &'static str {
    match state {
        ProfileState::Untested => "untested",
        ProfileState::OnTrial => "on trial",
        ProfileState::Kept => "kept",
        ProfileState::Failed => "failed",
        ProfileState::Suspect => "suspect",
    }
}

/// The end of the log line of an apply by profile: the state the profile
/// `id` is in now. Empty when it is no longer stored.
pub(super) fn state_after_text(engine: &Engine, id: &str) -> String {
    let found = engine.profiles().into_iter().find(|profile| profile.id == id);
    found.map_or_else(String::new, |profile| {
        format!("; the profile is now {}", state_words(profile.state))
    })
}

/// The answer on the wire for a refused change to the profiles: the error
/// code the engine names for it ([`ProfileError::wire_code`]: `not_found`,
/// `invalid_params`, `out_of_range`, `not_available`, `gpu_mismatch`, or
/// `access_denied` for a start mark on a limit above the factory maximum
/// asked for without the `override` level) and the engine's plain sentence.
/// A code this build of the protocol does not know is sent as `internal`.
/// Pure.
pub fn profile_failure(error: &ProfileError) -> Failure {
    let named = serde_json::from_value::<ErrorCode>(Value::String(error.wire_code().to_owned()));
    (named.unwrap_or(ErrorCode::Internal), error.to_string())
}

/// The answer to `list_profiles` while the profiles file cannot be read:
/// never an empty list, which would say that there are no profiles. Pure;
/// `service` is what is known about the service's own token.
///
/// `service_not_elevated` when the cause is one that administrator rights
/// cure and the service has none (the client then says that the service has
/// to be installed); `not_available`, with the reason, otherwise.
pub fn unreadable_failure(
    unreadable: &ProfilesUnreadable,
    service: Option<&TokenFacts>,
) -> Failure {
    if access::lacks_rights_for(unreadable.needs_administrator_rights, service) {
        return (ErrorCode::ServiceNotElevated, PROFILES_NEED_RIGHTS.to_owned());
    }
    let message = format!("the stored profiles cannot be read: {}", unreadable.reason);
    (ErrorCode::NotAvailable, message)
}

/// A change to the profiles the engine refused or could not carry out;
/// `outcome` says which it was ("not stored", "not deleted").
fn refused(asked: &str, outcome: &str, error: &ProfileError) -> (String, Failure) {
    // The engine's sentence can quote the name or the id the client sent.
    let line = format!("{asked}: {outcome}: {}", shown(&error.to_string(), SHOWN_TEXT_CHARS));
    (line, profile_failure(error))
}

/// What a stored profile holds, for the log line of a `put_profile`: its
/// values, its state, and whether it is applied when the service starts.
fn holds_text(profile: &Profile) -> String {
    let at_start = match (profile.automatic.mains, profile.automatic.battery) {
        (true, true) => ", applied by itself",
        (true, false) => ", applied by itself on mains",
        (false, true) => ", applied by itself on battery",
        (false, false) => "",
    };
    format!("{}, {}{at_start}", values_text(&profile.values), state_words(profile.state))
}

/// Answers `list_profiles` from `engine`: every stored profile, from the
/// engine's memory. Changes nothing. While the profiles file cannot be read
/// the answer is a refusal that says so ([`unreadable_failure`]), and the
/// cause is logged, sparingly, because any client can ask.
pub(super) fn list_profiles(engine: &Engine, params: Value) -> Result<Value, Failure> {
    static UNREADABLE: Throttle = Throttle::new();
    parse::<m::ListProfiles>(params)?;
    if let Some(unreadable) = engine.profiles_unreadable() {
        UNREADABLE.line(|| {
            format!("list_profiles: the stored profiles cannot be read: {}", unreadable.reason)
        });
        let service = access::service_token_facts();
        return Err(unreadable_failure(&unreadable, service.as_ref()));
    }
    reply::<m::ListProfiles>(m::ListProfilesResult { profiles: engine.profiles() })
}

impl Session {
    /// Stores the profile a client sent: a new one, or a change to the one
    /// its draft names. Writes the service's profiles file and nothing else
    /// (the engine reads the ranges the GPU reports, to check new values).
    /// Returns the log line and the answer.
    pub(super) fn put_profile(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::PutProfile>(params).map_err(|failure| unread(call, failure))?;
        let name = shown(&p.profile.name, SHOWN_ID_CHARS);
        let asked = match &p.profile.id {
            Some(id) => format!("{call} of `{name}`, a change to {}", stored_text(engine, id)),
            None => format!("{call} of `{name}`, a new profile"),
        };
        // Decided from the client's token, never from the request: marking a
        // profile that holds a limit above the factory maximum needs
        // `override`, and the mark records the level.
        let level = access::apply_level(self.level());
        let stored = self
            .ctx
            .slot
            .tune(|| engine.put_profile_as(&p.profile, level))
            .ok_or_else(|| stopping(&asked))?
            .map_err(|error| refused(&asked, "not stored", &error))?;
        let line = format!("{asked}: stored as {}: {}", profile_text(&stored), holds_text(&stored));
        let result = m::PutProfileResult { profile: stored };
        Ok((line, reply::<m::PutProfile>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Deletes the stored profile a client named. Writes the service's
    /// profiles file and nothing else; the engine refuses while what is
    /// applied to a GPU came from that profile. Returns the log line and
    /// the answer.
    pub(super) fn delete_profile(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::DeleteProfile>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} of {}", stored_text(engine, &p.id));
        let deleted = self
            .ctx
            .slot
            .tune(|| engine.delete_profile(&p.id))
            .ok_or_else(|| stopping(&asked))?
            .map_err(|error| refused(&asked, "not deleted", &error))?;
        // Named from what was deleted: the look before it could be stale.
        let line = format!("{call} of {}: deleted", profile_text(&deleted));
        let result = m::DeleteProfileResult { deleted: true };
        Ok((line, reply::<m::DeleteProfile>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Marks the profile that is applied to a GPU as kept: the user
    /// confirms it after using it. Writes the service's profiles file and
    /// nothing else. Returns the log line and the answer.
    pub(super) fn keep(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::Keep>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} on GPU {}", shown(p.gpu.as_str(), SHOWN_ID_CHARS));
        let kept: Result<_, TuningError> =
            self.ctx.slot.tune(|| engine.keep(&p.gpu)).ok_or_else(|| stopping(&asked))?;
        let (profile, state) = kept.map_err(|error| failed(&asked, "not kept", &error))?;
        let line = format!("{asked}: {} is kept", profile_text(&profile));
        let result = m::KeepResult { profile, state };
        Ok((line, reply::<m::Keep>(result).map_err(|failure| unsent(&asked, failure))?))
    }
}

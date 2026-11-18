//! `set_allow_unvalidated_overrides`: the machine switch "allow unvalidated
//! overrides" ("Before validation exists" in "The power-ceiling override"
//! of `docs/ARCHITECTURE.md`). It needs `override`. It writes the service's
//! own settings file and nothing else, on the engine in use, while that
//! engine cannot be replaced ([`crate::slot::EngineSlot::change_settings`]),
//! exactly as `set_adapter_rating` does. Switching it off leaves an
//! override that is written as it is.
//!
//! Every request leaves one line in the log with the client's account:
//! what the switch is now and what it was, or why nothing was changed.

use gt_engine::SetAdapterRatingError;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::Value;

use super::super::dispatch::{parse, reply, starting};
use super::super::session::{Failure, Session};
use super::super::tuning::{code_name, shown, SHOWN_TEXT_CHARS};
use crate::{access, log};

/// The switch's name, as the log and the clients call it.
const SWITCH: &str = "\"allow unvalidated overrides\"";

/// On or off, in words.
fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// What a change of the switch came to, for its log line: switched, or
/// left as it was. Pure.
pub fn switched_text(was: bool, now: bool) -> String {
    if was == now {
        format!("{SWITCH} stays {}", on_off(now))
    } else {
        format!("{SWITCH} is switched {} (it was {})", on_off(now), on_off(was))
    }
}

/// The answer and the log line's ending for a switch that was not saved.
fn not_saved(cause: gt_engine::settings_store::SettingsStoreError) -> (String, Failure) {
    let service = access::service_token_facts();
    match access::save_blocked_by_rights(&cause, service.as_ref()) {
        Some(blocked) => (
            format!("not saved: {cause}; the client was told: {blocked}"),
            (ErrorCode::ServiceNotElevated, blocked.to_string()),
        ),
        None => {
            let text = SetAdapterRatingError::NotSaved(cause).to_string();
            (format!("not saved: {text}"), (ErrorCode::Internal, text))
        }
    }
}

impl Session {
    /// Answers `set_allow_unvalidated_overrides`. Reached only by a client
    /// found to hold `override`. Writes the service's settings file only.
    pub(in super::super) fn set_allow_unvalidated(&self, params: Value) -> Result<Value, Failure> {
        let asked = format!("settings: set_allow_unvalidated_overrides by {}", self.who());
        let slot = &self.ctx.slot;
        if slot.get().is_none() {
            log::line(&format!("{asked}: not attempted: the hardware has not been found yet"));
            return Err(starting());
        }
        let p = match parse::<m::SetAllowUnvalidatedOverrides>(params) {
            Ok(p) => p,
            Err(failure) => {
                let why = shown(&failure.1, SHOWN_TEXT_CHARS);
                log::line(&format!(
                    "{asked}: not attempted, the request could not be read: {why} ({})",
                    code_name(failure.0)
                ));
                return Err(failure);
            }
        };
        let outcome = slot.change_settings(|engine| {
            let was = engine.settings().allow_unvalidated_overrides;
            (was, engine.set_allow_unvalidated_overrides(p.allow))
        });
        let Some((was, outcome)) = outcome else {
            log::line(&format!("{asked}: not attempted: the hardware has not been found yet"));
            return Err(starting());
        };
        match outcome {
            Ok(settings) => {
                let now = settings.allow_unvalidated_overrides;
                log::line(&format!("{asked}: {}", switched_text(was, now)));
                reply::<m::SetAllowUnvalidatedOverrides>(m::SetAllowUnvalidatedOverridesResult {
                    settings,
                })
            }
            Err(SetAdapterRatingError::NotSaved(cause)) => {
                let (line, failure) = not_saved(cause);
                log::line(&format!(
                    "{asked}: {line}; {SWITCH} stays {} ({})",
                    on_off(was),
                    code_name(failure.0)
                ));
                Err(failure)
            }
            // Switching is never refused for its value.
            Err(error @ SetAdapterRatingError::Refused(_)) => {
                log::line(&format!("{asked}: refused: {error}"));
                Err((ErrorCode::InvalidParams, error.to_string()))
            }
        }
    }
}

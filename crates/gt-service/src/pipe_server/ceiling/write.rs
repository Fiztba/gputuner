//! `apply_override` and `remove_override`, two of the methods that change
//! the registry: **they write the GPU's driver key**, through the engine in
//! use and nowhere else ([`gt_engine::Engine::apply_override`],
//! [`gt_engine::Engine::remove_override`]), which keeps the override
//! journal first and reads the key back; `remove_foreign_override`, the
//! third, which **deletes the values in the key that this app did not
//! write**, after saving them to a file in the data folder
//! ([`gt_engine::Engine::remove_foreign_override`]); and `keep_override`,
//! which keeps an override on trial and writes the override journal only
//! ([`gt_engine::Engine::keep_override`]). All four need `override`, and
//! all four pass through the gate for changes
//! ([`crate::slot::EngineSlot::tune`]): once the service has begun to stop,
//! they change nothing.
//!
//! The service adds no rule of its own. It hands the request to the engine
//! with the client's account, turns the engine's answer into the wire's
//! ([`override_failure`]), and logs: one line for every value written or
//! deleted (its name and its bytes), one for every value left alone, one
//! for what the request came to, and one for every refusal, each with the
//! client's account. A request refused for want of access is logged where
//! every such request is (`session`), sparingly.

use gt_core::{
    format_policy_value, KeyValue, OverrideRequest, OverrideState, OverrideStatus, PlanBlockerId,
    PlannedValue, PowerPolicyUnit,
};
use gt_engine::{Engine, OverrideError, TuningError};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::Value;

use super::super::dispatch::{parse, reply, starting};
use super::super::session::{Failure, Session};
use super::super::tuning::{
    code_name, failure_for, logged_on_panic, not_made, shown, unread, unsent, SHOWN_ID_CHARS,
};
use super::super::STARTING_MESSAGE;
use crate::log;

/// How much of the engine's sentence a log line shows. It names values and
/// their bytes, which can be long.
pub const OVERRIDE_TEXT_CHARS: usize = 2_000;

/// The answer on the wire for an override the engine did not write or did
/// not remove: its error code and the engine's sentence. Pure.
///
/// - A GPU the engine does not know, and a request of no meaning, are
///   `invalid_params` (the first with the sentence `get_override` gives).
/// - A ceiling that is no raise is `out_of_range`.
/// - A plan that cannot be applied has the code of its first blocker:
///   `no_map`, `foreign_values`, `proof_needed`, `unacknowledged_warning`;
///   a field that is not confirmed, "allow unvalidated overrides" switched
///   off, and a proof that failed on this GPU (`proof_failed`, for which
///   the wire has no code of its own) are `not_available`.
/// - A removal that is still pending is `restart_needed`.
/// - A reload (`reload_driver`): a GPU that is not the journal's is
///   `gpu_mismatch`; a reload under way, or a backend that did not close
///   in time, `unavailable`; a restart Windows refused or could not make,
///   `internal`; an override that is neither `written` nor
///   `removal_pending`, not exactly one NVIDIA GPU, and an adapter that is
///   not found, `not_available`.
/// - A write or a deletion that failed or did not read back is
///   `readback_mismatch`.
/// - An override that cannot be kept (it is not on trial, or it is the
///   proof) is `not_available`, with the sentence that says why.
/// - Everything else that keeps the engine from writing (an override that
///   is already written, a state that is not known, no data folder, a
///   journal that cannot be saved, no snapshot, a key that cannot be read,
///   a limit above the factory maximum that could not be put back before a
///   removal) is `not_available`.
pub fn override_failure(error: &OverrideError) -> Failure {
    let code = match error {
        OverrideError::UnknownGpu(gpu) => {
            return failure_for(&TuningError::UnknownGpu(gpu.clone()), None)
        }
        OverrideError::Invalid(_) => ErrorCode::InvalidParams,
        OverrideError::OutOfRange(_) => ErrorCode::OutOfRange,
        OverrideError::Blocked { first, .. } => match first {
            PlanBlockerId::NoMap => ErrorCode::NoMap,
            PlanBlockerId::ForeignValues => ErrorCode::ForeignValues,
            PlanBlockerId::ProofNeeded => ErrorCode::ProofNeeded,
            PlanBlockerId::UnacknowledgedWarning => ErrorCode::UnacknowledgedWarning,
            PlanBlockerId::UnconfirmedField
            | PlanBlockerId::UnvalidatedNotAllowed
            | PlanBlockerId::ProofFailed => ErrorCode::NotAvailable,
        },
        OverrideError::RestartNeeded => ErrorCode::RestartNeeded,
        // A reload: one under way, or a backend that did not close in time,
        // is a "not now".
        OverrideError::ReloadUnderWay(_) | OverrideError::NotClosed(_) => ErrorCode::Unavailable,
        OverrideError::NotTheJournalsGpu(_) => ErrorCode::GpuMismatch,
        // Windows could not restart the adapter, or refused before it did.
        OverrideError::RestartFailed(_) => ErrorCode::Internal,
        // The engine closed its hardware while a display adapter restarts:
        // the "not now" of a stopping service.
        OverrideError::AdapterRestarting => ErrorCode::Unavailable,
        OverrideError::ReadbackMismatch(_) => ErrorCode::ReadbackMismatch,
        OverrideError::AlreadyWritten
        | OverrideError::StateUnknown(_)
        | OverrideError::NoJournal(_)
        | OverrideError::NotSaved(_)
        | OverrideError::NoSnapshot(_)
        | OverrideError::KeyUnreadable(_)
        | OverrideError::NotKept(_)
        | OverrideError::NotPutBack(_)
        | OverrideError::NotRemoved(_)
        | OverrideError::NothingToReload(_)
        | OverrideError::NotOneNvidiaGpu(_)
        | OverrideError::AdapterNotFound(_) => ErrorCode::NotAvailable,
    };
    (code, error.to_string())
}

/// A request, as its log line names it: the proof, or the ceilings with
/// the warnings it acknowledges. Pure.
pub fn request_text(request: &OverrideRequest) -> String {
    if request.proof {
        return "the proof".to_owned();
    }
    let mut parts = Vec::new();
    let named = [
        ("power ceiling", PowerPolicyUnit::Milliwatt, request.power_ceiling_mw),
        ("core rail ceiling", PowerPolicyUnit::Milliampere, request.core_rail_ceiling_ma),
        ("input current ceiling", PowerPolicyUnit::Milliampere, request.input_current_ceiling_ma),
    ];
    for (what, unit, value) in named {
        if let Some(value) = value {
            parts.push(format!("{what} {}", format_policy_value(unit, value)));
        }
    }
    if parts.is_empty() {
        parts.push("nothing named".to_owned());
    }
    if !request.acknowledged.is_empty() {
        let names: Vec<&str> = request.acknowledged.iter().map(|id| id.as_str()).collect();
        parts.push(format!("acknowledging {}", names.join(", ")));
    }
    parts.join(", ")
}

/// A value written, as its log line names it: the name, the bytes, and the
/// field with its factory value and the value put there. Pure.
pub fn written_text(value: &PlannedValue) -> String {
    let field = value.touches;
    format!(
        "{} = {} (the {} of policy {}: {} in the firmware, {} written)",
        value.name,
        value.data_hex,
        field.field.label(),
        field.policy,
        format_policy_value(field.unit, field.factory),
        format_policy_value(field.unit, value.value)
    )
}

/// The status as its wire name. Pure.
pub fn status_name(status: OverrideStatus) -> String {
    let name = serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_owned));
    name.unwrap_or_else(|| format!("{status:?}"))
}

/// What a request left the override in, for the end of its last line.
fn state_text(state: &OverrideState) -> String {
    let restart = state.own.as_ref().is_some_and(|own| own.restart_needed);
    let status = status_name(state.status);
    if restart {
        format!(
            "the override is {status}; it takes effect when the driver loads again: a reload of \
             the driver on request, or the next restart of Windows"
        )
    } else if state.status == OverrideStatus::RemovalPending {
        format!(
            "the override is {status}; the driver keeps what it loaded until it loads again: a \
             reload of the driver on request, or the next restart of Windows"
        )
    } else {
        format!("the override is {status}")
    }
}

/// The log line of a request the engine refused or could not carry out,
/// and the answer.
fn refused(asked: &str, outcome: &str, error: &OverrideError) -> (String, Failure) {
    let line = format!("{asked}: {outcome}: {}", shown(&error.to_string(), OVERRIDE_TEXT_CHARS));
    (line, override_failure(error))
}

/// What a request came to: the log lines and the answer, or the log line
/// (to which the error code is added) and the failure.
type Changed = Result<(Vec<String>, Value), (String, Failure)>;

impl Session {
    /// Answers `apply_override`, `remove_override`, `keep_override` or
    /// `remove_foreign_override`. Reached only by a client found to hold
    /// `override`. The first, the second and the fourth **write the
    /// registry**, through the engine in use; the third writes the override
    /// journal only. Every request leaves its lines in the log,
    /// whatever comes of it, before the answer is sent.
    pub(in super::super) fn override_write(
        &self,
        method: Method,
        params: Value,
    ) -> Result<Value, Failure> {
        let call = format!("{} by {}", method.name(), self.who());
        let Some(engine) = self.engine() else {
            log::line(&format!("override: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let outcome = logged_on_panic(&call, || match method {
            Method::ApplyOverride => self.apply_override(&engine, &call, params),
            Method::RemoveOverride => self.remove_override(&engine, &call, params),
            Method::KeepOverride => self.keep_override(&engine, &call, params),
            Method::RemoveForeignOverride => self.remove_foreign_override(&engine, &call, params),
            // `dispatch` sends no other method here.
            _ => Err((
                format!("{call}: not attempted: this method does not change the override"),
                (ErrorCode::Internal, "this method is answered elsewhere".to_owned()),
            )),
        });
        match outcome {
            Ok((lines, result)) => {
                for line in lines {
                    log::line(&format!("override: {line}"));
                }
                Ok(result)
            }
            Err((line, failure)) => {
                log::line(&format!("override: {line} ({})", code_name(failure.0)));
                Err(failure)
            }
        }
    }

    /// Writes the override a client asked for. **Writes the registry.**
    fn apply_override(&self, engine: &Engine, call: &str, params: Value) -> Changed {
        let p = parse::<m::ApplyOverride>(params).map_err(|failure| unread(call, failure))?;
        let gpu = shown(p.gpu.as_str(), SHOWN_ID_CHARS);
        let asked = format!("{call} on GPU {gpu} ({})", request_text(&p.request));
        let who = self.who().to_owned();
        let state = self
            .ctx
            .slot
            .change_hardware(|| engine.apply_override(&p.gpu, &p.request, &who))
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| refused(&asked, "not written", &error))?;
        let own = state.own.iter().flat_map(|own| own.values.iter());
        let mut lines: Vec<String> =
            own.map(|value| format!("{asked}: wrote {}", written_text(value))).collect();
        lines.push(format!("{asked}: done; {}", state_text(&state)));
        let result = m::ApplyOverrideResult { state };
        let answer = reply::<m::ApplyOverride>(result).map_err(|failure| unsent(&asked, failure))?;
        Ok((lines, answer))
    }

    /// Removes this app's override values from the key. **Writes the
    /// registry** while the override is `written`.
    fn remove_override(&self, engine: &Engine, call: &str, params: Value) -> Changed {
        let p = parse::<m::RemoveOverride>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} on GPU {}", shown(p.gpu.as_str(), SHOWN_ID_CHARS));
        let who = self.who().to_owned();
        // What was written, read under the same gate, so that no other
        // change comes between: the values deleted are those of it that
        // are no longer in the key.
        let (before, (removed, put_back)) = self
            .ctx
            .slot
            .change_hardware(|| {
                (engine.override_state(&p.gpu).ok(), engine.remove_override_logged(&p.gpu, &who))
            })
            .map_err(|why| not_made(&asked, why))?;
        // What was put back first, if anything, whatever came of the rest.
        for line in &put_back {
            log::line(&format!("override: {asked}: {line}"));
        }
        let (state, left) = removed.map_err(|error| refused(&asked, "not removed", &error))?;
        let still = |value: &KeyValue| {
            let same = |held: &KeyValue| held.name == value.name && held.data_hex == value.data_hex;
            state.key_values.iter().any(same)
        };
        // The values that were the app's own before, and are not in the key
        // now: what was written, or what was still as written of an
        // override somebody else removed in part.
        let owned = before.iter().flat_map(|before| before.key_values.iter()).filter(|v| v.own);
        let deleted: Vec<&KeyValue> = owned.filter(|v| !still(v)).collect();
        let mut lines: Vec<String> = deleted
            .iter()
            .map(|value| format!("{asked}: deleted {} = {}", value.name, value.data_hex))
            .collect();
        for value in &left {
            lines.push(format!(
                "{asked}: left alone {} = {}, which somebody else changed",
                value.name, value.data_hex
            ));
        }
        let was = before.as_ref().map(|before| before.status);
        let end = match (was, deleted.is_empty()) {
            (Some(OverrideStatus::RemovedExternally), true) => format!(
                "the values GPUTuner wrote were gone or changed, so the override journal was \
                 closed; {}",
                state_text(&state)
            ),
            (Some(OverrideStatus::RemovedExternally), false) => format!(
                "somebody else had removed or changed part of the override, and what was still \
                 as GPUTuner wrote it is deleted; the override journal is closed as removed \
                 externally; {}",
                state_text(&state)
            ),
            (_, true) => format!("nothing was deleted; {}", state_text(&state)),
            (_, false) => format!("done; {}", state_text(&state)),
        };
        lines.push(format!("{asked}: {end}"));
        let result = m::RemoveOverrideResult { state, left };
        let answer =
            reply::<m::RemoveOverride>(result).map_err(|failure| unsent(&asked, failure))?;
        Ok((lines, answer))
    }
}

impl Session {
    /// Keeps the override on trial a client asked to keep. Writes the
    /// override journal only.
    fn keep_override(&self, engine: &Engine, call: &str, params: Value) -> Changed {
        let p = parse::<m::KeepOverride>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} on GPU {}", shown(p.gpu.as_str(), SHOWN_ID_CHARS));
        let who = self.who().to_owned();
        let state = self
            .ctx
            .slot
            .change_hardware(|| engine.keep_override(&p.gpu, &who))
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| refused(&asked, "not kept", &error))?;
        let lines = vec![format!("{asked}: kept; {}", state_text(&state))];
        let result = m::KeepOverrideResult { state };
        let answer = reply::<m::KeepOverride>(result).map_err(|failure| unsent(&asked, failure))?;
        Ok((lines, answer))
    }
}

impl Session {
    /// Deletes the override values in the GPU's driver key that this app
    /// did not write, once they are saved to a file in the data folder.
    /// **Writes the registry**, through the engine in use. Logs the file,
    /// every value deleted with its bytes, and what the request came to,
    /// each with the client's account.
    fn remove_foreign_override(&self, engine: &Engine, call: &str, params: Value) -> Changed {
        let p =
            parse::<m::RemoveForeignOverride>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} on GPU {}", shown(p.gpu.as_str(), SHOWN_ID_CHARS));
        let who = self.who().to_owned();
        let done = self
            .ctx
            .slot
            .change_hardware(|| engine.remove_foreign_override_by(&p.gpu, &who))
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| refused(&asked, "not removed", &error))?;
        let mut lines = Vec::new();
        if let Some(file) = &done.saved_as {
            lines.push(format!(
                "{asked}: saved the values GPUTuner did not write to {file} in the data folder \
                 first"
            ));
        }
        for value in &done.removed {
            lines.push(format!(
                "{asked}: deleted {} = {}, which GPUTuner did not write",
                value.name, value.data_hex
            ));
        }
        for line in &done.lines {
            lines.push(format!("{asked}: {line}"));
        }
        let end = if done.removed.is_empty() {
            format!(
                "nothing was deleted: the key holds no value that GPUTuner did not write; {}",
                state_text(&done.state)
            )
        } else if done.load_needed && done.state.status == OverrideStatus::RemovalPending {
            format!("done; {}", state_text(&done.state))
        } else if done.load_needed {
            format!(
                "done; {}; the driver keeps what it loaded from the deleted values until it next \
                 loads",
                state_text(&done.state)
            )
        } else {
            format!(
                "done; {}; the driver reports the firmware image's factory values, so it holds \
                 nothing of the deleted values",
                state_text(&done.state)
            )
        };
        lines.push(format!("{asked}: {end}"));
        let result = m::RemoveForeignOverrideResult {
            state: done.state,
            removed: done.removed,
            saved_as: done.saved_as,
            load_needed: done.load_needed,
        };
        let answer =
            reply::<m::RemoveForeignOverride>(result).map_err(|failure| unsent(&asked, failure))?;
        Ok((lines, answer))
    }
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "foreign_tests.rs"]
pub(super) mod foreign_tests;
#[cfg(test)]
#[path = "restarting_tests.rs"]
mod restarting_tests;

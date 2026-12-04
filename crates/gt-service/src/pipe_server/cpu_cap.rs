//! The cap on the processor's frequency ("The cap as a control set by hand"
//! in `docs/ARCHITECTURE.md`): `get_cpu_cap`, which only reads and is open
//! to every client, and `set_cpu_cap` and `clear_cpu_cap`, which **write the
//! power plan** through the engine in use and nowhere else, for a client
//! that holds `tune`.
//!
//! The service adds no rule of its own to the engine's. Both writing methods
//! pass through the gate for changes to hardware
//! ([`crate::slot::EngineSlot::change_hardware`]): once the service has
//! begun to stop, and throughout a run in Safe Mode, nothing is changed. The
//! answers are as the wire examples in `schemas/` have them; the errors are
//! [`failure_for`]'s. Every request leaves a line in the log, followed by the
//! engine's own lines: every write and every put-back with the plan, the
//! values before and after and the client's account, and every incident.

use gt_engine::{CpuCapError, Engine};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use gt_platform::token::TokenFacts;
use serde_json::Value;

use super::dispatch::{parse, reply, starting};
use super::session::{Failure, Session};
use super::tuning::{
    code_name, logged_on_panic, not_made, shown, unread, unsent, Written, SHOWN_TEXT_CHARS,
};
use super::STARTING_MESSAGE;
use crate::access;
use crate::log;

/// What a client is told when the cap's journal cannot be used because the
/// service process itself lacks administrator rights (sent with
/// [`ErrorCode::ServiceNotElevated`]). The technical cause goes to the log.
pub const CAP_JOURNAL_NEEDS_RIGHTS: &str = "the service is not running with administrator rights, \
    so it cannot keep the journal of the cap on the processor's frequency, and sets no cap";

/// Answers `get_cpu_cap` from `engine`: the state from the journal and a
/// fresh read of the power plan. Changes nothing.
pub(super) fn get_cpu_cap(engine: &Engine, params: Value) -> Result<Value, Failure> {
    parse::<m::GetCpuCap>(params)?;
    reply::<m::GetCpuCap>(m::GetCpuCapResult { state: engine.cpu_cap_state() })
}

/// The answer on the wire for an error of the cap: its error code and the
/// plain sentence the client is shown. Pure; `service` is what is known
/// about the service's own token.
///
/// - A refusal of [`gt_core::cpu_cap::check_cpu_cap`] (below the floor, off
///   the step, above the sanity bound, above a cap the plan already holds)
///   is `out_of_range`, with its sentence.
/// - A cap that cannot be set here (the state is `unavailable`, Safe Mode,
///   no power plan) is `not_available`, as for a control that cannot be
///   written.
/// - A value that did not read back as written is `readback_mismatch`; the
///   sentence says what was put back.
/// - A power-setting call Windows refused is `internal`, with the sentence
///   that says what the plan holds: it is not the client's fault, and
///   `access_denied` on the wire means the *client* lacks the level.
/// - A journal that cannot be used is `service_not_elevated` when the cause
///   is one that administrator rights cure and the service has none, and
///   `internal` otherwise, as for the tuning journal.
pub fn failure_for(error: &CpuCapError, service: Option<&TokenFacts>) -> Failure {
    let code = match error {
        CpuCapError::Refused(_) => ErrorCode::OutOfRange,
        CpuCapError::NotAvailable(_) => ErrorCode::NotAvailable,
        CpuCapError::ReadbackMismatch(_) => ErrorCode::ReadbackMismatch,
        CpuCapError::Windows(_) => ErrorCode::Internal,
        CpuCapError::Store(cause) => {
            if access::lacks_rights_for(cause.needs_administrator_rights(), service) {
                return (ErrorCode::ServiceNotElevated, CAP_JOURNAL_NEEDS_RIGHTS.to_owned());
            }
            ErrorCode::Internal
        }
    };
    (code, error.to_string())
}

/// As [`failure_for`], reading the service's own token when the answer
/// depends on it.
fn failure(error: &CpuCapError) -> Failure {
    let service = match error {
        CpuCapError::Store(_) => access::service_token_facts(),
        _ => None,
    };
    failure_for(error, service.as_ref())
}

/// A request the engine refused or could not carry out.
fn failed(asked: &str, outcome: &str, error: &CpuCapError) -> (String, Failure) {
    let line = format!("{asked}: {outcome}: {}", shown(&error.to_string(), SHOWN_TEXT_CHARS));
    (line, failure(error))
}

impl Session {
    /// Answers `set_cpu_cap` or `clear_cpu_cap`. Reached only by a client
    /// found to hold `tune`. **Writes the power plan**, through the engine
    /// in use and the gate for changes to hardware. Every request leaves
    /// one line in the log, whatever comes of it, and then the engine's.
    pub(super) fn cpu_cap_write(&self, method: Method, params: Value) -> Result<Value, Failure> {
        let call = format!("{} by {}", method.name(), self.who());
        let Some(engine) = self.engine() else {
            log::line(&format!("cap: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let outcome = logged_on_panic(&call, || match method {
            Method::SetCpuCap => self.set_cpu_cap(&engine, &call, params),
            Method::ClearCpuCap => self.clear_cpu_cap(&engine, &call, params),
            // `dispatch` sends no other method here.
            _ => Err((
                format!("{call}: not attempted: this method does not change the cap"),
                (ErrorCode::Internal, "this method is answered elsewhere".to_owned()),
            )),
        });
        match outcome {
            Ok((line, result)) => {
                log::line(&format!("cap: {line}"));
                Ok(result)
            }
            Err((line, failure)) => {
                log::line(&format!("cap: {line} ({})", code_name(failure.0)));
                Err(failure)
            }
        }
    }

    /// Sets the cap the client asked for. **Writes the power plan**, through
    /// [`Engine::set_cpu_cap`]: validated, journal first, read back after.
    fn set_cpu_cap(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::SetCpuCap>(params).map_err(|failure| unread(call, failure))?;
        let ask = p.ask().map_err(|why| unread(call, (ErrorCode::InvalidParams, why)))?;
        let asked = match &ask {
            m::CpuCapAsk::Every(mhz) => format!("{call} to {mhz} MHz"),
            m::CpuCapAsk::Limits(limits) => format!("{call} to {}", limits_words(limits)),
        };
        let change = self
            .ctx
            .slot
            .change_hardware(|| match &ask {
                m::CpuCapAsk::Every(mhz) => engine.set_cpu_cap(*mhz, self.who()),
                m::CpuCapAsk::Limits(limits) => engine.set_cpu_limits(limits, self.who()),
            })
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| failed(&asked, "not applied", &error))?;
        let plan = change.state.plan.as_deref().unwrap_or("that cannot be read now");
        let line = format!("{asked}: applied in the power plan {plan}");
        log_engine_lines(&change.lines);
        let result = m::SetCpuCapResult { state: change.state };
        Ok((line, reply::<m::SetCpuCap>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Puts back what the power plan held before this app's cap. **Writes
    /// the power plan** where it still holds the cap, through
    /// [`Engine::clear_cpu_cap`].
    fn clear_cpu_cap(&self, engine: &Engine, call: &str, params: Value) -> Written {
        parse::<m::ClearCpuCap>(params).map_err(|failure| unread(call, failure))?;
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.clear_cpu_cap(self.who()))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| failed(call, "not put back", &error))?;
        let line = if change.lines.is_empty() {
            format!("{call}: no cap of this app's was applied, so nothing was written")
        } else {
            format!("{call}: put back")
        };
        log_engine_lines(&change.lines);
        let result = m::ClearCpuCapResult { state: change.state };
        Ok((line, reply::<m::ClearCpuCap>(result).map_err(|failure| unsent(call, failure))?))
    }
}

/// The limits of a request in the words of the log: `class 1: 4500 MHz,
/// class 0: no limit`. Pure.
pub fn limits_words(limits: &[gt_core::cpu_cap::CpuLimit]) -> String {
    limits
        .iter()
        .map(|limit| match limit.mhz {
            Some(mhz) => format!("class {}: {mhz} MHz", limit.class),
            None => format!("class {}: no limit", limit.class),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Logs the engine's lines about a change of the cap: every write and
/// put-back, and every incident.
fn log_engine_lines(lines: &[String]) {
    for line in lines {
        log::line(line);
    }
}

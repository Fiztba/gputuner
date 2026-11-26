//! The adapter power budget's numbers, their calibration and the clamp ("The
//! calibration" and "The clamp" in `docs/ARCHITECTURE.md`): `get_budget`,
//! which only reads and is open to every client, and `start_calibration`,
//! `cancel_calibration`, `set_system_reserve`, `set_budget_enabled`,
//! `set_total_draw_limit` and `forget_learned_limit`, for a client that
//! holds `configure`.
//!
//! - `start_calibration` and `cancel_calibration` pass through the gate for
//!   changes to hardware ([`crate::slot::EngineSlot::change_hardware`]): a
//!   calibration **keeps every core busy** and sets the cap on the
//!   processor's frequency, which **writes the power plan**, and a cancel
//!   takes it away again. Once the service has begun to stop, and
//!   throughout a run in Safe Mode, neither is done.
//! - `set_system_reserve` writes the service's own numbers' file and
//!   nothing else, on the engine in use while that engine cannot be
//!   replaced, like `set_adapter_rating`; so do `set_total_draw_limit` and
//!   `forget_learned_limit` (the drain guard's learned limit; the standing
//!   cap follows the limit in use at the clamp's next pass).
//! - `set_budget_enabled` passes through the gate for changes to hardware:
//!   switching the budget off takes away the cap it holds, which **writes
//!   the power plan**, and once on, the clamp's moves (made by the watch's
//!   passes) write it too.
//!
//! The answers are as the wire examples in `schemas/` have them; the errors
//! are [`failure_for`]'s. Every request leaves a line in the log, followed
//! by the engine's own lines: every start, every phase, every end with its
//! sentence and the client's account; switching on and off, and the limit.

use gt_engine::{BudgetError, Engine};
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

/// What a client is told when the numbers' file cannot be written because
/// the service process itself lacks administrator rights (sent with
/// [`ErrorCode::ServiceNotElevated`]). The technical cause goes to the log.
pub const BUDGET_FILE_NEEDS_RIGHTS: &str = "the service is not running with administrator rights, \
    so it cannot store the adapter power budget's numbers";

/// Answers `get_budget` from `engine`, from memory. Changes nothing.
pub(super) fn get_budget(engine: &Engine, params: Value) -> Result<Value, Failure> {
    parse::<m::GetBudget>(params)?;
    reply::<m::GetBudget>(m::GetBudgetResult { state: engine.budget_state() })
}

/// The answer on the wire for an error of the budget: its error code and
/// the plain sentence the client is shown. Pure; `service` is what is known
/// about the service's own token. Only codes that exist already are used:
///
/// - A calibration under way (one at a time, and no reserve entered
///   meanwhile), the wrong power state, a battery whose rate cannot be read,
///   that shows no discharge or holds too little, and a cap of this app's
///   applied by hand are `not_available`: what is asked for cannot be done
///   now, nothing was changed, and the sentence says what to do.
/// - What cannot be done here at all (no energy meter, the cap unavailable,
///   Safe Mode, no data folder, a numbers' file that cannot be read) is
///   `not_available` too, as for a control that cannot be written.
/// - A reserve outside the bounds is `out_of_range`, with its sentence; so
///   is a total draw limit above the adapter's rating, one that leaves
///   nothing beside the reserve, or one with no rating to stay within.
/// - A numbers' file that cannot be written is `service_not_elevated` when
///   the cause is one that administrator rights cure and the service has
///   none, and `internal` otherwise, as for the cap's journal.
pub fn failure_for(error: &BudgetError, service: Option<&TokenFacts>) -> Failure {
    let code = match error {
        BudgetError::Underway(_)
        | BudgetError::WrongState(_)
        | BudgetError::NotAvailable(_)
        | BudgetError::CapApplied(_) => ErrorCode::NotAvailable,
        BudgetError::OutOfRange(_) | BudgetError::LimitRefused(_) => ErrorCode::OutOfRange,
        BudgetError::Store(cause) => {
            if access::lacks_rights_for(cause.needs_administrator_rights(), service) {
                return (ErrorCode::ServiceNotElevated, BUDGET_FILE_NEEDS_RIGHTS.to_owned());
            }
            ErrorCode::Internal
        }
    };
    (code, error.to_string())
}

/// As [`failure_for`], reading the service's own token when the answer
/// depends on it.
fn failure(error: &BudgetError) -> Failure {
    let service = match error {
        BudgetError::Store(_) => access::service_token_facts(),
        _ => None,
    };
    failure_for(error, service.as_ref())
}

/// A request the engine refused.
fn failed(asked: &str, error: &BudgetError) -> (String, Failure) {
    let line = format!("{asked}: refused: {}", shown(&error.to_string(), SHOWN_TEXT_CHARS));
    (line, failure(error))
}

/// Logs the engine's lines about a change of the budget.
fn log_engine_lines(lines: &[String]) {
    for line in lines {
        log::line(line);
    }
}

impl Session {
    /// Answers `start_calibration`, `cancel_calibration`,
    /// `set_system_reserve`, `set_budget_enabled` or `set_total_draw_limit`.
    /// Reached only by a client found to hold `configure`. Every request
    /// leaves one line in the log, whatever comes of it, and then the
    /// engine's.
    pub(super) fn budget_write(&self, method: Method, params: Value) -> Result<Value, Failure> {
        let call = format!("{} by {}", method.name(), self.who());
        let topic = match method {
            Method::SetBudgetEnabled | Method::SetTotalDrawLimit | Method::ForgetLearnedLimit => "budget",
            _ => "calibration",
        };
        let Some(engine) = self.engine() else {
            log::line(&format!("{topic}: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let outcome = logged_on_panic(&call, || match method {
            Method::StartCalibration => self.start_calibration(&engine, &call, params),
            Method::CancelCalibration => self.cancel_calibration(&engine, &call, params),
            Method::SetSystemReserve => self.set_system_reserve(&call, params),
            Method::SetBudgetEnabled => self.set_budget_enabled(&engine, &call, params),
            Method::SetTotalDrawLimit => self.set_total_draw_limit(&call, params),
            Method::ForgetLearnedLimit => self.forget_learned_limit(&call, params),
            // `dispatch` sends no other method here.
            _ => Err((
                format!("{call}: not attempted: this method does not change the budget"),
                (ErrorCode::Internal, "this method is answered elsewhere".to_owned()),
            )),
        });
        match outcome {
            Ok((line, result)) => {
                log::line(&format!("{topic}: {line}"));
                Ok(result)
            }
            Err((line, failure)) => {
                log::line(&format!("{topic}: {line} ({})", code_name(failure.0)));
                Err(failure)
            }
        }
    }

    /// Starts the calibration the client asked for. **Keeps every core
    /// busy**, and for the CPU minimum later **writes the power plan**,
    /// through [`Engine::start_calibration`] and the gate for changes.
    fn start_calibration(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::StartCalibration>(params).map_err(|failure| unread(call, failure))?;
        let step = serde_json::to_value(p.step).ok();
        let step = step.as_ref().and_then(Value::as_str).unwrap_or("?");
        let asked = format!("{call} of {step}");
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.start_calibration(p.step, self.who()))
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| failed(&asked, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{asked}: started");
        let result = m::StartCalibrationResult { state: change.state };
        Ok((line, reply::<m::StartCalibration>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Cancels the calibration under way. Stops the load and **writes the
    /// power plan** where the calibration set the cap, through
    /// [`Engine::cancel_calibration`] and the gate for changes.
    fn cancel_calibration(&self, engine: &Engine, call: &str, params: Value) -> Written {
        parse::<m::CancelCalibration>(params).map_err(|failure| unread(call, failure))?;
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.cancel_calibration(self.who()))
            .map_err(|why| not_made(call, why))?;
        let line = if change.lines.is_empty() {
            format!("{call}: no calibration was under way, so nothing was changed")
        } else {
            format!("{call}: cancelled")
        };
        log_engine_lines(&change.lines);
        let result = m::CancelCalibrationResult { state: change.state };
        Ok((line, reply::<m::CancelCalibration>(result).map_err(|failure| unsent(call, failure))?))
    }

    /// Stores or forgets the reserve the client entered, in the numbers'
    /// file and nothing else, on the engine in use while it cannot be
    /// replaced.
    fn set_system_reserve(&self, call: &str, params: Value) -> Written {
        let p = parse::<m::SetSystemReserve>(params).map_err(|failure| unread(call, failure))?;
        let asked = match p.mw {
            Some(mw) => format!("{call} to {mw} mW"),
            None => format!("{call} to none"),
        };
        let change = self
            .change_settings(|engine| engine.set_system_reserve(p.mw, self.who()))
            .ok_or_else(|| (format!("{asked}: not attempted: {STARTING_MESSAGE}"), starting()))?
            .map_err(|error| failed(&asked, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{asked}: stored");
        let result = m::SetSystemReserveResult { state: change.state };
        Ok((line, reply::<m::SetSystemReserve>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Switches the budget on or off, through [`Engine::set_budget_enabled`]
    /// and the gate for changes: switching off **writes the power plan**
    /// where the budget holds a cap.
    fn set_budget_enabled(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::SetBudgetEnabled>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} to {}", if p.enabled { "on" } else { "off" });
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.set_budget_enabled(p.enabled, self.who()))
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| failed(&asked, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{asked}: done");
        let result = m::SetBudgetEnabledResult { state: change.state };
        Ok((line, reply::<m::SetBudgetEnabled>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Stores or forgets the client's total draw limit, in the numbers'
    /// file and nothing else, on the engine in use while it cannot be
    /// replaced.
    fn set_total_draw_limit(&self, call: &str, params: Value) -> Written {
        let p = parse::<m::SetTotalDrawLimit>(params).map_err(|failure| unread(call, failure))?;
        let asked = match p.mw {
            Some(mw) => format!("{call} to {mw} mW"),
            None => format!("{call} to the adapter's rating"),
        };
        let change = self
            .change_settings(|engine| engine.set_total_draw_limit(p.mw, self.who()))
            .ok_or_else(|| (format!("{asked}: not attempted: {STARTING_MESSAGE}"), starting()))?
            .map_err(|error| failed(&asked, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{asked}: stored");
        let result = m::SetTotalDrawLimitResult { state: change.state };
        Ok((line, reply::<m::SetTotalDrawLimit>(result).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Forgets the limit the drain guard learned, in the numbers' file and
    /// nothing else, on the engine in use while it cannot be replaced, as
    /// `set_total_draw_limit` does.
    fn forget_learned_limit(&self, call: &str, params: Value) -> Written {
        parse::<m::ForgetLearnedLimit>(params).map_err(|failure| unread(call, failure))?;
        let had = self.engine().and_then(|engine| engine.budget_state().guard.learned);
        let change = self
            .change_settings(|engine| engine.forget_learned_limit(self.who()))
            .ok_or_else(|| (format!("{call}: not attempted: {STARTING_MESSAGE}"), starting()))?
            .map_err(|error| failed(call, &error))?;
        log_engine_lines(&change.lines);
        let line = match had {
            Some(learned) if change.state.guard.learned.is_none() => {
                format!("{call}: the learned limit of {} mW was forgotten", learned.mw)
            }
            _ => format!("{call}: nothing was learned, so nothing was changed"),
        };
        let result = m::ForgetLearnedLimitResult { state: change.state };
        Ok((line, reply::<m::ForgetLearnedLimit>(result).map_err(|failure| unsent(call, failure))?))
    }
}

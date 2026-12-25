//! The tuning methods: `get_controls` and `get_tuning_state`, which only
//! read, and `apply` and `revert`, which write to hardware through the
//! engine in use and nowhere else ("Milestone 2" in `docs/ARCHITECTURE.md`).
//! An `apply` takes either values or the id of a stored profile; the three
//! methods that change the stored profiles are in `profiles`, and enter
//! through [`Session::tuning_write`] like the two here.
//!
//! The service adds no rule of its own to the engine's. It decides who may
//! ask (`tune`, see [`crate::access`]), hands the request to the engine
//! with the level the client holds (a value above a control's factory
//! maximum needs `override`, and the engine refuses it otherwise; the line
//! of an apply above the factory maximum says so),
//! turns the engine's answer into the wire's ([`failure_for`]), and writes
//! one log line for every apply and revert: the client's account, the GPU,
//! the values or the profile (its name and id), and what came of it. A
//! request that was refused for want of access is logged too, sparingly,
//! because any client can send one.
//!
//! Every one of them passes through the gate for changes to hardware
//! ([`crate::slot::EngineSlot::tune`]): once the service has begun to stop,
//! no client changes anything any more.

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

use gt_core::{ControlId, GpuId, TuningState, TuningValues};
use gt_engine::{ApplyLevel, Engine, TuningError};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use gt_platform::token::TokenFacts;
use serde_json::Value;

use super::dispatch::{parse, reply, starting};
use super::profiles::{state_after_text, stored_text};
use super::session::{Failure, Session};
use super::STARTING_MESSAGE;
use crate::access::{self, Refusal};
use crate::applied::values_text;
use crate::log::{self, Throttle};
use crate::safe_mode::SAFE_MODE_MESSAGE;
use crate::slot::Refused;

/// What a client is told when the service cannot read its tuning journal
/// because the service process itself lacks administrator rights (sent with
/// [`ErrorCode::ServiceNotElevated`]). The technical cause goes to the
/// service log only.
pub const JOURNAL_NEEDS_RIGHTS: &str = "the service is not running with administrator rights, so \
    it cannot read its tuning journal and does not know what is applied";

/// What an apply, a revert or a change to the stored profiles is answered
/// once the service has begun to stop.
pub const STOPPING_MESSAGE: &str = "the service is stopping, so nothing was changed";

/// How much of a GPU id, a profile id or a profile's name a client sent is
/// shown in a log line.
pub(super) const SHOWN_ID_CHARS: usize = 64;
/// How much of any other text that can hold what a client sent is shown.
pub(super) const SHOWN_TEXT_CHARS: usize = 400;

/// Text that can hold what a client sent, made fit for one log line: every
/// control character becomes a space, and so does every character that
/// is none and still ends a line in some viewers, reorders it or hides
/// text ([`gt_core::text::breaks_a_line`]); what goes beyond `most`
/// characters is cut off and marked. Without this a client could write
/// anything, of any length, into the service's log. Pure.
pub fn shown(text: &str, most: usize) -> String {
    let clean = |c: char| if gt_core::text::breaks_a_line(c) { ' ' } else { c };
    let mut out: String = text.chars().take(most).map(clean).collect();
    if text.chars().nth(most).is_some() {
        out.push_str("...");
    }
    out
}

/// The wire name of an error code, for the log.
pub(super) fn code_name(code: ErrorCode) -> String {
    let name = serde_json::to_value(code).ok().and_then(|v| v.as_str().map(str::to_owned));
    name.unwrap_or_else(|| format!("{code:?}"))
}

/// The answer on the wire for a tuning error: its error code and the plain
/// sentence the client is shown. Pure; `service` is what is known about the
/// service's own token.
///
/// - The first four kinds have a code of their own, with the engine's
///   sentence.
/// - A value above the factory maximum asked for by a client without the
///   `override` level is `access_denied`, with the engine's sentence: the
///   client lacks the level, as for every other `access_denied`.
/// - A profile id that names no stored profile is `not_found`.
/// - A GPU the engine does not know, and values that name no control, are
///   mistakes in the request: `invalid_params`.
/// - A write the driver refused carries the code of the driver's error, with
///   one exception. `access_denied` on the wire means that the *client*
///   lacks the access level, and clients then tell the user who may tune; a
///   driver that denied the *service* access is sent as `internal`, with the
///   sentence that says so.
/// - While a display adapter restarts and the engine has closed its
///   hardware, every change is `unavailable`, the code a stopping service
///   answers with, with the sentence that says to try again in a moment.
/// - A journal that cannot be read is `service_not_elevated` when the cause
///   is one that administrator rights cure and the service has none (the
///   client then says that the service has to be installed), and `internal`
///   otherwise.
pub fn failure_for(error: &TuningError, service: Option<&TokenFacts>) -> Failure {
    let code = match error {
        TuningError::OutOfRange(_) => ErrorCode::OutOfRange,
        TuningError::NotAvailable(_) => ErrorCode::NotAvailable,
        TuningError::ReadbackMismatch(_) => ErrorCode::ReadbackMismatch,
        TuningError::GpuMismatch(_) => ErrorCode::GpuMismatch,
        TuningError::NoSuchProfile(_) => ErrorCode::NotFound,
        TuningError::UnknownGpu(_) | TuningError::NothingToApply => ErrorCode::InvalidParams,
        // The client lacks the level for a value above the factory maximum:
        // the wire's answer for a client without access, with the engine's
        // sentence, which says who has it.
        TuningError::NeedsOverride(_) => ErrorCode::AccessDenied,
        // The engine closed its hardware while a display adapter restarts:
        // the "not now" of a stopping service, with the engine's sentence.
        TuningError::AdapterRestarting => ErrorCode::Unavailable,
        TuningError::Backend(cause) => match ErrorCode::from(cause) {
            ErrorCode::AccessDenied => ErrorCode::Internal,
            code => code,
        },
        TuningError::Store(cause) => {
            if access::lacks_rights_for(cause.needs_administrator_rights(), service) {
                return (ErrorCode::ServiceNotElevated, JOURNAL_NEEDS_RIGHTS.to_owned());
            }
            ErrorCode::Internal
        }
    };
    (code, error.to_string())
}

/// As [`failure_for`], reading the service's own token when the answer
/// depends on it.
fn failure(error: &TuningError) -> Failure {
    let service = match error {
        TuningError::Store(_) => access::service_token_facts(),
        _ => None,
    };
    failure_for(error, service.as_ref())
}

/// What a request that was refused for want of access asked for, as far as
/// the request can be read: an apply, a revert, one of the three changes
/// to the stored profiles, or a change of the cap on the processor's
/// frequency. The request itself was refused without being
/// read; this is for the log only. Pure.
fn asked_for(method: Method, params: &Value) -> String {
    fn text(value: Option<&Value>) -> Option<&str> {
        value.and_then(Value::as_str)
    }
    let profile_id = |id: Option<&str>| match id {
        Some(id) => format!("the profile {}", shown(id, SHOWN_ID_CHARS)),
        None => "a profile it did not name".to_owned(),
    };
    match method {
        Method::PutProfile => {
            return match text(params.get("profile").and_then(|draft| draft.get("name"))) {
                Some(name) => format!("a profile named `{}`", shown(name, SHOWN_ID_CHARS)),
                None => "a profile whose name cannot be read".to_owned(),
            };
        }
        Method::DeleteProfile => return profile_id(text(params.get("id"))),
        Method::SetCpuCap => {
            return match params.get("mhz").and_then(Value::as_u64) {
                Some(mhz) => format!("a cap of {mhz} MHz on the processor's frequency"),
                None => "a cap on the processor's frequency that cannot be read".to_owned(),
            };
        }
        Method::ClearCpuCap => return "the cap on the processor's frequency".to_owned(),
        _ => {}
    }
    let gpu = match text(params.get("gpu")) {
        Some(gpu) => format!("GPU {}", shown(gpu, SHOWN_ID_CHARS)),
        None => "a GPU it did not name".to_owned(),
    };
    if method != Method::Apply {
        return gpu;
    }
    if let Some(id) = text(params.get("profile")) {
        return format!("{gpu} ({})", profile_id(Some(id)));
    }
    let values = params.get("values").cloned();
    match values.and_then(|v| serde_json::from_value::<TuningValues>(v).ok()) {
        Some(values) => format!("{gpu} ({})", values_text(&values)),
        None => format!("{gpu} (with values that cannot be read)"),
    }
}

/// The log line for a change that was refused for want of access (an apply,
/// a revert, or a change to the stored profiles): who asked, for which GPU
/// or profile, with which values, and why it was refused. Pure.
pub fn refused_line(who: &str, method: Method, params: &Value, refusal: &Refusal) -> String {
    let asked = asked_for(method, params);
    format!("tuning: {} by {who} on {asked}: refused: {refusal}", method.name())
}

/// Logs a change that was refused for want of access (an apply, a revert or
/// a change to the stored profiles), through `throttle`: any client can send
/// such a request as often as it likes, and that must not fill the log.
pub fn log_refused(
    throttle: &Throttle,
    who: &str,
    method: Method,
    params: &Value,
    refusal: &Refusal,
) {
    throttle.line(|| refused_line(who, method, params, refusal));
}

/// Logs a change that was refused for want of access, at most once a minute
/// for the whole service.
pub fn note_refused(who: &str, method: Method, params: &Value, refusal: &Refusal) {
    static REFUSED: Throttle = Throttle::new();
    log_refused(&REFUSED, who, method, params, refusal);
}

/// What was there before, for the log line of an apply that succeeded.
fn before_text(state: &TuningState) -> String {
    state.before.as_ref().map_or_else(|| "not recorded".to_owned(), values_text)
}

/// The part of the log line of an apply that says which of `values` lie
/// above their control's factory maximum, as the controls of `gpu` read
/// now give it; empty when none does, or the controls cannot be read. Reads
/// the controls, and writes nothing.
fn above_text(engine: &Engine, gpu: &GpuId, values: &TuningValues) -> String {
    let Ok(controls) = engine.controls(gpu) else { return String::new() };
    // The fans hold no number and have no factory maximum: `value` passes
    // them over on purpose.
    let above = |id: ControlId| {
        let value = values.value(id)?;
        let max = controls.iter().find(|control| control.id == id)?.max?;
        (value > max).then(|| {
            let show = |v: i64| id.unit().format(v);
            format!("{} of {}, above its factory maximum of {}", id.label(), show(value), show(max))
        })
    };
    let parts: Vec<String> = values.controls().into_iter().filter_map(above).collect();
    if parts.is_empty() {
        return String::new();
    }
    let power_above = above(ControlId::PowerLimit).is_some();
    let target = if power_above { target_text(engine, gpu, values) } else { String::new() };
    format!("; above the factory maximum, with the override level: {}{target}", parts.join(", "))
}

/// The part of the log line of an apply of a power limit above the factory
/// maximum that names the platform controller's GPU target, from what it
/// read before this app raised it to the limit now applied: `; the
/// platform controller's GPU target 175.0 W -> 180.0 W`. Empty when the
/// apply raised no target (a machine without such a controller). From the
/// engine's memory: nothing is read or written.
fn target_text(engine: &Engine, gpu: &GpuId, values: &TuningValues) -> String {
    let (Some(before), Some(now)) = (engine.platform_target_before(gpu), values.power_limit_mw)
    else {
        return String::new();
    };
    let show = |mw: u32| ControlId::PowerLimit.unit().format(i64::from(mw));
    format!("; the platform controller's GPU target {} -> {}", show(before), show(now))
}

/// The end of the log line of an apply whose write was the first on this
/// GPU model and driver to read back correctly.
fn first_confirmed_text(controls: &[ControlId]) -> String {
    if controls.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = controls.iter().map(|id| id.as_str()).collect();
    format!("; first confirmed write of {} on this GPU model and driver", names.join(", "))
}

impl Session {
    /// Answers `get_controls` or `get_tuning_state` from `engine`. Neither
    /// changes anything; `get_controls` reads the controls from the hardware
    /// afresh. A GPU the engine does not know is a mistake in the request.
    pub(super) fn tuning_read(
        &self,
        engine: &Engine,
        method: Method,
        params: Value,
    ) -> Result<Value, Failure> {
        if method == Method::GetControls {
            let p = parse::<m::GetControls>(params)?;
            let controls = engine.controls(&p.gpu).map_err(|error| failure(&error))?;
            return reply::<m::GetControls>(m::GetControlsResult { gpu: p.gpu, controls });
        }
        let p = parse::<m::GetTuningState>(params)?;
        // The engine answers "nothing applied" for a GPU it does not know;
        // the client is told that it asked about a GPU that is not there.
        if engine.system().gpu(&p.gpu).is_none() {
            return Err(failure(&TuningError::UnknownGpu(p.gpu)));
        }
        let state = engine.tuning_state(&p.gpu);
        reply::<m::GetTuningState>(m::GetTuningStateResult { state })
    }

    /// Answers a method that needs `tune`: `apply` and `revert`, the two
    /// that change hardware, and `put_profile`, `delete_profile` and `keep`,
    /// which change the stored profiles (see `profiles`). Reached only by a
    /// client found to hold `tune`. Every request leaves one line in the
    /// log, whatever comes of it.
    pub(super) fn tuning_write(&self, method: Method, params: Value) -> Result<Value, Failure> {
        let call = format!("{} by {}", method.name(), self.who());
        // While no engine exists there is nothing to ask, like for every
        // other method; the params are not looked at.
        let Some(engine) = self.engine() else {
            log::line(&format!("tuning: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let outcome = logged_on_panic(&call, || match method {
            Method::Apply => self.apply(&engine, &call, params),
            Method::Revert => self.revert(&engine, &call, params),
            Method::PutProfile => self.put_profile(&engine, &call, params),
            Method::DeleteProfile => self.delete_profile(&engine, &call, params),
            Method::Keep => self.keep(&engine, &call, params),
            // `dispatch` sends no other method here.
            _ => Err((
                format!("{call}: not attempted: this method changes nothing"),
                (ErrorCode::Internal, "this method is answered elsewhere".to_owned()),
            )),
        });
        // Logged before the answer is sent: the line does not depend on the
        // client still being there to read it.
        match outcome {
            Ok((line, result)) => {
                log::line(&format!("tuning: {line}"));
                Ok(result)
            }
            Err((line, failure)) => {
                log::line(&format!("tuning: {line} ({})", code_name(failure.0)));
                Err(failure)
            }
        }
    }

    /// Applies what a client asked for: values it names, or a stored
    /// profile it names by id. **Writes to hardware**, through
    /// [`Engine::apply`] or [`Engine::apply_profile`], which are one apply:
    /// validated against ranges read now, journal first, read back after.
    /// Returns the log line and the answer. The line of a profile names it
    /// (name and id), says which values were applied, and what state the
    /// profile is in afterwards.
    fn apply(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::Apply>(params).map_err(|failure| unread(call, failure))?;
        let gpu = shown(p.gpu.as_str(), SHOWN_ID_CHARS);
        let what = match &p.what {
            m::ApplyWhat::Values(values) => values_text(values),
            m::ApplyWhat::Profile(id) => stored_text(engine, id),
        };
        let asked = format!("{call} to GPU {gpu} ({what})");
        // Decided from the client's token, never from the request.
        let level = access::apply_level(self.level());
        let applied = self
            .ctx
            .slot
            .change_hardware(|| match &p.what {
                m::ApplyWhat::Values(values) => engine.apply(&p.gpu, values, level),
                m::ApplyWhat::Profile(id) => engine.apply_profile(&p.gpu, id, level),
            })
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| failed(&asked, "not applied", &error))?;
        let (before, first) =
            (before_text(&applied.state), first_confirmed_text(&applied.first_confirmed));
        // A client with `override`, or a kept profile, can have applied a
        // value above the factory maximum; the line then says so.
        let named = match &p.what {
            m::ApplyWhat::Values(values) => Some(*values),
            m::ApplyWhat::Profile(id) => {
                engine.profiles().into_iter().find(|profile| &profile.id == id).map(|p| p.values)
            }
        };
        let profile = matches!(p.what, m::ApplyWhat::Profile(_));
        let above = match named {
            Some(values) if profile || level == ApplyLevel::Override => {
                above_text(engine, &p.gpu, &values)
            }
            _ => String::new(),
        };
        // What the read-back noticed without failing (a fan speed one
        // percent off), once per apply.
        let notes: String = applied.notes.iter().map(|note| format!("; {note}")).collect();
        let line = match &p.what {
            m::ApplyWhat::Values(_) => {
                format!("{asked}: applied; before: {before}{first}{above}{notes}")
            }
            m::ApplyWhat::Profile(id) => format!(
                "{asked}: applied {}; before: {before}{first}{above}{notes}{}",
                applied.state.applied.as_ref().map_or_else(|| "no values".to_owned(), values_text),
                state_after_text(engine, id)
            ),
        };
        Ok((line, reply::<m::Apply>(applied).map_err(|failure| unsent(&asked, failure))?))
    }

    /// Puts back what was there before this app's first change to a GPU.
    /// **Writes to hardware** when something is applied, through
    /// [`Engine::revert`]. Returns the log line and the answer.
    fn revert(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::Revert>(params).map_err(|failure| unread(call, failure))?;
        let asked = format!("{call} on GPU {}", shown(p.gpu.as_str(), SHOWN_ID_CHARS));
        let reverted = self
            .ctx
            .slot
            .change_hardware(|| engine.revert(&p.gpu))
            .map_err(|why| not_made(&asked, why))?
            .map_err(|error| failed(&asked, "not put back", &error))?;
        let line = if reverted.restored.is_empty() {
            format!("{asked}: nothing was applied, so nothing was written")
        } else {
            format!("{asked}: put back {}", values_text(&reverted.restored))
        };
        Ok((line, reply::<m::Revert>(reverted).map_err(|failure| unsent(&asked, failure))?))
    }
}

/// What a change came to (an apply, a revert, or a change to the stored
/// profiles): the log line and the answer, or the log line (to which the
/// error code is added) and the failure.
pub(super) type Written = Result<(String, Value), (String, Failure)>;

/// Runs `work` for the request `call` ("apply by ..."). When `work` panics,
/// the request still gets its line in the log, and the panic then goes on
/// its way to whoever answers the client. The panic itself (thread, message
/// and place) is logged by the panic hook.
pub fn logged_on_panic<R>(call: &str, work: impl FnOnce() -> R) -> R {
    // AssertUnwindSafe: nothing is used after the panic; it is passed on.
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(result) => result,
        Err(panic) => {
            log::line(&format!(
                "tuning: {call}: failed: the service panicked while it worked on the request; \
                 what was changed, if anything, is looked at when the service starts next"
            ));
            resume_unwind(panic)
        }
    }
}

/// A request whose params could not be read: nothing was attempted.
pub(super) fn unread(call: &str, failure: Failure) -> (String, Failure) {
    let line = format!(
        "{call}: not attempted, the request could not be read: {}",
        shown(&failure.1, SHOWN_TEXT_CHARS)
    );
    (line, failure)
}

/// A request that arrived after the service had begun to stop.
pub(super) fn stopping(asked: &str) -> (String, Failure) {
    let line = format!("{asked}: not attempted: the service is stopping");
    (line, (ErrorCode::Unavailable, STOPPING_MESSAGE.to_owned()))
}

/// A change to hardware that the gate refused
/// ([`crate::slot::EngineSlot::change_hardware`]):
/// the service is stopping, or Windows is running in Safe Mode.
pub(super) fn not_made(asked: &str, why: Refused) -> (String, Failure) {
    match why {
        Refused::Stopping => stopping(asked),
        Refused::SafeMode => {
            let line = format!("{asked}: refused: Windows is running in Safe Mode");
            (line, (ErrorCode::NotAvailable, SAFE_MODE_MESSAGE.to_owned()))
        }
    }
}

/// A request the engine refused or could not carry out; `outcome` says
/// which of the two operations it was ("not applied", "not put back").
pub(super) fn failed(asked: &str, outcome: &str, error: &TuningError) -> (String, Failure) {
    // The engine's sentence can quote the GPU id the client sent.
    let line = format!("{asked}: {outcome}: {}", shown(&error.to_string(), SHOWN_TEXT_CHARS));
    (line, failure(error))
}

/// A change that was made and whose answer could not be encoded. It is
/// still logged as made: the hardware holds it.
pub(super) fn unsent(asked: &str, failure: Failure) -> (String, Failure) {
    let line = format!("{asked}: done, but the answer could not be put together: {}", failure.1);
    (line, failure)
}

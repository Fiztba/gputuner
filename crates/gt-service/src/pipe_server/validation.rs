//! Tests of a tune (`docs/ARCHITECTURE.md`, "Milestone 3: validation"):
//! `get_test`, which only reads memory and is open to every client, and
//! `start_test`, `report_test`, `switch_test`, `end_test` and `cancel_test`,
//! for a client that holds `tune`.
//!
//! The five pass through the gate for changes to hardware: `end_test` of a
//! test that failed **puts back what is applied**, `switch_test` **switches
//! it off and on** for a comparison, and no test begins or goes on once the
//! service has begun to stop, or in Safe Mode. A report
//! comes once a second and leaves no line in the log unless it is refused;
//! the others leave one, followed by the engine's own.

use gt_engine::{Engine, LoadNext, LoadSaid, TestError};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::Value;

use super::dispatch::{parse, reply, starting};
use super::session::{Failure, Session};
use super::tuning::{
    code_name, logged_on_panic, not_made, shown, unread, unsent, Written, SHOWN_TEXT_CHARS,
};
use super::STARTING_MESSAGE;
use crate::log;

/// Answers `get_test` from `engine`, from memory. Changes nothing.
pub(super) fn get_test(engine: &Engine, params: Value) -> Result<Value, Failure> {
    parse::<m::GetTest>(params)?;
    reply::<m::GetTest>(m::GetTestResult { state: engine.test_state() })
}

/// The answer on the wire for an error of a test. Pure.
pub fn failure_for(error: &TestError) -> Failure {
    let code = match error {
        TestError::NotAvailable(_) => ErrorCode::NotAvailable,
        TestError::UnknownGpu(_) => ErrorCode::InvalidParams,
        TestError::NoSuchTest(_) => ErrorCode::NotFound,
        TestError::Store(_) => ErrorCode::Internal,
    };
    (code, error.to_string())
}

fn refused(asked: &str, error: &TestError) -> (String, Failure) {
    let line = format!("{asked}: refused: {}", shown(&error.to_string(), SHOWN_TEXT_CHARS));
    (line, failure_for(error))
}

fn log_engine_lines(lines: &[String]) {
    for line in lines {
        log::line(line);
    }
}

impl Session {
    /// Answers `start_test`, `report_test`, `switch_test`, `end_test` or
    /// `cancel_test`.
    /// Reached only by a client found to hold `tune`.
    pub(super) fn test_write(&self, method: Method, params: Value) -> Result<Value, Failure> {
        let call = format!("{} by {}", method.name(), self.who());
        let Some(engine) = self.engine() else {
            log::line(&format!("test: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let outcome = logged_on_panic(&call, || match method {
            Method::StartTest => self.start_test(&engine, &call, params),
            Method::ReportTest => self.report_test(&engine, &call, params),
            Method::SwitchTest => self.switch_test(&engine, &call, params),
            Method::EndTest => self.end_test(&engine, &call, params),
            Method::CancelTest => self.cancel_test(&engine, &call, params),
            // `dispatch` sends no other method here.
            _ => Err((
                format!("{call}: not attempted: this method does not change a test"),
                (ErrorCode::Internal, "this method is answered elsewhere".to_owned()),
            )),
        });
        match outcome {
            Ok((line, result)) => {
                if !line.is_empty() {
                    log::line(&format!("test: {line}"));
                }
                Ok(result)
            }
            Err((line, failure)) => {
                log::line(&format!("test: {line} ({})", code_name(failure.0)));
                Err(failure)
            }
        }
    }

    fn start_test(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::StartTest>(params).map_err(|failure| unread(call, failure))?;
        let pci = engine.system().gpu(&p.gpu).and_then(|gpu| gpu.pci);
        let begun = self
            .ctx
            .slot
            .change_hardware(|| engine.start_test(&p.gpu, p.kind, &p.load_version))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&begun.change.lines);
        let result = m::StartTestResult {
            id: begun.id,
            seconds: begun.seconds,
            pci,
            state: begun.change.state,
        };
        let line = format!("{call}: started");
        Ok((line, reply::<m::StartTest>(result).map_err(|failure| unsent(call, failure))?))
    }

    fn report_test(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::ReportTest>(params).map_err(|failure| unread(call, failure))?;
        let next = self
            .ctx
            .slot
            .change_hardware(|| engine.report_test(p.id, &p.phase, p.checks, p.memory_bytes))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        let result = m::ReportTestResult {
            stop: next == LoadNext::Stop,
            enough: next == LoadNext::Finish,
        };
        Ok((String::new(), reply::<m::ReportTest>(result).map_err(|failure| unsent(call, failure))?))
    }

    /// **Writes to hardware**: the tune, or what was there before it. Leaves no
    /// line of its own: the engine's say what changed.
    fn switch_test(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::SwitchTest>(params).map_err(|failure| unread(call, failure))?;
        let (stop, change) = self
            .ctx
            .slot
            .change_hardware(|| engine.switch_test(p.id, p.piece, p.side))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let result = m::SwitchTestResult { stop };
        Ok((String::new(), reply::<m::SwitchTest>(result).map_err(|failure| unsent(call, failure))?))
    }

    /// **Puts back what is applied** when the test failed.
    fn end_test(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::EndTest>(params).map_err(|failure| unread(call, failure))?;
        let said = LoadSaid {
            end: p.end,
            detail: p.detail,
            every_kind_checked: p.every_kind_checked,
            checks: p.checks,
            measured: p.measured,
            memory_bytes_per_s: p.memory_bytes_per_s,
        };
        let (result, change) = self
            .ctx
            .slot
            .change_hardware(|| engine.end_test(p.id, said))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{call}: ended");
        let result = m::EndTestResult { result, state: change.state };
        Ok((line, reply::<m::EndTest>(result).map_err(|failure| unsent(call, failure))?))
    }

    fn cancel_test(&self, engine: &Engine, call: &str, params: Value) -> Written {
        parse::<m::CancelTest>(params).map_err(|failure| unread(call, failure))?;
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.cancel_test(self.who()))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{call}: done");
        let result = m::CancelTestResult { state: change.state };
        Ok((line, reply::<m::CancelTest>(result).map_err(|failure| unsent(call, failure))?))
    }
}

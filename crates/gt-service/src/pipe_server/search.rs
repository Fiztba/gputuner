//! The auto-tuner's search (`docs/ARCHITECTURE.md`, "Milestone 6: the
//! auto-tuner"): `get_search`, which only reads memory and is open to every
//! client, and `start_search`, `next_search_step`, `cancel_search` and
//! `discard_search`, for a client that holds `tune`.
//!
//! The four pass through the gate for changes to hardware: a step **writes
//! the values it tries**, and the end of a search applies what was found, or
//! what was applied before. A step leaves one line in the log, a client that
//! is told to wait none.

use gt_core::search::{offset_words, SearchStep};
use gt_core::validation::TestKind;
use gt_engine::{Engine, SearchError};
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

/// Answers `get_search` from `engine`, from memory. Changes nothing.
pub(super) fn get_search(engine: &Engine, params: Value) -> Result<Value, Failure> {
    parse::<m::GetSearch>(params)?;
    reply::<m::GetSearch>(m::GetSearchResult { state: engine.search_state() })
}

/// The answer on the wire for an error of a search. Pure.
pub fn failure_for(error: &SearchError) -> Failure {
    let code = match error {
        SearchError::NotAvailable(_) => ErrorCode::NotAvailable,
        SearchError::UnknownGpu(_) => ErrorCode::InvalidParams,
        SearchError::NoSuchSearch(_) => ErrorCode::NotFound,
        SearchError::Store(_) => ErrorCode::Internal,
    };
    (code, error.to_string())
}

fn refused(asked: &str, error: &SearchError) -> (String, Failure) {
    let line = format!("{asked}: refused: {}", shown(&error.to_string(), SHOWN_TEXT_CHARS));
    (line, failure_for(error))
}

fn log_engine_lines(lines: &[String]) {
    for line in lines {
        log::line(line);
    }
}

/// What a step is, for the log; empty for one that needs no line. Pure.
fn step_line(result: &m::NextSearchStepResult) -> String {
    let (SearchStep::Test { kind, .. }, Some(run)) = (&result.step, &result.state.run) else {
        return String::new();
    };
    let what = match kind {
        TestKind::Check => "tried",
        TestKind::Stability => "proved",
        TestKind::Comparison => "compared",
    };
    let power = run.power_limit_mw.map(|mw| format!(" at {} W", (mw + 500) / 1000));
    format!("{}{} is {what}", offset_words(run.offset_khz), power.unwrap_or_default())
}

impl Session {
    /// Answers `start_search`, `next_search_step`, `cancel_search` or
    /// `discard_search`. Reached only by a client found to hold `tune`.
    pub(super) fn search_write(&self, method: Method, params: Value) -> Result<Value, Failure> {
        let call = format!("{} by {}", method.name(), self.who());
        let Some(engine) = self.engine() else {
            log::line(&format!("search: {call}: not attempted: {STARTING_MESSAGE}"));
            return Err(starting());
        };
        let outcome = logged_on_panic(&call, || match method {
            Method::StartSearch => self.start_search(&engine, &call, params),
            Method::NextSearchStep => self.next_search_step(&engine, &call, params),
            Method::CancelSearch => self.cancel_search(&engine, &call, params),
            Method::DiscardSearch => self.discard_search(&engine, &call, params),
            // `dispatch` sends no other method here.
            _ => Err((
                format!("{call}: not attempted: this method does not change a search"),
                (ErrorCode::Internal, "this method is answered elsewhere".to_owned()),
            )),
        });
        let (line, answer) = match outcome {
            Ok((line, result)) => (line, Ok(result)),
            Err((line, failure)) => (format!("{line} ({})", code_name(failure.0)), Err(failure)),
        };
        if !line.is_empty() {
            log::line(&format!("search: {line}"));
        }
        answer
    }

    fn start_search(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::StartSearch>(params).map_err(|failure| unread(call, failure))?;
        let pci = engine.system().gpu(&p.gpu).and_then(|gpu| gpu.pci);
        let (id, change) = self
            .ctx
            .slot
            .change_hardware(|| engine.start_search(&p.gpu, p.goal, &p.load_version, p.resume))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let line = format!("{call}: {}", if p.resume { "goes on" } else { "started" });
        let result = m::StartSearchResult { id, pci, state: change.state };
        Ok((line, reply::<m::StartSearch>(result).map_err(|failure| unsent(call, failure))?))
    }

    /// **Writes to hardware**: the values of the next step, or what came of
    /// the search.
    fn next_search_step(&self, engine: &Engine, call: &str, params: Value) -> Written {
        let p = parse::<m::NextSearchStep>(params).map_err(|failure| unread(call, failure))?;
        let (step, change) = self
            .ctx
            .slot
            .change_hardware(|| engine.next_search_step(p.id))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let result = m::NextSearchStepResult { step, state: change.state };
        let line = step_line(&result);
        Ok((line, reply::<m::NextSearchStep>(result).map_err(|failure| unsent(call, failure))?))
    }

    /// **Applies again what was applied before**, at once or when the load
    /// under way has ended.
    fn cancel_search(&self, engine: &Engine, call: &str, params: Value) -> Written {
        parse::<m::CancelSearch>(params).map_err(|failure| unread(call, failure))?;
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.cancel_search(self.who()))
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let result = m::CancelSearchResult { state: change.state };
        let line = format!("{call}: done");
        Ok((line, reply::<m::CancelSearch>(result).map_err(|failure| unsent(call, failure))?))
    }

    fn discard_search(&self, engine: &Engine, call: &str, params: Value) -> Written {
        parse::<m::DiscardSearch>(params).map_err(|failure| unread(call, failure))?;
        let change = self
            .ctx
            .slot
            .change_hardware(|| engine.discard_search())
            .map_err(|why| not_made(call, why))?
            .map_err(|error| refused(call, &error))?;
        log_engine_lines(&change.lines);
        let result = m::DiscardSearchResult { state: change.state };
        let line = format!("{call}: done");
        Ok((line, reply::<m::DiscardSearch>(result).map_err(|failure| unsent(call, failure))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_logged_with_the_power_limit_the_search_set() {
        let event = include_str!("../../../../schemas/search_fitting.event.json");
        let event: Value = serde_json::from_str(event).unwrap();
        let said = |kind: &str, limit: Option<u32>| {
            let step = serde_json::json!({ "do": "test", "id": 7, "kind": kind, "work": "compare", "seconds": 540 });
            let mut state = event["data"]["state"].clone();
            state["run"]["power_limit_mw"] = serde_json::json!(limit);
            let result = serde_json::json!({ "step": step, "state": state });
            step_line(&serde_json::from_value(result).unwrap())
        };
        assert_eq!(said("comparison", Some(128_000)), "+120 MHz at 128 W is compared");
        assert_eq!(said("stability", Some(128_000)), "+120 MHz at 128 W is proved");
        assert_eq!(said("comparison", None), "+120 MHz is compared");
    }
}

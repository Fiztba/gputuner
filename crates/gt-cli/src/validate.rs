//! `gputuner test`: tests of a tune (`docs/ARCHITECTURE.md`, "Milestone 3:
//! validation").
//!
//! - `test` shows, from `get_test`, a test under way and the newest results.
//! - `test stability [--yes]` tests what is applied to a GPU now, or its own
//!   settings when nothing is: it announces the test to the service, starts
//!   `gputuner-load.exe` from its own folder, hands on what that says, and
//!   prints what the service made of it ([`follow`]). Without `--yes` it
//!   says what the test does and sends nothing.
//! - `test compare [--yes]` measures in the same way how much faster what is
//!   applied makes the GPU: the service switches it off and on meanwhile.
//! - `test cancel` stops a test under way, whoever runs it.
//!
//! This program is the one that runs the load, for the window as well. The
//! load knows nothing of the service.

use gt_core::validation::{TestKind, TestResult, TestState};
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::{gpus_of, the_one};
use crate::usage;

pub(crate) mod follow;
pub(crate) mod load;
pub(crate) mod text;

/// `test stability`, as the user types it.
pub(crate) const STABILITY: &str = "test stability";
/// `test compare`, as the user types it.
pub(crate) const COMPARE: &str = "test compare";
/// `test cancel`, as the user types it.
pub(crate) const CANCEL: &str = "test cancel";

/// What `test` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Show the test under way and the newest results.
    Show,
    /// Say what the stability test does, or with `yes` run it.
    Stability {
        /// `--yes` was given.
        yes: bool,
    },
    /// Say what the comparison does, or with `yes` run it.
    Compare {
        /// `--yes` was given.
        yes: bool,
    },
    /// Stop the test under way.
    Cancel,
}

/// A `test` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    /// What to do.
    pub action: Action,
    /// The GPU named with `--gpu`.
    pub gpu: Option<String>,
}

impl Action {
    /// Whether only the service can do it.
    pub fn changes_something(self) -> bool {
        matches!(self, Self::Stability { yes: true } | Self::Compare { yes: true } | Self::Cancel)
    }

    /// The test it runs, or would run with `--yes`; `None` for the others.
    fn runs(self) -> Option<(TestKind, bool)> {
        match self {
            Self::Stability { yes } => Some((TestKind::Stability, yes)),
            Self::Compare { yes } => Some((TestKind::Comparison, yes)),
            Self::Show | Self::Cancel => None,
        }
    }

    /// The command as the user types it, for messages.
    pub fn command(self) -> &'static str {
        match self {
            Self::Show => "test",
            Self::Stability { .. } => STABILITY,
            Self::Compare { .. } => COMPARE,
            Self::Cancel => CANCEL,
        }
    }
}

/// Parses what follows `test`. `yes` says whether `--yes` was given.
pub fn parse(words: &[&str], gpu: Option<&str>, yes: bool) -> Result<Test, CliError> {
    let action = match words {
        [] => Action::Show,
        ["stability"] => Action::Stability { yes },
        ["compare"] => Action::Compare { yes },
        ["cancel"] => Action::Cancel,
        [known @ ("stability" | "compare" | "cancel"), ..] => {
            return Err(usage(format!("too many arguments for 'test {known}'")))
        }
        [other, ..] => {
            return Err(usage(format!("unknown test '{other}' (use: stability, compare, cancel)")))
        }
    };
    if yes && action.runs().is_none() {
        return Err(usage("--yes applies only to 'test stability' and 'test compare'"));
    }
    if gpu.is_some() && action.runs().is_none() {
        return Err(usage("--gpu applies only to 'test stability' and 'test compare'"));
    }
    Ok(Test { action, gpu: gpu.map(str::to_owned) })
}

/// What the user is told when a method about a test fails.
pub(crate) fn explain(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, message } => match code.as_str() {
            "unknown_method" => CliError::TestServiceTooOld { method },
            "access_denied" => CliError::TestNotPermitted(message),
            _ => CliError::Refused(message),
        },
        other => other,
    }
}

/// The state in a reply.
pub(crate) fn state_of(reply: &Value) -> Result<TestState, CliError> {
    serde_json::from_value(reply["state"].clone())
        .map_err(|error| CliError::Data(format!("the state of the tests could not be read: {error}")))
}

/// What a form answers without any source: a test without `--yes`. `None`
/// for every other form.
pub fn without_source(test: &Test, json: bool) -> Option<String> {
    let (kind, false) = test.action.runs()? else { return None };
    let said = text::before_start(kind);
    Some(if json {
        pretty(&json!({ "action": kind, "started": false, "text": said }))
    } else {
        said
    })
}

/// Runs a `test` command against `source` in the real world.
pub fn run(source: &mut dyn Source, test: &Test, json: bool) -> Result<String, CliError> {
    run_in(source, test, json, &mut load::Console::new())
}

/// [`run`] in `world`.
pub(crate) fn run_in(
    source: &mut dyn Source,
    test: &Test,
    json: bool,
    world: &mut dyn follow::World,
) -> Result<String, CliError> {
    let name = source.name();
    match test.action {
        Action::Show => {
            let reply = source.call(Method::GetTest, json!({})).map_err(explain)?;
            let state = state_of(&reply)?;
            if json {
                return Ok(pretty(&json!({ "source": name, "state": reply["state"] })));
            }
            let names = names_of(source);
            Ok(text::show(name, &state, &names, world.now_unix_s()))
        }
        Action::Stability { yes: false } | Action::Compare { yes: false } => {
            Ok(without_source(test, json).unwrap_or_default())
        }
        Action::Stability { yes: true } | Action::Compare { yes: true } => {
            let kind = match test.action {
                Action::Compare { .. } => TestKind::Comparison,
                _ => TestKind::Stability,
            };
            let system = source.call(Method::GetSystem, json!({}))?;
            let gpu = the_one(gpus_of(&system), test.gpu.as_deref(), test.action.command())?;
            let result = follow::test(source, &gpu.id, kind, world)?;
            finish(source, &gpu.label(), &result, json)
        }
        Action::Cancel => {
            let reply = source.call(Method::CancelTest, json!({})).map_err(explain)?;
            if json {
                return Ok(pretty(&json!({ "source": name, "state": reply["state"] })));
            }
            Ok("The test is told to stop.\n".to_owned())
        }
    }
}

/// The names of the stored profiles by id, as far as they can be read.
fn names_of(source: &mut dyn Source) -> Vec<(String, String)> {
    let Ok(reply) = source.call(Method::ListProfiles, json!({})) else { return Vec::new() };
    let pair = |profile: &Value| {
        Some((profile["id"].as_str()?.to_owned(), profile["name"].as_str()?.to_owned()))
    };
    crate::commands::list(&reply["profiles"]).iter().filter_map(pair).collect()
}

/// The report of a test that has ended. Only a pass is a success, and a
/// comparison that ran to its end.
fn finish(
    source: &mut dyn Source,
    gpu: &str,
    result: &TestResult,
    json: bool,
) -> Result<String, CliError> {
    use gt_core::validation::TestOutcome;
    let report = if json {
        pretty(&json!({ "source": source.name(), "result": result }))
    } else {
        text::report(gpu, result)
    };
    match result.outcome {
        TestOutcome::Passed | TestOutcome::Measured => Ok(report),
        TestOutcome::Failed => {
            Err(CliError::TestUnfinished { report, why: "the test failed".to_owned() })
        }
        TestOutcome::NotFinished => Err(CliError::TestUnfinished {
            report,
            why: "the test was not finished, so it says nothing".to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests;

//! `gputuner tune auto`: the auto-tuner (`docs/ARCHITECTURE.md`, "Milestone
//! 6: the auto-tuner").
//!
//! - `tune auto` says what the auto-tuner does and shows, from `get_search`,
//!   a search under way, one that was cut short, and how the last one ended,
//!   with where its profile stands now ([`Standing`]).
//! - `tune auto --yes` runs a search for a higher clock, `tune auto quieter
//!   --yes` one for less power, and `tune auto memory --yes` one for a higher
//!   memory clock: it begins it with `start_search`, asks for each step with `next_search_step`, and runs the load of each
//!   as `test` does ([`run`]). The service decides, writes and judges.
//! - `tune auto continue --yes` goes on with a search that was cut short, below
//!   the value it was at: the machine went down under it, or it was stopped.
//! - `tune auto stop` stops one, whoever runs it; `tune auto discard` forgets
//!   one that was cut short, and the last result.
//!
//! A value that fails resets the graphics driver, and the service then opens
//! the driver anew and has every client connect again: that is an ordinary
//! event here ([`link`]).

use gt_core::search::{SearchGoal, SearchOutcome, SearchResult, SearchState};
use gt_core::ProfileState;
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::{gpus_of, the_one};
use crate::usage;

pub(crate) mod link;
pub(crate) mod run;
pub(crate) mod text;

use text::Standing;

/// `tune auto`, as the user types it.
pub(crate) const AUTO: &str = "tune auto";

/// What `tune auto` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Say what it does and how it stands.
    Show,
    /// Run a search for this.
    Run(SearchGoal),
    /// Go on with the one that was cut short.
    Continue,
    /// Stop the search under way.
    Stop,
    /// Forget a search that was cut short, and the last result.
    Discard,
}

/// A `tune auto` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Auto {
    /// What to do.
    pub action: Action,
    /// The GPU named with `--gpu`.
    pub gpu: Option<String>,
}

impl Action {
    /// Whether only the service can do it.
    pub fn changes_something(self) -> bool {
        self != Self::Show
    }

    /// The command as the user types it, for messages.
    pub fn command(self) -> &'static str {
        match self {
            Self::Show | Self::Run(SearchGoal::Faster) => AUTO,
            Self::Run(SearchGoal::Quieter) => "tune auto quieter",
            Self::Run(SearchGoal::Memory) => "tune auto memory",
            Self::Continue => "tune auto continue",
            Self::Stop => "tune auto stop",
            Self::Discard => "tune auto discard",
        }
    }
}

/// Parses what follows `tune auto`. `yes` says whether `--yes` was given.
pub fn parse(words: &[&str], gpu: Option<&str>, yes: bool) -> Result<Auto, CliError> {
    let action = match words {
        [] | ["faster"] if yes => Action::Run(SearchGoal::Faster),
        [] => Action::Show,
        ["quieter"] if yes => Action::Run(SearchGoal::Quieter),
        ["memory"] if yes => Action::Run(SearchGoal::Memory),
        ["continue"] if yes => Action::Continue,
        [known @ ("faster" | "quieter" | "memory" | "continue")] => {
            return Err(usage(format!(
                "'tune auto {known}' needs --yes: it runs the GPU at full power until something \
                 fails, as 'tune auto' says"
            )))
        }
        ["stop"] => Action::Stop,
        ["discard"] => Action::Discard,
        [known @ ("faster" | "quieter" | "memory" | "continue" | "stop" | "discard"), ..] => {
            return Err(usage(format!("too many arguments for 'tune auto {known}'")))
        }
        [other, ..] => {
            return Err(usage(format!(
                "unknown auto-tuner action '{other}' (use: faster, quieter, memory, continue, stop, \
                 discard)"
            )))
        }
    };
    let runs = matches!(action, Action::Run(_) | Action::Continue);
    if (yes || gpu.is_some()) && !runs {
        let option = if yes { "--yes" } else { "--gpu" };
        return Err(usage(format!("{option} applies only to 'tune auto' when it starts or continues")));
    }
    Ok(Auto { action, gpu: gpu.map(str::to_owned) })
}

/// What the user is told when a method of a search fails.
pub(crate) fn explain(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, message } => match code.as_str() {
            "unknown_method" => CliError::AutoTuneServiceTooOld { method },
            "access_denied" => CliError::TestNotPermitted(message),
            _ => CliError::Refused(message),
        },
        other => other,
    }
}

/// The state in a reply.
pub(crate) fn state_of(reply: &Value) -> Result<SearchState, CliError> {
    serde_json::from_value(reply["state"].clone())
        .map_err(|error| CliError::Data(format!("the state of the auto-tuner could not be read: {error}")))
}

/// Runs a `tune auto` command against `source` in the real world.
pub fn run(source: &mut dyn Source, auto: &Auto, json: bool) -> Result<String, CliError> {
    run_in(source, auto, json, &mut run::Real::new())
}

/// [`run`] in `world`.
pub(crate) fn run_in(
    source: &mut dyn Source,
    auto: &Auto,
    json: bool,
    world: &mut dyn run::World,
) -> Result<String, CliError> {
    let name = source.name();
    let simple = |source: &mut dyn Source, method| source.call(method, json!({})).map_err(explain);
    match auto.action {
        Action::Show => {
            let reply = simple(source, Method::GetSearch)?;
            let state = state_of(&reply)?;
            Ok(if json {
                pretty(&json!({ "source": name, "state": reply["state"] }))
            } else {
                let standing = standing_of(source, &state);
                text::show(&state, standing, world.now_unix_s())
            })
        }
        Action::Run(_) | Action::Continue => {
            let system = source.call(Method::GetSystem, json!({}))?;
            let gpu = the_one(gpus_of(&system), auto.gpu.as_deref(), auto.action.command())?;
            let (goal, resume) = match auto.action {
                Action::Run(goal) => (goal, false),
                _ => (goal_left(&state_of(&simple(source, Method::GetSearch)?)?), true),
            };
            let result = run::search(source, &gpu.id, goal, resume, world)?;
            finish(name, &gpu.label(), &result, json)
        }
        Action::Stop | Action::Discard => {
            let stop = auto.action == Action::Stop;
            let method = if stop { Method::CancelSearch } else { Method::DiscardSearch };
            let reply = simple(source, method)?;
            if json {
                return Ok(pretty(&json!({ "source": name, "state": reply["state"] })));
            }
            let still = state_of(&reply)?.run.is_some();
            Ok(match (stop, still) {
                (true, true) => "The auto-tuner is told to stop.\n",
                (true, false) => "The auto-tuner has stopped.\n",
                (false, _) => "Forgotten.\n",
            }
            .to_owned())
        }
    }
}

/// Where the profile of the last result stands, as far as the service says:
/// only what found something has one, and it is not shown while a search is
/// under way.
fn standing_of(source: &mut dyn Source, state: &SearchState) -> Standing {
    let found = state.last.as_ref().filter(|_| state.run.is_none());
    let Some((gpu, profile)) = found.and_then(|last| Some((&last.gpu, last.profile.as_ref()?))) else {
        return Standing::Unknown;
    };
    let Ok(tuning) = source.call(Method::GetTuningState, json!({ "gpu": gpu })) else {
        return Standing::Unknown;
    };
    if !tuning["state"].is_object() || tuning["state"]["status"] == "unknown" {
        return Standing::Unknown;
    }
    if tuning["state"]["profile"] != json!(profile) {
        return Standing::NotApplied;
    }
    let Ok(listed) = source.call(Method::ListProfiles, json!({})) else { return Standing::Unknown };
    let profiles = crate::commands::list(&listed["profiles"]);
    match profiles.iter().find(|known| known["id"] == json!(profile)).map(|known| &known["state"]) {
        Some(state) if *state == json!(ProfileState::OnTrial) => Standing::OnTrial,
        Some(state) if *state == json!(ProfileState::Kept) => Standing::Kept,
        _ => Standing::Unknown,
    }
}

/// What the search that was cut short is for. With none the service says so.
fn goal_left(state: &SearchState) -> SearchGoal {
    state.left.as_ref().map_or(SearchGoal::Faster, |left| left.goal)
}

/// The report of a search that has ended. Only one that found something is a
/// success.
fn finish(source: &str, gpu: &str, result: &SearchResult, json: bool) -> Result<String, CliError> {
    let report = if json {
        pretty(&json!({ "source": source, "result": result }))
    } else {
        text::report(gpu, result)
    };
    let why = match result.outcome {
        SearchOutcome::Found => return Ok(report),
        SearchOutcome::Nothing => match result.goal {
            SearchGoal::Faster => "nothing faster was found",
            SearchGoal::Quieter => "nothing that saves power was found",
            SearchGoal::Memory => "no faster memory clock was found",
        },
        SearchOutcome::OwnErrors => "this GPU makes errors at its own settings",
        SearchOutcome::Stopped | SearchOutcome::Ended => "the auto-tuner did not finish",
    };
    Err(CliError::TestUnfinished { report, why: why.to_owned() })
}

#[cfg(test)]
mod tests;

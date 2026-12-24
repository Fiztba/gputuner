//! The auto-tuner's search, as clients see it and as it is stored
//! ("Milestone 6: the auto-tuner" in `docs/ARCHITECTURE.md`). Plain data.
//!
//! The service decides, writes and judges; a client runs the load. A search
//! is a row of steps, each a test ([`crate::validation`]) of the values the
//! service has put in force for it.

use serde::{Deserialize, Serialize};

use crate::identity::GpuId;
use crate::validation::TestKind;

/// What a search is to make of the GPU. Serialised as a plain `snake_case`
/// string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchGoal {
    /// The highest core clock that holds, with the limits as they are.
    Faster,
    /// The least power at which the GPU is as fast as at its own settings.
    Quieter,
    /// The highest memory clock that holds and still makes the memory faster,
    /// with everything else as it is.
    Memory,
}

/// What a search does now. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchStage {
    /// The GPU's own curve under the hard load: it warms up, and has to be
    /// free of errors.
    Settling,
    /// Up, a step at a time, until something fails.
    Climbing,
    /// The comparisons that find the least power (only [`SearchGoal::Quieter`]).
    Fitting,
    /// The stability test of what is to be offered.
    Proving,
    /// The comparison with the GPU's own curve.
    Comparing,
    /// The graphics driver was reset: until the GPU answers again.
    Recovering,
}

/// How a value failed. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchFault {
    /// The GPU gave a wrong answer.
    Wrong,
    /// The graphics driver was reset, or crashed.
    Reset,
    /// The machine went down.
    WentDown,
    /// The user stopped the search there, and went on below it.
    Stopped,
}

/// A value that did not hold. Here and in the other types of a search,
/// `offset_khz` is of the clock the search looks for: the memory's with
/// [`SearchGoal::Memory`], else the core's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFailure {
    /// What the clock was raised by, in kHz.
    pub offset_khz: i32,
    /// The voltage limit with it, in microvolts, where there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_uv: Option<u32>,
    /// The power limit the search had set, in milliwatts, where it had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_limit_mw: Option<u32>,
    /// What the search did.
    pub stage: SearchStage,
    /// After how many seconds of that step.
    pub after_s: u32,
    /// How.
    pub fault: SearchFault,
    /// In a sentence.
    pub detail: String,
}

/// A value that failed an earlier test with the same graphics driver, though
/// it asked no more of the GPU than what a search found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedBefore {
    /// What the clock was raised by, in kHz.
    pub offset_khz: i32,
    /// After how many seconds of the test; 0 when that is not known.
    pub after_s: u32,
    /// When, in seconds since the Unix epoch.
    pub at_unix_s: u64,
}

/// A search under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchRun {
    /// Its number, which the client that runs it names.
    pub id: u64,
    /// The GPU it runs on.
    pub gpu: GpuId,
    /// What it is to find.
    pub goal: SearchGoal,
    /// What it does now.
    pub stage: SearchStage,
    /// What the clock is raised by in this step, in kHz.
    pub offset_khz: i32,
    /// The voltage limit of this step, in microvolts, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_uv: Option<u32>,
    /// The power limit the search has set for this step, in milliwatts,
    /// where it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_limit_mw: Option<u32>,
    /// The highest value that held on the way up, in kHz.
    pub held_khz: Option<i32>,
    /// With [`SearchGoal::Memory`], once a value has held: how much faster the
    /// memory was at the last one than before the first, in hundredths of a
    /// percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_gain_hundredths: Option<i32>,
    /// The values that did not hold, in order.
    pub failures: Vec<SearchFailure>,
    /// When it began, in seconds since the Unix epoch.
    pub started_at_unix_s: u64,
    /// About how long it still takes when nothing more fails, in seconds.
    pub left_s: u32,
    /// Whether it has been told to stop.
    pub stopping: bool,
}

/// What a search came to. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchOutcome {
    /// A value that holds and gains something: it is applied, as a profile
    /// on trial.
    Found,
    /// Nothing higher held, or what held gains nothing.
    Nothing,
    /// The GPU makes errors at its own settings.
    OwnErrors,
    /// The user stopped it.
    Stopped,
    /// Something else ended it.
    Ended,
}

/// How a search ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    /// The GPU.
    pub gpu: GpuId,
    /// What it was to find.
    pub goal: SearchGoal,
    /// What it came to.
    pub outcome: SearchOutcome,
    /// Why, as a plain sentence.
    pub detail: String,
    /// When it ended, in seconds since the Unix epoch.
    pub at_unix_s: u64,
    /// What it found, in kHz; `None` for every outcome but `found`.
    pub offset_khz: Option<i32>,
    /// The voltage limit it found with it, in microvolts, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_uv: Option<u32>,
    /// The power limit it found with it, in milliwatts, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_limit_mw: Option<u32>,
    /// The id of the profile that holds it, with its two results.
    pub profile: Option<String>,
    /// The values that did not hold, in order.
    pub failures: Vec<SearchFailure>,
    /// With `found`: the lowest value at or below it that had failed before.
    /// Then one pass says little.
    #[serde(default)]
    pub failed_before: Option<FailedBefore>,
}

/// A search that was cut short, which can be gone on with below the value it
/// was at: the machine went down under it, or the user stopped it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchLeft {
    /// The GPU.
    pub gpu: GpuId,
    /// What it was to find.
    pub goal: SearchGoal,
    /// The value it happened at, in kHz.
    pub offset_khz: i32,
    /// Whether the user stopped it; else the machine went down.
    #[serde(default)]
    pub stopped: bool,
}

/// The search under way, one that was cut short, and how the last one ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchState {
    /// The search under way; at most one on the machine.
    pub run: Option<SearchRun>,
    /// One that was cut short, until it is gone on with, discarded or
    /// replaced by another.
    pub left: Option<SearchLeft>,
    /// How the last one ended. One the user stopped is not kept.
    pub last: Option<SearchResult>,
}

/// The work the load is to do for a step. Serialised as a plain `snake_case`
/// string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadWork {
    /// The stability test's cycle.
    Cycle,
    /// The search's own: more of the quick changes between work and rest.
    Hard,
    /// That of a search for the memory clock: every kind of work, and more
    /// memory than the others. It says how fast the memory was.
    Memory,
    /// The comparison's pieces.
    Compare,
}

/// What a client that runs a search does next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum SearchStep {
    /// Run this test: its values are in force, and it has begun.
    Test {
        /// The test's number, for `report_test` and `end_test`.
        id: u64,
        /// Which test.
        kind: TestKind,
        /// What the load does.
        work: LoadWork,
        /// How long it is to run at most, in seconds.
        seconds: u32,
    },
    /// Ask again in a second: the GPU does not answer yet.
    Wait,
    /// Nothing more: the search has ended.
    Done {
        /// How.
        result: SearchResult,
    },
}

/// `+90 MHz`.
pub fn offset_words(offset_khz: i32) -> String {
    format!("{:+} MHz", offset_khz / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_says_what_to_do_in_one_word() {
        let test =
            SearchStep::Test { id: 7, kind: TestKind::Check, work: LoadWork::Hard, seconds: 60 };
        assert_eq!(
            serde_json::to_string(&test).unwrap(),
            r#"{"do":"test","id":7,"kind":"check","work":"hard","seconds":60}"#
        );
        assert_eq!(serde_json::to_string(&SearchStep::Wait).unwrap(), r#"{"do":"wait"}"#);
        assert_eq!(serde_json::from_str::<SearchStep>(r#"{"do":"wait"}"#).unwrap(), SearchStep::Wait);
    }

    #[test]
    fn a_value_reads_as_the_window_says_it() {
        assert_eq!((offset_words(90_000), offset_words(0)), ("+90 MHz".into(), "+0 MHz".into()));
    }
}

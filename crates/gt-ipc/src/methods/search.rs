//! The methods and the event of the auto-tuner's search ("Milestone 6: the
//! auto-tuner" in `docs/ARCHITECTURE.md`).
//!
//! A client that runs a search begins it with `start_search` and then asks
//! again and again for the next step (`next_search_step`), which puts the
//! values to try in force and begins their test. It runs that test's load as
//! for any other (`report_test`, `switch_test`, `end_test`). Any client may
//! follow the search through `get_search` and the `search` event, and stop
//! it with `cancel_search`.

use gt_core::search::{SearchGoal, SearchState, SearchStep};
use gt_core::{GpuId, PciIds};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients at every change of a search.
pub const SEARCH_EVENT: &str = "search";

method_spec!(/** `get_search`. */ GetSearch, "get_search", GetSearchParams, GetSearchResult);
method_spec!(/** `start_search`. */ StartSearch, "start_search", StartSearchParams, StartSearchResult);
method_spec!(
    /** `next_search_step`. */
    NextSearchStep,
    "next_search_step",
    NextSearchStepParams,
    NextSearchStepResult
);
method_spec!(/** `cancel_search`. */ CancelSearch, "cancel_search", CancelSearchParams, CancelSearchResult);
method_spec!(
    /** `discard_search`. */
    DiscardSearch,
    "discard_search",
    DiscardSearchParams,
    DiscardSearchResult
);

/// Parameters of `get_search` (none). Open to every client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSearchParams {}

/// Result of `get_search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSearchResult {
    /// The search under way, one that was cut short, and the last result.
    pub state: SearchState,
}

/// Parameters of `start_search`. Needs the `tune` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartSearchParams {
    /// The GPU to search on.
    pub gpu: GpuId,
    /// What to find.
    pub goal: SearchGoal,
    /// The version of the load the client will run.
    pub load_version: String,
    /// Whether to go on with the search that was cut short, below the value
    /// it happened at.
    #[serde(default)]
    pub resume: bool,
}

/// Result of `start_search`: the search is under way, nothing is written to
/// hardware yet, and the client asks for the first step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartSearchResult {
    /// The search's number, for `next_search_step`.
    pub id: u64,
    /// The PCI ids of the GPU, by which the load finds it.
    pub pci: Option<PciIds>,
    /// The state, as `get_search` gives it.
    pub state: SearchState,
}

/// Parameters of `next_search_step`. Needs the `tune` level. **Writes to
/// hardware**: the values of the step, or at the end what came of the search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextSearchStepParams {
    /// The search's number.
    pub id: u64,
}

/// Result of `next_search_step`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextSearchStepResult {
    /// What the client does now.
    pub step: SearchStep,
    /// The state, as `get_search` gives it.
    pub state: SearchState,
}

/// Parameters of `cancel_search` (none). Needs the `tune` level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelSearchParams {}

/// Result of `cancel_search`: the state afterwards. A search in the middle of
/// a test ends when its load has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelSearchResult {
    /// The state, as `get_search` gives it.
    pub state: SearchState,
}

/// Parameters of `discard_search` (none). Needs the `tune` level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardSearchParams {}

/// Result of `discard_search`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardSearchResult {
    /// The state, as `get_search` gives it.
    pub state: SearchState,
}

/// `data` of the [`SEARCH_EVENT`] event: the new state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchEvent {
    /// The state, as `get_search` gives it.
    pub state: SearchState,
}

//! The methods and the event of the tests of a tune ("Milestone 3:
//! validation" in `docs/ARCHITECTURE.md`).
//!
//! A client that runs a test announces it with `start_test`, runs the load
//! itself, says once a second how far it is with `report_test`, and says how
//! the load ended with `end_test`. A comparison has the tune switched off and
//! on in between with `switch_test`. Any client may follow the test through
//! `get_test` and the `test` event, and stop it with `cancel_test`.

use gt_core::validation::{LoadEnd, Measured, Side, TestKind, TestResult, TestState};
use gt_core::{GpuId, PciIds};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

/// Name of the event sent to subscribed clients at every change of a test.
pub const TEST_EVENT: &str = "test";

method_spec!(/** `get_test`. */ GetTest, "get_test", GetTestParams, GetTestResult);
method_spec!(/** `start_test`. */ StartTest, "start_test", StartTestParams, StartTestResult);
method_spec!(/** `report_test`. */ ReportTest, "report_test", ReportTestParams, ReportTestResult);
method_spec!(/** `switch_test`. */ SwitchTest, "switch_test", SwitchTestParams, SwitchTestResult);
method_spec!(/** `end_test`. */ EndTest, "end_test", EndTestParams, EndTestResult);
method_spec!(/** `cancel_test`. */ CancelTest, "cancel_test", CancelTestParams, CancelTestResult);

/// Parameters of `get_test` (none). Open to every client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTestParams {}

/// Result of `get_test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTestResult {
    /// The test under way and the newest results.
    pub state: TestState,
}

/// Parameters of `start_test`. Needs the `tune` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTestParams {
    /// The GPU to test, with what is applied to it now.
    pub gpu: GpuId,
    /// Which test.
    pub kind: TestKind,
    /// The version of the load the client will run.
    pub load_version: String,
}

/// Result of `start_test`: the test is under way, and the client starts its
/// load now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTestResult {
    /// The test's number, for every later call about it.
    pub id: u64,
    /// How long the load is to run at most, in seconds.
    pub seconds: u32,
    /// The PCI ids of the GPU, by which the load finds it.
    pub pci: Option<PciIds>,
    /// The state, as `get_test` gives it.
    pub state: TestState,
}

/// Parameters of `report_test`, sent about once a second. Needs the `tune`
/// level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportTestParams {
    /// The test's number.
    pub id: u64,
    /// What the load does now, in its own word.
    pub phase: String,
    /// How many answers it has checked so far.
    pub checks: u64,
    /// How much of the GPU's memory it tests, in bytes.
    pub memory_bytes: Option<u64>,
}

/// Result of `report_test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportTestResult {
    /// Whether the load is to stop now: the test was cancelled, or has
    /// ended already.
    pub stop: bool,
    /// Whether the load has had its time and is to end as one whose time is
    /// up: the test has run long enough, and the heat has settled.
    #[serde(default)]
    pub enough: bool,
}

/// Parameters of `switch_test`: has the settings in force that the next piece
/// of a comparison measures. Needs the `tune` level. **Writes to hardware**:
/// for `own` what was there before the tune, for `tune` the tune again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchTestParams {
    /// The test's number.
    pub id: u64,
    /// The piece that is next, counted from 1.
    pub piece: u32,
    /// What it measures.
    pub side: Side,
}

/// Result of `switch_test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchTestResult {
    /// Whether the load is to stop now, as in `report_test`. When not, the
    /// settings asked for are in force and were read back.
    pub stop: bool,
}

/// Parameters of `end_test`. Needs the `tune` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndTestParams {
    /// The test's number.
    pub id: u64,
    /// How the load ended.
    pub end: LoadEnd,
    /// What it said about that, as the end of a sentence.
    pub detail: Option<String>,
    /// Whether it checked every kind of work it was to check.
    pub every_kind_checked: bool,
    /// How many answers it checked.
    pub checks: u64,
    /// What a comparison measured, once it ran to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measured>,
    /// How fast the memory was, in bytes a second: with the work `memory` of
    /// a search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_bytes_per_s: Option<u64>,
}

/// Result of `end_test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndTestResult {
    /// What the test came to.
    pub result: TestResult,
    /// The state, as `get_test` gives it.
    pub state: TestState,
}

/// Parameters of `cancel_test` (none). Needs the `tune` level.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelTestParams {}

/// Result of `cancel_test`: the state afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelTestResult {
    /// The state, as `get_test` gives it.
    pub state: TestState,
}

/// `data` of the [`TEST_EVENT`] event: the new state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestEvent {
    /// The state, as `get_test` gives it.
    pub state: TestState,
}

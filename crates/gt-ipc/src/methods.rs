//! Typed parameters and results for the milestone-1 methods, all read-only.
//!
//! The envelopes in [`crate::envelope`] carry `params`, `result` and `data` as
//! loose JSON. The types here are what that JSON must contain for each method.
//! `schemas/` holds one example of every message; the tests in
//! `tests/schemas.rs` parse and re-emit each of them through these types.

use gt_core::{
    Baseline, CapabilitySet, CompatibilityReport, CpuInfo, GpuId, GpuIdentity, MachineInfo,
    PowerSource, TelemetrySample,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Name of the event sent to subscribed clients for every new sample.
pub const TELEMETRY_EVENT: &str = "telemetry";

/// The milestone-1 methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Protocol and build versions.
    Hello,
    /// Machine, CPU, power source and GPUs with capabilities.
    GetSystem,
    /// The recorded baseline of one GPU.
    GetBaseline,
    /// Latest sample per GPU.
    GetTelemetry,
    /// Ring buffer contents of one GPU.
    GetHistory,
    /// Start telemetry events on this connection.
    Subscribe,
    /// Stop telemetry events on this connection.
    Unsubscribe,
    /// Compatibility report as JSON.
    GetReport,
}

impl Method {
    /// Every method, in contract order.
    pub const ALL: [Method; 8] = [
        Method::Hello,
        Method::GetSystem,
        Method::GetBaseline,
        Method::GetTelemetry,
        Method::GetHistory,
        Method::Subscribe,
        Method::Unsubscribe,
        Method::GetReport,
    ];

    /// The name used in the request's `method` field.
    pub const fn name(self) -> &'static str {
        match self {
            Method::Hello => Hello::NAME,
            Method::GetSystem => GetSystem::NAME,
            Method::GetBaseline => GetBaseline::NAME,
            Method::GetTelemetry => GetTelemetry::NAME,
            Method::GetHistory => GetHistory::NAME,
            Method::Subscribe => Subscribe::NAME,
            Method::Unsubscribe => Unsubscribe::NAME,
            Method::GetReport => GetReport::NAME,
        }
    }

    /// Looks a method up by its wire name.
    pub fn from_name(name: &str) -> Option<Method> {
        Method::ALL.into_iter().find(|m| m.name() == name)
    }

    /// Whether the method changes anything. Always `false` in milestone 1.
    pub const fn is_mutating(self) -> bool {
        false
    }
}

/// Ties a method name to its parameter and result types.
pub trait MethodSpec {
    /// The matching [`Method`] value.
    const METHOD: Method;
    /// The wire name.
    const NAME: &'static str;
    /// Contents of the request's `params`.
    type Params: Serialize + DeserializeOwned;
    /// Contents of a successful response's `result`.
    type Result: Serialize + DeserializeOwned;
}

macro_rules! method_spec {
    ($(#[$doc:meta])* $marker:ident, $name:literal, $params:ty, $result:ty) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $marker;

        impl $marker {
            /// The wire name.
            pub const NAME: &'static str = $name;
        }

        impl MethodSpec for $marker {
            const METHOD: Method = Method::$marker;
            const NAME: &'static str = $name;
            type Params = $params;
            type Result = $result;
        }
    };
}

method_spec!(/** `hello`. */ Hello, "hello", HelloParams, HelloResult);
method_spec!(/** `get_system`. */ GetSystem, "get_system", GetSystemParams, GetSystemResult);
method_spec!(/** `get_baseline`. */ GetBaseline, "get_baseline", GetBaselineParams, GetBaselineResult);
method_spec!(/** `get_telemetry`. */ GetTelemetry, "get_telemetry", GetTelemetryParams, GetTelemetryResult);
method_spec!(/** `get_history`. */ GetHistory, "get_history", GetHistoryParams, GetHistoryResult);
method_spec!(/** `subscribe`. */ Subscribe, "subscribe", SubscribeParams, SubscribeResult);
method_spec!(/** `unsubscribe`. */ Unsubscribe, "unsubscribe", UnsubscribeParams, UnsubscribeResult);
method_spec!(/** `get_report`. */ GetReport, "get_report", GetReportParams, GetReportResult);

/// Parameters of `hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloParams {
    /// Protocol version the client speaks.
    pub protocol_version: u32,
    /// Free-text client name and version, for the service log only.
    #[serde(default)]
    pub client: Option<String>,
}

/// Result of `hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloResult {
    /// Protocol version the service speaks.
    pub protocol_version: u32,
    /// Service version.
    pub service_version: String,
    /// Build identifier, when the build recorded one.
    #[serde(default)]
    pub build: Option<String>,
}

/// Parameters of `get_system` (none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSystemParams {}

/// One GPU as listed by `get_system`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemGpu {
    /// Who the GPU is.
    pub identity: GpuIdentity,
    /// Name of the backend serving it, if any.
    #[serde(default)]
    pub backend: Option<String>,
    /// What can be read on it.
    pub capabilities: CapabilitySet,
}

/// Result of `get_system`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSystemResult {
    /// The machine.
    pub machine: MachineInfo,
    /// The processor.
    pub cpu: CpuInfo,
    /// Mains or battery.
    pub power_source: PowerSource,
    /// Every GPU found, any vendor.
    pub gpus: Vec<SystemGpu>,
}

/// Parameters of `get_baseline`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetBaselineParams {
    /// The GPU to look up.
    pub gpu: GpuId,
}

/// Result of `get_baseline`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetBaselineResult {
    /// The GPU the baseline belongs to.
    pub gpu: GpuId,
    /// The baseline, or `null` when none has been recorded yet.
    #[serde(default)]
    pub baseline: Option<Baseline>,
}

/// Parameters of `get_telemetry`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTelemetryParams {
    /// Restrict to one GPU; `null` means all.
    #[serde(default)]
    pub gpu: Option<GpuId>,
}

/// Latest sample of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuTelemetry {
    /// The GPU sampled.
    pub gpu: GpuId,
    /// Its latest sample, or `null` before the first one.
    #[serde(default)]
    pub sample: Option<TelemetrySample>,
}

/// Result of `get_telemetry`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTelemetryResult {
    /// One entry per GPU.
    pub gpus: Vec<GpuTelemetry>,
}

/// Parameters of `get_history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetHistoryParams {
    /// The GPU whose ring buffer is wanted.
    pub gpu: GpuId,
    /// Only samples with `timestamp_ms` greater than this; `null` means all.
    #[serde(default)]
    pub since_ms: Option<u64>,
    /// Keep only the newest this many samples; `null` means no cap.
    #[serde(default)]
    pub max_samples: Option<u32>,
}

/// Result of `get_history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetHistoryResult {
    /// The GPU the samples belong to.
    pub gpu: GpuId,
    /// Sampling interval in force.
    pub interval_ms: u32,
    /// Samples, oldest first.
    pub samples: Vec<TelemetrySample>,
    /// True when older matching samples were left out to fit a frame.
    #[serde(default)]
    pub truncated: bool,
}

/// Parameters of `subscribe`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeParams {
    /// GPUs to receive events for; `null` means all.
    #[serde(default)]
    pub gpus: Option<Vec<GpuId>>,
}

/// Result of `subscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeResult {
    /// Name of the event that will be sent.
    pub event: String,
    /// Sampling interval in force, so roughly one event per GPU per interval.
    pub interval_ms: u32,
}

/// Parameters of `unsubscribe` (none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsubscribeParams {}

/// Result of `unsubscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsubscribeResult {
    /// Whether the connection had a subscription to remove.
    pub was_subscribed: bool,
}

/// Parameters of `get_report` (none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetReportParams {}

/// Result of `get_report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetReportResult {
    /// The compatibility report.
    pub report: CompatibilityReport,
}

/// `data` of the [`TELEMETRY_EVENT`] event: one new sample of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    /// The GPU sampled.
    pub gpu: GpuId,
    /// The sample.
    pub sample: TelemetrySample,
}

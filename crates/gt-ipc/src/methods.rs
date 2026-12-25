//! Typed parameters and results for every method.
//!
//! Most of them only read. `set_adapter_rating` changes the service's own
//! settings file, `apply` and `revert` change hardware within the machine's
//! own limits, and `put_profile`, `delete_profile` and `keep` change the
//! stored profiles; [`Method::access`] says what each method needs. The
//! tuning methods and the `tuning` event are in the `tuning` submodule, the
//! profile methods and the `profiles` event in `profiles`.
//!
//! The envelopes in [`crate::envelope`] carry `params`, `result` and `data` as
//! loose JSON. The types here are what that JSON must contain for each method.
//! `schemas/` holds one example of every message; the tests in
//! `tests/schemas.rs` parse and re-emit each of them through these types.

use gt_core::{
    Baseline, BatteryAssistStats, CapabilitySet, CompatibilityReport, CpuInfo, GpuId, GpuIdentity,
    MachineInfo, MachineSettings, PowerSource, SystemSample, TelemetrySample,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

/// Name of the event sent to subscribed clients for every new sample.
pub const TELEMETRY_EVENT: &str = "telemetry";

/// Name of the event sent to subscribed clients once per sampling pass with
/// the system sample.
pub const SYSTEM_TELEMETRY_EVENT: &str = "system_telemetry";

/// What a client must be allowed to do to call a method. The service decides
/// a client's level from its token and never trusts the client. Levels are
/// ordered: a client may call a method when its level is at least the
/// method's ([`Access::allows`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// Any authenticated local user: everything that only reads.
    Read,
    /// SYSTEM, the service's own account or a local administrator (elevated
    /// or not): changes to the app's own stored settings that cannot raise a
    /// hardware limit.
    Configure,
    /// The same accounts as [`Access::Configure`]: changes to hardware that
    /// stay within the machine's own limits.
    Tune,
    /// An elevated administrator: changes beyond factory limits, and what
    /// leads up to them.
    Override,
}

impl Access {
    /// Every level, lowest first.
    pub const ALL: [Access; 4] =
        [Access::Read, Access::Configure, Access::Tune, Access::Override];

    /// True when a client holding this level may call a method that needs
    /// `required`.
    pub fn allows(self, required: Access) -> bool {
        self >= required
    }
}

/// The methods the service answers.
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
    /// The readings of one GPU over a longer time, as points.
    GetTrend,
    /// Start telemetry events on this connection.
    Subscribe,
    /// Stop telemetry events on this connection.
    Unsubscribe,
    /// Compatibility report as JSON.
    GetReport,
    /// Ring buffer contents of the system samples.
    GetSystemHistory,
    /// The machine settings.
    GetSettings,
    /// Store or clear the adapter rating in the service's settings file.
    SetAdapterRating,
    /// The controls of one GPU: range, current, applied, state.
    GetControls,
    /// Apply a set of values to one GPU, journal first, read back after.
    Apply,
    /// Put back what was there before this app's first change.
    Revert,
    /// What is applied to one GPU, and its newest incident.
    GetTuningState,
    /// The cap on the processor's frequency: what the power plan holds and
    /// what this app applied.
    GetCpuCap,
    /// Cap the processor's frequency on mains, journal first, read back after.
    SetCpuCap,
    /// Put back what the power plan held before this app's cap.
    ClearCpuCap,
    /// The adapter power budget's numbers, and a calibration under way.
    GetBudget,
    /// Start measuring the system reserve.
    StartCalibration,
    /// End a calibration under way; nothing is stored.
    CancelCalibration,
    /// Store, or forget, a system reserve the user enters.
    SetSystemReserve,
    /// Switch the adapter power budget on or off.
    SetBudgetEnabled,
    /// Store, or forget, the user's own total draw limit.
    SetTotalDrawLimit,
    /// Every stored profile.
    ListProfiles,
    /// Create a profile, or change one.
    PutProfile,
    /// Delete a profile that is not applied.
    DeleteProfile,
    /// Mark the profile that is applied to one GPU as kept.
    Keep,
    /// The power policies of one GPU, the platform controller's values and
    /// the power limit in force.
    GetPowerPolicies,
    /// The power-ceiling override's state on one GPU: the firmware image
    /// held, the map built from it, and what is in the driver key.
    GetOverride,
    /// Send one piece of a firmware image file for one GPU.
    PutFirmwareImage,
    /// Read one GPU's firmware image from the driver and keep it, on
    /// request only; nothing is read while a usable image is held.
    ReadFirmwareImage,
    /// Work out what an override request would write on one GPU, with every
    /// warning and everything that stands in the way. Writes nothing.
    PlanOverride,
    /// Write an override to one GPU's driver key: the proof, or ceilings.
    ApplyOverride,
    /// Delete this app's override values from one GPU's driver key.
    RemoveOverride,
    /// Keep the override that is on trial on one GPU.
    KeepOverride,
    /// Save and delete the override values in one GPU's driver key that
    /// this app did not write.
    RemoveForeignOverride,
    /// Restart one GPU's display adapter, so that the graphics driver loads
    /// again and reads its key: what puts a written override in force, and
    /// takes a removed one away, without a restart of Windows.
    ReloadDriver,
    /// The test of a tune under way, and the newest results.
    GetTest,
    /// Announce a test of what is applied to one GPU, or of its own
    /// settings: the client then runs the load.
    StartTest,
    /// Say how far the load of the test under way is.
    ReportTest,
    /// Have the settings in force that the next piece of a comparison
    /// measures: the tune, or what was there before it.
    SwitchTest,
    /// Say how the load of the test under way ended. A failure puts back
    /// what is applied.
    EndTest,
    /// Have the test under way stopped.
    CancelTest,
    /// The auto-tuner's search: the one under way, one that was cut short,
    /// and how the last one ended.
    GetSearch,
    /// Begin a search on one GPU, or go on with one that was cut short: the
    /// client then asks for its steps and runs their loads.
    StartSearch,
    /// Have the next value of the search in force, and say what to run.
    NextSearchStep,
    /// Have the search under way stopped: what was applied before is applied
    /// again.
    CancelSearch,
    /// Forget a search that was cut short, and how the last one ended.
    DiscardSearch,
    /// The frame times of one program of the client's own Windows session.
    GetFrames,
}

impl Method {
    /// Every method, in contract order.
    pub const ALL: [Method; 51] = [
        Method::Hello,
        Method::GetSystem,
        Method::GetBaseline,
        Method::GetTelemetry,
        Method::GetHistory,
        Method::Subscribe,
        Method::Unsubscribe,
        Method::GetReport,
        Method::GetSystemHistory,
        Method::GetSettings,
        Method::SetAdapterRating,
        Method::GetControls,
        Method::Apply,
        Method::Revert,
        Method::GetTuningState,
        Method::GetCpuCap,
        Method::SetCpuCap,
        Method::ClearCpuCap,
        Method::GetBudget,
        Method::StartCalibration,
        Method::CancelCalibration,
        Method::SetSystemReserve,
        Method::SetBudgetEnabled,
        Method::SetTotalDrawLimit,
        Method::ListProfiles,
        Method::PutProfile,
        Method::DeleteProfile,
        Method::Keep,
        Method::GetPowerPolicies,
        Method::GetOverride,
        Method::PutFirmwareImage,
        Method::ReadFirmwareImage,
        Method::PlanOverride,
        Method::ApplyOverride,
        Method::RemoveOverride,
        Method::KeepOverride,
        Method::RemoveForeignOverride,
        Method::ReloadDriver,
        Method::GetTest,
        Method::StartTest,
        Method::ReportTest,
        Method::SwitchTest,
        Method::EndTest,
        Method::CancelTest,
        Method::GetSearch,
        Method::StartSearch,
        Method::NextSearchStep,
        Method::CancelSearch,
        Method::DiscardSearch,
        Method::GetFrames,
        Method::GetTrend,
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
            Method::GetSystemHistory => GetSystemHistory::NAME,
            Method::GetSettings => GetSettings::NAME,
            Method::SetAdapterRating => SetAdapterRating::NAME,
            Method::GetControls => GetControls::NAME,
            Method::Apply => Apply::NAME,
            Method::Revert => Revert::NAME,
            Method::GetTuningState => GetTuningState::NAME,
            Method::GetCpuCap => GetCpuCap::NAME,
            Method::SetCpuCap => SetCpuCap::NAME,
            Method::ClearCpuCap => ClearCpuCap::NAME,
            Method::GetBudget => GetBudget::NAME,
            Method::StartCalibration => StartCalibration::NAME,
            Method::CancelCalibration => CancelCalibration::NAME,
            Method::SetSystemReserve => SetSystemReserve::NAME,
            Method::SetBudgetEnabled => SetBudgetEnabled::NAME,
            Method::SetTotalDrawLimit => SetTotalDrawLimit::NAME,
            Method::ListProfiles => ListProfiles::NAME,
            Method::PutProfile => PutProfile::NAME,
            Method::DeleteProfile => DeleteProfile::NAME,
            Method::Keep => Keep::NAME,
            Method::GetPowerPolicies => GetPowerPolicies::NAME,
            Method::GetOverride => GetOverride::NAME,
            Method::PutFirmwareImage => PutFirmwareImage::NAME,
            Method::ReadFirmwareImage => ReadFirmwareImage::NAME,
            Method::PlanOverride => PlanOverride::NAME,
            Method::ApplyOverride => ApplyOverride::NAME,
            Method::RemoveOverride => RemoveOverride::NAME,
            Method::KeepOverride => KeepOverride::NAME,
            Method::RemoveForeignOverride => RemoveForeignOverride::NAME,
            Method::ReloadDriver => ReloadDriver::NAME,
            Method::GetTest => GetTest::NAME,
            Method::StartTest => StartTest::NAME,
            Method::ReportTest => ReportTest::NAME,
            Method::SwitchTest => SwitchTest::NAME,
            Method::EndTest => EndTest::NAME,
            Method::CancelTest => CancelTest::NAME,
            Method::GetSearch => GetSearch::NAME,
            Method::StartSearch => StartSearch::NAME,
            Method::NextSearchStep => NextSearchStep::NAME,
            Method::CancelSearch => CancelSearch::NAME,
            Method::DiscardSearch => DiscardSearch::NAME,
            Method::GetFrames => GetFrames::NAME,
            Method::GetTrend => GetTrend::NAME,
        }
    }

    /// The access level a client needs to call the method. Every arm is
    /// spelled out so a new method cannot be given a level by accident.
    pub const fn access(self) -> Access {
        match self {
            Method::Hello
            | Method::GetSystem
            | Method::GetBaseline
            | Method::GetTelemetry
            | Method::GetHistory
            | Method::Subscribe
            | Method::Unsubscribe
            | Method::GetReport
            | Method::GetSystemHistory
            | Method::GetSettings
            | Method::GetControls
            | Method::GetTuningState
            | Method::GetCpuCap
            | Method::GetBudget
            | Method::ListProfiles
            | Method::GetPowerPolicies
            | Method::GetOverride
            | Method::PlanOverride
            | Method::GetTest
            | Method::GetSearch
            | Method::GetFrames
            | Method::GetTrend => Access::Read,
            Method::SetAdapterRating
            | Method::StartCalibration
            | Method::CancelCalibration
            | Method::SetSystemReserve
            | Method::SetBudgetEnabled
            | Method::SetTotalDrawLimit => Access::Configure,
            Method::Apply
            | Method::Revert
            | Method::PutProfile
            | Method::DeleteProfile
            | Method::Keep
            | Method::SetCpuCap
            | Method::ClearCpuCap
            | Method::StartTest
            | Method::ReportTest
            | Method::SwitchTest
            | Method::EndTest
            | Method::CancelTest
            | Method::StartSearch
            | Method::NextSearchStep
            | Method::CancelSearch
            | Method::DiscardSearch => Access::Tune,
            Method::PutFirmwareImage
            | Method::ReadFirmwareImage
            | Method::ApplyOverride
            | Method::RemoveOverride
            | Method::KeepOverride
            | Method::RemoveForeignOverride
            | Method::ReloadDriver => Access::Override,
        }
    }

    /// Looks a method up by its wire name.
    pub fn from_name(name: &str) -> Option<Method> {
        Method::ALL.into_iter().find(|m| m.name() == name)
    }

    /// Whether the method changes anything at all, the app's own settings
    /// and hardware included: true for every method that needs more than
    /// [`Access::Read`].
    pub const fn is_mutating(self) -> bool {
        !matches!(self.access(), Access::Read)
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

mod budget;
mod ceiling;
mod cpu_cap;
mod frames;
mod power;
mod profiles;
mod search;
mod trend;
mod tuning;
mod validation;

pub use ceiling::{
    ApplyOverride, ApplyOverrideParams, ApplyOverrideResult, GetOverride, GetOverrideParams,
    GetOverrideResult, KeepOverride, KeepOverrideParams, KeepOverrideResult, OverrideEvent,
    RemoveForeignOverride, RemoveForeignOverrideParams, RemoveForeignOverrideResult,
    ReloadDriver, ReloadDriverParams, ReloadDriverResult,
    OVERRIDE_EVENT,
    PlanOverride, PlanOverrideParams, PlanOverrideResult, PutFirmwareImage,
    PutFirmwareImageParams, PutFirmwareImageResult, ReadFirmwareImage, ReadFirmwareImageParams,
    ReadFirmwareImageResult, RemoveOverride, RemoveOverrideParams,
    RemoveOverrideResult, FIRMWARE_PIECE_MAX_BYTES,
};

pub use power::{GetPowerPolicies, GetPowerPoliciesParams, GetPowerPoliciesResult};

pub use budget::{
    BudgetEvent, CancelCalibration, CancelCalibrationParams, CancelCalibrationResult,
    GetBudget,
    GetBudgetParams, GetBudgetResult, SetBudgetEnabled, SetBudgetEnabledParams,
    SetBudgetEnabledResult, SetSystemReserve, SetSystemReserveParams, SetSystemReserveResult,
    SetTotalDrawLimit, SetTotalDrawLimitParams, SetTotalDrawLimitResult, StartCalibration, StartCalibrationParams, StartCalibrationResult,
    BUDGET_EVENT,
};
pub use cpu_cap::{
    ClearCpuCap, ClearCpuCapParams, ClearCpuCapResult, CpuCapAsk, CpuCapEvent, GetCpuCap,
    GetCpuCapParams, GetCpuCapResult, SetCpuCap, SetCpuCapParams, SetCpuCapResult, CPU_CAP_EVENT,
};
pub use frames::{GetFrames, GetFramesParams, GetFramesResult};
pub use trend::{GetTrend, GetTrendParams, GetTrendResult, TrendColumn, TrendHeld};
pub use profiles::{
    DeleteProfile, DeleteProfileParams, DeleteProfileResult, Keep, KeepParams, KeepResult,
    ListProfiles, ListProfilesParams, ListProfilesResult, ProfilesEvent, PutProfile,
    PutProfileParams, PutProfileResult, PROFILES_EVENT,
};
pub use search::{
    CancelSearch, CancelSearchParams, CancelSearchResult, DiscardSearch, DiscardSearchParams,
    DiscardSearchResult, GetSearch, GetSearchParams, GetSearchResult, NextSearchStep,
    NextSearchStepParams, NextSearchStepResult, SearchEvent, StartSearch, StartSearchParams,
    StartSearchResult, SEARCH_EVENT,
};
pub use tuning::{
    Apply, ApplyParams, ApplyResult, ApplyWhat, GetControls, GetControlsParams,
    GetControlsResult, GetTuningState, GetTuningStateParams, GetTuningStateResult, Revert,
    RevertParams, RevertResult, TuningEvent, TUNING_EVENT,
};
pub use validation::{
    CancelTest, CancelTestParams, CancelTestResult, EndTest, EndTestParams, EndTestResult,
    GetTest, GetTestParams, GetTestResult, ReportTest, ReportTestParams, ReportTestResult,
    SwitchTest, SwitchTestParams, SwitchTestResult,
    StartTest, StartTestParams, StartTestResult, TestEvent, TEST_EVENT,
};

method_spec!(/** `hello`. */ Hello, "hello", HelloParams, HelloResult);
method_spec!(/** `get_system`. */ GetSystem, "get_system", GetSystemParams, GetSystemResult);
method_spec!(/** `get_baseline`. */ GetBaseline, "get_baseline", GetBaselineParams, GetBaselineResult);
method_spec!(/** `get_telemetry`. */ GetTelemetry, "get_telemetry", GetTelemetryParams, GetTelemetryResult);
method_spec!(/** `get_history`. */ GetHistory, "get_history", GetHistoryParams, GetHistoryResult);
method_spec!(/** `subscribe`. */ Subscribe, "subscribe", SubscribeParams, SubscribeResult);
method_spec!(/** `unsubscribe`. */ Unsubscribe, "unsubscribe", UnsubscribeParams, UnsubscribeResult);
method_spec!(/** `get_report`. */ GetReport, "get_report", GetReportParams, GetReportResult);
method_spec!(
    /** `get_system_history`. */
    GetSystemHistory,
    "get_system_history",
    GetSystemHistoryParams,
    GetSystemHistoryResult
);
method_spec!(/** `get_settings`. */ GetSettings, "get_settings", GetSettingsParams, GetSettingsResult);
method_spec!(
    /** `set_adapter_rating`. */
    SetAdapterRating,
    "set_adapter_rating",
    SetAdapterRatingParams,
    SetAdapterRatingResult
);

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
    /// What the machine as a whole can do (`battery_telemetry`,
    /// `adapter_budget`). These ids never appear in a GPU's list.
    #[serde(default)]
    pub system_capabilities: CapabilitySet,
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
    /// The latest system sample, or `null` before the first one.
    #[serde(default)]
    pub system: Option<SystemSample>,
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

/// Parameters of `get_system_history`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSystemHistoryParams {
    /// Only samples with `timestamp_ms` greater than this; `null` means all.
    #[serde(default)]
    pub since_ms: Option<u64>,
    /// Keep only the newest this many samples; `null` means no cap.
    #[serde(default)]
    pub max_samples: Option<u32>,
}

/// Result of `get_system_history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSystemHistoryResult {
    /// Sampling interval in force.
    pub interval_ms: u32,
    /// System samples, oldest first.
    pub samples: Vec<SystemSample>,
    /// How many of the returned `samples` had `battery_assist` known, and how
    /// many of those had it set.
    pub battery_assist: BatteryAssistStats,
    /// True when older matching samples were left out to fit a frame.
    #[serde(default)]
    pub truncated: bool,
}

/// Parameters of `get_settings` (none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSettingsParams {}

/// Result of `get_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetSettingsResult {
    /// The machine settings as stored.
    pub settings: MachineSettings,
}

/// Parameters of `set_adapter_rating`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAdapterRatingParams {
    /// The adapter rating in milliwatts, or `null` to clear it. The field
    /// must be present: a request that leaves it out is refused rather than
    /// read as "clear".
    #[serde(deserialize_with = "required_nullable")]
    pub rating_mw: Option<u32>,
}

/// Result of `set_adapter_rating`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAdapterRatingResult {
    /// The machine settings after the change.
    pub settings: MachineSettings,
}

/// Reads a field that may be `null` but may not be left out. (serde treats a
/// plain `Option` field as optional; naming a deserialiser makes it required.)
fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// `data` of the [`SYSTEM_TELEMETRY_EVENT`] event: the system sample of one
/// sampling pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemTelemetryEvent {
    /// The sample.
    pub sample: SystemSample,
}

/// `data` of the [`TELEMETRY_EVENT`] event: one new sample of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    /// The GPU sampled.
    pub gpu: GpuId,
    /// The sample.
    pub sample: TelemetrySample,
}

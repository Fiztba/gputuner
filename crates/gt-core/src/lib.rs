//! Vendor-neutral model and pure logic for GPUTuner.
//!
//! This crate makes no OS calls and contains no `unsafe`. Everything in it is
//! plain data plus rules, so it can be tested without hardware.
//!
//! Conventions (see `docs/ARCHITECTURE.md`):
//!
//! - JSON field names are `snake_case` and carry their unit (`power_mw`,
//!   `temp_mc` for milli-degrees C, `clock_khz`, `voltage_uv`).
//! - Every sensor value is an `Option`: a missing sensor is `null` on the wire
//!   and is shown as "n/a", never as zero.
//! - No hardware value is hardcoded. Limits, ranges and defaults come from the
//!   machine, and each carries a [`Provenance`].

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backend;
pub mod baseline;
pub mod battery;
pub mod budget;
pub mod cpu_cap;
pub mod capability;
pub mod ceiling;
pub mod ceiling_plan;
pub mod closing;
pub mod control;
pub mod curve;
pub mod decode;
pub mod error;
pub mod fans;
pub mod frames;
pub mod guard;
pub mod identity;
pub mod idle;
pub mod library;
pub mod limiter;
pub mod limits;
pub mod power_policy;
pub mod profile;
pub mod report;
pub mod ring;
pub mod search;
pub mod settings;
pub mod telemetry;
pub mod text;
pub mod thermal_rule;
pub mod trend;
pub mod tuning;
pub mod validation;
pub mod vf;

pub use backend::{BackendDescription, BackendHealth, GpuBackend, ItemError, Partial};
pub use baseline::{
    Baseline, BaselineKey, BaselineStore, BaselineValue, BaselineValueId, ExternalModification,
    ModificationKind, Provenance, RecordOutcome, ResetValue,
};
pub use battery::{battery_assist, BatteryAssistStats, SystemSample};
pub use capability::{Capability, CapabilityId, CapabilityScope, CapabilitySet, CapabilityState};
pub use ceiling::{
    FirmwareImageInfo, ForeignAfterLoad, ForeignRemoved, ImageRead, ImageSource, KeyEffect,
    KeyValue, MapError, MapField, MapFieldKind, MapPolicy,
    OverrideRecord, OverrideState, OverrideStatus, OverrideValue, PowerMap, TouchedField,
    FIRMWARE_IMAGE_MAX_BYTES,
};
pub use ceiling_plan::{
    check_ceiling, far_above_factory, format_policy_value, proof_value, proportional_current_ma,
    CeilingError, OverrideCheck, OverridePlan, OverrideRequest, OverrideWarning,
    OverrideWarningId, OwnOverride, PlanBlocker, PlanBlockerId, PlannedValue, ProofRecord,
    RequestError, PROOF_STEP_MW,
};
pub use control::{
    format_temp_mc, reduce_only_upper_bound, validate_gpu_temp_limit, validate_value, ControlId,
    ControlInfo, ControlReading, ControlUnit, ControlValue, TempLimitError, TuningValues,
    ValueError, CURRENT_STEP_MA, GPU_TEMP_LIMIT_STEP_MC, MEM_CLOCK_OFFSET_STEP_KHZ, POWER_STEP_MW,
};
pub use fans::{
    in_place as fans_in_place, in_place_commanded as fans_in_place_commanded,
    present as fans_present, validate_fans, Commanded, FanBounds, FanCurve, FanNow, FanPoint,
    FanPolicy, FanRead, FanRefusal, FanSetting, FansInfo, FansReading, InPlace, Present,
    NO_FANS_OF_ITS_OWN, RUN_BY_THE_LOOP,
};
pub use curve::{VfCurve, VfPoint};
pub use vf::{
    curve_name, in_place as vf_in_place, inward_range, limit_shape, make_shape, offset_in_steps,
    offset_shape, resolve_vf, shape_of, validate_vf, vf_step_khz, VfCurveInfo, VfInPlace,
    VfOffset, VfOffsets, VfPointNow, VfRefusal, VfSetting, VfShape, VfShapeError,
    VfShapeSetting, MAX_VF_POINTS, VF_STEP_FLOOR_KHZ, VF_STEP_MIN_POINTS,
};
pub use error::GpuError;
pub use identity::{
    BusLocation, CpuInfo, CpuVendor, DriverInfo, GpuId, GpuIdentity, GpuVendor, MachineInfo,
    PciIds, PowerSource, SystemInfo,
};
pub use limiter::{LimiterReason, LimiterReasons};
pub use limits::{
    ClockDomain, ClockOffsetRange, FanRange, GpuLimits, PowerLimits, ThermalLimits, VoltageRailInfo,
};
pub use power_policy::{
    PlatformPowerReading, PowerLimitCandidates, PowerLimitSource, PowerPolicyEntry,
    PowerPolicyRole, PowerPolicyUnit, PowerReading,
};
pub use profile::{
    is_profile_id, profile_id_from, same_profile_name, validate_profile_name, Automatic, Profile,
    ProfileDraft, ProfileEvent, ProfileNameError, ProfileState, Supply, MAX_PROFILES,
    PROFILE_NAME_MAX_CHARS,
};
pub use report::{CompatibilityReport, GpuReport, REPORT_FORMAT_VERSION};
pub use ring::RingBuffer;
pub use settings::{
    validate_adapter_rating_mw, MachineSettings, SettingsError, ADAPTER_RATING_MAX_MW,
    ADAPTER_RATING_MIN_MW,
};
pub use idle::{GpuState, KeepsAwake};
pub use telemetry::{FanReading, PlatformPowerBudget, TelemetrySample};
pub use trend::{HeldBy, Reading, Trend, TrendPoint, TrendSpan, IN_USE_PERCENT};
pub use thermal_rule::{reduce_only_temp_limit, ReduceOnlyDecision, ReduceOnlyUnavailable};
pub use tuning::{
    Applied, IncidentKind, Reverted, TuningIncident, TuningSource, TuningState, TuningStatus,
};

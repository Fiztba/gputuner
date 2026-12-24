//! The control model: the hardware values the app can set.
//!
//! A control is one hardware value, or one table, with one owner. Its range
//! is read from the machine at the time of use and is never built in. A
//! backend reports what it reads as a [`ControlReading`]; the engine turns
//! that into the [`ControlInfo`] clients see, and applies [`TuningValues`].
//!
//! The rules here are pure: the reduce-only upper bound
//! ([`reduce_only_upper_bound`]), the check of a requested temperature
//! limit ([`validate_gpu_temp_limit`]) and the check of a requested power
//! or current value ([`validate_value`]).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::capability::CapabilityState;
use crate::fans::{FanSetting, FansInfo};
use crate::vf::{VfCurveInfo, VfSetting};

mod as_read;

/// The step of the GPU temperature limit, in milli-degrees C: whole degrees.
/// A property of the driver's fixed-point format, not of any machine: a
/// whole degree is written and read back exactly.
pub const GPU_TEMP_LIMIT_STEP_MC: i64 = 1_000;

/// The step of a power value, in milliwatts: whole watts. The app's own
/// grid for what it applies, not a property of any machine: a value the
/// hardware itself reports for the control is accepted off the grid.
pub const POWER_STEP_MW: i64 = 1_000;

/// The step of a current limit, in milliamperes: tenths of an ampere. The
/// app's own grid, like [`POWER_STEP_MW`]: the driver keeps a limit to the
/// milliampere, and a value the hardware itself reports is accepted off the
/// grid.
pub const CURRENT_STEP_MA: i64 = 100;

/// The step of the memory clock offset, in kHz: whole MHz of the clock the
/// driver reports. The app's own grid; a value that was there before is put
/// back off the grid.
pub const MEM_CLOCK_OFFSET_STEP_KHZ: i64 = 1_000;

/// Identifier of one control. Serialised as a plain `snake_case` string.
///
/// The order of the variants is the order the controls are written in
/// ([`ControlId::ALL`]), so that sorting by control sorts in that order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlId {
    /// The GPU's maximum-temperature limit (reduce-only).
    GpuTempLimit,
    /// The voltage/frequency curve, which owns the core frequency.
    VfCurve,
    /// The board power limit.
    PowerLimit,
    /// The limit of the current on the GPU core supply rail.
    CoreRailCurrentLimit,
    /// The limit of the current drawn at the board input.
    InputCurrentLimit,
    /// The limit of the current on the video memory supply rail.
    MemoryRailCurrentLimit,
    /// The budget a laptop's platform controller shares between CPU and
    /// GPU.
    PlatformEnvelope,
    /// The memory clock offset: written after the limits and the platform
    /// power budget.
    MemClockOffset,
    /// Fan control.
    Fans,
}

impl ControlId {
    /// Every control, in the fixed order they are written in: the memory
    /// clock offset after the limits and the platform power budget.
    pub const ALL: [ControlId; 9] = [
        ControlId::GpuTempLimit,
        ControlId::VfCurve,
        ControlId::PowerLimit,
        ControlId::CoreRailCurrentLimit,
        ControlId::InputCurrentLimit,
        ControlId::MemoryRailCurrentLimit,
        ControlId::PlatformEnvelope,
        ControlId::MemClockOffset,
        ControlId::Fans,
    ];

    /// The wire name, identical to the JSON string.
    pub const fn as_str(self) -> &'static str {
        match self {
            ControlId::GpuTempLimit => "gpu_temp_limit",
            ControlId::VfCurve => "vf_curve",
            ControlId::MemClockOffset => "mem_clock_offset",
            ControlId::PowerLimit => "power_limit",
            ControlId::CoreRailCurrentLimit => "core_rail_current_limit",
            ControlId::InputCurrentLimit => "input_current_limit",
            ControlId::MemoryRailCurrentLimit => "memory_rail_current_limit",
            ControlId::PlatformEnvelope => "platform_envelope",
            ControlId::Fans => "fans",
        }
    }

    /// What the control is called in a sentence, for messages.
    pub const fn label(self) -> &'static str {
        match self {
            ControlId::GpuTempLimit => "the GPU temperature limit",
            ControlId::VfCurve => "the V/F curve",
            ControlId::MemClockOffset => "the memory clock offset",
            ControlId::PowerLimit => "the power limit",
            ControlId::CoreRailCurrentLimit => "the core rail current limit",
            ControlId::InputCurrentLimit => "the input current limit",
            ControlId::MemoryRailCurrentLimit => "the memory rail current limit",
            ControlId::PlatformEnvelope => "the platform power budget",
            ControlId::Fans => "fan control",
        }
    }

    /// The unit its values are in.
    pub const fn unit(self) -> ControlUnit {
        match self {
            ControlId::GpuTempLimit => ControlUnit::MillidegreesC,
            ControlId::VfCurve | ControlId::MemClockOffset => ControlUnit::Kilohertz,
            ControlId::PowerLimit | ControlId::PlatformEnvelope => ControlUnit::Milliwatts,
            ControlId::CoreRailCurrentLimit
            | ControlId::InputCurrentLimit
            | ControlId::MemoryRailCurrentLimit => ControlUnit::Milliamperes,
            ControlId::Fans => ControlUnit::Percent,
        }
    }

    /// Whether the control may only be lowered from the machine's own
    /// factory value (hard rule 6).
    pub const fn reduce_only(self) -> bool {
        matches!(self, ControlId::GpuTempLimit)
    }

    /// Whether a value of this control is of a kind that a profile may hold
    /// and still be applied when the service starts. That is the GPU
    /// temperature limit, which can only be lowered, and the power limit,
    /// the current limits and the platform power budget. Within the
    /// machine's own factory range they cannot make the GPU unstable; a
    /// limit above the factory maximum (with a power-ceiling override in
    /// force) is of the same kind, and the service adds its own rule for it:
    /// the mark needs the `override` level and a profile that is `kept`.
    /// Clocks and voltage join them only once validation exists. The memory
    /// clock offset is a clock: it can make the GPU unstable, and is not of
    /// this kind. Fan settings are of the safe kind: the GPU's own
    /// protections stay in force in every mode, and in `fixed`, `curve` and
    /// `target` the service's guard sends every fan to maximum within 5 C of
    /// the temperature limit, while a loop that cannot read the temperature
    /// or write the fans hands them back to the driver.
    pub const fn safe_for_start_up(self) -> bool {
        match self {
            ControlId::GpuTempLimit
            | ControlId::PowerLimit
            | ControlId::CoreRailCurrentLimit
            | ControlId::InputCurrentLimit
            | ControlId::MemoryRailCurrentLimit
            | ControlId::PlatformEnvelope
            | ControlId::Fans => true,
            ControlId::VfCurve | ControlId::MemClockOffset => false,
        }
    }
}

impl std::fmt::Display for ControlId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The unit of a control's values. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlUnit {
    /// Milli-degrees C.
    MillidegreesC,
    /// Milliwatts.
    Milliwatts,
    /// Milliamperes.
    Milliamperes,
    /// Kilohertz.
    Kilohertz,
    /// Percent.
    Percent,
}

impl ControlUnit {
    /// A value in this unit as text for a message, in the unit people use:
    /// `87.0 C`, `150.0 W`, `0.001 W`, `12.434 A`, `+150 MHz`, `40 %`.
    /// Kilohertz are the unit of the clock offsets, so they are shown in MHz
    /// with their sign: `+150 MHz`, `-200 MHz`, `0 MHz`, `+150.5 MHz`.
    pub fn format(self, value: i64) -> String {
        match self {
            ControlUnit::MillidegreesC => format_temp_mc(value),
            ControlUnit::Milliwatts => format!("{} W", format_thousandths(value)),
            ControlUnit::Milliamperes => format!("{} A", format_thousandths(value)),
            ControlUnit::Kilohertz => {
                let sign = if value > 0 { "+" } else { "" };
                format!("{sign}{} MHz", format_whole_or_thousandths(value))
            }
            ControlUnit::Percent => format!("{value} %"),
        }
    }

    /// A step between values in this unit as text: as [`ControlUnit::format`],
    /// without the sign an offset carries (`1 MHz`, not `+1 MHz`).
    pub fn format_step(self, step: i64) -> String {
        match self {
            ControlUnit::Kilohertz => format!("{} MHz", format_whole_or_thousandths(step)),
            other => other.format(step),
        }
    }
}

/// The value of one control in a set of values: one number for every
/// control but the fans and the V/F curve, whose settings are not one
/// number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlValue {
    /// The value of a control that holds one number, in its unit.
    Number(i64),
    /// The setting of the fans.
    Fans(FanSetting),
    /// The setting of the V/F curve: its offsets, a shape, or both.
    Curve(VfSetting),
}

impl ControlValue {
    /// The number, for a control that holds one.
    pub fn number(self) -> Option<i64> {
        match self {
            ControlValue::Number(value) => Some(value),
            ControlValue::Fans(_) | ControlValue::Curve(_) => None,
        }
    }

    /// The fan setting, for the fans.
    pub fn fans(self) -> Option<FanSetting> {
        match self {
            ControlValue::Fans(setting) => Some(setting),
            ControlValue::Number(_) | ControlValue::Curve(_) => None,
        }
    }

    /// The setting, for the V/F curve.
    pub fn curve(self) -> Option<VfSetting> {
        match self {
            ControlValue::Curve(offsets) => Some(offsets),
            ControlValue::Number(_) | ControlValue::Fans(_) => None,
        }
    }

    /// The value as text for a message, in the unit people use for `id`
    /// (`87.0 C`, `150.0 W`, `+150 MHz`), the fan setting in words (`fixed
    /// 60 %`), or the curve's setting in words (`offset +45 MHz, voltage
    /// limit 900 mV`, `a curve changed at 40 points`: see
    /// [`VfSetting::text`]).
    pub fn show(self, id: ControlId) -> String {
        match self {
            ControlValue::Number(value) => id.unit().format(value),
            ControlValue::Fans(setting) => setting.text(),
            ControlValue::Curve(offsets) => offsets.text(),
        }
    }
}

/// A set of values to apply, or the values that were there. A control that
/// is `None` is not touched. On the wire an absent field is `None`, and a
/// `None` field is left out. A field this build does not know is refused
/// rather than ignored, so that no part of a request is dropped silently.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "as_read::AnyValues")]
pub struct TuningValues {
    /// The GPU temperature limit, in milli-degrees C.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_temp_limit_mc: Option<i32>,
    /// The V/F curve: the offset of every point that can be changed, in
    /// kHz, each a multiple of the curve's step; or a shape the apply makes
    /// into such offsets; in what is applied, the offsets written with the
    /// shape they were made from ([`VfSetting`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vf_curve: Option<VfSetting>,
    /// The power limit, in milliwatts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_limit_mw: Option<u32>,
    /// The limit of the current on the GPU core rail, in milliamperes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_rail_current_limit_ma: Option<u32>,
    /// The limit of the current drawn at the board input, in milliamperes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_current_limit_ma: Option<u32>,
    /// The limit of the current on the video memory rail, in milliamperes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_rail_current_limit_ma: Option<u32>,
    /// The platform power budget for CPU and GPU together, in milliwatts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_envelope_mw: Option<u32>,
    /// The memory clock offset, in kHz of the clock the driver reports,
    /// signed. Whole MHz only (a multiple of [`MEM_CLOCK_OFFSET_STEP_KHZ`]):
    /// the engine refuses anything else. (`mem_clock_offset_khz`, as earlier
    /// builds wrote it, counted twice as much and is halved when it is read.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_clock_offset_khz: Option<i32>,
    /// The setting of every fan of the GPU together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fans: Option<FanSetting>,
}

impl TuningValues {
    /// True when no control is named.
    pub fn is_empty(&self) -> bool {
        self.controls().is_empty()
    }

    /// Every value with the control it belongs to, in the order the controls
    /// are written in. Taken apart field by field, so that a field added to
    /// the set later cannot be left out of anything that goes by control.
    fn fields(&self) -> [(ControlId, Option<ControlValue>); 9] {
        let Self {
            gpu_temp_limit_mc,
            vf_curve,
            power_limit_mw,
            core_rail_current_limit_ma,
            input_current_limit_ma,
            memory_rail_current_limit_ma,
            platform_envelope_mw,
            memory_clock_offset_khz,
            fans,
        } = *self;
        let number = |value: Option<i64>| value.map(ControlValue::Number);
        [
            (ControlId::GpuTempLimit, number(gpu_temp_limit_mc.map(i64::from))),
            (ControlId::VfCurve, vf_curve.map(ControlValue::Curve)),
            (ControlId::PowerLimit, number(power_limit_mw.map(i64::from))),
            (ControlId::CoreRailCurrentLimit, number(core_rail_current_limit_ma.map(i64::from))),
            (ControlId::InputCurrentLimit, number(input_current_limit_ma.map(i64::from))),
            (
                ControlId::MemoryRailCurrentLimit,
                number(memory_rail_current_limit_ma.map(i64::from)),
            ),
            (ControlId::PlatformEnvelope, number(platform_envelope_mw.map(i64::from))),
            (ControlId::MemClockOffset, number(memory_clock_offset_khz.map(i64::from))),
            (ControlId::Fans, fans.map(ControlValue::Fans)),
        ]
    }

    /// The controls that are named, in the order they are written in: the
    /// V/F curve and the fans among them.
    pub fn controls(&self) -> Vec<ControlId> {
        self.fields().into_iter().filter_map(|(id, value)| value.map(|_| id)).collect()
    }

    /// Every control named with its value, in the order they are written
    /// in: the V/F curve with its offsets, the fans with their setting.
    pub fn settings(&self) -> Vec<(ControlId, ControlValue)> {
        self.fields().into_iter().filter_map(|(id, value)| Some((id, value?))).collect()
    }

    /// The value named for `id`, whatever it holds; `None` when the control
    /// is not named.
    pub fn setting(&self, id: ControlId) -> Option<ControlValue> {
        self.fields().into_iter().find(|(field, _)| *field == id).and_then(|(_, value)| value)
    }

    /// The value named for a control that holds one number; `None` when the
    /// control is not named, or holds no single number (the V/F curve and
    /// the fans: see [`TuningValues::setting`]).
    pub fn value(&self, id: ControlId) -> Option<i64> {
        self.setting(id).and_then(ControlValue::number)
    }

    /// These values with `id` set to `value`, whatever it holds. `None` when
    /// the value is not of the control's kind or does not fit its type.
    pub fn with_setting(self, id: ControlId, value: ControlValue) -> Option<TuningValues> {
        match (id, value) {
            (ControlId::Fans, ControlValue::Fans(setting)) => {
                Some(TuningValues { fans: Some(setting), ..self })
            }
            (ControlId::VfCurve, ControlValue::Curve(offsets)) => {
                Some(TuningValues { vf_curve: Some(offsets), ..self })
            }
            (_, ControlValue::Number(number)) => self.with(id, number),
            (_, ControlValue::Fans(_) | ControlValue::Curve(_)) => None,
        }
    }

    /// These values with the value of `id` set to `value`. `None` when the
    /// control holds no single number (the V/F curve and the fans: see
    /// [`TuningValues::with_setting`]), or `value` does not fit its type.
    pub fn with(mut self, id: ControlId, value: i64) -> Option<TuningValues> {
        let unsigned = u32::try_from(value).ok();
        match id {
            ControlId::GpuTempLimit => self.gpu_temp_limit_mc = Some(i32::try_from(value).ok()?),
            ControlId::PowerLimit => self.power_limit_mw = Some(unsigned?),
            ControlId::CoreRailCurrentLimit => self.core_rail_current_limit_ma = Some(unsigned?),
            ControlId::InputCurrentLimit => self.input_current_limit_ma = Some(unsigned?),
            ControlId::MemoryRailCurrentLimit => {
                self.memory_rail_current_limit_ma = Some(unsigned?);
            }
            ControlId::PlatformEnvelope => self.platform_envelope_mw = Some(unsigned?),
            ControlId::MemClockOffset => {
                self.memory_clock_offset_khz = Some(i32::try_from(value).ok()?);
            }
            ControlId::VfCurve | ControlId::Fans => return None,
        }
        Some(self)
    }

    /// True only when at least one control is named and every control named
    /// is of the kind that cannot make the GPU unstable
    /// ([`ControlId::safe_for_start_up`]): the values a profile must hold to
    /// be applied when the service starts. An empty set is not safe: there
    /// would be nothing to apply.
    pub fn safe_for_start_up(&self) -> bool {
        let named = self.controls();
        !named.is_empty() && named.into_iter().all(ControlId::safe_for_start_up)
    }

    /// These values with every control `newer` names replaced by its value,
    /// the V/F curve's offsets and the fans' setting included.
    pub fn overlaid_with(&self, newer: &TuningValues) -> TuningValues {
        // A value that came out of a field fits that field again.
        newer.settings().into_iter().fold(*self, |merged, (id, value)| {
            merged.with_setting(id, value).unwrap_or(merged)
        })
    }

    /// Only the value of `id`, whatever it holds: what one write of that
    /// control carries. Empty when these values do not name it.
    pub fn only(&self, id: ControlId) -> TuningValues {
        let none = TuningValues::default();
        self.setting(id).and_then(|value| none.with_setting(id, value)).unwrap_or(none)
    }
}

/// What a backend reads for one control, in the control's unit. Every value
/// the hardware does not report stays `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlReading {
    /// Which control this is.
    pub id: ControlId,
    /// The lowest value the hardware reports as allowed.
    pub min: Option<i64>,
    /// The default the hardware reports. Not a factory value on a machine
    /// another tool has modified (hard rule 2).
    pub default: Option<i64>,
    /// The highest value the hardware reports as allowed.
    pub max: Option<i64>,
    /// The value in force right now. For the V/F curve, which holds no
    /// single value, the graphics clock offset the vendor library reports,
    /// in kHz: shown beside the curve, never as its value.
    pub current: Option<i64>,
    /// Whether the backend has a way to write the control at all.
    pub writable: bool,
}

/// One control as clients see it. On the wire the state is flattened:
/// `{"id":"gpu_temp_limit","state":"unverified","unit":"millidegrees_c",...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlInfo {
    /// Which control this is.
    pub id: ControlId,
    /// Whether it can be changed here: `available`, `unverified` (the first
    /// change is a test), `read_only` (see `note`) or `unavailable` (with
    /// its reason).
    #[serde(flatten)]
    pub state: CapabilityState,
    /// The unit of the values below.
    pub unit: ControlUnit,
    /// The lowest value that may be applied.
    pub min: Option<i64>,
    /// The highest value that may be applied. For a reduce-only control this
    /// is the machine's own factory value, never the reported maximum.
    pub max: Option<i64>,
    /// The step between values that may be applied.
    pub step: Option<i64>,
    /// The value in force right now.
    pub current: Option<i64>,
    /// The value this app applied, when something is applied.
    pub applied: Option<i64>,
    /// Whether the control may only be lowered from the factory value.
    pub reduce_only: bool,
    /// A plain sentence about the state: what an unverified control's first
    /// change means, or why a read-only control cannot be changed.
    pub note: Option<String>,
    /// The highest value that may be applied with the `override` level,
    /// while a raised ceiling of this app's is in force for the control:
    /// above `max`, which stays the factory maximum. `None` otherwise.
    #[serde(default)]
    pub ceiling: Option<i64>,
    /// For the control `fans`, whose setting is not one number: the setting
    /// they hold now, the one this app applied and every fan as read
    /// (`current` and `applied` are then `null`). Left out on the wire for
    /// every other control, and where the fans could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fans: Option<FansInfo>,
    /// For the control `vf_curve`, whose setting is not one number: the
    /// offsets in force, the ones this app applied, every point as read and
    /// the graphics clock offset the vendor library reports (`current` and
    /// `applied` are then `null`). Left out on the
    /// wire for every other control, and where the curve could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vf_curve: Option<VfCurveInfo>,
}

/// The upper bound of a reduce-only control: the machine's own factory
/// value, as well as it is known. `None` when nothing is known, and the
/// control then cannot be changed.
///
/// With a trusted baseline it is the lower of the factory default the
/// baseline recorded and the maximum reported now. Otherwise a reported
/// default is not a factory value (hard rule 2), and the bound is the lowest
/// of the default reported now, the maximum reported now and the value
/// observed when the baseline was taken; whichever of them is missing is
/// left out. A trusted baseline that holds no factory default is treated
/// like an untrusted one.
pub fn reduce_only_upper_bound(
    reading_default: Option<i64>,
    reading_max: Option<i64>,
    baseline_trusted: bool,
    baseline_default: Option<i64>,
    baseline_observed_current: Option<i64>,
) -> Option<i64> {
    let lowest = |values: [Option<i64>; 3]| values.into_iter().flatten().min();
    match (baseline_trusted, baseline_default) {
        (true, Some(factory)) => lowest([Some(factory), reading_max, None]),
        _ => lowest([reading_default, reading_max, baseline_observed_current]),
    }
}

/// Why a requested GPU temperature limit is refused. The texts are what the
/// client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TempLimitError {
    /// The value is below the minimum or above the upper bound.
    #[error(
        "{} is outside the {} to {} this GPU allows for its temperature limit",
        format_temp_mc(*.value_mc), format_temp_number(*.min_mc), format_temp_mc(*.max_mc)
    )]
    OutOfRange {
        /// The value that was asked for.
        value_mc: i64,
        /// The lowest value allowed.
        min_mc: i64,
        /// The highest value allowed.
        max_mc: i64,
    },
    /// The value is not a whole multiple of the step.
    #[error(
        "{} is not a whole multiple of {}, the step of the GPU temperature limit",
        format_temp_mc(*.value_mc), format_temp_mc(*.step_mc)
    )]
    NotOnStep {
        /// The value that was asked for.
        value_mc: i64,
        /// The step.
        step_mc: i64,
    },
}

/// Checks a requested GPU temperature limit: inside `min_mc..=upper_mc` and
/// a whole multiple of `step_mc` (whole degrees, so that the value is read
/// back exactly as it was written). `upper_mc` is the reduce-only bound, not
/// the maximum the hardware reports. An empty range, or a step that is not
/// positive, accepts nothing.
pub fn validate_gpu_temp_limit(
    value_mc: i64,
    min_mc: i64,
    upper_mc: i64,
    step_mc: i64,
) -> Result<(), TempLimitError> {
    if value_mc < min_mc || value_mc > upper_mc {
        return Err(TempLimitError::OutOfRange { value_mc, min_mc, max_mc: upper_mc });
    }
    if step_mc <= 0 || value_mc % step_mc != 0 {
        return Err(TempLimitError::NotOnStep { value_mc, step_mc });
    }
    Ok(())
}

/// Why a requested value of a control is refused ([`validate_value`]). The
/// texts are what the client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ValueError {
    /// The value is below the minimum or above the maximum.
    #[error(
        "{} is outside the {} to {} this GPU allows for {}",
        .control.unit().format(*.value), .control.unit().format(*.min),
        .control.unit().format(*.max), .control.label()
    )]
    OutOfRange {
        /// The control.
        control: ControlId,
        /// The value that was asked for.
        value: i64,
        /// The lowest value allowed.
        min: i64,
        /// The highest value allowed.
        max: i64,
    },
    /// The value is not on the step, and is not a value the hardware itself
    /// reports for the control.
    #[error(
        "{} is not a whole multiple of {}, the step of {}",
        .control.unit().format(*.value), .control.unit().format_step(*.step), .control.label()
    )]
    NotOnStep {
        /// The control.
        control: ControlId,
        /// The value that was asked for.
        value: i64,
        /// The step.
        step: i64,
    },
}

/// Checks a requested value of a control that holds one number: inside
/// `min..=max`, and either a whole multiple of `step` or exactly one of
/// `reported`, the values the hardware itself reports for the control (its
/// minimum, default and maximum), which are accepted whatever the grid. An
/// empty range, or a step that is not positive, accepts nothing but those.
pub fn validate_value(
    control: ControlId,
    value: i64,
    min: i64,
    max: i64,
    step: i64,
    reported: &[i64],
) -> Result<(), ValueError> {
    if value < min || value > max {
        return Err(ValueError::OutOfRange { control, value, min, max });
    }
    let on_step = step > 0 && value % step == 0;
    if !on_step && !reported.contains(&value) {
        return Err(ValueError::NotOnStep { control, value, step });
    }
    Ok(())
}

/// Thousandths as a number with at least one decimal and no more than are
/// needed: `87.0`, `80.5`, `87.301`, `0.001`.
fn format_thousandths(value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let (whole, fraction) = (value.unsigned_abs() / 1000, value.unsigned_abs() % 1000);
    let digits = format!("{fraction:03}");
    let digits = digits.trim_end_matches('0');
    format!("{sign}{whole}.{}", if digits.is_empty() { "0" } else { digits })
}

/// Thousandths as a whole number where they make one, and otherwise with
/// no more decimals than are needed: `150`, `-200`, `0`, `150.5`, `0.001`.
fn format_whole_or_thousandths(value: i64) -> String {
    let text = format_thousandths(value);
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// Milli-degrees C as degrees with at least one decimal and no more than
/// are needed: `87.0`, `80.5`, `87.301`.
fn format_temp_number(mc: i64) -> String {
    format_thousandths(mc)
}

/// Milli-degrees C as text for a message: `87.0 C`, `80.5 C`.
pub fn format_temp_mc(mc: i64) -> String {
    format!("{} C", format_temp_number(mc))
}

#[cfg(test)]
mod tests;

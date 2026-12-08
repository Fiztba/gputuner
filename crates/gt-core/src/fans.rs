//! The fans: the one setting a user applies to all of a GPU's fans together
//! (the control `fans`), what a backend reads of them, and the pure rules
//! the engine judges both by ("The fans: design (2026-12-08)" in
//! `docs/ARCHITECTURE.md`).
//!
//! - [`FanSetting`]: the five modes, on the wire as the contract's table
//!   shows them: `{"mode":"automatic"}`, `{"mode":"fixed","percent":60}`,
//!   `{"mode":"max"}`, `{"mode":"curve","points":[...]}` and
//!   `{"mode":"target","temp_mc":70000,"floor_percent":30}`. A field that
//!   does not belong to the mode, and a mode this build does not know, are
//!   refused. The setting is `Copy`: a curve is a list of at most
//!   [`MAX_CURVE_POINTS`] points held in place ([`FanCurve`]).
//! - [`validate_fans`]: what an apply refuses, each with a sentence that
//!   names the rule and the numbers.
//! - [`FansReading`]: what a backend reads of every fan (its control policy
//!   and the speed it is driven to); [`present`] says what setting that is,
//!   and [`in_place`] whether it is the setting that was applied.
//!
//! Temperatures are in milli-degrees C like every temperature on the wire,
//! whole degrees only; speeds are in percent of a fan's maximum.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::error::GpuError;

/// The most points a fan curve holds.
pub const MAX_CURVE_POINTS: usize = 8;
/// The fewest points a fan curve holds: one line between two points.
pub const MIN_CURVE_POINTS: usize = 2;
/// The step of a fan speed, in percent: the library takes whole percent.
pub const FAN_STEP_PERCENT: i64 = 1;
/// The lowest temperature a target may hold the GPU at, in milli-degrees C.
pub const TARGET_LOWEST_MC: i64 = 40_000;
/// How far under the GPU temperature limit a target must stay at least, in
/// milli-degrees C.
pub const TARGET_UNDER_LIMIT_MC: i64 = 10_000;
/// How far, in percent, a fan's target speed may read from the speed that
/// was commanded and still count as in place: a driver may round, and
/// nobody could look.
pub const READ_BACK_TOLERANCE_PERCENT: u32 = 1;

/// Why a backend does not write a fan curve or a temperature target as
/// such: the service's loop runs them, and writes one speed at a time.
pub const RUN_BY_THE_LOOP: &str = "a fan curve or a temperature target is run by the service, \
                                   which writes one speed at a time; it is never written as such";
/// Why the fans cannot be read or set on a GPU that reports none.
pub const NO_FANS_OF_ITS_OWN: &str = "this GPU reports no fans of its own";

/// One point of a fan curve: at `temp_mc`, the fans run at `percent`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanPoint {
    /// The GPU's temperature, in milli-degrees C (whole degrees).
    pub temp_mc: i32,
    /// The speed at that temperature, in percent of the fans' maximum.
    pub percent: u32,
}

/// The points of a fan curve: at most [`MAX_CURVE_POINTS`], held in place
/// so that the setting stays `Copy`. The slots after the last point are
/// always zero, so that two curves with the same points are equal. On the
/// wire a list of points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FanCurve {
    len: u8,
    points: [FanPoint; MAX_CURVE_POINTS],
}

impl FanCurve {
    /// A curve of `points`, in their order; `None` when there are more than
    /// [`MAX_CURVE_POINTS`]. Fewer than [`MIN_CURVE_POINTS`] make a curve
    /// that [`validate_fans`] refuses.
    pub fn new(points: &[FanPoint]) -> Option<Self> {
        if points.len() > MAX_CURVE_POINTS {
            return None;
        }
        let mut held = [FanPoint::default(); MAX_CURVE_POINTS];
        held[..points.len()].copy_from_slice(points);
        Some(Self { len: points.len() as u8, points: held })
    }

    /// The points, in their order.
    pub fn points(&self) -> &[FanPoint] {
        &self.points[..usize::from(self.len)]
    }

    /// The speed the curve gives at `temp_mc`, in whole percent: on a
    /// straight line between the two points around it, rounded to the
    /// nearest whole percent (a half up), and level below the first point
    /// and above the last. Integer arithmetic only. A curve without points
    /// gives `None`. Pure.
    ///
    /// Meant for a curve that [`validate_fans`] accepts (temperatures rising
    /// from point to point, speed never falling); a curve that is not is
    /// read all the same, never by dividing by zero.
    pub fn percent_at(&self, temp_mc: i64) -> Option<u32> {
        let points = self.points();
        let first = points.first()?;
        let last = points.last()?;
        if temp_mc <= i64::from(first.temp_mc) {
            return Some(first.percent);
        }
        if temp_mc >= i64::from(last.temp_mc) {
            return Some(last.percent);
        }
        for pair in points.windows(2) {
            let (low, high) = (pair[0], pair[1]);
            let (t0, t1) = (i64::from(low.temp_mc), i64::from(high.temp_mc));
            if temp_mc < t0 || temp_mc > t1 {
                continue;
            }
            if t1 <= t0 {
                return Some(high.percent);
            }
            let (p0, p1) = (i64::from(low.percent), i64::from(high.percent));
            let rise = (p1 - p0) * (temp_mc - t0);
            let run = t1 - t0;
            // Rounded to the nearest, a half away from zero.
            let step = if rise >= 0 { (2 * rise + run) / (2 * run) } else { -((-2 * rise + run) / (2 * run)) };
            return u32::try_from(p0 + step).ok();
        }
        Some(last.percent)
    }
}

impl Serialize for FanCurve {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.points().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for FanCurve {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let points = Vec::<FanPoint>::deserialize(deserializer)?;
        FanCurve::new(&points).ok_or_else(|| {
            D::Error::custom(format!(
                "a fan curve has at most {MAX_CURVE_POINTS} points; this one has {}",
                points.len()
            ))
        })
    }
}

/// What the fans of a GPU are set to: one setting for all of them. On the
/// wire an object with its `mode` and the fields of that mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "FanWire", into = "FanWire")]
pub enum FanSetting {
    /// The driver's own control: the default, and what every put-back
    /// restores.
    Automatic,
    /// One speed for every fan, in percent.
    Fixed {
        /// The speed.
        percent: u32,
    },
    /// The highest speed the card reports, read when it is written.
    Max,
    /// Speed by temperature: straight lines between the points, level below
    /// the first and above the last. Run by the service's loop.
    Curve {
        /// The points.
        points: FanCurve,
    },
    /// Holds the GPU at a temperature: the fans run as fast as that needs
    /// and no faster. Run by the service's loop.
    Target {
        /// The temperature to hold, in milli-degrees C.
        temp_mc: i32,
        /// The lowest speed, in percent; `None` is the card's minimum.
        floor_percent: Option<u32>,
    },
}

/// The modes on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FanMode {
    Automatic,
    Fixed,
    Max,
    Curve,
    Target,
}

/// A fan setting as it is on the wire: the mode and every field any mode
/// has. Only the fields of the mode may be there.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FanWire {
    mode: FanMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    points: Option<FanCurve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temp_mc: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    floor_percent: Option<u32>,
}

impl TryFrom<FanWire> for FanSetting {
    type Error = String;

    fn try_from(wire: FanWire) -> Result<Self, String> {
        let FanWire { mode, percent, points, temp_mc, floor_percent } = wire;
        let given = [
            ("percent", percent.is_some()),
            ("points", points.is_some()),
            ("temp_mc", temp_mc.is_some()),
            ("floor_percent", floor_percent.is_some()),
        ];
        let (name, takes): (&str, &[&str]) = match mode {
            FanMode::Automatic => ("automatic", &[]),
            FanMode::Fixed => ("fixed", &["percent"]),
            FanMode::Max => ("max", &[]),
            FanMode::Curve => ("curve", &["points"]),
            FanMode::Target => ("target", &["temp_mc", "floor_percent"]),
        };
        if let Some((field, _)) = given.iter().find(|(field, set)| *set && !takes.contains(field)) {
            return Err(format!("the fan mode `{name}` has no field `{field}`"));
        }
        let missing = |field: &str| format!("the fan mode `{name}` needs `{field}`");
        Ok(match mode {
            FanMode::Automatic => FanSetting::Automatic,
            FanMode::Fixed => FanSetting::Fixed { percent: percent.ok_or_else(|| missing("percent"))? },
            FanMode::Max => FanSetting::Max,
            FanMode::Curve => FanSetting::Curve { points: points.ok_or_else(|| missing("points"))? },
            FanMode::Target => FanSetting::Target {
                temp_mc: temp_mc.ok_or_else(|| missing("temp_mc"))?,
                floor_percent,
            },
        })
    }
}

impl From<FanSetting> for FanWire {
    fn from(setting: FanSetting) -> Self {
        let mut wire = FanWire {
            mode: FanMode::Automatic,
            percent: None,
            points: None,
            temp_mc: None,
            floor_percent: None,
        };
        match setting {
            FanSetting::Automatic => {}
            FanSetting::Fixed { percent } => {
                wire.mode = FanMode::Fixed;
                wire.percent = Some(percent);
            }
            FanSetting::Max => wire.mode = FanMode::Max,
            FanSetting::Curve { points } => {
                wire.mode = FanMode::Curve;
                wire.points = Some(points);
            }
            FanSetting::Target { temp_mc, floor_percent } => {
                wire.mode = FanMode::Target;
                wire.temp_mc = Some(temp_mc);
                wire.floor_percent = floor_percent;
            }
        }
        wire
    }
}

/// A temperature for the words of a fan setting: whole degrees as `70 C`,
/// anything finer as `70.5 C`.
fn degrees(mc: i64) -> String {
    if mc % 1000 == 0 {
        format!("{} C", mc / 1000)
    } else {
        crate::control::format_temp_mc(mc)
    }
}

impl FanSetting {
    /// The setting in the words people read: `automatic`, `fixed 60 %`,
    /// `maximum`, `curve 40 C 30 %, 60 C 55 %, 80 C 100 %`, `target 70 C,
    /// floor 30 %` (or `target 70 C` with no floor named).
    pub fn text(&self) -> String {
        match *self {
            FanSetting::Automatic => "automatic".to_owned(),
            FanSetting::Fixed { percent } => format!("fixed {percent} %"),
            FanSetting::Max => "maximum".to_owned(),
            FanSetting::Curve { points } => {
                let each = points
                    .points()
                    .iter()
                    .map(|point| format!("{} {} %", degrees(i64::from(point.temp_mc)), point.percent));
                format!("curve {}", each.collect::<Vec<_>>().join(", "))
            }
            FanSetting::Target { temp_mc, floor_percent } => match floor_percent {
                Some(floor) => format!("target {}, floor {floor} %", degrees(i64::from(temp_mc))),
                None => format!("target {}", degrees(i64::from(temp_mc))),
            },
        }
    }

    /// The mode's name on the wire.
    pub fn mode(&self) -> &'static str {
        match self {
            FanSetting::Automatic => "automatic",
            FanSetting::Fixed { .. } => "fixed",
            FanSetting::Max => "max",
            FanSetting::Curve { .. } => "curve",
            FanSetting::Target { .. } => "target",
        }
    }

    /// Whether this app holds a speed of its own in this mode, which it may
    /// do only where it can watch the GPU's temperature: `fixed`, `curve`
    /// and `target`. `automatic` and `max` need neither the temperature nor
    /// the limit.
    pub fn needs_temperature(&self) -> bool {
        matches!(self, FanSetting::Fixed { .. } | FanSetting::Curve { .. } | FanSetting::Target { .. })
    }

    /// Whether the mode is run by the service's loop, which moves the speed
    /// with the temperature: `curve` and `target`.
    pub fn run_by_loop(&self) -> bool {
        matches!(self, FanSetting::Curve { .. } | FanSetting::Target { .. })
    }

    /// Whether the service's guard watches the mode, sending every fan to
    /// maximum near the temperature limit: every mode in which this app
    /// holds a speed of its own, `fixed`, `curve` and `target`
    /// ([`FanSetting::needs_temperature`]). `max` and `automatic` need none.
    pub fn guarded(&self) -> bool {
        self.needs_temperature()
    }
}

/// What an apply refuses about a fan setting ([`validate_fans`]). The texts
/// are what the client is told; each names the rule and the numbers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FanRefusal {
    /// A speed is outside the range the card reports.
    #[error("{lead} outside the {min} % to {max} % this GPU allows for its fans")]
    PercentOutOfRange {
        /// Which speed it is and its value, as the start of a sentence:
        /// `a fixed speed of 120 % is`.
        lead: String,
        /// The speed asked for.
        percent: i64,
        /// The lowest speed the card reports.
        min: i64,
        /// The highest speed the card reports.
        max: i64,
    },
    /// A curve with too few points (more than the most cannot be read at
    /// all).
    #[error(
        "a fan curve has {MIN_CURVE_POINTS} to {MAX_CURVE_POINTS} points; this one has {count}"
    )]
    CurvePoints {
        /// How many points it has.
        count: usize,
    },
    /// A temperature that is not whole degrees.
    #[error("{lead} not a whole number of degrees, and fan temperatures are whole degrees")]
    NotWholeDegrees {
        /// Which temperature it is and its value, as the start of a
        /// sentence: `a temperature target of 70.5 C is`.
        lead: String,
        /// The temperature asked for, in milli-degrees C.
        temp_mc: i32,
    },
    /// A curve whose temperatures do not rise from point to point.
    #[error(
        "the temperatures of a fan curve must rise from point to point: point {point} is at {}, \
         not above the {} of point {}",
        degrees(i64::from(*.temp_mc)), degrees(i64::from(*.before_mc)), .point - 1
    )]
    NotRising {
        /// The point, counted from 1.
        point: usize,
        /// Its temperature.
        temp_mc: i32,
        /// The temperature of the point before it.
        before_mc: i32,
    },
    /// A curve whose speed falls as the temperature rises.
    #[error(
        "the speed of a fan curve may not fall as the temperature rises: point {point} asks for \
         {percent} %, below the {before} % of point {}",
        .point - 1
    )]
    Falling {
        /// The point, counted from 1.
        point: usize,
        /// Its speed.
        percent: u32,
        /// The speed of the point before it.
        before: u32,
    },
    /// A target below the lowest this app holds the fans to.
    #[error(
        "a temperature target of {} is below {}, the lowest temperature the fans are held at",
        degrees(*.temp_mc), degrees(TARGET_LOWEST_MC)
    )]
    TargetTooLow {
        /// The target, in milli-degrees C.
        temp_mc: i64,
    },
    /// A target too near the GPU temperature limit.
    #[error(
        "a temperature target of {} is above {}: it must stay at least {} under the GPU \
         temperature limit of {}",
        degrees(*.temp_mc), degrees(*.limit_mc - TARGET_UNDER_LIMIT_MC),
        degrees(TARGET_UNDER_LIMIT_MC), degrees(*.limit_mc)
    )]
    TargetTooHigh {
        /// The target, in milli-degrees C.
        temp_mc: i64,
        /// The GPU temperature limit it is judged by.
        limit_mc: i64,
    },
    /// The GPU's temperature cannot be read now.
    #[error(
        "the fans are not set to {mode} here, because the GPU's temperature cannot be read: a \
         speed this app holds has to be watched against the temperature. Automatic and maximum \
         need no temperature"
    )]
    NoTemperature {
        /// The setting asked for, in words.
        mode: String,
    },
    /// The GPU's temperature limit cannot be read now.
    #[error(
        "the fans are not set to {mode} here, because the GPU's temperature limit cannot be read: \
         a speed this app holds has to be watched against it. Automatic and maximum need no limit"
    )]
    NoLimit {
        /// The setting asked for, in words.
        mode: String,
    },
}

impl FanRefusal {
    /// Whether the refusal is about the values asked for (`out_of_range`);
    /// otherwise it is about what this GPU can be read for now
    /// (`not_available`).
    pub fn is_out_of_range(&self) -> bool {
        !matches!(self, FanRefusal::NoTemperature { .. } | FanRefusal::NoLimit { .. })
    }
}

/// What a fan setting is judged against: the range the card reports now,
/// and what can be read of the GPU's temperature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanBounds {
    /// The lowest speed the card reports, in percent.
    pub min_percent: i64,
    /// The highest speed the card reports, in percent.
    pub max_percent: i64,
    /// The GPU's temperature now, in milli-degrees C, when it can be read.
    pub temp_mc: Option<i64>,
    /// The GPU temperature limit the setting is judged by (the one named in
    /// the same apply, else the one in force), when it is known.
    pub limit_mc: Option<i64>,
    /// True for an apply, which writes now: the temperature and the limit
    /// must then be readable for `fixed`, `curve` and `target`. False for a
    /// check without a write (a profile being saved), which judges the
    /// numbers only, and the target against the limit only where it is
    /// known.
    pub to_apply: bool,
}

/// Checks a fan setting by the rules of "What an apply refuses": every
/// speed within the range the card reports; a curve of 2 to 8 points, in
/// whole degrees, its temperatures rising from point to point and its speed
/// never falling; a target of whole degrees, not below 40 C and not above
/// the temperature limit less 10 C; a floor within the range; and, for an
/// apply, `fixed`, `curve` and `target` only where the GPU's temperature
/// and its temperature limit can be read. Nothing is clamped. Pure.
pub fn validate_fans(setting: &FanSetting, bounds: &FanBounds) -> Result<(), FanRefusal> {
    let (min, max) = (bounds.min_percent, bounds.max_percent);
    let in_range = |lead: &dyn Fn(u32) -> String, percent: u32| {
        let value = i64::from(percent);
        if value < min || value > max {
            return Err(FanRefusal::PercentOutOfRange { lead: lead(percent), percent: value, min, max });
        }
        Ok(())
    };
    let whole = |lead: &dyn Fn(&str) -> String, temp_mc: i32| {
        if temp_mc % 1000 != 0 {
            let lead = lead(&degrees(i64::from(temp_mc)));
            return Err(FanRefusal::NotWholeDegrees { lead, temp_mc });
        }
        Ok(())
    };
    match *setting {
        FanSetting::Automatic | FanSetting::Max => return Ok(()),
        FanSetting::Fixed { percent } => {
            in_range(&|p| format!("a fixed speed of {p} % is"), percent)?;
        }
        FanSetting::Curve { points } => {
            let points = points.points();
            if points.len() < MIN_CURVE_POINTS {
                return Err(FanRefusal::CurvePoints { count: points.len() });
            }
            for (index, point) in points.iter().enumerate() {
                let number = index + 1;
                let at = |t: &str| format!("the temperature of point {number} of the fan curve, {t}, is");
                whole(&at, point.temp_mc)?;
                if let Some(before) = index.checked_sub(1).map(|i| points[i]) {
                    if point.temp_mc <= before.temp_mc {
                        return Err(FanRefusal::NotRising {
                            point: number,
                            temp_mc: point.temp_mc,
                            before_mc: before.temp_mc,
                        });
                    }
                    if point.percent < before.percent {
                        return Err(FanRefusal::Falling {
                            point: number,
                            percent: point.percent,
                            before: before.percent,
                        });
                    }
                }
                let speed = |p: u32| format!("the speed of point {number} of the fan curve, {p} %, is");
                in_range(&speed, point.percent)?;
            }
        }
        FanSetting::Target { temp_mc, floor_percent } => {
            whole(&|t: &str| format!("a temperature target of {t} is"), temp_mc)?;
            let target = i64::from(temp_mc);
            if target < TARGET_LOWEST_MC {
                return Err(FanRefusal::TargetTooLow { temp_mc: target });
            }
            if let Some(limit_mc) = bounds.limit_mc {
                if target > limit_mc - TARGET_UNDER_LIMIT_MC {
                    return Err(FanRefusal::TargetTooHigh { temp_mc: target, limit_mc });
                }
            }
            if let Some(floor) = floor_percent {
                in_range(&|p| format!("a floor of {p} % is"), floor)?;
            }
        }
    }
    if bounds.to_apply {
        let mode = setting.text();
        if bounds.temp_mc.is_none() {
            return Err(FanRefusal::NoTemperature { mode });
        }
        if bounds.limit_mc.is_none() {
            return Err(FanRefusal::NoLimit { mode });
        }
    }
    Ok(())
}

/// Who controls a fan, as the library reports its control policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanPolicy {
    /// The driver controls the fan by temperature (policy 0).
    Driver,
    /// The fan is under manual control (policy 1): nothing in the driver
    /// moves it.
    Manual,
    /// A policy this build does not know, kept as the number the library
    /// gave. Nothing is guessed about it.
    Unknown(u32),
}

impl FanPolicy {
    /// The policy the library's number stands for: 0 the driver's, 1
    /// manual, anything else unknown.
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => FanPolicy::Driver,
            1 => FanPolicy::Manual,
            other => FanPolicy::Unknown(other),
        }
    }

    /// The policy in words, after a fan's name.
    fn words(self) -> String {
        match self {
            FanPolicy::Driver => "under the driver's control".to_owned(),
            FanPolicy::Manual => "under manual control".to_owned(),
            FanPolicy::Unknown(raw) => {
                format!("under a control policy this app does not know ({raw})")
            }
        }
    }
}

/// What a backend read of one fan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanRead {
    /// The fan, counted from 0 as the library counts them.
    pub index: u32,
    /// Who controls it, or why that could not be read.
    pub policy: Result<FanPolicy, GpuError>,
    /// The speed it is being driven to, in percent, or why that could not
    /// be read.
    pub target_percent: Result<u32, GpuError>,
}

/// What a backend read of a GPU's fans, for the engine: the range a user
/// can set, and every fan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FansReading {
    /// The lowest speed a user can set, in percent.
    pub min_percent: u32,
    /// The highest speed a user can set, in percent.
    pub max_percent: u32,
    /// Every fan, in the library's order.
    pub fans: Vec<FanRead>,
}

/// What the fans hold now, as one setting where they hold one
/// ([`present`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Present {
    /// Every fan under the driver's control (`automatic`), or every fan
    /// under manual control at one target speed (`fixed` at that speed).
    One(FanSetting),
    /// Anything else: fans under different policies, at different speeds,
    /// or under a policy this build does not know. Any apply over it counts
    /// as a change. The text says what each fan reads.
    NotOne(String),
    /// What a fan holds could not be read. The text says which and why.
    Unread(String),
}

impl Present {
    /// What the fans read, in words: the setting, or `not at one setting
    /// (...)` with what each fan reads.
    pub fn text(&self) -> String {
        match self {
            Present::One(setting) => setting.text(),
            Present::NotOne(each) => format!("not at one setting ({each})"),
            Present::Unread(why) => format!("not known ({why})"),
        }
    }
}

/// One fan in words: `fan 1 under manual control at 60 %`.
fn fan_words(fan: &FanRead) -> String {
    let policy = match &fan.policy {
        Ok(policy) => policy.words(),
        Err(error) => format!("whose control policy could not be read ({error})"),
    };
    match (&fan.policy, &fan.target_percent) {
        (Ok(FanPolicy::Manual), Ok(percent)) => format!("fan {} {policy} at {percent} %", fan.index),
        _ => format!("fan {} {policy}", fan.index),
    }
}

/// What the fans of `reading` hold, as one setting where they hold one:
/// every fan under the driver's control is `automatic`; every fan under
/// manual control with one target speed is `fixed` at that speed; anything
/// else is not one setting. A fan whose policy (or, under manual control,
/// whose target speed) could not be read leaves it unread. Pure.
pub fn present(reading: &FansReading) -> Present {
    if reading.fans.is_empty() {
        return Present::Unread(NO_FANS_OF_ITS_OWN.to_owned());
    }
    let mut policies = Vec::new();
    for fan in &reading.fans {
        match &fan.policy {
            Ok(policy) => policies.push(*policy),
            Err(error) => {
                return Present::Unread(format!(
                    "the control policy of fan {} could not be read: {error}",
                    fan.index
                ))
            }
        }
    }
    if policies.iter().all(|policy| *policy == FanPolicy::Driver) {
        return Present::One(FanSetting::Automatic);
    }
    let each = || reading.fans.iter().map(fan_words).collect::<Vec<_>>().join(", ");
    if !policies.iter().all(|policy| *policy == FanPolicy::Manual) {
        return Present::NotOne(each());
    }
    let mut speeds = Vec::new();
    for fan in &reading.fans {
        match &fan.target_percent {
            Ok(percent) => speeds.push(*percent),
            Err(error) => {
                return Present::Unread(format!(
                    "the target speed of fan {} could not be read: {error}",
                    fan.index
                ))
            }
        }
    }
    match speeds[..] {
        [first, ref rest @ ..] if rest.iter().all(|speed| *speed == first) => {
            Present::One(FanSetting::Fixed { percent: first })
        }
        _ => Present::NotOne(each()),
    }
}

/// Whether the fans hold a setting that was applied ([`in_place`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InPlace {
    /// They do. A target speed one percent off what was commanded counts;
    /// the text, when there is one, says which fan read what, for the log.
    Yes(Option<String>),
    /// They do not. The text is what they read now ([`Present::text`]).
    No(String),
    /// What they hold could not be read. The text says why.
    Unread(String),
}

/// Whether the fans of `reading` hold `wanted`: for `automatic`, every fan
/// under the driver's control; for `fixed`, every fan under manual control
/// at the commanded speed, and for `max` at the top of the range in
/// `reading`, where a target speed [`READ_BACK_TOLERANCE_PERCENT`] off
/// counts as in place; for `curve` and `target`, every fan under manual
/// control. Pure.
///
/// That last rule is the loose one, for where no loop runs the setting
/// (recovery at the next start, after a crash: fans this app left under
/// manual control are its own). Where the service's loop runs a setting,
/// it is judged by [`in_place_commanded`] against the speed the loop last
/// commanded.
pub fn in_place(wanted: &FanSetting, reading: &FansReading) -> InPlace {
    let now = present(reading);
    if let Present::Unread(why) = &now {
        return InPlace::Unread(why.clone());
    }
    let speed = match *wanted {
        FanSetting::Automatic => {
            return match now {
                Present::One(FanSetting::Automatic) => InPlace::Yes(None),
                other => InPlace::No(other.text()),
            };
        }
        FanSetting::Curve { .. } | FanSetting::Target { .. } => {
            return in_place_commanded(Commanded::AnyManual, reading);
        }
        FanSetting::Fixed { percent } => percent,
        FanSetting::Max => reading.max_percent,
    };
    held_at(speed, reading, &now)
}

/// What the service's loop expects the fans of a setting it runs to hold
/// ([`in_place_commanded`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commanded {
    /// Every fan under manual control at this speed, in percent, one
    /// percent either way included: the speed the loop last wrote and read
    /// back (the card's maximum while its guard holds).
    Speed(u32),
    /// Every fan under manual control, at whatever speed: after a write of
    /// the loop's that failed part of the way, until one reads back again.
    AnyManual,
}

/// Whether the fans of `reading` hold what the loop commanded: under manual
/// control at the speed it last wrote, one percent either way included
/// (`Speed`), or merely under manual control (`AnyManual`). Pure.
pub fn in_place_commanded(commanded: Commanded, reading: &FansReading) -> InPlace {
    let now = present(reading);
    if let Present::Unread(why) = &now {
        return InPlace::Unread(why.clone());
    }
    match commanded {
        Commanded::Speed(speed) => held_at(speed, reading, &now),
        Commanded::AnyManual => {
            let all_manual = reading.fans.iter().all(|fan| fan.policy == Ok(FanPolicy::Manual));
            if all_manual {
                InPlace::Yes(None)
            } else {
                InPlace::No(now.text())
            }
        }
    }
}

/// Whether every fan of `reading` is under manual control at `speed`, one
/// percent either way included; `now` is what they hold, for the words.
fn held_at(speed: u32, reading: &FansReading, now: &Present) -> InPlace {
    let all_manual = reading.fans.iter().all(|fan| fan.policy == Ok(FanPolicy::Manual));
    if !all_manual {
        return InPlace::No(now.text());
    }
    let mut off = Vec::new();
    for fan in &reading.fans {
        let read = match &fan.target_percent {
            Ok(read) => *read,
            Err(error) => {
                return InPlace::Unread(format!(
                    "the target speed of fan {} could not be read: {error}",
                    fan.index
                ))
            }
        };
        if read.abs_diff(speed) > READ_BACK_TOLERANCE_PERCENT {
            return InPlace::No(now.text());
        }
        if read != speed {
            off.push(format!("fan {} reads {read} %", fan.index));
        }
    }
    if off.is_empty() {
        return InPlace::Yes(None);
    }
    InPlace::Yes(Some(format!(
        "the fans were set to {speed} % and {}: taken as in place, since a driver may round a \
         speed by one percent",
        off.join(", ")
    )))
}

/// One fan as clients are shown it beside the control `fans`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanNow {
    /// The fan, counted from 0.
    pub index: u32,
    /// Who controls it; `None` when that could not be read.
    pub policy: Option<FanPolicy>,
    /// The speed it is being driven to, in percent; `None` when that could
    /// not be read.
    pub target_percent: Option<u32>,
}

/// What clients are shown of the fans beside the control `fans`: the
/// setting they hold now, the one this app applied, every fan, and what the
/// service's loop and its guard do with a setting this app holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FansInfo {
    /// The setting the fans hold now: `automatic`, or `fixed` at one speed.
    /// `None` when they are not at one setting, or could not be read.
    pub setting: Option<FanSetting>,
    /// The setting this app applied, when something is applied.
    pub applied: Option<FanSetting>,
    /// Every fan as it was read.
    pub fans: Vec<FanNow>,
    /// The speed the service last commanded for a setting it holds
    /// (`fixed`, `curve` or `target`), in percent: the card's maximum while
    /// the guard holds. `None` when no such setting is applied.
    #[serde(default)]
    pub commanded_percent: Option<u32>,
    /// Whether the guard holds every fan at maximum now, because the GPU
    /// came within 5 C of its temperature limit.
    #[serde(default)]
    pub guard_holds: bool,
    /// How many times the guard has taken hold since the setting was
    /// applied.
    #[serde(default)]
    pub guard_times: u32,
    /// When the guard last took hold, in seconds since the Unix epoch;
    /// `None` when it never has since the setting was applied.
    #[serde(default)]
    pub guard_last_at_unix_s: Option<u64>,
    /// Why the fans could not be given back to the driver yet, when a
    /// setting this app held was let go of and the hand-back failed: it is
    /// tried again at every look of the service's watch. `None` otherwise.
    #[serde(default)]
    pub not_given_back: Option<String>,
}

impl FansInfo {
    /// What clients are shown of `reading`, with `applied` the setting this
    /// app applied; nothing of the loop or the guard. Pure.
    pub fn from_reading(reading: &FansReading, applied: Option<FanSetting>) -> Self {
        let setting = match present(reading) {
            Present::One(setting) => Some(setting),
            Present::NotOne(_) | Present::Unread(_) => None,
        };
        let fans = reading
            .fans
            .iter()
            .map(|fan| FanNow {
                index: fan.index,
                policy: fan.policy.clone().ok(),
                target_percent: fan.target_percent.clone().ok(),
            })
            .collect();
        Self {
            setting,
            applied,
            fans,
            commanded_percent: None,
            guard_holds: false,
            guard_times: 0,
            guard_last_at_unix_s: None,
            not_given_back: None,
        }
    }
}

#[cfg(test)]
#[path = "fans_tests.rs"]
mod tests;

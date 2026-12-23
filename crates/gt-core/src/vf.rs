//! The V/F curve as a control (`vf_curve`): the offset of every point of the
//! graphics core's voltage/frequency curve that can be changed, the pure
//! rules an apply judges it by, and the two shapes worth a name ("The V/F
//! curve: design (2026-12-08)" and "Decided 2026-12-10" in
//! `docs/ARCHITECTURE.md`).
//!
//! - [`VfSetting`]: the setting, on the wire one of two forms:
//!   `{"points":[{"index":1,"offset_khz":15000},...]}`, the whole curve
//!   point by point ([`VfOffsets`]), or `{"shape":{"offset_khz":45000,
//!   "limit_uv":900000}}`, a shape ([`VfShapeSetting`]) the service makes
//!   into offsets at each apply. What is applied holds both: the offsets
//!   written and, where they were made from a shape, that shape. It is
//!   `Copy`: at most [`MAX_VF_POINTS`] points held in place.
//! - [`vf_step_khz`]: the step a curve moves in, found from the curve.
//! - [`validate_vf`]: what an apply refuses, each with a sentence that names
//!   the rule, the point and the numbers; [`resolve_vf`] makes a setting
//!   into the offsets to write and judges them.
//! - [`offset_shape`], [`limit_shape`] and [`make_shape`] make the shapes
//!   from a curve; [`shape_of`] says which shape a set of offsets is, and
//!   [`curve_name`] what a curve is called.
//! - [`VfCurveInfo`]: what clients are shown beside the control.
//!
//! Offsets and frequencies are in kHz like every clock on the wire; offsets
//! an apply asks for are multiples of the curve's step. Voltages are in
//! microvolts.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use crate::control::ControlUnit;
use crate::curve::{VfCurve, VfPoint};

/// The most points a V/F curve setting holds: the driver's table has 255
/// slots, and the first has no offset.
pub const MAX_VF_POINTS: usize = 254;
/// The smallest step of a V/F curve, in kHz: whole MHz. Every curve's step
/// ([`vf_step_khz`]) is a multiple of it, and a curve that has too few
/// points to show a step has this one.
pub const VF_STEP_FLOOR_KHZ: i64 = 1_000;
/// The fewest points whose reported frequency was read that show a curve's
/// step ([`vf_step_khz`]). Fewer numbers do not show one.
pub const VF_STEP_MIN_POINTS: usize = 16;

/// One point of a V/F curve setting: the point's index as the driver
/// numbers it, and its offset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfOffset {
    /// The point, as the driver numbers it.
    pub index: u32,
    /// Its offset in kHz, signed.
    pub offset_khz: i32,
}

/// The offsets of a V/F curve: at most [`MAX_VF_POINTS`], held in place so
/// that the values that carry them stay `Copy`. The slots after the last
/// point are always zero, so that two settings with the same points are
/// equal. On the wire `{"points":[...]}`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct VfOffsets {
    len: u8,
    points: [VfOffset; MAX_VF_POINTS],
}

impl Default for VfOffsets {
    fn default() -> Self {
        Self { len: 0, points: [VfOffset::default(); MAX_VF_POINTS] }
    }
}

impl std::fmt::Debug for VfOffsets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VfOffsets").field("points", &self.points()).finish()
    }
}

impl VfOffsets {
    /// A setting of `points`, in their order; `None` when there are more
    /// than [`MAX_VF_POINTS`].
    pub fn new(points: &[VfOffset]) -> Option<Self> {
        if points.len() > MAX_VF_POINTS {
            return None;
        }
        let mut held = Self::default();
        held.points[..points.len()].copy_from_slice(points);
        held.len = points.len() as u8;
        Some(held)
    }

    /// The points, in their order.
    pub fn points(&self) -> &[VfOffset] {
        &self.points[..usize::from(self.len)]
    }

    /// The offsets `curve` holds now at every point that can be changed;
    /// `None` when the offset of one of them could not be read, or there
    /// are more than this holds. Pure.
    pub fn in_force(curve: &VfCurve) -> Option<Self> {
        let points: Option<Vec<VfOffset>> = changeable(curve)
            .map(|point| Some(VfOffset { index: point.index, offset_khz: point.delta_khz? }))
            .collect();
        Self::new(&points?)
    }

    /// Whether every offset is 0: the curve the GPU came with.
    pub fn is_own(&self) -> bool {
        self.points().iter().all(|point| point.offset_khz == 0)
    }

    /// How many points have an offset other than 0.
    pub fn changed(&self) -> usize {
        self.points().iter().filter(|point| point.offset_khz != 0).count()
    }

    /// The setting in words without the curve it is for, for a sentence
    /// that has named the control (`set to ...`, `put back to ...`): `the
    /// GPU's own curve`, `offset +45 MHz` when every point has the same
    /// offset, else `a curve changed at N points`. With the curve,
    /// [`shape_of`] also names a voltage limit.
    pub fn text(&self) -> String {
        let points = self.points();
        match points.first() {
            _ if self.is_own() => "the GPU's own curve".to_owned(),
            Some(first) if points.iter().all(|p| p.offset_khz == first.offset_khz) => {
                VfShape::Offset { offset_khz: first.offset_khz }.text()
            }
            _ => format!("a curve {}", VfShape::Other { changed: self.changed() }.text()),
        }
    }
}

/// The offsets as they are on the wire.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VfWire {
    points: Vec<VfOffset>,
}

/// The offsets from the points on the wire, or the error of too many.
fn offsets_from_wire<E: serde::de::Error>(points: &[VfOffset]) -> Result<VfOffsets, E> {
    VfOffsets::new(points).ok_or_else(|| {
        E::custom(format!(
            "a V/F curve has at most {MAX_VF_POINTS} points; this one has {}",
            points.len()
        ))
    })
}

impl Serialize for VfOffsets {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        VfWire { points: self.points().to_vec() }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VfOffsets {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = VfWire::deserialize(deserializer)?;
        offsets_from_wire(&wire.points)
    }
}

/// A shape of the V/F curve as a setting holds it: an offset for every
/// point, and the voltage from which the curve is held flat. On the wire
/// `{"offset_khz":45000,"limit_uv":900000}`; `limit_uv` null or absent is
/// an offset with no limit. Offset 0 and no limit is the GPU's own curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfShapeSetting {
    /// The offset at and below the limit, in kHz, signed.
    pub offset_khz: i32,
    /// The voltage limit in microvolts: the curve is flat above the last
    /// changeable point at or under it. `None`: no limit. In what is
    /// applied it is the voltage of the point it was taken at.
    #[serde(default)]
    pub limit_uv: Option<u32>,
}

impl VfShapeSetting {
    /// The shape this setting names: the GPU's own (offset 0, no limit), an
    /// offset, or an offset with a voltage limit. Pure.
    pub fn shape(self) -> VfShape {
        match self.limit_uv {
            None if self.offset_khz == 0 => VfShape::Own,
            None => VfShape::Offset { offset_khz: self.offset_khz },
            Some(limit_uv) => VfShape::Limit { offset_khz: self.offset_khz, limit_uv },
        }
    }

    /// The shape in words for a sentence that has named the control: `the
    /// GPU's own curve`, `offset +45 MHz`, `offset +45 MHz, voltage limit
    /// 900 mV`, `voltage limit 900 mV`.
    pub fn text(self) -> String {
        match self.shape() {
            VfShape::Own => "the GPU's own curve".to_owned(),
            shape => shape.text(),
        }
    }
}

/// The setting of the V/F curve (`vf_curve` in a set of values): its points,
/// a shape, or, in what is applied, the points written with the shape they
/// were made from. Never neither. `Copy`.
///
/// On the wire `{"points":[...]}`, `{"shape":{...}}`, or both keys in what
/// the service reports as applied. A request that names both is refused by
/// the apply ([`resolve_vf`]); the form itself reads both, so that what was
/// applied reads back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VfSetting {
    points: Option<VfOffsets>,
    shape: Option<VfShapeSetting>,
}

impl From<VfOffsets> for VfSetting {
    fn from(offsets: VfOffsets) -> Self {
        Self::of_points(offsets)
    }
}

impl From<VfShapeSetting> for VfSetting {
    fn from(shape: VfShapeSetting) -> Self {
        Self::of_shape(shape)
    }
}

impl VfSetting {
    /// The curve point by point.
    pub fn of_points(offsets: VfOffsets) -> Self {
        Self { points: Some(offsets), shape: None }
    }

    /// A shape, made into offsets at the apply.
    pub fn of_shape(shape: VfShapeSetting) -> Self {
        Self { points: None, shape: Some(shape) }
    }

    /// What an apply of a shape wrote: the offsets it made, and the shape
    /// they were made from.
    pub fn made(offsets: VfOffsets, shape: VfShapeSetting) -> Self {
        Self { points: Some(offsets), shape: Some(shape) }
    }

    /// The offsets, where the setting holds them: a setting of points, or
    /// what was applied. `None` for a shape not yet made.
    pub fn offsets(&self) -> Option<VfOffsets> {
        self.points
    }

    /// The shape, where the setting is one or was made from one.
    pub fn shape(&self) -> Option<VfShapeSetting> {
        self.shape
    }

    /// Whether it names both its points and a shape: what an apply wrote
    /// from a shape, and what a request may not name.
    pub fn is_both(&self) -> bool {
        self.points.is_some() && self.shape.is_some()
    }

    /// What was asked: the shape alone where there is one, else the points.
    /// What a profile holds of what was applied.
    pub fn asked(&self) -> Self {
        match self.shape {
            Some(shape) => Self::of_shape(shape),
            None => *self,
        }
    }

    /// The setting in words for a sentence that has named the control: the
    /// shape where there is one ([`VfShapeSetting::text`]), else the points
    /// ([`VfOffsets::text`]).
    pub fn text(&self) -> String {
        match (self.shape, &self.points) {
            (Some(shape), _) => shape.text(),
            (None, Some(points)) => points.text(),
            (None, None) => "nothing".to_owned(),
        }
    }
}

/// The setting as it is written on the wire.
#[derive(Serialize)]
struct VfSettingOut<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    points: Option<&'a [VfOffset]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shape: Option<VfShapeSetting>,
}

/// The setting as it is read from the wire.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VfSettingIn {
    #[serde(default)]
    points: Option<Vec<VfOffset>>,
    #[serde(default)]
    shape: Option<VfShapeSetting>,
}

impl Serialize for VfSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let points = self.points.as_ref().map(VfOffsets::points);
        VfSettingOut { points, shape: self.shape }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VfSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = VfSettingIn::deserialize(deserializer)?;
        let points = match &wire.points {
            Some(points) => Some(offsets_from_wire::<D::Error>(points)?),
            None => None,
        };
        if points.is_none() && wire.shape.is_none() {
            return Err(D::Error::custom(
                "a V/F curve setting names its points (\"points\") or a shape (\"shape\")",
            ));
        }
        Ok(Self { points, shape: wire.shape })
    }
}

/// The points of `curve` that can be changed, in its order.
pub fn changeable(curve: &VfCurve) -> impl Iterator<Item = &VfPoint> {
    curve.points.iter().filter(|point| point.editable)
}

/// The greatest common divisor of two numbers; 0 with 0.
fn gcd(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The step a curve moves in, in kHz: the greatest common divisor of every
/// frequency the driver reports for its points (`effective_frequency_khz`,
/// the fixed first point included), made a whole number of MHz (the least
/// common multiple of that divisor and [`VF_STEP_FLOOR_KHZ`]). It does not
/// depend on the offsets in force: the reported frequencies are on the steps
/// whatever the offsets are. A curve with fewer than
/// [`VF_STEP_MIN_POINTS`] points whose reported frequency was read has the
/// step [`VF_STEP_FLOOR_KHZ`]. 15 MHz on the development laptop. Pure.
pub fn vf_step_khz(points: &[VfPoint]) -> i64 {
    let reported: Vec<i64> =
        points.iter().filter_map(|point| point.effective_frequency_khz).map(i64::from).collect();
    if reported.len() < VF_STEP_MIN_POINTS {
        return VF_STEP_FLOOR_KHZ;
    }
    let divisor = reported.iter().fold(0, |divisor, &khz| gcd(divisor, khz));
    if divisor == 0 {
        return VF_STEP_FLOOR_KHZ;
    }
    divisor / gcd(divisor, VF_STEP_FLOOR_KHZ) * VF_STEP_FLOOR_KHZ
}

/// The part of `offset_khz` the frequency follows on a curve that moves in
/// steps of `step_khz`: the offset brought down to the step, toward minus
/// infinity (+10 MHz on a step of 15 MHz is 0, -10 MHz is -15 MHz). Shown
/// on hardware for an offset above zero only. A step that is not positive
/// leaves the offset as it is. Pure.
pub fn offset_in_steps(offset_khz: i64, step_khz: i64) -> i64 {
    if step_khz <= 0 {
        return offset_khz;
    }
    offset_khz.div_euclid(step_khz) * step_khz
}

/// The range `min_khz..=max_khz` brought inward to `step_khz`: the lowest
/// multiple of the step at or above `min_khz` and the highest at or below
/// `max_khz` (NVML's -1000 to +1000 MHz is -990 to +990 MHz in steps of 15
/// MHz). The first may come out above the second where the range holds no
/// multiple of the step. Pure.
pub fn inward_range(min_khz: i64, max_khz: i64, step_khz: i64) -> (i64, i64) {
    if step_khz <= 0 {
        return (min_khz, max_khz);
    }
    (-(-min_khz).div_euclid(step_khz) * step_khz, max_khz.div_euclid(step_khz) * step_khz)
}

/// An offset as text: `+45 MHz`, `-30 MHz`, `0 MHz`.
pub fn offset_text(offset_khz: i64) -> String {
    ControlUnit::Kilohertz.format(offset_khz)
}

/// A frequency as text: `1950 MHz`.
pub fn frequency_text(khz: i64) -> String {
    ControlUnit::Kilohertz.format_step(khz)
}

/// A voltage in microvolts as text in mV: `900 mV`, `706.25 mV`.
pub fn millivolts_text(uv: u32) -> String {
    let (whole, fraction) = (uv / 1000, uv % 1000);
    if fraction == 0 {
        return format!("{whole} mV");
    }
    let digits = format!("{fraction:03}");
    format!("{whole}.{} mV", digits.trim_end_matches('0'))
}

/// A point in words: `point 12 (850 mV)`, or `point 12` when its voltage
/// was not read.
fn point_words(point: &VfPoint) -> String {
    match point.voltage_uv {
        Some(uv) => format!("point {} ({})", point.index, millivolts_text(uv)),
        None => format!("point {}", point.index),
    }
}

/// What an apply refuses about a V/F curve ([`validate_vf`],
/// [`resolve_vf`]). The texts are what the client is told; each names the
/// rule, the point and the numbers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VfRefusal {
    /// The points named are not exactly the GPU's changeable points, once
    /// each and in order.
    #[error(
        "a V/F curve names every point of this GPU's curve that can be changed, once each and in \
         order ({expected}); this one {found}"
    )]
    NotThePoints {
        /// The points the GPU has, in words: `points 1 to 126`.
        expected: String,
        /// What is wrong, in words: `names 3 points`, `names point 7 where
        /// point 5 comes`.
        found: String,
    },
    /// An offset that is not a multiple of the curve's step.
    #[error(
        "the V/F curve moves in steps of {} on this GPU: the offset of {point}, {}, is not one \
         (the nearest are {} and {})",
        frequency_text(*.step_khz), offset_text(i64::from(*.offset_khz)),
        offset_text(offset_in_steps(i64::from(*.offset_khz), *.step_khz)),
        offset_text(offset_in_steps(i64::from(*.offset_khz), *.step_khz) + *.step_khz)
    )]
    NotOnStep {
        /// The point, in words.
        point: String,
        /// The offset asked for.
        offset_khz: i32,
        /// The curve's step.
        step_khz: i64,
    },
    /// An offset outside the range the GPU allows.
    #[error(
        "the offset of {point}, {}, is outside the {} to {} this GPU allows for the V/F curve",
        offset_text(i64::from(*.offset_khz)), offset_text(*.min_khz), offset_text(*.max_khz)
    )]
    OutOfRange {
        /// The point, in words.
        point: String,
        /// The offset asked for.
        offset_khz: i32,
        /// The lowest offset allowed.
        min_khz: i64,
        /// The highest offset allowed.
        max_khz: i64,
    },
    /// A curve that falls: a point would run lower than the point before.
    #[error(
        "the V/F curve may not fall: {point} would run at {}, below the {} of {before}",
        frequency_text(*.frequency_khz), frequency_text(*.before_khz)
    )]
    Falling {
        /// The point, in words.
        point: String,
        /// Its frequency with its offset.
        frequency_khz: i64,
        /// The point before it, in words.
        before: String,
        /// That point's frequency with its offset.
        before_khz: i64,
    },
    /// A point whose frequency could not be read, so the curve cannot be
    /// judged.
    #[error(
        "the frequency of {point} could not be read, so whether the curve falls cannot be told; \
         nothing is written"
    )]
    NoFrequency {
        /// The point, in words.
        point: String,
    },
    /// A setting that names both its points and a shape.
    #[error(
        "a V/F curve is asked for either as points or as a shape, and this one names both; send \
         one of them"
    )]
    Both,
    /// A shape that cannot be made from the curve read now.
    #[error("the V/F curve cannot be set to {}: {error}", .shape.text())]
    Shape {
        /// The shape asked for.
        shape: VfShapeSetting,
        /// Why it cannot be made.
        error: VfShapeError,
    },
}

impl VfRefusal {
    /// Whether the refusal is about the values asked for (`out_of_range`);
    /// otherwise it is about what could be read of the GPU now
    /// (`not_available`).
    pub fn is_out_of_range(&self) -> bool {
        match self {
            VfRefusal::NoFrequency { .. } => false,
            VfRefusal::Shape { error, .. } => !matches!(error, VfShapeError::Unread { .. }),
            _ => true,
        }
    }
}

/// The changeable points of a curve in words: `points 1 to 126`, `point 1`,
/// `no point`. Pure.
fn points_words(points: &[&VfPoint]) -> String {
    match points {
        [] => "this GPU's curve has no point that can be changed".to_owned(),
        [one] => format!("point {}", one.index),
        [first, .., last] => {
            format!("{} points, {} to {}", points.len(), first.index, last.index)
        }
    }
}

/// Checks a V/F curve by the rules of "What an apply refuses": the points
/// are exactly the changeable points of `curve`, once each and in order;
/// every offset is a multiple of `step_khz` (the curve's step,
/// [`vf_step_khz`]) and within `min_khz..=max_khz` (the range the GPU
/// reports for the graphics clock, brought inward to the step); and the
/// curve does not fall: among the changeable points, no point's frequency
/// without offset plus its offset is below that of the point before it. A
/// flat stretch is allowed. The fixed first point is not part of that rule.
/// Nothing is clamped. A put-back is not judged by this: it restores what
/// was read. Pure.
pub fn validate_vf(
    offsets: &VfOffsets,
    curve: &VfCurve,
    min_khz: i64,
    max_khz: i64,
    step_khz: i64,
) -> Result<(), VfRefusal> {
    let points: Vec<&VfPoint> = changeable(curve).collect();
    let named = offsets.points();
    let not_the_points = |found: String| VfRefusal::NotThePoints { expected: points_words(&points), found };
    if points.is_empty() {
        return Err(not_the_points("cannot be applied".to_owned()));
    }
    if let Some((got, want)) = named.iter().zip(&points).find(|(got, want)| got.index != want.index) {
        return Err(not_the_points(format!(
            "names point {} where point {} comes",
            got.index, want.index
        )));
    }
    if named.len() != points.len() {
        let count = match named.len() {
            1 => "1 point".to_owned(),
            n => format!("{n} points"),
        };
        return Err(not_the_points(format!("names {count}")));
    }
    let mut before: Option<(&VfPoint, i64)> = None;
    for (point, named) in points.iter().zip(named) {
        let words = point_words(point);
        let offset = i64::from(named.offset_khz);
        if offset_in_steps(offset, step_khz) != offset {
            return Err(VfRefusal::NotOnStep { point: words, offset_khz: named.offset_khz, step_khz });
        }
        if offset < min_khz || offset > max_khz {
            return Err(VfRefusal::OutOfRange {
                point: words,
                offset_khz: named.offset_khz,
                min_khz,
                max_khz,
            });
        }
        let Some(stock) = point.stock_frequency_khz else {
            return Err(VfRefusal::NoFrequency { point: words });
        };
        let frequency = i64::from(stock) + offset;
        if let Some((previous, before_khz)) = before {
            if frequency < before_khz {
                return Err(VfRefusal::Falling {
                    point: words,
                    frequency_khz: frequency,
                    before: point_words(previous),
                    before_khz,
                });
            }
        }
        before = Some((point, frequency));
    }
    Ok(())
}

/// What an apply writes for `setting` on `curve`, the curve read for that
/// apply, judged by [`validate_vf`] against `min_khz..=max_khz` (the range
/// brought inward to the curve's step) and the curve's step
/// ([`vf_step_khz`]):
///
/// - points are judged as they are, and written as they are;
/// - a shape is made into offsets from `curve` ([`make_shape`]), and what
///   is written is those offsets with the shape they were made from, its
///   limit the voltage of the point it was taken at;
/// - a setting that names both is refused ([`VfRefusal::Both`]).
///
/// Pure.
pub fn resolve_vf(
    setting: &VfSetting,
    curve: &VfCurve,
    min_khz: i64,
    max_khz: i64,
) -> Result<VfSetting, VfRefusal> {
    let step = vf_step_khz(&curve.points);
    match (setting.points, setting.shape) {
        (Some(_), Some(_)) => Err(VfRefusal::Both),
        (Some(points), None) => {
            validate_vf(&points, curve, min_khz, max_khz, step)?;
            Ok(*setting)
        }
        (None, Some(asked)) => {
            let (offsets, shape) = made_from(curve, asked)
                .map_err(|error| VfRefusal::Shape { shape: asked, error })?;
            validate_vf(&offsets, curve, min_khz, max_khz, step)?;
            Ok(VfSetting::made(offsets, shape))
        }
        (None, None) => Err(VfRefusal::NotThePoints {
            expected: points_words(&changeable(curve).collect::<Vec<_>>()),
            found: "names no point".to_owned(),
        }),
    }
}

/// A set of offsets as a shape worth a name ([`shape_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfShape {
    /// Every offset 0: the curve the GPU came with.
    Own,
    /// Every point moved by the same offset.
    Offset {
        /// The offset, in kHz.
        offset_khz: i32,
    },
    /// The offset at and below the point at the voltage limit, and flat at
    /// that point's frequency above it.
    Limit {
        /// The offset, in kHz.
        offset_khz: i32,
        /// The voltage of the point the curve is flat from, in microvolts.
        limit_uv: u32,
    },
    /// Any other curve.
    Other {
        /// How many points have an offset other than 0.
        changed: usize,
    },
}

impl VfShape {
    /// The shape in words: `the GPU's own`, `offset +45 MHz`, `offset +45
    /// MHz, voltage limit 900 mV` (`voltage limit 900 mV` with no offset),
    /// `changed at 12 points`.
    pub fn text(&self) -> String {
        match *self {
            VfShape::Own => "the GPU's own".to_owned(),
            VfShape::Offset { offset_khz } => format!("offset {}", offset_text(i64::from(offset_khz))),
            VfShape::Limit { offset_khz: 0, limit_uv } => {
                format!("voltage limit {}", millivolts_text(limit_uv))
            }
            VfShape::Limit { offset_khz, limit_uv } => format!(
                "offset {}, voltage limit {}",
                offset_text(i64::from(offset_khz)),
                millivolts_text(limit_uv)
            ),
            VfShape::Other { changed: 1 } => "changed at 1 point".to_owned(),
            VfShape::Other { changed } => format!("changed at {changed} points"),
        }
    }
}

/// Why a shape cannot be made from a curve. The texts are what the user is
/// told.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VfShapeError {
    /// The curve has no point that can be changed.
    #[error("this GPU's V/F curve has no point that can be changed")]
    NoPoints,
    /// The curve has more points than a setting holds.
    #[error("this GPU's V/F curve has {0} points that can be changed, more than this app handles")]
    TooMany(usize),
    /// A frequency or a voltage the shape needs was not read.
    #[error("the {what} of point {index} of the V/F curve could not be read")]
    Unread {
        /// The point.
        index: u32,
        /// `frequency` or `voltage`.
        what: &'static str,
    },
    /// No changeable point is at or under the voltage limit.
    #[error(
        "no point of the V/F curve that can be changed is at or under {}: the lowest is at {}",
        millivolts_text(*.limit_uv), millivolts_text(*.lowest_uv)
    )]
    BelowCurve {
        /// The limit asked for.
        limit_uv: u32,
        /// The voltage of the lowest changeable point.
        lowest_uv: u32,
    },
}

/// The frequency without offset of a point, or the error that says it was
/// not read.
fn stock_of(point: &VfPoint) -> Result<i64, VfShapeError> {
    let unread = VfShapeError::Unread { index: point.index, what: "frequency" };
    point.stock_frequency_khz.map(i64::from).ok_or(unread)
}

/// The offsets that make the shape with the flat stretch starting after the
/// changeable point at position `at` (the last one for a plain offset), on
/// a curve that moves in steps of `step_khz`.
fn shape_at(
    points: &[&VfPoint],
    offset_khz: i32,
    at: usize,
    step_khz: i64,
) -> Result<VfOffsets, VfShapeError> {
    let top = stock_of(points[at])? + i64::from(offset_khz);
    let mut made = Vec::with_capacity(points.len());
    for (position, point) in points.iter().enumerate() {
        let offset = if position <= at {
            i64::from(offset_khz)
        } else {
            // Ends at the frequency of the point at the limit, its own
            // offset brought down to the curve's step.
            offset_in_steps(top - stock_of(point)?, step_khz)
        };
        let offset_khz = i32::try_from(offset).unwrap_or(if offset < 0 { i32::MIN } else { i32::MAX });
        made.push(VfOffset { index: point.index, offset_khz });
    }
    VfOffsets::new(&made).ok_or(VfShapeError::TooMany(points.len()))
}

/// The changeable points of `curve`, or the error of a curve with none.
fn points_of(curve: &VfCurve) -> Result<Vec<&VfPoint>, VfShapeError> {
    let points: Vec<&VfPoint> = changeable(curve).collect();
    if points.is_empty() {
        return Err(VfShapeError::NoPoints);
    }
    if points.len() > MAX_VF_POINTS {
        return Err(VfShapeError::TooMany(points.len()));
    }
    Ok(points)
}

/// The position among `points` of the last changeable point whose voltage
/// is at or under `limit_uv`, or why there is none.
fn limit_at(points: &[&VfPoint], limit_uv: u32) -> Result<usize, VfShapeError> {
    let mut at = None;
    for (position, point) in points.iter().enumerate() {
        let voltage =
            point.voltage_uv.ok_or(VfShapeError::Unread { index: point.index, what: "voltage" })?;
        if voltage <= limit_uv {
            at = Some(position);
        }
    }
    at.ok_or_else(|| {
        let lowest_uv = points[0].voltage_uv.unwrap_or_default();
        VfShapeError::BelowCurve { limit_uv, lowest_uv }
    })
}

/// The shape *offset*: every changeable point of `curve` moved by
/// `offset_khz`. `0` is the GPU's own curve. Pure; [`validate_vf`] judges
/// the result.
pub fn offset_shape(curve: &VfCurve, offset_khz: i32) -> Result<VfOffsets, VfShapeError> {
    let points = points_of(curve)?;
    let made: Vec<VfOffset> =
        points.iter().map(|point| VfOffset { index: point.index, offset_khz }).collect();
    VfOffsets::new(&made).ok_or(VfShapeError::TooMany(points.len()))
}

/// The shape *voltage limit*: at and below the last changeable point whose
/// voltage is at or under `limit_uv`, every point has `offset_khz`; every
/// point above it ends at that point's frequency with the offset, its own
/// offset brought down to the curve's step ([`vf_step_khz`]). On a curve
/// whose frequencies are on the step, with an offset on the step, every
/// offset made is on the step. Pure; [`validate_vf`] judges the result (an
/// offset it needs may lie outside the range the GPU allows).
pub fn limit_shape(
    curve: &VfCurve,
    offset_khz: i32,
    limit_uv: u32,
) -> Result<VfOffsets, VfShapeError> {
    let points = points_of(curve)?;
    let at = limit_at(&points, limit_uv)?;
    shape_at(&points, offset_khz, at, vf_step_khz(&curve.points))
}

/// The voltage limit at which `curve`, raised by `offset_khz`, still reaches
/// `frequency_khz` to the nearest step: the voltage of the first changeable
/// point that does. `None` when none does or only the last, which is no
/// limit, and when a point below it was not read. Pure.
pub fn limit_reaching(curve: &VfCurve, offset_khz: i32, frequency_khz: u32) -> Option<u32> {
    let points = points_of(curve).ok()?;
    let least = i64::from(frequency_khz) - vf_step_khz(&curve.points) / 2;
    for point in &points[..points.len() - 1] {
        if stock_of(point).ok()? + i64::from(offset_khz) >= least {
            return point.voltage_uv;
        }
    }
    None
}

/// The offsets a shape makes on `curve` and the shape as what is applied
/// holds it: its limit the voltage of the point it was taken at (a limit of
/// 905 mV taken at the point at 900 mV is 900 mV); a limit at or above the
/// last changeable point holds nothing flat and is no limit. Pure.
pub fn make_shape(curve: &VfCurve, asked: VfShapeSetting) -> Result<VfSetting, VfShapeError> {
    made_from(curve, asked).map(|(offsets, shape)| VfSetting::made(offsets, shape))
}

/// [`make_shape`], as the offsets and the shape apart.
fn made_from(
    curve: &VfCurve,
    asked: VfShapeSetting,
) -> Result<(VfOffsets, VfShapeSetting), VfShapeError> {
    let Some(limit_uv) = asked.limit_uv else {
        return Ok((offset_shape(curve, asked.offset_khz)?, asked));
    };
    let points = points_of(curve)?;
    let at = limit_at(&points, limit_uv)?;
    let offsets = shape_at(&points, asked.offset_khz, at, vf_step_khz(&curve.points))?;
    let taken = if at + 1 == points.len() { None } else { points[at].voltage_uv };
    Ok((offsets, VfShapeSetting { offset_khz: asked.offset_khz, limit_uv: taken }))
}

/// Which shape `offsets` make on `curve`: the GPU's own (every offset 0),
/// an offset (every point the same), an offset with a voltage limit (what
/// [`limit_shape`] makes, at the voltage of the last point before the flat
/// stretch), or another curve. Offsets that are not for the changeable
/// points of `curve` are another curve. Pure.
pub fn shape_of(curve: &VfCurve, offsets: &VfOffsets) -> VfShape {
    let other = VfShape::Other { changed: offsets.changed() };
    let named = offsets.points();
    if offsets.is_own() {
        return VfShape::Own;
    }
    let Ok(points) = points_of(curve) else { return other };
    let same = points.len() == named.len()
        && points.iter().zip(named).all(|(point, named)| point.index == named.index);
    if !same {
        return other;
    }
    let first = named[0].offset_khz;
    if named.iter().all(|point| point.offset_khz == first) {
        return VfShape::Offset { offset_khz: first };
    }
    // The last point from which the flat stretch makes these offsets: a
    // stretch of equal frequencies at the top of the offset part gives the
    // same offsets from each of its points, and the last is what the voltage
    // limit then finds again.
    let step = vf_step_khz(&curve.points);
    let found = (0..points.len())
        .rev()
        .find(|&at| shape_at(&points, first, at, step).is_ok_and(|made| made == *offsets));
    match found.and_then(|at| points[at].voltage_uv) {
        Some(limit_uv) => VfShape::Limit { offset_khz: first, limit_uv },
        None => other,
    }
}

/// What a curve whose offsets in force are `in_force` is called, with
/// `applied` what this app applied to it, if anything: while the offsets in
/// force are the offsets written, a curve written from a shape is called by
/// that shape, whatever [`shape_of`] would find on the curve now (the GPU's
/// own curve may have moved under it); otherwise, and for offsets another
/// program set, [`shape_of`] names it. Pure.
pub fn curve_name(curve: &VfCurve, in_force: &VfOffsets, applied: Option<&VfSetting>) -> VfShape {
    let written = applied.and_then(|applied| Some((applied.offsets()?, applied.shape()?)));
    match written {
        Some((offsets, shape)) if offsets == *in_force => shape.shape(),
        _ => shape_of(curve, in_force),
    }
}

/// Whether a curve holds the offsets that were set ([`in_place`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VfInPlace {
    /// Every changeable point reads exactly the offset that was set.
    Yes,
    /// It does not. The text says how many points differ and names the
    /// first, for a sentence that has named the control and says `reads`:
    /// `other offsets at 5 points, the first point 12 (570 mV) at +30 MHz
    /// in place of +15 MHz`.
    Differs(String),
    /// An offset could not be read. The text says which.
    Unread(String),
}

/// Whether `curve` holds `wanted`: its changeable points are the points of
/// `wanted`, and each reads exactly its offset. Only offsets are compared:
/// the GPU's own frequencies moving under them is no change. Pure.
pub fn in_place(wanted: &VfOffsets, curve: &VfCurve) -> VfInPlace {
    let points: Vec<&VfPoint> = changeable(curve).collect();
    let named = wanted.points();
    let same = points.len() == named.len()
        && points.iter().zip(named).all(|(point, named)| point.index == named.index);
    if !same {
        return VfInPlace::Differs(format!(
            "a curve of {} points that can be changed, where {} were set",
            points.len(),
            named.len()
        ));
    }
    let mut differ = Vec::new();
    for (point, named) in points.iter().zip(named) {
        let Some(now) = point.delta_khz else {
            return VfInPlace::Unread(format!("the offset of {} could not be read", point_words(point)));
        };
        if now != named.offset_khz {
            differ.push((point, now, named.offset_khz));
        }
    }
    let Some(&(first, now, set)) = differ.first() else { return VfInPlace::Yes };
    let at = format!(
        "{} at {} in place of {}",
        point_words(first),
        offset_text(i64::from(now)),
        offset_text(i64::from(set))
    );
    VfInPlace::Differs(match differ.len() {
        1 => format!("another offset at 1 point, {at}"),
        n => format!("other offsets at {n} points, the first {at}"),
    })
}

/// One point of the curve as clients are shown it beside the control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfPointNow {
    /// The point, as the driver numbers it.
    pub index: u32,
    /// Its voltage, in microvolts; `None` when not read.
    pub voltage_uv: Option<u32>,
    /// Its own frequency, without offset, in kHz: the reported frequency
    /// less the offset brought down to the step. `None` when not read.
    pub frequency_khz: Option<u32>,
    /// Its offset now, in kHz, as the driver keeps it (off the step where
    /// another program left it so); `None` for the fixed first point, and
    /// when not read.
    pub offset_khz: Option<i32>,
    /// Whether it can be changed.
    pub editable: bool,
}

/// What clients are shown of the V/F curve beside the control `vf_curve`:
/// the offsets in force, what this app applied, every point, and the
/// graphics clock offset the vendor library reports, so that a client can
/// tell an offset another program set through that call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfCurveInfo {
    /// The offsets in force at every changeable point (points only); `None`
    /// when one could not be read.
    pub offsets: Option<VfOffsets>,
    /// What this app applied, when the curve is applied: the offsets
    /// written, with the shape they were made from where there was one.
    pub applied: Option<VfSetting>,
    /// Every point of the curve as read, the fixed first point included.
    pub points: Vec<VfPointNow>,
    /// The graphics clock offset the vendor library reports now, in kHz;
    /// `None` when it could not be read.
    pub graphics_clock_offset_khz: Option<i64>,
}

impl VfCurveInfo {
    /// What clients are shown of `curve`, with `applied` what this app
    /// applied and `graphics_clock_offset_khz` the library's graphics clock
    /// offset. Pure.
    pub fn from_curve(
        curve: &VfCurve,
        applied: Option<VfSetting>,
        graphics_clock_offset_khz: Option<i64>,
    ) -> Self {
        let points = curve
            .points
            .iter()
            .map(|point| VfPointNow {
                index: point.index,
                voltage_uv: point.voltage_uv,
                frequency_khz: point.stock_frequency_khz,
                offset_khz: point.delta_khz,
                editable: point.editable,
            })
            .collect();
        Self { offsets: VfOffsets::in_force(curve), applied, points, graphics_clock_offset_khz }
    }

    /// The curve these points describe, for the shapes and the name: the
    /// own frequency as shown, and the reported frequency as that plus the
    /// offset brought down to `step_khz`, the control's step. With the step
    /// the control shows, the curve read is given back exactly. Pure.
    pub fn curve(&self, step_khz: i64) -> VfCurve {
        VfCurve::new(
            self.points
                .iter()
                .map(|point| VfPoint {
                    index: point.index,
                    voltage_uv: point.voltage_uv,
                    stock_frequency_khz: point.frequency_khz,
                    effective_frequency_khz: point.frequency_khz.and_then(|stock| {
                        let offset = i64::from(point.offset_khz.unwrap_or(0));
                        u32::try_from(i64::from(stock) + offset_in_steps(offset, step_khz)).ok()
                    }),
                    delta_khz: point.offset_khz,
                    editable: point.editable,
                })
                .collect(),
        )
    }

    /// What the curve is called now ([`curve_name`]); `None` when an offset
    /// in force could not be read. `step_khz` is the control's step. Pure.
    pub fn name(&self, step_khz: i64) -> Option<VfShape> {
        let in_force = self.offsets?;
        Some(curve_name(&self.curve(step_khz), &in_force, self.applied.as_ref()))
    }
}

#[cfg(test)]
#[path = "vf_tests.rs"]
mod tests;

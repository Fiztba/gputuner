//! The record behind the history page ("The history page" in
//! `docs/ARCHITECTURE.md`): the samples of a GPU, put together into points
//! of one length each. Pure.
//!
//! [`Trend`] keeps two series: a point a second over the last thirty minutes,
//! and one for every ten seconds over the last four hours. A point stands
//! for the samples whose stamps fall into it. One in which the GPU was not
//! asked, or gave nothing, is not made, so that a gap is seen as one.

use serde::{Deserialize, Serialize};

use crate::limiter::{LimiterReason, LimiterReasons};
use crate::ring::RingBuffer;
use crate::telemetry::TelemetrySample;

/// What holds a GPU back, in the words for people. Several of the vendor's
/// reasons can stand behind one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldBy {
    /// It is as hot as it may get.
    Temperature,
    /// The power supply asked it to slow down.
    PowerSupply,
    /// It draws what it may draw.
    Power,
    /// A limit of the board.
    BoardLimit,
    /// It runs as fast as its voltage allows.
    Voltage,
    /// Its clocks are locked.
    LockedClocks,
    /// Anything else that lowers its clocks while it works.
    Other,
}

impl HeldBy {
    /// Every one, the ones that matter most first.
    pub const ALL: [HeldBy; 7] = [
        HeldBy::Temperature,
        HeldBy::PowerSupply,
        HeldBy::Power,
        HeldBy::BoardLimit,
        HeldBy::Voltage,
        HeldBy::LockedClocks,
        HeldBy::Other,
    ];

    /// One word or two for people.
    pub const fn word(self) -> &'static str {
        match self {
            HeldBy::Temperature => "Temperature",
            HeldBy::PowerSupply => "Power supply",
            HeldBy::Power => "Power",
            HeldBy::BoardLimit => "Board limit",
            HeldBy::Voltage => "Voltage",
            HeldBy::LockedClocks => "Locked clocks",
            HeldBy::Other => "Other",
        }
    }

    /// What a vendor's reason comes to; `None` for the two that say that
    /// nothing holds the GPU back.
    pub const fn of(reason: LimiterReason) -> Option<HeldBy> {
        Some(match reason {
            LimiterReason::None | LimiterReason::Idle => return None,
            LimiterReason::Thermal | LimiterReason::ThermalHardware => HeldBy::Temperature,
            LimiterReason::PowerBrake => HeldBy::PowerSupply,
            LimiterReason::Power => HeldBy::Power,
            LimiterReason::BoardLimit => HeldBy::BoardLimit,
            LimiterReason::VoltageReliability => HeldBy::Voltage,
            LimiterReason::LockedClocks => HeldBy::LockedClocks,
            LimiterReason::Sync | LimiterReason::DisplayClock | LimiterReason::Other => HeldBy::Other,
        })
    }

    /// Whether it applies where the vendor gives `reasons`.
    pub fn applies(self, reasons: &LimiterReasons) -> bool {
        reasons.reasons().iter().any(|reason| HeldBy::of(*reason) == Some(self))
    }
}

/// From how much use on a GPU counts as in use, in percent. Below it a
/// desktop draws its windows, and what then limits the clocks says nothing.
pub const IN_USE_PERCENT: u32 = 10;

/// Whether what holds the GPU back counts in this sample: the vendor gives
/// reasons, and the GPU is in use.
fn counts(sample: &TelemetrySample) -> Option<&LimiterReasons> {
    let limiter = sample.limiter.as_ref()?;
    let busy = sample.gpu_util_percent.is_none_or(|percent| percent >= IN_USE_PERCENT);
    (busy && !limiter.contains(LimiterReason::Idle)).then_some(limiter)
}

/// One reading over a point: its average, rounded, and its highest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// The average of the samples that had it.
    pub avg: i32,
    /// The highest of them.
    pub max: i32,
}

/// The samples of one stretch of time, put together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrendPoint {
    /// When the stretch begins: milliseconds since the Unix epoch.
    pub from_ms: u64,
    /// Core temperature, in milli-degrees C.
    pub core_temp_mc: Option<Reading>,
    /// Power drawn, in milliwatts.
    pub power_mw: Option<Reading>,
    /// Core clock, in kilohertz.
    pub core_clock_khz: Option<Reading>,
    /// Use of the GPU, in percent.
    pub gpu_util_percent: Option<Reading>,
    /// The fastest fan, in revolutions a minute.
    pub fan_rpm: Option<Reading>,
    /// The fastest fan, in percent.
    pub fan_percent: Option<Reading>,
    /// The temperature limit in force at its end, in milli-degrees C.
    pub temp_limit_mc: Option<i32>,
    /// The power limit in force at its end, in milliwatts.
    pub power_limit_mw: Option<i32>,
    /// In how many samples the GPU was in use and gave its reasons.
    pub used: u32,
    /// In how many of those each of [`HeldBy::ALL`] applied, in that order.
    pub held: [u32; HeldBy::ALL.len()],
}

/// Adds up one reading.
#[derive(Debug, Clone, Copy, Default)]
struct Sum {
    total: i64,
    count: i64,
    max: Option<i32>,
}

impl Sum {
    fn add(&mut self, value: Option<i32>) {
        let Some(value) = value else { return };
        self.total += i64::from(value);
        self.count += 1;
        self.max = Some(self.max.map_or(value, |max| max.max(value)));
    }

    fn reading(&self) -> Option<Reading> {
        let max = self.max?;
        // Half of the count, with the total's sign, rounds to the nearest.
        let half = if self.total < 0 { -self.count / 2 } else { self.count / 2 };
        // An average lies between values that fit.
        let avg = i32::try_from((self.total + half) / self.count).unwrap_or(max);
        Some(Reading { avg, max })
    }
}

/// A vendor's unsigned reading. Nothing a GPU gives comes near the limit.
fn whole(value: Option<u32>) -> Option<i32> {
    value.map(|value| i32::try_from(value).unwrap_or(i32::MAX))
}

/// The stretch that is being filled.
#[derive(Debug, Clone, Copy)]
struct Open {
    point: TrendPoint,
    temp: Sum,
    power: Sum,
    clock: Sum,
    util: Sum,
    rpm: Sum,
    percent: Sum,
}

impl Open {
    fn new(from_ms: u64) -> Self {
        let point = TrendPoint { from_ms, ..TrendPoint::default() };
        let sum = Sum::default();
        Self { point, temp: sum, power: sum, clock: sum, util: sum, rpm: sum, percent: sum }
    }

    fn add(&mut self, sample: &TelemetrySample) {
        self.temp.add(sample.core_temp_mc);
        self.power.add(whole(sample.power_mw));
        self.clock.add(whole(sample.core_clock_khz));
        self.util.add(whole(sample.gpu_util_percent));
        self.rpm.add(whole(sample.fans.iter().filter_map(|fan| fan.speed_rpm).max()));
        self.percent.add(whole(sample.fans.iter().filter_map(|fan| fan.duty_percent).max()));
        self.point.temp_limit_mc = sample.temp_limit_mc.or(self.point.temp_limit_mc);
        self.point.power_limit_mw = whole(sample.power_limit_mw).or(self.point.power_limit_mw);
        if let Some(reasons) = counts(sample) {
            self.point.used += 1;
            for (count, held) in self.point.held.iter_mut().zip(HeldBy::ALL) {
                *count += u32::from(held.applies(reasons));
            }
        }
    }

    /// The point; `None` when no sample gave any reading.
    fn close(&self) -> Option<TrendPoint> {
        let point = TrendPoint {
            core_temp_mc: self.temp.reading(),
            power_mw: self.power.reading(),
            core_clock_khz: self.clock.reading(),
            gpu_util_percent: self.util.reading(),
            fan_rpm: self.rpm.reading(),
            fan_percent: self.percent.reading(),
            ..self.point
        };
        let any = [
            point.core_temp_mc,
            point.power_mw,
            point.core_clock_khz,
            point.gpu_util_percent,
            point.fan_rpm,
            point.fan_percent,
        ];
        any.iter().any(Option::is_some).then_some(point)
    }
}

/// How long the points of a series are, and how far back it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendSpan {
    /// The last thirty minutes, a point a second.
    Recent,
    /// The last four hours, a point for every ten seconds.
    Long,
}

impl TrendSpan {
    /// Both.
    pub const ALL: [TrendSpan; 2] = [TrendSpan::Recent, TrendSpan::Long];

    /// The length of a point, in milliseconds.
    pub const fn step_ms(self) -> u64 {
        match self {
            TrendSpan::Recent => 1_000,
            TrendSpan::Long => 10_000,
        }
    }

    /// How far back it goes, in milliseconds.
    pub const fn window_ms(self) -> u64 {
        match self {
            TrendSpan::Recent => 30 * 60 * 1_000,
            TrendSpan::Long => 4 * 60 * 60 * 1_000,
        }
    }

    /// The most points it holds.
    pub const fn points(self) -> usize {
        (self.window_ms() / self.step_ms()) as usize
    }
}

#[derive(Debug, Clone)]
struct Series {
    span: TrendSpan,
    /// `None` only if a span held no point at all.
    points: Option<RingBuffer<TrendPoint>>,
    open: Option<Open>,
}

impl Series {
    fn new(span: TrendSpan) -> Self {
        Self { span, points: RingBuffer::with_capacity(span.points()), open: None }
    }

    fn saw(&mut self, sample: &TelemetrySample) {
        let from_ms = sample.timestamp_ms - sample.timestamp_ms % self.span.step_ms();
        // Stamps never go backwards, so another beginning is a later one.
        if self.open.is_some_and(|open| open.point.from_ms != from_ms) {
            let done = self.open.take().and_then(|open| open.close());
            if let (Some(points), Some(done)) = (&mut self.points, done) {
                points.push(done);
            }
        }
        self.open.get_or_insert_with(|| Open::new(from_ms)).add(sample);
    }
}

/// The record of one GPU.
#[derive(Debug, Clone)]
pub struct Trend {
    series: [Series; 2],
    /// The stamp of the newest sample, whether it held readings or not.
    seen_ms: Option<u64>,
}

impl Default for Trend {
    fn default() -> Self {
        Self { series: TrendSpan::ALL.map(Series::new), seen_ms: None }
    }
}

impl Trend {
    /// Takes the GPU's next sample.
    pub fn saw(&mut self, sample: &TelemetrySample) {
        self.seen_ms = Some(sample.timestamp_ms);
        for series in &mut self.series {
            series.saw(sample);
        }
    }

    /// The stamp of the newest sample.
    pub fn seen_ms(&self) -> Option<u64> {
        self.seen_ms
    }

    /// The finished points of `span` that begin after `since_ms` (all when
    /// `None`), oldest first. The stretch that is still being filled is not
    /// among them, so a point never changes once it was given.
    pub fn points(&self, span: TrendSpan, since_ms: Option<u64>) -> Vec<TrendPoint> {
        let oldest = self.seen_ms.unwrap_or(0).saturating_sub(span.window_ms());
        let wanted = |point: &&TrendPoint| {
            point.from_ms >= oldest && since_ms.is_none_or(|since| point.from_ms > since)
        };
        self.series
            .iter()
            .filter(|series| series.span == span)
            .filter_map(|series| series.points.as_ref())
            .flat_map(|points| points.iter().filter(wanted))
            .copied()
            .collect()
    }
}

#[cfg(test)]
#[path = "trend_tests.rs"]
mod tests;

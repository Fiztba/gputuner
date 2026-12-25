//! The method behind the history page ("The history page" in
//! `docs/ARCHITECTURE.md`): a GPU's readings over the last thirty minutes or
//! four hours, as points. Columns, one list for each reading, so that the
//! whole of it fits one message.

use gt_core::{GpuId, HeldBy, Reading, TrendPoint, TrendSpan};
use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

method_spec!(/** `get_trend`. */ GetTrend, "get_trend", GetTrendParams, GetTrendResult);

/// Parameters of `get_trend`. Open to every client; it wakes no GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTrendParams {
    /// The GPU.
    pub gpu: GpuId,
    /// How far back, and with it how long a point is.
    pub span: TrendSpan,
    /// Only points that begin after this: the last `from_ms` the client has.
    /// `null` means all.
    #[serde(default)]
    pub since_ms: Option<u64>,
}

/// One reading, point by point. `null` where a point does not have it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrendColumn {
    /// The averages.
    pub avg: Vec<Option<i32>>,
    /// The highest values.
    pub max: Vec<Option<i32>>,
}

impl TrendColumn {
    fn of(points: &[TrendPoint], reading: impl Fn(&TrendPoint) -> Option<Reading>) -> Self {
        let (avg, max) = points
            .iter()
            .map(reading)
            .map(|one| (one.map(|one| one.avg), one.map(|one| one.max)))
            .unzip();
        Self { avg, max }
    }
}

/// How often one thing held the GPU back, point by point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrendHeld {
    /// What.
    pub by: HeldBy,
    /// In how many of the point's `used` samples.
    pub samples: Vec<u32>,
}

/// Result of `get_trend`. Every list has one entry for each point, oldest
/// first. A stretch in which the GPU gave nothing has no point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTrendResult {
    /// The GPU.
    pub gpu: GpuId,
    /// The length of a point, in milliseconds.
    pub step_ms: u64,
    /// The stamp of the newest sample, of which there need be no point yet;
    /// `null` before the first.
    pub until_ms: Option<u64>,
    /// When each point begins: milliseconds since the Unix epoch.
    pub from_ms: Vec<u64>,
    /// Core temperature, in milli-degrees C.
    pub core_temp_mc: TrendColumn,
    /// Power drawn, in milliwatts.
    pub power_mw: TrendColumn,
    /// Core clock, in kilohertz.
    pub core_clock_khz: TrendColumn,
    /// Use of the GPU, in percent.
    pub gpu_util_percent: TrendColumn,
    /// The fastest fan, in revolutions a minute.
    pub fan_rpm: TrendColumn,
    /// The fastest fan, in percent.
    pub fan_percent: TrendColumn,
    /// The temperature limit in force, in milli-degrees C.
    pub temp_limit_mc: Vec<Option<i32>>,
    /// The power limit in force, in milliwatts.
    pub power_limit_mw: Vec<Option<i32>>,
    /// In how many samples the GPU was in use and gave its reasons.
    pub used: Vec<u32>,
    /// What held it back, only what did in one of the points at least.
    pub held_by: Vec<TrendHeld>,
}

impl GetTrendResult {
    /// The answer that holds `points`.
    pub fn of(gpu: GpuId, span: TrendSpan, points: &[TrendPoint], until_ms: Option<u64>) -> Self {
        let held_by = HeldBy::ALL
            .into_iter()
            .enumerate()
            .map(|(at, by)| TrendHeld { by, samples: points.iter().map(|p| p.held[at]).collect() })
            .filter(|held| held.samples.iter().any(|samples| *samples > 0))
            .collect();
        Self {
            gpu,
            step_ms: span.step_ms(),
            until_ms,
            from_ms: points.iter().map(|p| p.from_ms).collect(),
            core_temp_mc: TrendColumn::of(points, |p| p.core_temp_mc),
            power_mw: TrendColumn::of(points, |p| p.power_mw),
            core_clock_khz: TrendColumn::of(points, |p| p.core_clock_khz),
            gpu_util_percent: TrendColumn::of(points, |p| p.gpu_util_percent),
            fan_rpm: TrendColumn::of(points, |p| p.fan_rpm),
            fan_percent: TrendColumn::of(points, |p| p.fan_percent),
            temp_limit_mc: points.iter().map(|p| p.temp_limit_mc).collect(),
            power_limit_mw: points.iter().map(|p| p.power_limit_mw).collect(),
            used: points.iter().map(|p| p.used).collect(),
            held_by,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point with the widest numbers that can be true.
    fn widest(from_ms: u64) -> TrendPoint {
        let reading = |value| Some(Reading { avg: value, max: value });
        TrendPoint {
            from_ms,
            core_temp_mc: reading(100_000),
            power_mw: reading(1_000_000),
            core_clock_khz: reading(4_000_000),
            gpu_util_percent: reading(100),
            fan_rpm: reading(10_000),
            fan_percent: reading(100),
            temp_limit_mc: Some(100_000),
            power_limit_mw: Some(1_000_000),
            used: 40,
            held: [40; HeldBy::ALL.len()],
        }
    }

    #[test]
    fn the_whole_of_either_span_fits_one_message() {
        for span in TrendSpan::ALL {
            let points: Vec<TrendPoint> =
                (0..span.points() as u64).map(|n| widest(1_800_000_000_000 + n * 10_000)).collect();
            let answer = GetTrendResult::of(GpuId::new("g0"), span, &points, Some(1));
            let size = serde_json::to_vec(&answer).unwrap().len();
            assert!(size < crate::MAX_FRAME_LEN / 3, "{span:?}: {size}");
        }
    }

    #[test]
    fn only_what_held_the_gpu_back_is_listed() {
        let mut points = [widest(1_000), TrendPoint { from_ms: 2_000, ..TrendPoint::default() }];
        points[0].held = [0, 0, 3, 0, 1, 0, 0];
        let answer = GetTrendResult::of(GpuId::new("g0"), TrendSpan::Recent, &points, Some(2_500));
        let held: Vec<(HeldBy, &[u32])> =
            answer.held_by.iter().map(|held| (held.by, held.samples.as_slice())).collect();
        assert_eq!(held, [(HeldBy::Power, &[3, 0][..]), (HeldBy::Voltage, &[1, 0][..])]);
        assert_eq!(answer.power_mw.avg, [Some(1_000_000), None]);
        assert_eq!((answer.step_ms, answer.from_ms), (1_000, vec![1_000, 2_000]));
    }
}

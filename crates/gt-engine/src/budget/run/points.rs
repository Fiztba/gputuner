//! The curve's calibration, pass by pass ("The clamp, second design: a
//! standing cap", "The curve's calibration"): the cap stands at the floor
//! before the load starts; the first point is measured for
//! [`CURVE_FIRST_POINT_SECONDS`], each later one, [`CURVE_STEP_MHZ`] higher,
//! for [`CURVE_POINT_SECONDS`]; a point's figure is the median of the
//! readings of its last [`CURVE_COUNTED_SECONDS`], counted only from passes
//! after its cap was really set.
//!
//! It ends well when two points in a row are less than the band above the
//! point before them (the last of them is the curve's end); when the
//! package's draw and the GPUs' together come within [`CURVE_HEADROOM_MW`]
//! of the allowance on any reading (the curve ends at the point before); or
//! after [`CURVE_MOST_POINTS`]. It ends at once when a GPU's draw rises
//! above its highest limit divided by [`CURVE_GPU_IDLE_DIVISOR`]. In both of
//! the last cases the cap goes back to the floor before the load stops.

use gt_core::budget::{
    cpu_minimum_result, median, watts_text, CpuMinimum, CurvePoint, CLAMP_BAND_MW,
    CURVE_COUNTED_SECONDS, CURVE_FIRST_POINT_SECONDS, CURVE_GPU_IDLE_DIVISOR, CURVE_HEADROOM_MW,
    CURVE_POINT_SECONDS, CURVE_STEP_MHZ,
};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::{ms, to_mw, EndReason, Measured, Reading, Run, Step, CURVE_MOST_POINTS};

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// Why the curve ended where it does, in the words of its sentence.
const NO_LONGER_BINDS: &str = "two points in a row rose by less than the band, so the cap no longer binds there";
const MOST_POINTS: &str = "it reached thirty points";

impl Run {
    /// One pass of the curve: the GPUs' idle bound, the headroom, the
    /// readings of the point under way, and its end.
    pub(super) fn curve_pass(&mut self, now_ms: u64, reading: &Reading) -> Step {
        if let Some(what) = self.gpu_awake(reading) {
            self.floor_first = true;
            return Step::End(EndReason::GpuWoke(what));
        }
        if let (Some(allowance), Some(cpu)) = (self.allowance_mw, reading.cpu_mw) {
            let pair = cpu.saturating_add(reading.gpus_mw);
            if pair.saturating_add(CURVE_HEADROOM_MW) >= allowance {
                self.floor_first = true;
                let how = format!(
                    "the CPU package and the GPUs drew {} W together at {} MHz, within {} W of \
                     the allowance of {} W, so the curve ends at the point before",
                    w(pair),
                    self.cap_mhz,
                    w(CURVE_HEADROOM_MW),
                    w(allowance)
                );
                return Step::Done(self.judge_curve(now_ms, &how));
            }
        }
        if !self.cap_set {
            return Step::Go;
        }
        if let Some(mw) = reading.cpu_mw {
            self.readings.push((now_ms, i64::from(mw), reading.busy_permille));
        }
        let seconds = if self.points.is_empty() { CURVE_FIRST_POINT_SECONDS } else { CURVE_POINT_SECONDS };
        if now_ms.saturating_sub(self.point_from_ms) < ms(seconds) {
            return Step::Go;
        }
        // The point is over: the readings of its last seconds count.
        let from = now_ms.saturating_sub(ms(CURVE_COUNTED_SECONDS));
        let counted: Vec<(i64, Option<u32>)> =
            self.readings.iter().filter(|(at, _, _)| *at > from).map(|(_, mw, busy)| (*mw, *busy)).collect();
        let figures: Vec<i64> = counted.iter().map(|(mw, _)| *mw).collect();
        // With no reading in its last seconds the point goes on; a draw
        // missing for ten seconds ends the run.
        let Some(figure) = median(&figures) else { return Step::Go };
        for (_, busy) in counted {
            self.count_busy(busy);
        }
        self.points.push(CurvePoint { cap_mhz: self.cap_mhz, mw: to_mw(figure) });
        if self.no_longer_binds() {
            return Step::Done(self.judge_curve(now_ms, NO_LONGER_BINDS));
        }
        if self.points.len() >= CURVE_MOST_POINTS {
            return Step::Done(self.judge_curve(now_ms, MOST_POINTS));
        }
        self.cap_mhz += CURVE_STEP_MHZ;
        self.cap_set = false;
        self.readings.clear();
        Step::SetCap(self.cap_mhz)
    }

    /// The first GPU whose draw is above its idle bound, in words.
    fn gpu_awake(&self, reading: &Reading) -> Option<String> {
        self.limits.iter().find_map(|(gpu, limit)| {
            let bound = limit / CURVE_GPU_IDLE_DIVISOR;
            let draw = reading.gpu_draws.iter().find(|(id, _)| id == gpu).and_then(|(_, draw)| *draw)?;
            (draw > bound).then(|| {
                format!(
                    "GPU {gpu} drew {} W, more than {} W, a third of its highest limit of {} W",
                    w(draw),
                    w(bound),
                    w(*limit)
                )
            })
        })
    }

    /// Whether the last two points each rose by less than the band above the
    /// point before them.
    fn no_longer_binds(&self) -> bool {
        let n = self.points.len();
        n >= 3
            && (n - 2..n).all(|i| self.points[i].mw < self.points[i - 1].mw.saturating_add(CLAMP_BAND_MW))
    }

    /// What the points measured come to at `now_ms`, with `how` it ended:
    /// the curve and its CPU minimum, or why nothing is stored.
    pub(super) fn judge_curve(&self, now_ms: u64, how: &str) -> Result<Measured, String> {
        if let Some(weak) = self.weak_load() {
            return Err(weak);
        }
        let points = &self.points;
        if points.len() < 3 {
            return Err(format!(
                "{how}, and the curve has {} point(s); at least three are needed",
                points.len()
            ));
        }
        if let Some(pair) = points.windows(2).find(|pair| pair[1].mw.saturating_add(CLAMP_BAND_MW) < pair[0].mw) {
            return Err(format!(
                "the draw fell from {} W at {} MHz to {} W at {} MHz, by more than the band of {} \
                 W, so the curve does not hold together",
                w(pair[0].mw),
                pair[0].cap_mhz,
                w(pair[1].mw),
                pair[1].cap_mhz,
                w(CLAMP_BAND_MW)
            ));
        }
        let first = points[0];
        let highest = points.iter().map(|point| point.mw).max().unwrap_or(first.mw);
        let mw = cpu_minimum_result(first.mw, highest).map_err(|e| e.to_string())?;
        let minimum = CpuMinimum { mw, at_unix_s: now_ms / 1_000, cap_mhz: CPU_CAP_FLOOR_MHZ, uncapped_mw: highest };
        Ok(Measured::Curve { curve: points.clone(), minimum, how: how.to_owned() })
    }
}

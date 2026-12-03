//! The curve's calibration, pass by pass ("The clamp, second design: a
//! standing cap", "The curve's calibration"): the cap stands at the floor
//! before the load starts; the first point is measured for
//! [`CURVE_FIRST_POINT_SECONDS`], each later one, [`CURVE_STEP_MHZ`] higher,
//! for [`CURVE_POINT_SECONDS`]; a point's figure is the median of the
//! readings of its last [`CURVE_COUNTED_SECONDS`], counted only from passes
//! after its cap was really set, and only once they are at least
//! [`CURVE_MIN_READINGS`].
//!
//! It ends well when two points in a row each rose by less than a rise
//! ([`curve_rise_mw`] of the highest draw measured so far) above the point
//! before them (the last of them is the curve's end); when the package's
//! draw and the GPUs' together come within the headroom
//! ([`gt_core::budget::curve_headroom_mw`] of the total draw limit in use)
//! of the allowance on any reading (the curve ends at the point before);
//! after [`CURVE_MOST_POINTS`]; or when the power plan's own maximum
//! processor frequency refuses the raise to the next point (the curve ends
//! at the last point, which the plan's cap does not reach below:
//! [`Run::plan_cap_binds`]). It ends at once when a GPU's draw rises
//! above its highest limit divided by [`CURVE_GPU_IDLE_DIVISOR`]. In both of
//! the last cases the cap goes back to the floor before the load stops. A
//! curve does not hold together where the draw falls between two
//! neighbours by more than a rise of the curve's highest draw.

use gt_core::budget::{
    cpu_minimum_result, curve_flaw, curve_rise_mw, median, watts_text, CpuMinimum, CurvePoint,
    CURVE_COUNTED_SECONDS, CURVE_FIRST_POINT_SECONDS, CURVE_GPU_IDLE_DIVISOR, CURVE_POINT_SECONDS,
    CURVE_RISE_PER_10000, CURVE_STEP_MHZ,
};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::{ms, to_mw, EndReason, Measured, Reading, Run, Step, CURVE_MIN_READINGS, CURVE_MOST_POINTS};

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// A share in ten-thousandths as a percentage: "5 %", "2.5 %".
fn percent_text(per_10000: u32) -> String {
    let tenths = per_10000 / 10;
    if tenths % 10 == 0 {
        format!("{} %", tenths / 10)
    } else {
        format!("{}.{} %", tenths / 10, tenths % 10)
    }
}

/// What counts as a rise, in words, with what `highest_mw` is: "7.5 W (5 %
/// of 149.3 W, the curve's highest draw)".
fn rise_words(highest_mw: u32, what: &str) -> String {
    format!(
        "{} W ({} of {} W, {what})",
        w(curve_rise_mw(highest_mw)),
        percent_text(CURVE_RISE_PER_10000),
        w(highest_mw)
    )
}

/// Why the curve ended where it does, in the words of its sentence.
fn no_longer_binds(highest_mw: u32) -> String {
    format!(
        "two points in a row each rose by less than {}, so the cap no longer binds there",
        rise_words(highest_mw, "the highest draw measured so far")
    )
}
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
            if pair.saturating_add(self.headroom_mw) >= allowance {
                self.floor_first = true;
                let how = format!(
                    "the CPU package and the GPUs drew {} W together at {} MHz, within {} W of \
                     the allowance of {} W, so the curve ends at the point before",
                    w(pair),
                    self.cap_mhz,
                    w(self.headroom_mw),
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
        // With fewer readings in its last seconds than they hold at a
        // reading a second, the point goes on; a draw missing for ten
        // seconds ends the run.
        if counted.len() < CURVE_MIN_READINGS {
            return Step::Go;
        }
        let figures: Vec<i64> = counted.iter().map(|(mw, _)| *mw).collect();
        let Some(figure) = median(&figures) else { return Step::Go };
        for (_, busy) in counted {
            self.count_busy(busy);
        }
        self.points.push(CurvePoint { cap_mhz: self.cap_mhz, mw: to_mw(figure) });
        if let Some(highest) = self.no_longer_binds() {
            return Step::Done(self.judge_curve(now_ms, &no_longer_binds(highest)));
        }
        if self.points.len() >= CURVE_MOST_POINTS {
            return Step::Done(self.judge_curve(now_ms, MOST_POINTS));
        }
        self.cap_mhz += CURVE_STEP_MHZ;
        self.cap_set = false;
        self.readings.clear();
        Step::SetCap(self.cap_mhz)
    }

    /// The raise to the next point, `asked` MHz, was refused before anything
    /// was written because the power plan already holds a cap of `plan_mhz`
    /// on mains, below it: above that the plan's own cap binds, not the
    /// calibration's, so the curve ends at its last point, judged as any
    /// curve is at `now_ms` (three points at least, and the rest). `None`
    /// when the plan's cap is below the last point measured (the plan
    /// changed under the run): those points are not the plan's to explain,
    /// and the run ends as a cap that could not be set.
    pub fn plan_cap_binds(&mut self, now_ms: u64, asked: u32, plan_mhz: u32) -> Option<Step> {
        let last = self.points.last().copied()?;
        if plan_mhz < last.cap_mhz {
            return None;
        }
        // The cap the run holds is the last point's, as written.
        self.cap_mhz = last.cap_mhz;
        self.cap_set = true;
        let how = format!(
            "the power plan's own maximum processor frequency, {plan_mhz} MHz, is below the next \
             point's {asked} MHz: above it the plan's cap binds, not the calibration's, so the \
             curve ends at {} MHz",
            last.cap_mhz
        );
        Some(Step::Done(self.judge_curve(now_ms, &how)))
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

    /// Whether the last two points each rose by less than a rise
    /// ([`curve_rise_mw`] of the highest draw measured so far) above the
    /// point before them: `Some` with that highest draw.
    fn no_longer_binds(&self) -> Option<u32> {
        let n = self.points.len();
        let highest = self.points.iter().map(|point| point.mw).max()?;
        let rise = curve_rise_mw(highest);
        (n >= 3 && (n - 2..n).all(|i| self.points[i].mw < self.points[i - 1].mw.saturating_add(rise)))
            .then_some(highest)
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
        // A curve the numbers' file would refuse when it is read next is
        // not stored: a meter's glitch must not make the file unusable.
        if let Some(flaw) = curve_flaw(points, "the curve") {
            return Err(format!("{how}, but {flaw}, so it cannot be right"));
        }
        let first = points[0];
        let highest = points.iter().map(|point| point.mw).max().unwrap_or(first.mw);
        let rise = curve_rise_mw(highest);
        if let Some(pair) = points.windows(2).find(|pair| pair[1].mw.saturating_add(rise) < pair[0].mw) {
            return Err(format!(
                "the draw fell from {} W at {} MHz to {} W at {} MHz, by more than {}, so the curve \
                 does not hold together",
                w(pair[0].mw),
                pair[0].cap_mhz,
                w(pair[1].mw),
                pair[1].cap_mhz,
                rise_words(highest, "the curve's highest draw")
            ));
        }
        let mw = cpu_minimum_result(first.mw, highest).map_err(|e| e.to_string())?;
        let minimum = CpuMinimum { mw, at_unix_s: self.unix_s_at(now_ms), cap_mhz: CPU_CAP_FLOOR_MHZ, uncapped_mw: highest };
        Ok(Measured::Curve { curve: points.clone(), minimum, how: how.to_owned() })
    }
}

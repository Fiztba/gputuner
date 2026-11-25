//! The governor's moves and its bookkeeping: what it does when the cap it
//! holds is not the control's, when a reading is missing, how it lowers and
//! raises the cap, how it judges what a move bought, and its status.

use gt_core::budget::{
    watts_text, ClampStatus, CLAMP_BAND_MW, CLAMP_MISSING_SECONDS, CLAMP_OVER_SECONDS,
    CLAMP_UNDER_SECONDS,
};
use gt_core::cpu_cap::{CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};

use super::{
    down_to_step, leave, steps_for, Action, Decision, Governor, Kind, Reading, Slope,
    FIGHT_WINDOW_MS, MOST_STEPS, QUIET_MIN_MW, SLOPE_MIN_MW,
};

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

impl Governor {
    /// One look without a reading, for when the sampler's passes stop
    /// coming: after [`CLAMP_MISSING_SECONDS`] without a complete reading on
    /// mains the governor lets go.
    pub fn tick(&mut self, now_ms: u64, held_mhz: Option<u32>) -> Decision {
        self.pending = None;
        if self.let_go.is_some() || self.stopped.is_some() {
            return leave(Vec::new());
        }
        if self.state.status == ClampStatus::OnBattery || self.state.status == ClampStatus::Unavailable {
            return leave(Vec::new());
        }
        let since = self.last_complete_ms.or(self.first_ms).unwrap_or(now_ms);
        if now_ms.saturating_sub(since) < u64::from(CLAMP_MISSING_SECONDS) * 1_000 {
            return leave(Vec::new());
        }
        let r = Reading {
            now_ms,
            on_ac: None,
            cpu_mw: None,
            gpus: Vec::new(),
            allowance_mw: Err(String::new()),
            held_mhz,
            highest_mhz: None,
            start_mhz: None,
        };
        let why = format!(
            "no reading has come for {CLAMP_MISSING_SECONDS} s, and the clamp does not steer \
             without one"
        );
        self.let_go_for(&r, Vec::new(), why)
    }


    /// The cap the control holds for the budget is not the one the governor
    /// holds: one taken over is steered on from; one lost to somebody else
    /// makes the governor start again from no cap.
    pub(super) fn reconcile(&mut self, r: &Reading, lines: &mut Vec<String>) {
        if self.cap == r.held_mhz {
            return;
        }
        let Some(mine) = self.cap else {
            // A cap the budget holds already, set in this run by an engine
            // that this one replaces: steered on from.
            self.reset();
            self.cap = r.held_mhz;
            self.answered = true;
            if let Some(held) = r.held_mhz {
                lines.push(format!("the budget holds a cap of {held} MHz already and steers on from it"));
            }
            return;
        };
        let what = match r.held_mhz {
            None => "is no longer in the power plan".to_owned(),
            Some(other) => format!("reads as {other} MHz"),
        };
        let why = format!(
            "the cap of {mine} MHz the budget set {what}: somebody else changed the processor's \
             maximum frequency"
        );
        self.reset();
        self.cap = r.held_mhz;
        match self.interfered(r.now_ms, &why) {
            Some(stop) => lines.push(format!("the clamp lets go: {stop}")),
            None => lines.push(format!("{why}; the clamp starts again from no cap at its next judgement")),
        }
    }

    /// Notes a cap lost or a move failed; `Some` with the reason when it is
    /// the second within [`FIGHT_WINDOW_MS`], and the governor stops.
    pub(super) fn interfered(&mut self, now_ms: u64, why: &str) -> Option<String> {
        let recent = self.interfered_at_ms.is_some_and(|at| now_ms.saturating_sub(at) < FIGHT_WINDOW_MS);
        if !recent {
            self.interfered_at_ms = Some(now_ms);
            return None;
        }
        let stop = format!(
            "{why}, the second time within {} minutes: the budget stops steering rather than fight \
             over the setting; switch the budget off and on again to steer again",
            FIGHT_WINDOW_MS / 60_000
        );
        self.stopped = Some(stop.clone());
        self.set_status(ClampStatus::LetGo, Some(stop.clone()));
        Some(stop)
    }

    /// A reading that lacks `what`: nothing changes until it has been
    /// missing for [`CLAMP_MISSING_SECONDS`]; then the governor lets go.
    pub(super) fn missing(&mut self, r: &Reading, lines: Vec<String>, what: &str) -> Decision {
        if self.let_go.is_some() {
            return leave(lines);
        }
        let since = self.last_complete_ms.or(self.first_ms).unwrap_or(r.now_ms);
        if r.now_ms.saturating_sub(since) < u64::from(CLAMP_MISSING_SECONDS) * 1_000 {
            return leave(lines);
        }
        let why = format!(
            "{what} has not been read for {CLAMP_MISSING_SECONDS} s, and the clamp does not steer \
             without it"
        );
        self.let_go_for(r, lines, why)
    }

    pub(super) fn let_go_for(&mut self, r: &Reading, mut lines: Vec<String>, why: String) -> Decision {
        self.clear_counts();
        self.forget_last();
        self.set_status(ClampStatus::LetGo, Some(why.clone()));
        self.let_go = Some(why.clone());
        lines.push(format!("the clamp lets go: {why}"));
        self.away_if_held(r, lines, 0)
    }

    /// Takes the cap away when the governor or the control holds one, at
    /// most once a minute after a failure; otherwise nothing.
    pub(super) fn away_if_held(&mut self, r: &Reading, lines: Vec<String>, avg_cpu: u32) -> Decision {
        let held = self.cap.is_some() || r.held_mhz.is_some();
        if held && r.now_ms >= self.retry_after_ms {
            return self.ask(Action::TakeAway, avg_cpu, lines);
        }
        leave(lines)
    }

    /// Lowers the cap: the search's first move from no cap, its next moves
    /// [`MOST_STEPS`] steps at a time until the draw answers, and then moves
    /// sized from the watts per megahertz the move before bought.
    pub(super) fn lower(&mut self, r: &Reading, mut lines: Vec<String>, cpu: u32, gpus: u32, allowance: u32) -> Decision {
        let total = cpu.saturating_add(gpus);
        let (to, how) = match self.cap {
            None => {
                let Some(start) = r.start_mhz else {
                    let why = "Windows does not report the processor's nominal frequency, so the \
                               clamp has no frequency to start from"
                        .to_owned();
                    self.set_status(ClampStatus::Unavailable, Some(why));
                    return leave(lines);
                };
                let start = r.highest_mhz.map_or(start, |highest| down_to_step(start.min(highest)));
                (start.max(CPU_CAP_FLOOR_MHZ), "the first move of the search, from no cap".to_owned())
            }
            Some(cap) if !self.answered => {
                let to = cap.saturating_sub(MOST_STEPS * CPU_CAP_STEP_MHZ).max(CPU_CAP_FLOOR_MHZ);
                (to, format!("the draw has not answered the cap yet, so the search comes down {} MHz", cap - to))
            }
            Some(cap) => {
                let target = allowance.saturating_sub(CLAMP_BAND_MW / 2);
                let excess = total.saturating_sub(target);
                let (steps, how) = match self.slope {
                    Some(slope) => (
                        steps_for(excess, slope),
                        format!(
                            "the move before bought {} W for {} MHz, so {} W comes off with about {} MHz",
                            w(slope.mw),
                            slope.mhz,
                            w(excess),
                            u64::from(excess) * u64::from(slope.mhz) / u64::from(slope.mw.max(1))
                        ),
                    ),
                    None => (MOST_STEPS, "no move has yet shown what a megahertz buys".to_owned()),
                };
                let to = cap.saturating_sub(steps * CPU_CAP_STEP_MHZ).max(CPU_CAP_FLOOR_MHZ);
                (to, how)
            }
        };
        let from = self.cap.map_or("no cap".to_owned(), |cap| format!("{cap} MHz"));
        lines.push(format!(
            "the draw is over the allowance of {} W by {} W for {CLAMP_OVER_SECONDS} s (CPU package \
             {} W, GPUs {} W): the cap goes from {from} to {to} MHz; {how}",
            w(allowance),
            w(total - allowance),
            w(cpu),
            w(gpus)
        ));
        self.ask(Action::Set(to), cpu, lines)
    }

    /// Raises the cap by half of the last lowering, at least a step; at the
    /// cap the plan held before, takes it away instead.
    pub(super) fn raise(&mut self, r: &Reading, mut lines: Vec<String>, cap: u32, cpu: u32, gpus: u32, allowance: u32) -> Decision {
        let total = cpu.saturating_add(gpus);
        let by = down_to_step(self.last_lowering_mhz / 2).max(CPU_CAP_STEP_MHZ);
        let to = cap.saturating_add(by);
        let under = format!(
            "the draw is under the allowance of {} W by {} W, more than the band of {} W, for \
             {CLAMP_UNDER_SECONDS} s (CPU package {} W, GPUs {} W)",
            w(allowance),
            w(allowance - total),
            w(CLAMP_BAND_MW),
            w(cpu),
            w(gpus)
        );
        if let Some(highest) = r.highest_mhz.filter(|&highest| to >= highest) {
            lines.push(format!(
                "{under}: a raise to {to} MHz reaches the cap the power plan held before, {highest} \
                 MHz, so the cap of {cap} MHz is taken away"
            ));
            return self.ask(Action::TakeAway, cpu, lines);
        }
        lines.push(format!("{under}: the cap goes from {cap} to {to} MHz"));
        self.ask(Action::Set(to), cpu, lines)
    }

    /// Judges the answer to the last move, once a full average after it is
    /// there: what it bought per megahertz, whether the search has been
    /// answered, and whether a raise changed anything.
    pub(super) fn judge(&mut self, avg_cpu: u32) {
        let Some(mv) = self.last.as_mut().filter(|mv| !mv.judged) else { return };
        mv.judged = true;
        let mv = *mv;
        let change = avg_cpu.abs_diff(mv.cpu_before);
        if let Some(from) = mv.from {
            let mhz = mv.to.abs_diff(from);
            if change >= SLOPE_MIN_MW && mhz > 0 {
                self.slope = Some(Slope { mw: change, mhz });
            }
        }
        match mv.kind {
            Kind::Lower => {
                if mv.cpu_before.saturating_sub(avg_cpu) >= CLAMP_BAND_MW {
                    self.answered = true;
                }
            }
            Kind::Raise => {
                // Changed nothing: less than the band, or, where the raise
                // was expected to buy less than twice the band, less than
                // half of what it was expected to buy (at least the noise).
                let quiet = match mv.expected_mw {
                    Some(expected) => (expected / 2).clamp(QUIET_MIN_MW, CLAMP_BAND_MW),
                    None => CLAMP_BAND_MW,
                };
                if change < quiet {
                    self.quiet_raises += 1;
                } else {
                    self.quiet_raises = 0;
                }
            }
        }
    }

    pub(super) fn ask(&mut self, action: Action, cpu: u32, lines: Vec<String>) -> Decision {
        self.pending = Some((action, cpu));
        Decision { action, lines }
    }

    /// The status from the cap and, when there is one, the newest average.
    pub(super) fn update_status(&mut self, judged: Option<(u32, u32)>) {
        let at_floor = self.cap.is_some_and(|cap| cap <= CPU_CAP_FLOOR_MHZ);
        let (status, over_by) = match (self.cap, judged) {
            (None, _) => (ClampStatus::Idle, None),
            (Some(_), Some((total, allowance))) if at_floor && total > allowance => {
                (ClampStatus::AtFloor, Some(total - allowance))
            }
            (Some(_), _) => (ClampStatus::Holding, None),
        };
        self.set_status(status, None);
        self.state.over_by_mw = over_by;
    }

    pub(super) fn set_status(&mut self, status: ClampStatus, reason: Option<String>) {
        self.state.status = status;
        self.state.reason = reason;
        self.state.cap_mhz = self.cap;
        if status != ClampStatus::AtFloor {
            self.state.over_by_mw = None;
        }
    }

    pub(super) fn clear_counts(&mut self) {
        self.window.clear();
        self.over = 0;
        self.under = 0;
    }

    /// Forgets the last move's answer: the load it was measured under is
    /// gone.
    pub(super) fn forget_last(&mut self) {
        if let Some(mv) = self.last.as_mut() {
            mv.judged = true;
        }
    }

    /// Back to no cap: what a cap taken away, lost or failed leaves.
    pub(super) fn reset(&mut self) {
        self.cap = None;
        self.answered = false;
        self.last = None;
        self.quiet_raises = 0;
        self.settle_until_ms = 0;
        self.clear_counts();
        self.state.cap_mhz = None;
    }
}

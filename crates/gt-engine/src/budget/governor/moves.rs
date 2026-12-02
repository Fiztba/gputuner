//! The governor's moves and its bookkeeping: what it does when the cap it
//! holds is not the control's, when a reading is missing, how it sets the
//! standing cap, trims and comes back up, and its status.

use gt_core::budget::{
    watts_text, ClampStatus, CurvePoint, CLAMP_MISSING_SECONDS, CLAMP_OVER_SECONDS, CLAMP_UNDER_SECONDS,
};
use gt_core::cpu_cap::{CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};

use super::super::curve::{self, Rule, Standing};
use super::{
    average, down_to_step, gpus_total, leave, missing_what, steps_for, Action, Decision, Governor,
    Kind, Reading, CLAMP_AVERAGE_READINGS, FIGHT_WINDOW_MS,
};

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

fn cap_words(cap: Option<u32>) -> String {
    cap.map_or("no cap".to_owned(), |cap| format!("{cap} MHz"))
}

impl Governor {
    /// One look without a reading, for when the sampler's passes stop
    /// coming: after [`CLAMP_MISSING_SECONDS`] without a complete reading on
    /// mains the governor lets go. It moves nothing: the cap stays where it
    /// is, at or below the standing cap. `steady_ms` is now by the steady
    /// clock, as [`Reading::steady_ms`].
    pub fn tick(&mut self, steady_ms: u64, _held_mhz: Option<u32>) -> Decision {
        self.pending = None;
        if self.let_go.is_some() || self.stopped.is_some() {
            return leave(Vec::new());
        }
        if matches!(self.state.status, ClampStatus::OnBattery | ClampStatus::Unavailable) {
            return leave(Vec::new());
        }
        let since = self.last_complete_ms.or(self.first_ms).unwrap_or(steady_ms);
        if steady_ms.saturating_sub(since) < u64::from(CLAMP_MISSING_SECONDS) * 1_000 {
            return leave(Vec::new());
        }
        let why = format!(
            "no reading has come for {CLAMP_MISSING_SECONDS} s, and the clamp does not steer \
             without one"
        );
        self.let_go_for(Vec::new(), why)
    }

    /// The cap the control holds for the budget is not the one the governor
    /// holds: one taken over is steered on from; one lost to somebody else
    /// makes the governor set the standing cap again.
    pub(super) fn reconcile(&mut self, r: &Reading, lines: &mut Vec<String>) {
        if self.cap == r.held_mhz {
            return;
        }
        let Some(mine) = self.cap else {
            // A cap the budget holds already, set in this run by an engine
            // that this one replaces: steered on from.
            self.cap = r.held_mhz;
            self.standing = None;
            self.trimmed = false;
            self.clear_counts();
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
        self.cap = r.held_mhz;
        self.standing = None;
        self.trimmed = false;
        self.clear_counts();
        match self.interfered(r.steady_ms, &why) {
            Some(stop) => lines.push(format!("the clamp lets go: {stop}")),
            None => lines.push(format!("{why}; the clamp sets its standing cap again")),
        }
    }

    /// Notes a cap lost or a move failed; `Some` with the reason when it is
    /// the second within [`FIGHT_WINDOW_MS`], and the governor stops.
    pub(super) fn interfered(&mut self, steady_ms: u64, why: &str) -> Option<String> {
        let recent = self.interfered_at_ms.is_some_and(|at| steady_ms.saturating_sub(at) < FIGHT_WINDOW_MS);
        if !recent {
            self.interfered_at_ms = Some(steady_ms);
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

    /// The standing cap the rule gives, when it is not the one set: `Ok`
    /// with the move, or `Err` with the lines when no move is needed (it is
    /// set, it is the cap held, or a trim holds the cap below it).
    pub(super) fn standing_move(
        &mut self,
        r: &Reading,
        rule: &Rule,
        mut lines: Vec<String>,
    ) -> Result<Decision, Vec<String>> {
        let target = rule.standing;
        if self.standing == Some(target) {
            return Err(lines);
        }
        let words = curve::rule_words(rule);
        let mut want = target.cap_mhz();
        if let Some(highest) = r.highest_mhz.filter(|&highest| want > highest) {
            want = down_to_step(highest).max(CPU_CAP_FLOOR_MHZ);
        }
        // The drain guard's ceiling holds the standing cap under it too.
        let guarded = self.ceiling.filter(|&ceiling| want > ceiling);
        if let Some(ceiling) = guarded {
            want = ceiling;
        }
        if let (true, Some(cap)) = (self.trimmed, self.cap) {
            if want >= cap {
                self.standing = Some(target);
                lines.push(format!(
                    "{words}; a trim holds the cap at {cap} MHz, below it, and it comes back up by \
                     itself"
                ));
                return Err(lines);
            }
        }
        if self.cap == Some(want) {
            self.standing = Some(target);
            self.trimmed = guarded.is_some();
            lines.push(format!("{words}; the cap is {want} MHz already"));
            return Err(lines);
        }
        match guarded {
            Some(ceiling) => lines.push(format!(
                "{words}; the drain guard holds the cap under {ceiling} MHz for now: the cap goes \
                 from {} to {want} MHz",
                cap_words(self.cap)
            )),
            None => lines.push(format!("{words}: the cap goes from {} to {want} MHz", cap_words(self.cap))),
        }
        self.pending = Some(Kind::Standing(target));
        Ok(Decision { action: Action::Set(want), lines, seen: None })
    }

    /// The cap lowered to the drain guard's ceiling, when it is above it:
    /// `Ok` with the move (a trim), or `Err` with the lines when there is
    /// no ceiling, no cap, or the cap is at or under it already.
    pub(super) fn ceiling_move(&mut self, mut lines: Vec<String>) -> Result<Decision, Vec<String>> {
        let (Some(ceiling), Some(cap)) = (self.ceiling, self.cap) else { return Err(lines) };
        if cap <= ceiling {
            return Err(lines);
        }
        lines.push(format!("the drain guard holds the cap under {ceiling} MHz: it goes from {cap} to {ceiling} MHz"));
        self.pending = Some(Kind::Trim);
        Ok(Decision { action: Action::Set(ceiling), lines, seen: None })
    }

    /// Judges a reading on mains with the rule: missing readings, the time
    /// after a move, the counts, a trim and a step back up.
    pub(super) fn judge(&mut self, r: &Reading, rule: &Rule, mut lines: Vec<String>) -> Decision {
        let gpus = gpus_total(&r.gpus);
        let (Some(cpu), Some(gpus)) = (r.cpu_mw, gpus) else {
            return self.missing(r, lines, missing_what(r.cpu_mw, gpus));
        };
        self.last_complete_ms = Some(r.steady_ms);
        if self.let_go.take().is_some() {
            lines.push("the readings are back: the clamp steers again".to_owned());
            self.clear_counts();
        }
        if r.steady_ms < self.settle_until_ms {
            self.update_status(None, Some(rule.standing));
            return leave(lines);
        }
        self.window.push_back((cpu, gpus));
        while self.window.len() > CLAMP_AVERAGE_READINGS {
            self.window.pop_front();
        }
        let (avg_cpu, avg_gpus) = average(&self.window);
        self.state.cpu_mw = Some(avg_cpu);
        self.state.gpus_mw = Some(avg_gpus);
        if self.window.len() == CLAMP_AVERAGE_READINGS && self.cap.is_some_and(|cap| cap <= CPU_CAP_FLOOR_MHZ) {
            self.floor_seen_mw = Some(self.floor_seen_mw.map_or(avg_cpu, |seen| seen.max(avg_cpu)));
        }
        let total = cpu.saturating_add(gpus);
        let allowance = rule.allowance_mw;
        if total > allowance {
            self.over_cpu.push(cpu);
            self.under = 0;
        } else if total.saturating_add(rule.band_mw) < allowance {
            self.under += 1;
            self.over_cpu.clear();
        } else {
            self.over_cpu.clear();
            self.under = 0;
        }
        self.update_status(Some((total, allowance)), Some(rule.standing));
        if self.over_cpu.len() >= CLAMP_OVER_SECONDS as usize {
            return self.trim(rule, lines, cpu, gpus);
        }
        if self.under >= CLAMP_UNDER_SECONDS && self.trimmed {
            return self.raise(r, rule, lines, total);
        }
        leave(lines)
    }

    /// A reading that lacks `what`: nothing changes until it has been
    /// missing for [`CLAMP_MISSING_SECONDS`]; then the governor lets go.
    fn missing(&mut self, r: &Reading, lines: Vec<String>, what: &str) -> Decision {
        if self.let_go.is_some() {
            return leave(lines);
        }
        let since = self.last_complete_ms.or(self.first_ms).unwrap_or(r.steady_ms);
        if r.steady_ms.saturating_sub(since) < u64::from(CLAMP_MISSING_SECONDS) * 1_000 {
            return leave(lines);
        }
        let why = format!(
            "{what} has not been read for {CLAMP_MISSING_SECONDS} s, and the clamp does not steer \
             without it"
        );
        self.let_go_for(lines, why)
    }

    /// Lets go for `why`: nothing is trimmed until the readings are back,
    /// and the cap stays where it is.
    pub(super) fn let_go_for(&mut self, mut lines: Vec<String>, why: String) -> Decision {
        self.clear_counts();
        self.set_status(ClampStatus::LetGo, Some(why.clone()));
        self.let_go = Some(why.clone());
        lines.push(format!(
            "the clamp lets go: {why}; the cap stays where it is ({})",
            cap_words(self.cap)
        ));
        leave(lines)
    }

    /// Lowers the cap by a move sized from the curve's slope at the cap, and
    /// hands back the draw seen at the cap it was at. At the floor nothing
    /// more is lowered.
    fn trim(&mut self, rule: &Rule, mut lines: Vec<String>, cpu: u32, gpus: u32) -> Decision {
        let seen_mw = average_of(&self.over_cpu);
        self.over_cpu.clear();
        let end = rule.curve.last().map_or(CPU_CAP_FLOOR_MHZ, |point| point.cap_mhz);
        let from = self.cap.map_or(end, |cap| cap.min(end));
        let seen = CurvePoint { cap_mhz: curve::bucket(from), mw: seen_mw };
        let total = cpu.saturating_add(gpus);
        let allowance = rule.allowance_mw;
        let over = format!(
            "the draw is over the allowance of {} W by {} W on {CLAMP_OVER_SECONDS} readings in a \
             row (CPU package {} W, GPUs {} W)",
            w(allowance),
            w(total.saturating_sub(allowance)),
            w(cpu),
            w(gpus)
        );
        if self.cap.is_some_and(|cap| cap <= CPU_CAP_FLOOR_MHZ) {
            lines.push(format!("{over}: the cap is at the floor already, so nothing more is lowered"));
            return Decision { action: Action::Leave, lines, seen: Some(seen) };
        }
        let excess = total.saturating_sub(allowance.saturating_sub(rule.band_mw / 2));
        let slope = curve::slope_at(&rule.curve, from);
        let steps = steps_for(excess, slope);
        let to = from.saturating_sub(steps * CPU_CAP_STEP_MHZ).max(CPU_CAP_FLOOR_MHZ);
        let how = match slope {
            Some((mw, mhz)) => format!(
                "the curve gives {} W per {mhz} MHz there, so {} W comes off with about {} MHz",
                w(mw),
                w(excess),
                u64::from(excess) * u64::from(mhz) / u64::from(mw.max(1))
            ),
            None => "the curve does not rise there, so one step".to_owned(),
        };
        lines.push(format!(
            "{over}: the cap is trimmed from {} to {to} MHz; {how}; {} W was seen at {} MHz",
            cap_words(self.cap),
            w(seen_mw),
            seen.cap_mhz
        ));
        self.pending = Some(Kind::Trim);
        Decision { action: Action::Set(to), lines, seen: Some(seen) }
    }

    /// One step back up after a trim, never above the standing cap nor the
    /// cap the plan held before.
    fn raise(&mut self, r: &Reading, rule: &Rule, mut lines: Vec<String>, total: u32) -> Decision {
        let Some(cap) = self.cap else {
            self.trimmed = false;
            return leave(lines);
        };
        // Held where it is by the drain guard's ceiling: no step up, and it
        // stays a trim, to come back up once the ceiling is lifted.
        if self.ceiling.is_some_and(|ceiling| ceiling <= cap) {
            self.under = 0;
            return leave(lines);
        }
        let allowance = rule.allowance_mw;
        let under = format!(
            "the draw is under the allowance of {} W by {} W, more than the band of {} W, on \
             {CLAMP_UNDER_SECONDS} readings in a row",
            w(allowance),
            w(allowance.saturating_sub(total)),
            w(rule.band_mw)
        );
        let mut to = cap.saturating_add(CPU_CAP_STEP_MHZ).min(rule.standing.cap_mhz());
        if let Some(highest) = r.highest_mhz {
            to = to.min(down_to_step(highest));
        }
        if let Some(ceiling) = self.ceiling {
            to = to.min(ceiling);
        }
        if to <= cap {
            self.trimmed = false;
            self.under = 0;
            return leave(lines);
        }
        self.pending = Some(Kind::Raise);
        lines.push(format!("{under}: the cap comes back up from {cap} to {to} MHz"));
        Decision { action: Action::Set(to), lines, seen: None }
    }

    /// The status from the cap, the standing cap and, when there is one, the
    /// newest reading's pair against the allowance.
    pub(super) fn update_status(&mut self, judged: Option<(u32, u32)>, standing: Option<Standing>) {
        if self.stopped.is_some() || self.let_go.is_some() {
            return;
        }
        let at_floor = self.cap.is_some_and(|cap| cap <= CPU_CAP_FLOOR_MHZ);
        let over_now = judged.and_then(|(total, allowance)| total.checked_sub(allowance)).filter(|&over| over > 0);
        let over_standing = match standing {
            Some(Standing::Floor { over_by_mw }) => Some(over_by_mw),
            _ => None,
        };
        let (status, over) = match self.cap {
            None => (ClampStatus::Idle, None),
            Some(_) if at_floor && (over_now.is_some() || over_standing.is_some()) => {
                (ClampStatus::AtFloor, over_now.or(over_standing))
            }
            Some(_) => (ClampStatus::Holding, None),
        };
        self.set_status(status, None);
        self.state.over_by_mw = over;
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
        self.over_cpu.clear();
        self.under = 0;
    }
}

fn average_of(values: &[u32]) -> u32 {
    let n = values.len().max(1) as u64;
    // An average of `u32`s fits in a `u32`.
    (values.iter().map(|&v| u64::from(v)).sum::<u64>() / n) as u32
}

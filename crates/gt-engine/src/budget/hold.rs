//! The guard's hold on the groups of cores ("The guard steps down by
//! itself", rules 14 to 19): a pure state machine fed one reading a second
//! with what the sign did in it ([`SignNow`]), each group's speed and the
//! user's limits. It reads no clock and touches nothing: what is to be
//! written is returned ([`HoldAnswer::write`]), and the engine writes it
//! through the CPU limits' own seam. Every number is `gt_core::guard`'s.
//!
//! - *The first sign* begins a hold: for each group, the lower of the
//!   user's limit and the group's speed (the highest over the last
//!   [`SPEED_SAMPLES`] readings, rounded down; the group's top where there
//!   is none), less [`HOLD_STEP_MHZ`] ([`hold_start_mhz`]).
//! - *Each further reading that shows the sign* steps every hold down by
//!   [`HOLD_STEP_MHZ`], to [`HOLD_FLOOR_MHZ`]; one that does not steps
//!   nothing.
//! - *The sign ended:* the hold stays for the wait ([`HOLD_STAY_SECONDS`]
//!   at first), then rises by [`HOLD_RISE_MHZ`] every [`HOLD_RISE_SECONDS`]
//!   to the user's limit, or the group's top where there is none; a group
//!   that reaches it is let go, and the hold ends with the last.
//! - *A sign that returns* while the hold stays or rises steps it down from
//!   where it is, and the wait doubles ([`doubled_stay_s`]); the doubled
//!   wait is forgotten after [`HOLD_FORGET_SECONDS`] without a hold.
//! - *A proof while every group's hold is at the floor* asks, once for the
//!   hold, that a GPU's raised limit be set aside.
//! - *Ending at once* ([`Hold::end`]) is the engine's to call: a reading on
//!   battery, a gap, a calibration, the budget switched off.

use std::collections::VecDeque;

use gt_core::cpu_cap::{ClassLimits, ClassSpeeds, CoreGroupKind, CpuLimit, CPU_CAP_CLASSES};
use gt_core::guard::{
    doubled_stay_s, hold_start_mhz, speed_mhz, ClassHold, DrainSign, GuardStatus, HoldState,
    HOLD_FLOOR_MHZ, HOLD_FORGET_SECONDS, HOLD_RISE_MHZ, HOLD_RISE_SECONDS, HOLD_STAY_SECONDS,
    HOLD_STEP_MHZ, SPEED_SAMPLES,
};

/// Seconds as milliseconds.
fn ms(seconds: u32) -> u64 {
    u64::from(seconds) * 1_000
}

/// One group of cores the hold can hold: its efficiency class and its top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    /// The efficiency class.
    pub class: usize,
    /// The highest frequency the processor names for it, in megahertz.
    pub top_mhz: u32,
    /// What the group is called, for the hold's record; the rule does not
    /// look at it.
    pub kind: Option<CoreGroupKind>,
}

/// What the guard's sign did in one reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SignNow {
    /// A first sign came with this reading: a sag was recognised, or the
    /// discharging flag was proof.
    pub begins: Option<DrainSign>,
    /// This reading shows a sign that lasts: the voltage still down, the
    /// flag still set.
    pub shows: bool,
    /// A sign lasts: begun and not ended.
    pub lasts: bool,
}

/// One reading for the hold.
#[derive(Debug, Clone, Copy)]
pub struct HoldReading<'a> {
    /// Now, by the clock that never goes back.
    pub steady_ms: u64,
    /// What the sign did.
    pub sign: SignNow,
    /// Whether a proof came with this reading.
    pub proof: bool,
    /// The groups that can be held, looked at only when a sign begins.
    pub groups: &'a [Group],
    /// The user's limits, class by class.
    pub limits: ClassLimits,
    /// The highest speed of each class in this reading.
    pub speeds: Option<ClassSpeeds>,
}

/// What one reading came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoldAnswer {
    /// The holds that changed, to be written: `None` lets a class go.
    pub write: Vec<CpuLimit>,
    /// A hold began with this reading, on this sign.
    pub began: Option<DrainSign>,
    /// A sign returned while the hold stayed or rose.
    pub returned: bool,
    /// The hold ended with this reading (every group let go).
    pub ended: bool,
    /// A raised GPU limit is to be set aside: a proof with every group at
    /// the floor, the first for this hold.
    pub set_aside: bool,
    /// What happened, as lines for the log.
    pub lines: Vec<String>,
}

/// Where a hold is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The sign lasts.
    Stepping,
    /// The sign has ended; the hold stays until then.
    Staying { until_ms: u64 },
    /// The hold rises; the next rise is then.
    Rising { next_ms: u64 },
}

/// The hold: its memory between readings. Nothing of it is stored.
#[derive(Debug, Clone)]
pub struct Hold {
    /// The newest readings' speeds.
    speeds: VecDeque<ClassSpeeds>,
    /// The groups as they were when the hold began.
    groups: Vec<Group>,
    /// Each held group's hold.
    holds: Vec<ClassHold>,
    /// `None` without a hold.
    phase: Option<Phase>,
    /// The wait once the sign has ended, in seconds.
    stay_s: u32,
    /// When the newest hold ended.
    ended_ms: Option<u64>,
    /// Whether this hold has asked for a setting aside.
    aside_asked: bool,
    /// The lowest hold of each group in this hold.
    lowest: Vec<ClassHold>,
}

impl Default for Hold {
    fn default() -> Self {
        Self::new()
    }
}

impl Hold {
    /// No hold, and the first wait.
    pub fn new() -> Self {
        Self {
            speeds: VecDeque::new(),
            groups: Vec::new(),
            holds: Vec::new(),
            phase: None,
            stay_s: HOLD_STAY_SECONDS,
            ended_ms: None,
            aside_asked: false,
            lowest: Vec::new(),
        }
    }

    /// Whether a hold is in force.
    pub fn active(&self) -> bool {
        self.phase.is_some()
    }

    /// Each held group's hold.
    pub fn holds(&self) -> &[ClassHold] {
        &self.holds
    }

    /// The lowest hold of each group in the hold in force or the newest.
    pub fn lowest(&self) -> &[ClassHold] {
        &self.lowest
    }

    /// The wait once the sign has ended, in seconds.
    pub fn stay_s(&self) -> u32 {
        self.stay_s
    }

    /// The guard's status while a hold is in force; `None` without one.
    pub fn status(&self) -> Option<GuardStatus> {
        Some(match self.phase? {
            Phase::Stepping => GuardStatus::SteppingDown,
            Phase::Staying { .. } => GuardStatus::Holding,
            Phase::Rising { .. } => GuardStatus::Rising,
        })
    }

    /// The hold as clients see it, at `steady_ms` and `unix_ms`: when it
    /// stays, the time it begins to rise in Unix seconds.
    pub fn view(&self, steady_ms: u64, unix_ms: u64) -> Option<HoldState> {
        let phase = self.phase?;
        let rises_at_unix_s = match phase {
            Phase::Staying { until_ms } => Some(unix_ms.saturating_add(until_ms.saturating_sub(steady_ms)).div_ceil(1_000)),
            _ => None,
        };
        Some(HoldState { classes: self.holds.clone(), stay_s: self.stay_s, rises_at_unix_s })
    }

    /// Takes one reading and says what to write.
    pub fn feed(&mut self, r: &HoldReading<'_>) -> HoldAnswer {
        let mut a = HoldAnswer::default();
        if let Some(speeds) = r.speeds {
            self.speeds.push_back(speeds);
            while self.speeds.len() > SPEED_SAMPLES as usize {
                self.speeds.pop_front();
            }
        }
        let before = self.holds.clone();
        match (self.phase, r.sign.begins) {
            (None, Some(sign)) => self.begin(r, sign, &mut a),
            (None, None) => {}
            (Some(Phase::Staying { .. } | Phase::Rising { .. }), Some(_)) => {
                self.stay_s = doubled_stay_s(self.stay_s);
                self.phase = Some(Phase::Stepping);
                a.returned = true;
                self.step_down(r);
                a.lines.push(format!(
                    "the sign returned: the guard steps the CPU down again from where it was, and the wait is {} s now.",
                    self.stay_s
                ));
            }
            (Some(Phase::Stepping), _) if r.sign.shows || r.sign.begins.is_some() => self.step_down(r),
            (Some(Phase::Stepping), None) if !r.sign.lasts => {
                self.phase = Some(Phase::Staying { until_ms: r.steady_ms.saturating_add(ms(self.stay_s)) });
                a.lines.push(format!("the sign has ended: the hold stays {} s, then rises.", self.stay_s));
            }
            _ => {}
        }
        if let Some(Phase::Staying { until_ms }) = self.phase {
            if r.steady_ms >= until_ms {
                self.phase = Some(Phase::Rising { next_ms: until_ms });
            }
        }
        if let Some(Phase::Rising { next_ms }) = self.phase {
            if r.steady_ms >= next_ms {
                self.rise(r);
                self.phase = Some(Phase::Rising { next_ms: next_ms.saturating_add(ms(HOLD_RISE_SECONDS)) });
            }
        }
        if self.phase.is_some() && self.holds.is_empty() && a.began.is_none() {
            self.phase = None;
            self.ended_ms = Some(r.steady_ms);
            a.ended = true;
            a.lines.push("the hold has risen back to the user's limits and ends.".to_owned());
        }
        let floor = !self.holds.is_empty() && self.holds.iter().all(|hold| hold.mhz <= HOLD_FLOOR_MHZ);
        if r.proof && floor && !self.aside_asked && self.phase.is_some() {
            self.aside_asked = true;
            a.set_aside = true;
        }
        a.write = changes(&before, &self.holds);
        a
    }

    /// Begins a hold on `sign`: every group from where it runs.
    fn begin(&mut self, r: &HoldReading<'_>, sign: DrainSign, a: &mut HoldAnswer) {
        if self.ended_ms.is_some_and(|ended| r.steady_ms.saturating_sub(ended) >= ms(HOLD_FORGET_SECONDS)) {
            self.stay_s = HOLD_STAY_SECONDS;
        }
        self.groups = r.groups.to_vec();
        self.holds = self
            .groups
            .iter()
            .map(|group| ClassHold { class: group.class, mhz: self.start(group, &r.limits), kind: group.kind })
            .collect();
        self.lowest = self.holds.clone();
        self.aside_asked = false;
        a.began = Some(sign);
        if self.holds.is_empty() {
            // Nothing can be held here: no hold, but the drain is said.
            self.ended_ms = Some(r.steady_ms);
            return;
        }
        self.phase = Some(Phase::Stepping);
    }

    /// Where a group's hold begins, from its speed and the user's limit.
    fn start(&self, group: &Group, limits: &ClassLimits) -> u32 {
        let speed = speed_mhz(self.speeds.iter().filter_map(|speeds| speeds.get(group.class).copied().flatten()));
        let limit = limits.get(group.class).copied().flatten();
        hold_start_mhz(limit, speed, group.top_mhz)
    }

    /// Every hold down by a step, to the floor; a group let go while the
    /// hold rose is held again from where it runs.
    fn step_down(&mut self, r: &HoldReading<'_>) {
        for hold in &mut self.holds {
            hold.mhz = hold.mhz.saturating_sub(HOLD_STEP_MHZ).max(HOLD_FLOOR_MHZ);
        }
        let let_go: Vec<Group> = self
            .groups
            .iter()
            .filter(|group| !self.holds.iter().any(|hold| hold.class == group.class))
            .copied()
            .collect();
        for group in &let_go {
            let mhz = self.start(group, &r.limits);
            self.holds.push(ClassHold { class: group.class, mhz, kind: group.kind });
        }
        self.holds.sort_by_key(|hold| self.groups.iter().position(|group| group.class == hold.class));
        for hold in &self.holds {
            match self.lowest.iter_mut().find(|low| low.class == hold.class) {
                Some(low) => low.mhz = low.mhz.min(hold.mhz),
                None => self.lowest.push(*hold),
            }
        }
    }

    /// Every hold up by a step; a group that reaches the user's limit (its
    /// top without one) is let go.
    fn rise(&mut self, r: &HoldReading<'_>) {
        let groups = &self.groups;
        self.holds.retain_mut(|hold| {
            let top = groups.iter().find(|group| group.class == hold.class).map_or(u32::MAX, |group| group.top_mhz);
            let target = r.limits.get(hold.class).copied().flatten().unwrap_or(top);
            hold.mhz = hold.mhz.saturating_add(HOLD_RISE_MHZ);
            hold.mhz < target
        });
    }

    /// Lets the classes `classes` go (the watch ended their hold). Returns
    /// whether the hold ended with them.
    pub fn drop_classes(&mut self, classes: &[usize], steady_ms: u64) -> bool {
        if self.phase.is_none() {
            return false;
        }
        self.holds.retain(|hold| !classes.contains(&hold.class));
        self.groups.retain(|group| !classes.contains(&group.class));
        if self.holds.is_empty() {
            self.phase = None;
            self.ended_ms = Some(steady_ms);
            return true;
        }
        false
    }

    /// Ends the hold at once, at `steady_ms`: every held class to be let go.
    pub fn end(&mut self, steady_ms: u64) -> Vec<CpuLimit> {
        if self.phase.take().is_none() {
            return Vec::new();
        }
        self.ended_ms = Some(steady_ms);
        let write = self.holds.iter().map(|hold| CpuLimit { class: hold.class, mhz: None }).collect();
        self.holds.clear();
        write
    }
}

/// What changed from `before` to `after`, class by class: a new hold, or
/// `None` for a class let go.
fn changes(before: &[ClassHold], after: &[ClassHold]) -> Vec<CpuLimit> {
    (0..CPU_CAP_CLASSES)
        .filter_map(|class| {
            let was = before.iter().find(|hold| hold.class == class).map(|hold| hold.mhz);
            let now = after.iter().find(|hold| hold.class == class).map(|hold| hold.mhz);
            (was != now).then_some(CpuLimit { class, mhz: now })
        })
        .collect()
}

#[cfg(test)]
mod tests;

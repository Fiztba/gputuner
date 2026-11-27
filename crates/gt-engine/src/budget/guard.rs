//! The drain guard's rule (`docs/ARCHITECTURE.md`, "The guard's rule, in
//! numbers", with "What the build fixes beyond those numbers"): a pure state
//! machine, fed one reading a second, that says what to do. It reads no
//! clock and touches nothing: everything it needs is in the reading
//! ([`GuardReading`]), and what it says is returned ([`GuardAnswer`]).
//! Every number is `gt_core::guard`'s.
//!
//! - *It judges only* readings on mains with a battery there. A reading
//!   without a battery, or whose power state is not known, breaks every run
//!   of readings (the low run, the run back, the flagged run) and proves
//!   nothing. A reading **known to be on battery** ends a sag at once,
//!   empties the resting window and ends the watch on the charge.
//! - *Settling:* for [`SETTLE_SECONDS`] after the machine comes onto mains
//!   (a new guard's first reading on mains included) and after a limit was
//!   learned ([`Guard::learned`]) or forgotten ([`Guard::settle`]), no sag is
//!   recognised and no flag is counted; the resting window is emptied and
//!   gathered anew meanwhile, so that it is full once the settling is over.
//!   A sag under way goes on to its end.
//! - *The resting value* is [`resting_mv`] over the window: the voltages of
//!   the last [`RESTING_SAMPLES`] readings that were no part of a sag nor of
//!   the hold after one. Readings counted as low are kept out of it; a sag
//!   keeps the value it was recognised against until it ends.
//! - *A sag* is [`SAG_SAMPLES`] low readings running, each with the pair's
//!   draw known and near the limit in use ([`near_limit`]). It ends after
//!   [`SAG_END_SAMPLES`] readings running back ([`is_back`]), when the
//!   voltage has not been read on mains for [`SAG_UNREAD_SECONDS`], or at
//!   once on battery. A trim is wanted while it lasts and for
//!   [`HOLD_AFTER_SAG_SECONDS`] after.
//! - *Proofs:* the flag ([`FLAG_SAMPLES`] readings running on mains and
//!   discharging); the charge ([`CHARGE_FALL_PERCENT`] under its figure at a
//!   sag's recognition, until [`CHARGE_AFTER_SAG_SECONDS`] after its end, on
//!   mains throughout); a second sag within [`SECOND_SAG_SECONDS`] of the
//!   end of the one before (the lower of the two draws). Each gives
//!   [`learned_limit_mw`]: a limit to learn, or a proof not learned from.
//!   A proof is used once: a learning proposed is not proposed again from
//!   the same flagged run or the same sags, whether or not it is stored.
//! - *It never raises anything:* it answers with a trim, a limit to learn
//!   (always under the limit in use), or nothing.

use std::collections::VecDeque;

use gt_core::guard::{
    is_back, is_low, near_limit, resting_mv, GuardProof, GuardStatus, LearnedLimit, NotLearned,
    Sag, CHARGE_AFTER_SAG_SECONDS, DRAW_SAMPLES, HOLD_AFTER_SAG_SECONDS, RESTING_SAMPLES,
    SAG_END_SAMPLES, SAG_SAMPLES, SAG_UNREAD_SECONDS, SECOND_SAG_SECONDS, SETTLE_SECONDS,
};

mod proofs;
mod words;

pub use words::{volts_text, CALIBRATION, NEITHER, NO_BATTERY, ON_BATTERY, POWER_UNKNOWN};

/// Seconds as milliseconds.
fn ms(seconds: u32) -> u64 {
    u64::from(seconds) * 1_000
}

/// One second's readings for the guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GuardReading {
    /// Now, in milliseconds since 1970.
    pub now_ms: u64,
    /// Whether the machine runs on mains, from the system sample.
    pub on_ac: Option<bool>,
    /// Whether a battery is there, from the system sample.
    pub battery_present: Option<bool>,
    /// Whether Windows says the battery discharges, from the system sample.
    pub discharging: Option<bool>,
    /// The battery's charge in percent, from the system sample.
    pub battery_percent: Option<u32>,
    /// The battery's voltage in millivolts, from the system sample.
    pub battery_voltage_mv: Option<u32>,
    /// What the CPU package and the GPUs draw together, counted as the
    /// clamp counts them, in milliwatts; `None` when the clamp has none.
    pub draw_mw: Option<u32>,
    /// The system reserve, in milliwatts.
    pub reserve_mw: Option<u32>,
    /// The total draw limit in use, in milliwatts.
    pub limit_mw: Option<u32>,
}

/// What one reading came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardAnswer {
    /// Whether a trim is wanted now: a sag lasts, or its hold does.
    pub trim: bool,
    /// A limit to learn, proven by this reading. Always under the limit in
    /// use. It counts only once stored: then [`Guard::learned`].
    pub learn: Option<LearnedLimit>,
    /// A proof not learned from, from this reading.
    pub not_learned: Option<NotLearned>,
    /// The newest sag, as it stands.
    pub sag: Option<Sag>,
    /// Whether a sag was recognised by this reading.
    pub new_sag: bool,
    /// Whether a sag ended with this reading.
    pub sag_ended: bool,
    /// What the guard is doing.
    pub status: GuardStatus,
    /// Why it cannot watch, for `not_watching`.
    pub reason: Option<String>,
    /// What happened, with the figures that caused it: whole sentences for
    /// the log.
    pub lines: Vec<String>,
}

/// A sag under way.
#[derive(Debug, Clone, Copy)]
struct SagRun {
    sag: Sag,
    /// Readings running back.
    back: u32,
    /// The newest reading on mains with a voltage.
    last_read_ms: u64,
}

/// The watch on the charge from a sag's recognition.
#[derive(Debug, Clone, Copy)]
struct ChargeWatch {
    /// The charge at the sag's recognition (the first known from then on).
    from_percent: Option<u32>,
    /// The sag's draw.
    draw_mw: u32,
    /// The end of the watch, once the sag has ended.
    until_ms: Option<u64>,
}

/// A sag that ended, for a second one.
#[derive(Debug, Clone, Copy)]
struct Ended {
    end_ms: u64,
    draw_mw: u32,
}

/// How a sag ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndHow {
    Back,
    Unread,
    Battery,
}

/// The guard: its memory between readings.
#[derive(Debug, Clone, Default)]
pub struct Guard {
    /// Whether the newest reading with a known power state was on mains.
    on_mains: bool,
    settle_until_ms: u64,
    window: VecDeque<u32>,
    /// The voltage and the draw of the low readings running.
    low: Vec<(u32, u32)>,
    sag: Option<SagRun>,
    hold_until_ms: Option<u64>,
    previous: Option<Ended>,
    charge: Option<ChargeWatch>,
    flagged: u32,
    /// Whether the flagged run under way has been said not to be learned
    /// from.
    flag_said: bool,
    /// Whether the flagged run under way has proposed a learning.
    flag_proposed: bool,
    /// The pair's draw of the last [`DRAW_SAMPLES`] readings.
    draws: VecDeque<Option<u32>>,
    last_sag: Option<Sag>,
    status: Option<(GuardStatus, Option<String>)>,
    /// When the newest reading was taken.
    read_at_ms: u64,
}

impl Guard {
    /// A guard that has read nothing: its first reading on mains begins the
    /// settling.
    pub fn new() -> Self {
        Self::default()
    }

    /// What the guard said of the newest reading; `None` before the first.
    pub fn status(&self) -> Option<(GuardStatus, Option<String>)> {
        self.status.clone()
    }

    /// When the settling ends, in milliseconds since 1970, while the guard
    /// settles: its newest reading was on mains, judged (the status is
    /// `watching` or `trimming`) and taken before the settling's end. `None`
    /// before the first reading and once it judges.
    pub fn settling_until_ms(&self) -> Option<u64> {
        let judging = matches!(self.status, Some((GuardStatus::Watching | GuardStatus::Trimming, _)));
        (judging && self.on_mains && self.read_at_ms < self.settle_until_ms).then_some(self.settle_until_ms)
    }

    /// The newest sag since this guard was made.
    pub fn last_sag(&self) -> Option<Sag> {
        self.last_sag
    }

    /// Says that a limit this guard proposed was stored: nothing is judged
    /// for [`SETTLE_SECONDS`], and the resting window is gathered anew.
    pub fn learned(&mut self, now_ms: u64) {
        self.settle(now_ms);
    }

    /// Begins the settling again from `now_ms` (after a limit was learned
    /// or forgotten): the runs and the resting window start anew.
    pub fn settle(&mut self, now_ms: u64) {
        self.settle_until_ms = now_ms.saturating_add(ms(SETTLE_SECONDS));
        self.window.clear();
        self.low.clear();
        self.flagged = 0;
        self.flag_said = false;
        self.flag_proposed = false;
    }

    /// Notes the cap a sag's trim lowered to (`None`: none), on the sag
    /// under way, or on the newest sag when it has ended.
    pub fn note_trim(&mut self, trimmed_to_mhz: Option<u32>) {
        if let Some(run) = self.sag.as_mut() {
            run.sag.trimmed_to_mhz = trimmed_to_mhz;
            self.last_sag = Some(run.sag);
        } else if let Some(sag) = self.last_sag.as_mut() {
            sag.trimmed_to_mhz = trimmed_to_mhz;
        }
    }

    /// Takes one second's readings and says what to do.
    pub fn feed(&mut self, r: &GuardReading) -> GuardAnswer {
        let mut a = GuardAnswer {
            trim: false,
            learn: None,
            not_learned: None,
            sag: None,
            new_sag: false,
            sag_ended: false,
            status: GuardStatus::Watching,
            reason: None,
            lines: Vec::new(),
        };
        self.read_at_ms = r.now_ms;
        self.draws.push_back(r.draw_mw);
        while self.draws.len() > DRAW_SAMPLES as usize {
            self.draws.pop_front();
        }
        match r.on_ac {
            Some(false) => self.left_mains(r.now_ms, &mut a),
            Some(true) if !self.on_mains => {
                self.on_mains = true;
                self.settle(r.now_ms);
                a.lines.push(words::came_onto_mains());
            }
            _ => {}
        }
        let (status, reason) = match watchable(r) {
            Err(why) => {
                self.unjudged(r);
                (GuardStatus::NotWatching, Some(why.to_owned()))
            }
            Ok(()) => {
                self.judge(r, &mut a);
                (GuardStatus::Watching, None)
            }
        };
        if self.sag.is_some_and(|run| r.now_ms.saturating_sub(run.last_read_ms) >= ms(SAG_UNREAD_SECONDS)) {
            self.end_sag(r.now_ms, EndHow::Unread, &mut a);
        }
        if self.charge.is_some_and(|watch| watch.until_ms.is_some_and(|until| r.now_ms > until)) {
            self.charge = None;
        }
        let holding = self.hold_until_ms.is_some_and(|until| r.now_ms < until);
        if !holding {
            self.hold_until_ms = None;
        }
        a.trim = self.sag.is_some() || holding;
        a.status = if status == GuardStatus::Watching && a.trim { GuardStatus::Trimming } else { status };
        a.reason = reason;
        a.sag = self.last_sag;
        self.status = Some((a.status, a.reason.clone()));
        a
    }

    /// A reading known to be on battery: a sag ends at once, the resting
    /// window is emptied, every run and the watch on the charge end.
    fn left_mains(&mut self, now_ms: u64, a: &mut GuardAnswer) {
        self.on_mains = false;
        if self.sag.is_some() {
            self.end_sag(now_ms, EndHow::Battery, a);
        }
        self.window.clear();
        self.low.clear();
        self.flagged = 0;
        self.flag_said = false;
        self.flag_proposed = false;
        self.charge = None;
    }

    /// A reading that is not judged: it breaks every run; one whose power
    /// state is not known ends the watch on the charge (on mains throughout
    /// can no longer be said).
    fn unjudged(&mut self, r: &GuardReading) {
        self.low.clear();
        self.flagged = 0;
        self.flag_said = false;
        self.flag_proposed = false;
        if let Some(run) = self.sag.as_mut() {
            run.back = 0;
        }
        if r.on_ac.is_none() {
            self.charge = None;
        }
    }

    /// A reading on mains with a battery that gives the flag, the voltage or
    /// both.
    fn judge(&mut self, r: &GuardReading, a: &mut GuardAnswer) {
        let settling = r.now_ms < self.settle_until_ms;
        let holding = self.hold_until_ms.is_some_and(|until| r.now_ms < until);
        let back = self.sag.as_mut().map(|run| {
            match r.battery_voltage_mv {
                Some(voltage) => {
                    run.last_read_ms = r.now_ms;
                    run.sag.fall_mv = run.sag.fall_mv.max(run.sag.resting_mv.saturating_sub(voltage));
                    run.back = if is_back(voltage, run.sag.resting_mv) { run.back + 1 } else { 0 };
                }
                None => run.back = 0,
            }
            (run.sag, run.back >= SAG_END_SAMPLES)
        });
        match back {
            Some((sag, ended)) => {
                self.last_sag = Some(sag);
                if ended {
                    self.end_sag(r.now_ms, EndHow::Back, a);
                }
            }
            None => match r.battery_voltage_mv {
                Some(voltage) if !holding => self.look_at(r, voltage, settling, a),
                _ => self.low.clear(),
            },
        }
        self.charge_check(r, a);
        self.flag(r, settling, a);
    }

    /// A voltage with no sag under way and no hold: counted as low, or
    /// taken into the resting window.
    fn look_at(&mut self, r: &GuardReading, voltage: u32, settling: bool, a: &mut GuardAnswer) {
        let window: Vec<u32> = self.window.iter().copied().collect();
        let near = match (r.draw_mw, r.reserve_mw, r.limit_mw) {
            (Some(draw), Some(reserve), Some(limit)) => near_limit(draw, reserve, limit).then_some(draw),
            _ => None,
        };
        match (resting_mv(&window), near) {
            (Some(resting), Some(draw)) if !settling && is_low(voltage, resting) => {
                self.low.push((voltage, draw));
                if self.low.len() >= SAG_SAMPLES as usize {
                    self.recognise(r, resting, a);
                }
            }
            _ => {
                self.low.clear();
                self.window.push_back(voltage);
                while self.window.len() > RESTING_SAMPLES as usize {
                    self.window.pop_front();
                }
            }
        }
    }

    /// The low run is a sag.
    fn recognise(&mut self, r: &GuardReading, resting_mv: u32, a: &mut GuardAnswer) {
        let draw_mw = average(self.low.iter().map(|&(_, draw)| draw));
        let deepest = self.low.iter().map(|&(voltage, _)| voltage).min().unwrap_or(resting_mv);
        self.low.clear();
        let sag = Sag {
            at_unix_s: r.now_ms / 1_000,
            resting_mv,
            fall_mv: resting_mv.saturating_sub(deepest),
            draw_mw,
            trimmed_to_mhz: None,
            ended_at_unix_s: None,
        };
        self.sag = Some(SagRun { sag, back: 0, last_read_ms: r.now_ms });
        self.last_sag = Some(sag);
        a.new_sag = true;
        a.lines.push(words::sag_recognised(&sag, r));
        self.charge = Some(ChargeWatch { from_percent: r.battery_percent, draw_mw, until_ms: None });
        let before = self.previous.take();
        if let Some(before) = before.filter(|before| r.now_ms.saturating_sub(before.end_ms) <= ms(SECOND_SAG_SECONDS)) {
            let since_s = r.now_ms.saturating_sub(before.end_ms) / 1_000;
            let why = words::second_sag(since_s, before.draw_mw, draw_mw);
            self.prove(GuardProof::SecondSag, before.draw_mw.min(draw_mw), &why, r, a);
        }
    }

    /// Ends the sag under way.
    fn end_sag(&mut self, now_ms: u64, how: EndHow, a: &mut GuardAnswer) {
        let Some(run) = self.sag.take() else { return };
        let mut sag = run.sag;
        sag.ended_at_unix_s = Some(now_ms / 1_000);
        self.last_sag = Some(sag);
        self.hold_until_ms = Some(now_ms.saturating_add(ms(HOLD_AFTER_SAG_SECONDS)));
        self.previous = Some(Ended { end_ms: now_ms, draw_mw: sag.draw_mw });
        if let Some(watch) = self.charge.as_mut() {
            watch.until_ms = Some(now_ms.saturating_add(ms(CHARGE_AFTER_SAG_SECONDS)));
        }
        a.sag_ended = true;
        a.lines.push(words::sag_ended(&sag, how));
    }
}

/// Whether a reading can be watched, or why not (a sentence for the client).
fn watchable(r: &GuardReading) -> Result<(), &'static str> {
    match r.on_ac {
        Some(false) => return Err(ON_BATTERY),
        None => return Err(POWER_UNKNOWN),
        Some(true) => {}
    }
    if r.battery_present != Some(true) {
        return Err(NO_BATTERY);
    }
    if r.discharging.is_none() && r.battery_voltage_mv.is_none() {
        return Err(NEITHER);
    }
    Ok(())
}

/// What the guard would say of a sample before it has judged one: watching,
/// or why not. Pure.
pub fn watch_status(
    on_ac: Option<bool>,
    battery_present: Option<bool>,
    discharging: Option<bool>,
    battery_voltage_mv: Option<u32>,
) -> (GuardStatus, Option<String>) {
    let reading = GuardReading { on_ac, battery_present, discharging, battery_voltage_mv, ..GuardReading::default() };
    match watchable(&reading) {
        Ok(()) => (GuardStatus::Watching, None),
        Err(why) => (GuardStatus::NotWatching, Some(why.to_owned())),
    }
}

/// The average of some `u32`s; 0 of none.
fn average(values: impl Iterator<Item = u32>) -> u32 {
    let (sum, n) = values.fold((0u64, 0u64), |(sum, n), value| (sum + u64::from(value), n + 1));
    // An average of `u32`s fits in a `u32`.
    (sum / n.max(1)) as u32
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_model;

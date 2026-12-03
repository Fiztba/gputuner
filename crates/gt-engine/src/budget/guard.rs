//! The drain guard's rule (`docs/ARCHITECTURE.md`, "The guard's rule, in
//! numbers", with "What the build fixes beyond those numbers"): a pure state
//! machine, fed one reading a second, that says what to do. It reads no
//! clock and touches nothing: everything it needs is in the reading
//! ([`GuardReading`]), and what it says is returned ([`GuardAnswer`]).
//! Every number is `gt_core::guard`'s. Every length is counted by the
//! steady clock the reading carries ([`GuardReading::steady_ms`]); Unix time
//! ([`GuardReading::unix_ms`]) is only stamped, never compared.
//!
//! - *It judges only* readings on mains with a battery there. A reading
//!   without a battery, or whose power state is not known, breaks every run
//!   of readings (the low run, the run back, the flagged run) and proves
//!   nothing. A reading **known to be on battery** ends a sag at once,
//!   empties the resting window and ends the watch on the charge.
//! - *Settling:* for [`SETTLE_SECONDS`] after the machine comes onto mains
//!   (a new guard's first reading on mains included) and after a limit was
//!   learned ([`Guard::learned`]) or forgotten ([`Guard::forget`]), no sag is
//!   recognised and no flag is counted; the resting window is emptied and
//!   gathered anew meanwhile, so that it is full once the settling is over.
//!   A sag under way goes on to its end. A forget also forgets the evidence:
//!   the sag before, the watch on the charge, and the pairing of a sag under
//!   way with a later one.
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
//! - *A gap:* two readings further apart than [`GAP_SECONDS`] by the steady
//!   clock are not one series (on Windows that clock counts the time a
//!   machine is suspended, so it jumps by hours across a sleep, during
//!   which the adapter may have been pulled and put back unseen). A reading
//!   earlier than the one before is taken the same way. The guard then
//!   forgets its evidence as a forget does ([`Guard::forget_evidence`]),
//!   ends a sag under way unjudged, without a trim and with nothing learned
//!   from it, ends the hold after one, empties the resting window and the
//!   draws, and settles as after the machine comes onto mains; the gap is
//!   said once. What is learned and stored is not the guard's and is not
//!   touched.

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

/// The longest time between two readings, by the steady clock, that the
/// guard still takes as one series, in seconds; a longer one is a gap
/// ([`Guard::feed`]). Twice [`SAG_UNREAD_SECONDS`], the guard's shortest
/// length: four of the sampler's slowest intervals (5 s), twenty of its
/// usual one (1 s), so a pass a few seconds late is no gap; a third of
/// [`SETTLE_SECONDS`] and of the hold after a sag, a sixth of
/// [`CHARGE_AFTER_SAG_SECONDS`], so a sleep of a minute is one. A sampler
/// held up for the watchdog's 30 s is a gap. It belongs beside the rule's
/// other numbers in `gt_core::guard`, which this build could not edit.
pub const GAP_SECONDS: u32 = 2 * SAG_UNREAD_SECONDS;

/// One second's readings for the guard.
///
/// It carries now by two clocks, each named for what it is: `steady_ms`, a
/// clock that never goes back, which every length the guard counts is
/// counted by (the settling, the hold after a sag, the watch on the charge,
/// a voltage unread, a second sag within so long); and `unix_ms`, Unix
/// time, which is only stamped on what goes on the wire (a sag's start and
/// end, a learned limit, a proof not learned from) and never compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GuardReading {
    /// Now, in milliseconds of the clock that never goes back
    /// (`Ctx::steady_ms`): for every length.
    pub steady_ms: u64,
    /// Now, in milliseconds since 1970 (`Ctx::now_ms`): for the stamps only.
    pub unix_ms: u64,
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
    /// Whether this reading came after a gap ([`GAP_SECONDS`]), or earlier
    /// than the reading before: nothing watched before it counts, a trim
    /// ends, and the guard settles.
    pub broken: bool,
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
    /// The newest reading on mains with a voltage, by the steady clock.
    last_read_ms: u64,
    /// Whether it was under way at a forget ([`Guard::forget`]): its trim
    /// goes on to its end, and its end is no sag a later one is paired with.
    forgotten: bool,
}

/// The watch on the charge from a sag's recognition.
#[derive(Debug, Clone, Copy)]
struct ChargeWatch {
    /// The charge at the sag's recognition (the first known from then on).
    from_percent: Option<u32>,
    /// The sag's draw.
    draw_mw: u32,
    /// The end of the watch, once the sag has ended, by the steady clock.
    until_ms: Option<u64>,
}

impl ChargeWatch {
    /// Whether the watch still runs at `steady_ms`: until its end,
    /// inclusive. The one test of its end, which every use goes through.
    fn runs_at(&self, steady_ms: u64) -> bool {
        self.until_ms.is_none_or(|until| steady_ms <= until)
    }
}

/// How the readings broke: a gap of so many milliseconds, or a reading so
/// many milliseconds earlier than the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    Gap(u64),
    Back(u64),
}

/// A sag that ended, for a second one.
#[derive(Debug, Clone, Copy)]
struct Ended {
    /// When it ended, by the steady clock.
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

/// The guard: its memory between readings. Every time it keeps is by the
/// steady clock ([`GuardReading::steady_ms`]), which begins at zero in every
/// process; none of it is stored: a new process has a new guard.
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
    /// The newest reading's two clocks (steady, Unix), for the gap; `None`
    /// before the first.
    before: Option<(u64, u64)>,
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

    /// When the settling ends, in milliseconds of the steady clock, while
    /// the guard settles: its newest reading was on mains, judged (the
    /// status is `watching` or `trimming`) and taken before the settling's
    /// end. `None` before the first reading and once it judges.
    pub fn settling_until_steady_ms(&self) -> Option<u64> {
        let judging = matches!(self.status, Some((GuardStatus::Watching | GuardStatus::Trimming, _)));
        (judging && self.on_mains && self.read_at_ms < self.settle_until_ms).then_some(self.settle_until_ms)
    }

    /// When the settling ends, for display, in whole seconds since 1970
    /// (rounded up), while the guard settles ([`Guard::settling_until_steady_ms`]):
    /// Unix time now (`unix_ms`) plus what is left of the settling by the
    /// steady clock now (`steady_ms`). It moves when the wall clock is set;
    /// the settling itself does not.
    pub fn settling_until_unix_s(&self, steady_ms: u64, unix_ms: u64) -> Option<u64> {
        let until = self.settling_until_steady_ms()?;
        Some(unix_ms.saturating_add(until.saturating_sub(steady_ms)).div_ceil(1_000))
    }

    /// The newest sag since this guard was made.
    pub fn last_sag(&self) -> Option<Sag> {
        self.last_sag
    }

    /// Says that a limit this guard proposed was stored, at `steady_ms` of
    /// the steady clock: nothing is judged for [`SETTLE_SECONDS`], and the
    /// resting window is gathered anew.
    pub fn learned(&mut self, steady_ms: u64) {
        self.settle(steady_ms);
    }

    /// Begins the settling again from `steady_ms` of the steady clock (after
    /// a limit was learned or forgotten): the runs and the resting window
    /// start anew.
    pub fn settle(&mut self, steady_ms: u64) {
        self.settle_until_ms = steady_ms.saturating_add(ms(SETTLE_SECONDS));
        self.window.clear();
        self.low.clear();
        self.flagged = 0;
        self.flag_said = false;
        self.flag_proposed = false;
    }

    /// What a forget of the learned limit, or a new adapter rating, does
    /// (at `steady_ms` of the steady clock): it settles again
    /// ([`Guard::settle`]), and forgets the evidence ([`Guard::forget_evidence`]).
    /// Until 2026-12-02 a forget only settled: a sag from before it, or
    /// under the adapter before, could prove a limit within seconds of the
    /// settling's end. Returns whether there was evidence.
    pub fn forget(&mut self, steady_ms: u64) -> bool {
        let seen = self.forget_evidence(steady_ms);
        self.settle(steady_ms);
        seen
    }

    /// Forgets every piece of evidence a later reading could use as proof,
    /// without settling again: the sag before (which a second sag is paired
    /// with), the watch on the charge after a sag, and the flagged run. A
    /// sag under way goes on, with its trim and its hold, to its end, which
    /// is then no sag a later one is paired with. What "forget what was
    /// learned" does with nothing learned: no limit changes, so the guard
    /// does not settle again and its state does not change. Returns whether
    /// there was such evidence (as of `steady_ms`).
    pub fn forget_evidence(&mut self, steady_ms: u64) -> bool {
        let pairing = self.sag.is_some_and(|run| !run.forgotten);
        let previous = self.previous.is_some_and(|ended| steady_ms.saturating_sub(ended.end_ms) <= ms(SECOND_SAG_SECONDS));
        let charge = self.charge.is_some_and(|watch| watch.runs_at(steady_ms));
        let seen = previous || charge || self.flagged > 0 || pairing;
        self.flagged = 0;
        self.flag_said = false;
        self.flag_proposed = false;
        self.previous = None;
        self.charge = None;
        if let Some(run) = self.sag.as_mut() {
            run.forgotten = true;
        }
        seen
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
            broken: false,
            status: GuardStatus::Watching,
            reason: None,
            lines: Vec::new(),
        };
        // The gap first, before anything of this reading is judged, so that
        // every length counted below starts after it.
        if let Some((before_ms, before_unix_ms)) = self.before {
            match r.steady_ms.checked_sub(before_ms) {
                Some(since) if since <= ms(GAP_SECONDS) => {}
                Some(since) => self.broke(r, Break::Gap(since), before_unix_ms, &mut a),
                None => self.broke(r, Break::Back(before_ms - r.steady_ms), before_unix_ms, &mut a),
            }
        }
        self.before = Some((r.steady_ms, r.unix_ms));
        self.read_at_ms = r.steady_ms;
        self.draws.push_back(r.draw_mw);
        while self.draws.len() > DRAW_SAMPLES as usize {
            self.draws.pop_front();
        }
        match r.on_ac {
            Some(false) => self.left_mains(r, &mut a),
            Some(true) if !self.on_mains => {
                self.on_mains = true;
                self.settle(r.steady_ms);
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
        if self.sag.is_some_and(|run| r.steady_ms.saturating_sub(run.last_read_ms) >= ms(SAG_UNREAD_SECONDS)) {
            self.end_sag(r, EndHow::Unread, &mut a);
        }
        self.charge_watch(r.steady_ms);
        let holding = self.hold_until_ms.is_some_and(|until| r.steady_ms < until);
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

    /// The watch on the charge while it runs at `steady_ms`; one whose end
    /// has passed is dropped here, so that no step, in whatever order,
    /// counts it.
    fn charge_watch(&mut self, steady_ms: u64) -> Option<&mut ChargeWatch> {
        if self.charge.is_some_and(|watch| !watch.runs_at(steady_ms)) {
            self.charge = None;
        }
        self.charge.as_mut()
    }

    /// The readings broke before `r` (a gap, or `r` earlier than the
    /// reading before, which was taken at `before_unix_ms` of Unix time):
    /// the evidence is forgotten as a forget does, a sag under way ends
    /// unjudged (stamped when it was last seen), its trim and the hold
    /// after a sag end, the draws and the resting window are emptied, and
    /// the guard settles as after the machine comes onto mains (from the
    /// next reading on mains, this one included). Said once.
    fn broke(&mut self, r: &GuardReading, how: Break, before_unix_ms: u64, a: &mut GuardAnswer) {
        a.broken = true;
        self.forget_evidence(r.steady_ms);
        let sag = self.sag.take().map(|run| {
            let mut sag = run.sag;
            sag.ended_at_unix_s = Some(before_unix_ms / 1_000);
            sag
        });
        if let Some(sag) = sag {
            self.last_sag = Some(sag);
            a.sag_ended = true;
        }
        let trimmed = sag.is_some() || self.hold_until_ms.is_some();
        self.hold_until_ms = None;
        self.draws.clear();
        self.settle(r.steady_ms);
        self.on_mains = false;
        a.lines.push(words::broke(how, sag.as_ref(), trimmed));
    }

    /// A reading known to be on battery: a sag ends at once, the resting
    /// window is emptied, every run and the watch on the charge end.
    fn left_mains(&mut self, r: &GuardReading, a: &mut GuardAnswer) {
        self.on_mains = false;
        if self.sag.is_some() {
            self.end_sag(r, EndHow::Battery, a);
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
        let settling = r.steady_ms < self.settle_until_ms;
        let holding = self.hold_until_ms.is_some_and(|until| r.steady_ms < until);
        let back = self.sag.as_mut().map(|run| {
            match r.battery_voltage_mv {
                Some(voltage) => {
                    run.last_read_ms = r.steady_ms;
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
                    self.end_sag(r, EndHow::Back, a);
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
            at_unix_s: r.unix_ms / 1_000,
            resting_mv,
            fall_mv: resting_mv.saturating_sub(deepest),
            draw_mw,
            trimmed_to_mhz: None,
            ended_at_unix_s: None,
        };
        self.sag = Some(SagRun { sag, back: 0, last_read_ms: r.steady_ms, forgotten: false });
        self.last_sag = Some(sag);
        a.new_sag = true;
        a.lines.push(words::sag_recognised(&sag, r));
        self.charge = Some(ChargeWatch { from_percent: r.battery_percent, draw_mw, until_ms: None });
        let before = self.previous.take();
        if let Some(before) = before.filter(|before| r.steady_ms.saturating_sub(before.end_ms) <= ms(SECOND_SAG_SECONDS)) {
            let since_s = r.steady_ms.saturating_sub(before.end_ms) / 1_000;
            let why = words::second_sag(since_s, before.draw_mw, draw_mw);
            self.prove(GuardProof::SecondSag, before.draw_mw.min(draw_mw), &why, r, a);
        }
    }

    /// Ends the sag under way with the reading `r`: its end stamped by Unix
    /// time, the hold, the watch on the charge and the time for a second
    /// sag counted from it by the steady clock.
    fn end_sag(&mut self, r: &GuardReading, how: EndHow, a: &mut GuardAnswer) {
        let Some(run) = self.sag.take() else { return };
        let mut sag = run.sag;
        sag.ended_at_unix_s = Some(r.unix_ms / 1_000);
        self.last_sag = Some(sag);
        let steady_ms = r.steady_ms;
        self.hold_until_ms = Some(steady_ms.saturating_add(ms(HOLD_AFTER_SAG_SECONDS)));
        // A sag from before a forget proves nothing with a later one.
        self.previous = (!run.forgotten).then_some(Ended { end_ms: steady_ms, draw_mw: sag.draw_mw });
        if let Some(watch) = self.charge.as_mut() {
            watch.until_ms = Some(steady_ms.saturating_add(ms(CHARGE_AFTER_SAG_SECONDS)));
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
mod tests_gap;
#[cfg(test)]
mod tests_model;

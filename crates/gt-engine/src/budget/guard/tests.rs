//! The guard's rule alone, reading by reading, with readings the test
//! chooses: each proof, the sag that only trims, the charge and the second
//! sag inside and outside their times, the settling, a battery that goes
//! missing for seconds, the slow fall of a charge that ends, the wobbles of
//! the development laptop at rest, and machines without a voltage or
//! without the flag. Nothing here touches anything.

use gt_core::guard::{learn_step_mw, GuardProof, GuardStatus};

use super::*;

/// When these runs begin, in milliseconds since 1970.
pub(super) const T0: u64 = 1_764_050_000_000;
/// The battery's voltage at rest, as the development laptop showed it.
pub(super) const REST: u32 = 16_185;
/// The total draw limit in use.
pub(super) const LIMIT: u32 = 300_000;
/// The system reserve.
pub(super) const RESERVE: u32 = 31_000;
/// A draw of the pair near the limit: with the reserve, 293 W.
pub(super) const HIGH: u32 = 262_000;
/// A draw far under it: with the reserve, 91 W, under two thirds of 300 W.
pub(super) const LOW_DRAW: u32 = 60_000;
/// A sag's voltage: 0.207 V under the resting value.
pub(super) const SAGGED: u32 = REST - 207;

/// Where the steady clock stands when these runs begin: anything but Unix
/// time, so that a stamp taken from it would show.
pub(super) const S0: u64 = 7_000;

/// A guard with its two clocks, which move on together unless a test sets
/// the wall clock; every limit it proposes is taken as stored.
pub(super) struct Rig {
    pub guard: Guard,
    /// The clock that never goes back.
    pub steady_ms: u64,
    /// The wall clock, Unix time.
    pub unix_ms: u64,
    pub answers: Vec<GuardAnswer>,
    /// Whether a limit proposed is stored (and the guard told so).
    pub stores: bool,
}

impl Rig {
    pub(super) fn new() -> Self {
        Self { guard: Guard::new(), steady_ms: S0, unix_ms: T0, answers: Vec::new(), stores: true }
    }

    /// A rig whose guard has settled after its first minute on mains at
    /// rest, near the limit.
    pub(super) fn settled() -> Self {
        let mut rig = Self::new();
        rig.rest(60);
        assert!(rig.answers.iter().all(|a| a.learn.is_none() && !a.trim));
        rig
    }

    /// A reading on mains with a battery at 100 %, not discharging, at
    /// `voltage`, the pair drawing `draw`.
    pub(super) fn mains(&self, voltage: Option<u32>, draw: Option<u32>) -> GuardReading {
        GuardReading {
            steady_ms: self.steady_ms,
            unix_ms: self.unix_ms,
            on_ac: Some(true),
            battery_present: Some(true),
            discharging: Some(false),
            battery_percent: Some(100),
            battery_voltage_mv: voltage,
            draw_mw: draw,
            reserve_mw: Some(RESERVE),
            limit_mw: Some(LIMIT),
        }
    }

    /// Feeds `reading` at the rig's clocks, which then move on a second.
    pub(super) fn feed(&mut self, reading: GuardReading) -> GuardAnswer {
        let reading = GuardReading { steady_ms: self.steady_ms, unix_ms: self.unix_ms, ..reading };
        let answer = self.guard.feed(&reading);
        if answer.learn.is_some() && self.stores {
            self.guard.learned(self.steady_ms);
        }
        self.steady_ms += 1_000;
        self.unix_ms += 1_000;
        self.answers.push(answer.clone());
        answer
    }

    /// `seconds` readings on mains at `voltage` and `draw`.
    pub(super) fn run(&mut self, seconds: u32, voltage: u32, draw: u32) -> Vec<GuardAnswer> {
        (0..seconds).map(|_| self.feed(self.mains(Some(voltage), Some(draw)))).collect()
    }

    /// `seconds` at rest, near the limit.
    pub(super) fn rest(&mut self, seconds: u32) -> Vec<GuardAnswer> {
        self.run(seconds, REST, HIGH)
    }

    /// A sag of `seconds` low readings at `draw`, then five back: returns
    /// the answers.
    pub(super) fn sag(&mut self, seconds: u32, draw: u32) -> Vec<GuardAnswer> {
        let mut answers = self.run(seconds, SAGGED, draw);
        answers.extend(self.run(SAG_END_SAMPLES, REST, draw));
        answers
    }

    fn learned(&self) -> Vec<LearnedLimit> {
        self.answers.iter().filter_map(|a| a.learn).collect()
    }

    fn said(&self, part: &str) -> usize {
        self.answers.iter().flat_map(|a| &a.lines).filter(|line| line.contains(part)).count()
    }
}

#[test]
fn a_single_sag_only_trims_and_its_hold_ends_after_the_minute() {
    let mut rig = Rig::settled();
    let low = rig.run(SAG_SAMPLES, SAGGED, 251_000);
    assert!(low[..4].iter().all(|a| !a.new_sag && !a.trim));
    let recognised = &low[4];
    assert!(recognised.new_sag && recognised.trim);
    assert_eq!(recognised.status, GuardStatus::Trimming);
    let sag = recognised.sag.unwrap();
    assert_eq!((sag.resting_mv, sag.fall_mv, sag.draw_mw), (REST, 207, 251_000));
    assert_eq!((sag.ended_at_unix_s, sag.trimmed_to_mhz), (None, None));
    let line = &recognised.lines[0];
    assert!(line.contains("fell by 0.207 V under its resting value of 16.185 V for 5 s"), "{line}");
    assert!(line.contains("drew 251.0 W on mains") && line.contains("300.0 W"), "{line}");
    // It lasts, deeper, then comes back.
    let deeper = rig.feed(rig.mains(Some(REST - 260), Some(251_000)));
    assert_eq!(deeper.sag.unwrap().fall_mv, 260);
    rig.run(10, SAGGED, 251_000);
    let back = rig.run(SAG_END_SAMPLES, REST - 70, 251_000);
    assert!(back[..4].iter().all(|a| a.trim && a.sag.unwrap().ended_at_unix_s.is_none()));
    assert!(back[4].sag_ended && back[4].trim);
    let ended = back[4].sag.unwrap().ended_at_unix_s.unwrap();
    // 0.45 % of 16.185 V.
    assert!(back[4].lines[0].contains("back within 0.073 V of 16.185 V"), "{:?}", back[4].lines);
    // Held for the minute after its end, then watching.
    let after = rig.rest(HOLD_AFTER_SAG_SECONDS);
    assert!(after[..59].iter().all(|a| a.trim && a.status == GuardStatus::Trimming));
    assert!(!after[59].trim);
    assert_eq!(after[59].status, GuardStatus::Watching);
    assert_eq!(after[59].sag.unwrap().ended_at_unix_s, Some(ended));
    assert!(rig.learned().is_empty());
}

#[test]
fn the_sag_is_judged_by_the_resting_voltage_of_the_battery_at_hand() {
    // Three cells in series resting at 12.4 V: a fall of 120 mV is 0.97 %
    // of it, and a sag.
    let mut three = Rig::new();
    three.run(60, 12_400, HIGH);
    let low = three.run(SAG_SAMPLES, 12_400 - 120, 251_000);
    assert!(low[..4].iter().all(|a| !a.new_sag && !a.trim));
    assert!(low[4].new_sag && low[4].trim, "{:?}", low[4].lines);
    let sag = low[4].sag.unwrap();
    assert_eq!((sag.resting_mv, sag.fall_mv), (12_400, 120));
    assert!(low[4].lines[0].contains("fell by 0.120 V under its resting value of 12.400 V"), "{:?}", low[4].lines);
    // Its way back is 0.45 % of 12.4 V, 56 mV: 60 mV under is not back yet.
    let near = three.run(SAG_END_SAMPLES, 12_400 - 60, 251_000);
    assert!(near.iter().all(|a| !a.sag_ended));
    let back = three.run(SAG_END_SAMPLES, 12_400 - 50, 251_000);
    assert!(back[4].sag_ended, "{:?}", back[4].lines);
    assert!(back[4].lines[0].contains("back within 0.056 V of 12.400 V"), "{:?}", back[4].lines);
    // On four cells resting at 16.185 V the same 120 mV is 0.74 %: no sag,
    // however long it lasts.
    let mut four = Rig::settled();
    let low = four.run(SAG_SAMPLES * 4, REST - 120, 251_000);
    assert!(low.iter().all(|a| !a.new_sag && !a.trim));
}

#[test]
fn the_flag_on_three_readings_running_near_the_limit_is_proof() {
    let mut rig = Rig::settled();
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    assert!(rig.feed(flagged).learn.is_none());
    assert!(rig.feed(flagged).learn.is_none());
    let third = rig.feed(flagged);
    let learned = third.learn.unwrap();
    // 262 W and 31 W are 293 W; less one band of 300 W, 7.5 W, 285.5 W; in
    // whole watts 285 W.
    assert_eq!((learned.mw, learned.draw_mw, learned.proof), (285_000, HIGH, GuardProof::Discharging));
    assert_eq!(learned.at_unix_s, (T0 + 62_000) / 1_000);
    assert!(learned.mw + learn_step_mw(LIMIT) <= LIMIT);
    assert!(third.lines.iter().any(|line| line.contains("293.0 W, less one band of 7.5 W, in whole watts")), "{:?}", third.lines);
    let line = third.lines.iter().find(|line| line.contains("learns a total draw limit of 285.0 W")).unwrap();
    assert!(line.contains("discharging on mains in 3 readings running") && line.contains("262.0 W"), "{line}");
    // The run goes on: nothing more is learned from it, nor for the minute
    // after the learning.
    for _ in 0..30 {
        assert!(rig.feed(flagged).learn.is_none());
    }
}

#[test]
fn the_flag_draw_is_the_average_of_the_last_five_readings_up_to_the_third_flagged_one() {
    let mut rig = Rig::settled();
    rig.run(2, REST, 240_000);
    let flagged = |rig: &Rig| GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(270_000)) };
    rig.feed(flagged(&rig));
    rig.feed(GuardReading { draw_mw: None, ..flagged(&rig) });
    let third = rig.feed(flagged(&rig));
    // 240, 240, 270, (not read), 270: 255 W; with the reserve 286 W, less 8.
    let learned = third.learn.unwrap();
    assert_eq!((learned.draw_mw, learned.mw), (255_000, 278_000));
    // With no draw read in any of the five, nothing is learned and a line
    // says why, once.
    let mut rig = Rig::settled();
    for _ in 0..2 {
        rig.feed(rig.mains(Some(REST), None));
    }
    for _ in 0..8 {
        rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), None) });
    }
    assert!(rig.learned().is_empty());
    assert_eq!(rig.said("read in none of the last 5"), 1);
}

#[test]
fn the_flag_at_a_low_draw_is_said_once_for_the_run_and_not_learned() {
    let mut rig = Rig::settled();
    rig.run(2, REST, LOW_DRAW);
    for _ in 0..20 {
        rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(LOW_DRAW)) });
    }
    assert!(rig.learned().is_empty());
    let not: Vec<NotLearned> = rig.answers.iter().filter_map(|a| a.not_learned).collect();
    assert_eq!(not.len(), 1);
    assert_eq!((not[0].draw_mw, not[0].proof), (LOW_DRAW, GuardProof::Discharging));
    assert_eq!(rig.said("weak charger or the firmware's own doing"), 1);
    let line = rig.answers.iter().flat_map(|a| &a.lines).find(|l| l.contains("weak charger")).unwrap();
    assert!(line.contains("draw only 60.0 W, 91.0 W with the reserve of 31.0 W") && line.contains("300.0 W"), "{line}");
    // A new run is a new proof, said again.
    rig.run(1, REST, LOW_DRAW);
    for _ in 0..3 {
        rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(LOW_DRAW)) });
    }
    assert_eq!(rig.said("weak charger"), 2);
    assert!(rig.learned().is_empty());
}

#[test]
fn a_proof_whose_limit_would_leave_no_allowance_is_not_learned_and_says_why() {
    // A 65 W adapter and a reserve of 44 W, which leave an allowance of
    // 21 W. The pair draws 1.5 W: with the reserve, 45.5 W, two thirds of
    // 65 W or more, so near the limit. One band (1.6 W) under it is 43 W,
    // under the reserve: learned, it would leave no allowance at all.
    let mut rig = Rig::new();
    let small = |rig: &Rig| GuardReading { reserve_mw: Some(44_000), limit_mw: Some(65_000), ..rig.mains(Some(REST), Some(1_500)) };
    for _ in 0..62 {
        rig.feed(small(&rig));
    }
    for _ in 0..20 {
        rig.feed(GuardReading { discharging: Some(true), ..small(&rig) });
    }
    assert!(rig.learned().is_empty(), "{:?}", rig.learned());
    let not: Vec<NotLearned> = rig.answers.iter().filter_map(|a| a.not_learned).collect();
    assert_eq!(not.len(), 1, "said once for the run");
    assert_eq!((not[0].draw_mw, not[0].proof), (1_500, GuardProof::Discharging));
    let line = rig.answers.iter().flat_map(|a| &a.lines).find(|l| l.contains("is not learned")).unwrap();
    for part in [
        "drew only 1.5 W, with the reserve of 44.0 W that is 45.5 W, less one band of 1.6 W, in whole watts 43.0 W",
        "would leave nothing beside the system reserve",
        "The limit in use stays 65.0 W.",
    ] {
        assert!(line.contains(part), "{part:?} missing from {line}");
    }
    assert_eq!(rig.said("weak charger"), 0, "not the words for a draw far under the limit");
}

#[test]
fn the_charge_falling_during_a_sag_is_proof() {
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, 251_000);
    rig.run(3, SAGGED, 251_000);
    let fell = rig.feed(GuardReading { battery_percent: Some(99), ..rig.mains(Some(SAGGED), Some(251_000)) });
    let learned = fell.learn.unwrap();
    // The sag's draw, 251 W, with 31 W, less 8: 274 W.
    assert_eq!((learned.proof, learned.draw_mw, learned.mw), (GuardProof::ChargeFell, 251_000, 274_000));
    assert!(fell.lines.iter().any(|l| l.contains("charge fell from 100 % to 99 %")), "{:?}", fell.lines);
    // The trim goes on while the sag lasts.
    assert!(fell.trim);
}

#[test]
fn the_charge_falling_within_two_minutes_of_the_sags_end_is_proof_and_later_is_not() {
    for (after_s, proves) in [(100u32, true), (CHARGE_AFTER_SAG_SECONDS - 1, true), (CHARGE_AFTER_SAG_SECONDS + 2, false)] {
        let mut rig = Rig::settled();
        rig.sag(SAG_SAMPLES, 251_000);
        assert!(rig.answers.last().unwrap().sag_ended);
        rig.rest(after_s);
        rig.feed(GuardReading { battery_percent: Some(99), ..rig.mains(Some(REST), Some(HIGH)) });
        let learned = rig.learned();
        assert_eq!(learned.len(), usize::from(proves), "{after_s} s after");
        if proves {
            assert_eq!(learned[0].proof, GuardProof::ChargeFell);
        }
    }
    // A reading on battery in between: not on mains throughout, no proof.
    let mut rig = Rig::settled();
    rig.sag(SAG_SAMPLES, 251_000);
    rig.feed(GuardReading { on_ac: Some(false), ..rig.mains(Some(REST), Some(HIGH)) });
    rig.rest(20);
    rig.feed(GuardReading { battery_percent: Some(99), ..rig.mains(Some(REST), Some(HIGH)) });
    assert!(rig.learned().is_empty());
}

/// Two sags `gap_s` seconds apart (from the first one's end to the second
/// one's recognition), drawing `first` and `second`.
fn two_sags(gap_s: u32, first: u32, second: u32) -> Rig {
    let mut rig = Rig::settled();
    rig.sag(SAG_SAMPLES, first);
    rig.rest(gap_s - SAG_SAMPLES);
    rig.run(SAG_SAMPLES, SAGGED, second);
    rig
}

#[test]
fn a_second_sag_within_ten_minutes_is_proof_and_the_lower_draw_is_learned() {
    let rig = two_sags(300, 262_000, 250_000);
    let learned = rig.learned();
    assert_eq!(learned.len(), 1);
    // The lower of 262 W and 250 W, with 31 W, less 8: 273 W.
    assert_eq!((learned[0].proof, learned[0].draw_mw, learned[0].mw), (GuardProof::SecondSag, 250_000, 273_000));
    assert_eq!(rig.said("the lower of their draws, 262.0 W and 250.0 W"), 1);
    // The other way round, the first one's.
    let rig = two_sags(300, 240_000, 262_000);
    assert_eq!(rig.learned()[0].draw_mw, 240_000);
    // At the edge of the ten minutes, still proof.
    let rig = two_sags(SECOND_SAG_SECONDS, 262_000, 262_000);
    assert_eq!(rig.learned().len(), 1);
}

#[test]
fn a_wall_clock_set_back_or_forward_changes_no_length_only_the_stamps() {
    for shift in [-3_600_000i64, 3_600_000] {
        let mut rig = Rig::settled();
        let sag = rig.sag(SAG_SAMPLES, 262_000);
        let ended = sag.last().unwrap();
        assert!(ended.sag_ended);
        assert_eq!(ended.sag.unwrap().ended_at_unix_s, Some((rig.unix_ms - 1_000) / 1_000));
        // Ten seconds into the hold the wall clock is set by an hour: the
        // hold still ends a minute after the sag, by the steady clock.
        rig.rest(10);
        rig.unix_ms = rig.unix_ms.checked_add_signed(shift).unwrap();
        let hold = rig.rest(HOLD_AFTER_SAG_SECONDS - 10);
        assert!(hold[..49].iter().all(|a| a.trim), "{shift}");
        assert!(!hold[49].trim, "{shift}");
        // A second sag five minutes after the first one's end by the steady
        // clock (an hour and five minutes, or minus fifty-five, by the wall
        // clock) is proof, stamped with the wall clock.
        rig.rest(300 - HOLD_AFTER_SAG_SECONDS - SAG_SAMPLES);
        let second = rig.run(SAG_SAMPLES, SAGGED, 250_000);
        let last = second.last().unwrap();
        assert!(last.new_sag, "{shift}");
        let learned = last.learn.unwrap_or_else(|| panic!("{shift}: {:?}", last.lines));
        assert_eq!(learned.proof, GuardProof::SecondSag);
        let now_s = (rig.unix_ms - 1_000) / 1_000;
        assert_eq!((learned.at_unix_s, last.sag.unwrap().at_unix_s), (now_s, now_s));
        assert!(last.lines.iter().any(|line| line.contains("300 s")), "{shift}: {:?}", last.lines);
    }
}

#[test]
fn a_second_sag_after_ten_minutes_is_no_proof() {
    let rig = two_sags(SECOND_SAG_SECONDS + 1, 262_000, 262_000);
    assert!(rig.learned().is_empty());
    assert_eq!(rig.answers.iter().filter(|a| a.new_sag).count(), 2);
}

#[test]
fn a_sag_at_a_low_draw_is_not_recognised() {
    let mut rig = Rig::settled();
    let answers = rig.run(30, SAGGED, LOW_DRAW);
    assert!(answers.iter().all(|a| !a.new_sag && !a.trim && a.learn.is_none()));
    // Nor where the draw is not read.
    let mut rig = Rig::settled();
    for _ in 0..10 {
        assert!(!rig.feed(rig.mains(Some(SAGGED), None)).new_sag);
    }
}

#[test]
fn nothing_is_judged_for_a_minute_after_the_machine_comes_back_onto_mains() {
    let mut rig = Rig::settled();
    for _ in 0..10 {
        let answer = rig.feed(GuardReading { on_ac: Some(false), discharging: Some(true), ..rig.mains(Some(REST - 400), Some(HIGH)) });
        assert_eq!((answer.status, answer.reason.as_deref()), (GuardStatus::NotWatching, Some(ON_BATTERY)));
    }
    // Back on mains: discharging and sagged for the whole minute, judged
    // nothing.
    let back = rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) });
    assert!(back.lines.iter().any(|l| l.contains("judges nothing for 60 s")), "{:?}", back.lines);
    for _ in 0..(SETTLE_SECONDS - 1) {
        let answer = rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(SAGGED), Some(HIGH)) });
        assert!(answer.learn.is_none() && !answer.new_sag, "{answer:?}");
        assert_eq!(answer.status, GuardStatus::Watching);
    }
    // Then the flag is counted again.
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(SAGGED), Some(HIGH)) };
    rig.feed(flagged);
    rig.feed(flagged);
    assert!(rig.feed(flagged).learn.is_some());
}

#[test]
fn nothing_is_judged_for_a_minute_after_a_learning_and_the_resting_value_is_gathered_anew() {
    let mut rig = Rig::settled();
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    for _ in 0..3 {
        rig.feed(flagged);
    }
    assert_eq!(rig.learned().len(), 1);
    // A sag right after: the minute's values are gathered anew, so none is
    // recognised, and the flag is not counted.
    for _ in 0..SETTLE_SECONDS {
        let answer = rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) });
        assert!(answer.learn.is_none() && !answer.new_sag);
    }
    // The window was gathered during the settling: a sag is judged at once.
    let answers = rig.run(SAG_SAMPLES, SAGGED, HIGH);
    assert!(answers[4].new_sag);
}

#[test]
fn without_a_stored_learning_the_guard_does_not_settle_and_does_not_propose_again() {
    let mut rig = Rig::settled();
    rig.stores = false;
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    for _ in 0..20 {
        rig.feed(flagged);
    }
    assert_eq!(rig.learned().len(), 1);
    // Still judging: a sag is recognised.
    let answers = rig.run(SAG_SAMPLES, SAGGED, HIGH);
    assert!(answers[4].new_sag);
}

#[test]
fn a_battery_missing_for_five_seconds_breaks_every_run_and_proves_nothing() {
    let mut rig = Rig::settled();
    let missing = |rig: &Rig| GuardReading {
        battery_present: Some(false),
        battery_voltage_mv: None,
        battery_percent: None,
        discharging: None,
        ..rig.mains(None, Some(HIGH))
    };
    rig.run(3, SAGGED, HIGH);
    for _ in 0..5 {
        let answer = rig.feed(missing(&rig));
        assert_eq!((answer.status, answer.reason.as_deref()), (GuardStatus::NotWatching, Some(NO_BATTERY)));
    }
    let answers = rig.run(3, SAGGED, HIGH);
    assert!(rig.answers.iter().all(|a| !a.new_sag), "the low run was broken");
    assert!(answers.iter().all(|a| a.learn.is_none()));
    // The flag: two, the battery missing, two.
    let flagged = |rig: &Rig| GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    let mut rig = Rig::settled();
    rig.feed(flagged(&rig));
    rig.feed(flagged(&rig));
    for _ in 0..5 {
        rig.feed(missing(&rig));
    }
    rig.feed(flagged(&rig));
    rig.feed(flagged(&rig));
    assert!(rig.learned().is_empty());
    // A sag under way is not ended by five seconds without the battery.
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    for _ in 0..5 {
        assert!(rig.feed(missing(&rig)).trim);
    }
    assert!(rig.answers.iter().all(|a| !a.sag_ended));
    assert!(rig.run(1, SAGGED, HIGH)[0].sag.unwrap().ended_at_unix_s.is_none());
}

#[test]
fn a_sag_whose_voltage_cannot_be_read_ends_after_ten_seconds_and_on_battery_at_once() {
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    let unread: Vec<GuardAnswer> = (0..SAG_UNREAD_SECONDS).map(|_| rig.feed(rig.mains(None, Some(HIGH)))).collect();
    assert!(unread[..9].iter().all(|a| !a.sag_ended));
    assert!(unread[9].sag_ended, "{:?}", unread[9]);
    assert!(unread[9].lines[0].contains("not been read on mains for 10 s"), "{:?}", unread[9].lines);
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    let off = rig.feed(GuardReading { on_ac: Some(false), ..rig.mains(Some(SAGGED), Some(HIGH)) });
    assert!(off.sag_ended && off.lines[0].contains("went onto battery"), "{off:?}");
    // The hold goes on by the clock; the status says why it is not watching.
    assert!(off.trim);
    assert_eq!(off.status, GuardStatus::NotWatching);
}

#[test]
fn a_slow_fall_of_120_mv_over_three_minutes_never_becomes_a_sag() {
    let mut rig = Rig::settled();
    for second in 0..180u32 {
        let voltage = REST - second * 120 / 180;
        assert!(!rig.feed(rig.mains(Some(voltage), Some(HIGH))).new_sag, "second {second}");
    }
    // And stays down: still none.
    rig.run(120, REST - 120, HIGH);
    assert!(rig.answers.iter().all(|a| !a.new_sag && !a.trim));
}

#[test]
fn the_wobbles_seen_on_the_development_laptop_prove_nothing() {
    let mut rig = Rig::settled();
    rig.run(12, REST - 47, HIGH);
    rig.rest(20);
    rig.run(3, REST - 71, HIGH);
    rig.rest(20);
    assert!(rig.answers.iter().all(|a| !a.new_sag && !a.trim && a.learn.is_none() && a.not_learned.is_none()));
}

#[test]
fn a_machine_without_a_voltage_watches_the_flag_alone() {
    let mut rig = Rig::new();
    let no_voltage = |rig: &Rig, discharging| GuardReading { discharging: Some(discharging), ..rig.mains(None, Some(HIGH)) };
    for _ in 0..SETTLE_SECONDS {
        let answer = rig.feed(no_voltage(&rig, false));
        assert_eq!(answer.status, GuardStatus::Watching);
    }
    for _ in 0..3 {
        rig.feed(no_voltage(&rig, true));
    }
    assert_eq!(rig.learned().len(), 1);
    assert!(rig.answers.iter().all(|a| !a.new_sag));
}

#[test]
fn a_machine_without_the_flag_watches_the_voltage_alone() {
    let mut rig = Rig::new();
    let no_flag = |rig: &Rig, voltage| GuardReading { discharging: None, ..rig.mains(Some(voltage), Some(HIGH)) };
    for _ in 0..SETTLE_SECONDS {
        assert_eq!(rig.feed(no_flag(&rig, REST)).status, GuardStatus::Watching);
    }
    for voltage in [SAGGED; 5].into_iter().chain([REST; 5]).chain([REST; 100]).chain([SAGGED; 5]) {
        rig.feed(no_flag(&rig, voltage));
    }
    assert_eq!(rig.learned().len(), 1);
    assert_eq!(rig.learned()[0].proof, GuardProof::SecondSag);
}

#[test]
fn a_machine_with_neither_cannot_be_watched_and_says_so() {
    let mut rig = Rig::new();
    let neither = GuardReading { discharging: None, ..rig.mains(None, Some(HIGH)) };
    let answer = rig.feed(neither);
    assert_eq!((answer.status, answer.reason.as_deref()), (GuardStatus::NotWatching, Some(NEITHER)));
    assert_eq!(watch_status(Some(true), Some(true), None, None).0, GuardStatus::NotWatching);
    assert_eq!(watch_status(Some(true), Some(true), Some(false), None), (GuardStatus::Watching, None));
    assert_eq!(watch_status(None, Some(true), Some(false), Some(REST)).1.as_deref(), Some(POWER_UNKNOWN));
}

#[test]
fn a_trim_noted_stays_on_the_sag_after_its_end() {
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    rig.guard.note_trim(Some(3_000));
    let answers = rig.sag(2, HIGH);
    let sag = answers.last().unwrap().sag.unwrap();
    assert_eq!(sag.trimmed_to_mhz, Some(3_000));
    assert!(sag.ended_at_unix_s.is_some());
}

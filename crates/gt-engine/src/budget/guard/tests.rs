//! The guard's rule alone, reading by reading, with readings the test
//! chooses: each proof, the sag and its sign, the charge and the second
//! sag inside and outside their times, the settling, a battery that goes
//! missing for seconds, the slow fall of a charge that ends, the wobbles of
//! the development laptop at rest, and machines without a voltage or
//! without the flag. Nothing here touches anything.

use gt_core::guard::{GuardProof, GuardStatus};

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
/// the wall clock.
pub(super) struct Rig {
    pub guard: Guard,
    /// The clock that never goes back.
    pub steady_ms: u64,
    /// The wall clock, Unix time.
    pub unix_ms: u64,
    pub answers: Vec<GuardAnswer>,
}

impl Rig {
    pub(super) fn new() -> Self {
        Self { guard: Guard::new(), steady_ms: S0, unix_ms: T0, answers: Vec::new() }
    }

    /// A rig whose guard has settled after its first minute on mains at
    /// rest, near the limit.
    pub(super) fn settled() -> Self {
        let mut rig = Self::new();
        rig.rest(60);
        assert!(rig.answers.iter().all(|a| a.proof.is_none() && a.sign.begins.is_none()));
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

    /// Every proof acted on, in order.
    pub(super) fn proofs(&self) -> Vec<GuardProof> {
        self.answers.iter().filter_map(|a| a.proof).collect()
    }

    pub(super) fn said(&self, part: &str) -> usize {
        self.answers.iter().flat_map(|a| &a.lines).filter(|line| line.contains(part)).count()
    }
}

#[test]
fn a_sag_begins_the_sign_and_ends_after_five_readings_back() {
    let mut rig = Rig::settled();
    let low = rig.run(SAG_SAMPLES, SAGGED, 251_000);
    assert!(low[..4].iter().all(|a| !a.new_sag && a.sign == SignNow::default()));
    let recognised = &low[4];
    assert!(recognised.new_sag);
    assert_eq!(recognised.sign, SignNow { begins: Some(DrainSign::Sag), shows: true, lasts: true });
    assert_eq!(recognised.proof, None, "a single sag proves nothing");
    let sag = recognised.sag.unwrap();
    assert_eq!((sag.resting_mv, sag.fall_mv, sag.draw_mw, sag.ended_at_unix_s), (REST, 207, 251_000, None));
    assert_eq!(
        recognised.lines,
        ["sag: the battery fell 0.207 V under 16.185 V for 5 s at 251.0 W (reserve 31.0 W, limit 300.0 W)."]
    );
    // It lasts, deeper, then comes back.
    let deeper = rig.feed(rig.mains(Some(REST - 260), Some(251_000)));
    assert_eq!(deeper.sag.unwrap().fall_mv, 260);
    assert!(deeper.sign.shows && deeper.sign.lasts && deeper.sign.begins.is_none());
    rig.run(10, SAGGED, 251_000);
    let back = rig.run(SAG_END_SAMPLES, REST - 70, 251_000);
    assert!(back[..4].iter().all(|a| a.sign.lasts && !a.sign.shows && !a.sag_ended));
    assert!(back[4].sag_ended && !back[4].sign.lasts);
    assert!(back[4].sag.unwrap().ended_at_unix_s.is_some());
    // 0.45 % of 16.185 V.
    assert_eq!(back[4].lines, ["the sag ended (back within 0.073 V of 16.185 V for 5 s); deepest fall 0.260 V."]);
    // For the minute after its end no sag is looked for; then one is.
    let paused = rig.run(HOLD_AFTER_SAG_SECONDS - 1, SAGGED, 251_000);
    assert!(paused.iter().all(|a| !a.new_sag && !a.sign.lasts));
    let after = rig.run(SAG_SAMPLES, SAGGED, 251_000);
    assert!(after[4].new_sag, "{:?}", after[4].lines);
    // A second sag inside ten minutes of the first's end, near the limit:
    // the proof.
    assert_eq!(rig.proofs(), [GuardProof::SecondSag]);
}

#[test]
fn the_sag_is_judged_by_the_resting_voltage_of_the_battery_at_hand() {
    // Three cells in series resting at 12.4 V: a fall of 120 mV is 0.97 %
    // of it, and a sag.
    let mut three = Rig::new();
    three.run(60, 12_400, HIGH);
    let low = three.run(SAG_SAMPLES, 12_400 - 120, 251_000);
    assert!(low[..4].iter().all(|a| !a.new_sag));
    assert!(low[4].new_sag, "{:?}", low[4].lines);
    let sag = low[4].sag.unwrap();
    assert_eq!((sag.resting_mv, sag.fall_mv), (12_400, 120));
    assert!(low[4].lines[0].contains("fell 0.120 V under 12.400 V"), "{:?}", low[4].lines);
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
    assert!(low.iter().all(|a| !a.new_sag && a.sign == SignNow::default()));
}

#[test]
fn the_flag_on_three_readings_running_near_the_limit_is_proof_at_each_and_begins_the_sign() {
    let mut rig = Rig::settled();
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    assert!(rig.feed(flagged).proof.is_none());
    assert!(rig.feed(flagged).proof.is_none());
    let third = rig.feed(flagged);
    assert_eq!(third.proof, Some(GuardProof::Discharging));
    assert_eq!(third.sign.begins, Some(DrainSign::Discharging));
    assert!(third.sign.lasts);
    assert_eq!(
        third.lines,
        ["proof that the battery helps: Windows reports the battery discharging on mains in 3 readings, at 262.0 W \
          with the reserve of 31.0 W."]
    );
    // The run goes on: proof at every reading, said once, shown, begun once.
    for _ in 0..10 {
        let answer = rig.feed(flagged);
        assert_eq!(answer.proof, Some(GuardProof::Discharging));
        assert_eq!(answer.sign, SignNow { begins: None, shows: true, lasts: true });
        assert!(answer.lines.is_empty());
    }
    // Clear in five readings running: the sign ends with the fifth.
    let clear = rig.rest(FLAG_END_SAMPLES);
    assert!(clear[..4].iter().all(|a| a.sign.lasts && !a.sign.shows && a.proof.is_none()));
    assert!(!clear[4].sign.lasts);
    assert_eq!(clear[4].lines, ["the discharging flag is clear in 5 readings: the sign has ended."]);
}

#[test]
fn a_flag_back_inside_the_five_clear_readings_keeps_the_sign() {
    let mut rig = Rig::settled();
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    for _ in 0..3 {
        rig.feed(flagged);
    }
    rig.rest(FLAG_END_SAMPLES - 1);
    let again = rig.feed(flagged);
    assert!(again.sign.shows && again.sign.lasts && again.sign.begins.is_none());
    let clear = rig.rest(FLAG_END_SAMPLES);
    assert!(!clear[4].sign.lasts && clear[3].sign.lasts);
}

#[test]
fn the_flag_draw_is_the_average_of_the_last_five_readings_up_to_the_third_flagged_one() {
    let mut rig = Rig::settled();
    rig.run(2, REST, 240_000);
    let flagged = |rig: &Rig| GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(270_000)) };
    rig.feed(flagged(&rig));
    rig.feed(GuardReading { draw_mw: None, ..flagged(&rig) });
    let third = rig.feed(flagged(&rig));
    // 240, 240, 270, (not read), 270: 255 W.
    assert_eq!(third.draw_mw, Some(255_000));
    assert_eq!(third.proof, Some(GuardProof::Discharging));
    assert!(third.lines[0].contains("at 255.0 W with the reserve of 31.0 W"), "{:?}", third.lines);
    // With no draw read in any of the five, nothing is proved and a line
    // says why, once.
    let mut rig = Rig::settled();
    for _ in 0..2 {
        rig.feed(rig.mains(Some(REST), None));
    }
    for _ in 0..8 {
        rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), None) });
    }
    assert!(rig.proofs().is_empty());
    assert_eq!(rig.said("but the draw is not known"), 1);
}

#[test]
fn the_flag_at_a_low_draw_is_said_once_for_the_run_and_proves_nothing() {
    let mut rig = Rig::settled();
    rig.run(2, REST, LOW_DRAW);
    for _ in 0..20 {
        rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(LOW_DRAW)) });
    }
    assert!(rig.proofs().is_empty());
    assert!(rig.answers.iter().all(|a| a.sign == SignNow::default()));
    assert_eq!(rig.said("not the limit"), 1);
    let line = rig.answers.iter().flat_map(|a| &a.lines).find(|l| l.contains("not the limit")).unwrap();
    assert_eq!(
        line,
        "Windows reports the battery discharging on mains in 3 readings, at only 60.0 W with the reserve of \
         31.0 W, under two thirds of 300.0 W: not the limit, so nothing is done."
    );
    // A new run is said again.
    rig.run(1, REST, LOW_DRAW);
    for _ in 0..3 {
        rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(LOW_DRAW)) });
    }
    assert_eq!(rig.said("not the limit"), 2);
    // Without a reserve or a limit, nothing is judged either.
    let mut rig = Rig::settled();
    for _ in 0..3 {
        rig.feed(GuardReading { discharging: Some(true), reserve_mw: None, ..rig.mains(Some(REST), Some(HIGH)) });
    }
    assert!(rig.proofs().is_empty());
    assert_eq!(rig.said("no reserve or limit is known, so nothing is done"), 1);
}

#[test]
fn the_charge_falling_during_a_sag_is_proof() {
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, 251_000);
    rig.run(3, SAGGED, 251_000);
    let fell = rig.feed(GuardReading { battery_percent: Some(99), ..rig.mains(Some(SAGGED), Some(251_000)) });
    assert_eq!(fell.proof, Some(GuardProof::ChargeFell));
    assert!(fell.lines.iter().any(|l| l.contains("charge fell from 100 % to 99 %") && l.contains("at 251.0 W")), "{:?}", fell.lines);
    // The sign goes on while the sag lasts; the same sag proves it once.
    assert!(fell.sign.lasts);
    let lower = rig.feed(GuardReading { battery_percent: Some(98), ..rig.mains(Some(SAGGED), Some(251_000)) });
    assert_eq!(lower.proof, None);
}

#[test]
fn the_charge_falling_within_two_minutes_of_the_sags_end_is_proof_and_later_is_not() {
    for (after_s, proves) in [(100u32, true), (CHARGE_AFTER_SAG_SECONDS - 1, true), (CHARGE_AFTER_SAG_SECONDS + 2, false)] {
        let mut rig = Rig::settled();
        rig.sag(SAG_SAMPLES, 251_000);
        assert!(rig.answers.last().unwrap().sag_ended);
        rig.rest(after_s);
        rig.feed(GuardReading { battery_percent: Some(99), ..rig.mains(Some(REST), Some(HIGH)) });
        let proofs = rig.proofs();
        assert_eq!(proofs.len(), usize::from(proves), "{after_s} s after");
        if proves {
            assert_eq!(proofs[0], GuardProof::ChargeFell);
        }
    }
    // A reading on battery in between: not on mains throughout, no proof.
    let mut rig = Rig::settled();
    rig.sag(SAG_SAMPLES, 251_000);
    rig.feed(GuardReading { on_ac: Some(false), ..rig.mains(Some(REST), Some(HIGH)) });
    rig.rest(20);
    rig.feed(GuardReading { battery_percent: Some(99), ..rig.mains(Some(REST), Some(HIGH)) });
    assert!(rig.proofs().is_empty());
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
fn a_second_sag_within_ten_minutes_is_proof_at_the_lower_draw() {
    let rig = two_sags(300, 262_000, 250_000);
    assert_eq!(rig.proofs(), [GuardProof::SecondSag]);
    assert_eq!(
        rig.said(
            "proof that the battery helps: a second sag 300 s after the one before (within 600 s), at 262.0 W \
             and 250.0 W, at 250.0 W with the reserve of 31.0 W."
        ),
        1
    );
    // The other way round, the first one's.
    let rig = two_sags(300, 240_000, 262_000);
    assert_eq!(rig.said("at 240.0 W with the reserve"), 1);
    // At the edge of the ten minutes, still proof.
    let rig = two_sags(SECOND_SAG_SECONDS, 262_000, 262_000);
    assert_eq!(rig.proofs().len(), 1);
}

#[test]
fn a_wall_clock_set_back_or_forward_changes_no_length_only_the_stamps() {
    for shift in [-3_600_000i64, 3_600_000] {
        let mut rig = Rig::settled();
        let sag = rig.sag(SAG_SAMPLES, 262_000);
        let ended = sag.last().unwrap();
        assert!(ended.sag_ended);
        assert_eq!(ended.sag.unwrap().ended_at_unix_s, Some((rig.unix_ms - 1_000) / 1_000));
        // Ten seconds into the pause the wall clock is set by an hour: the
        // pause still ends a minute after the sag, by the steady clock.
        rig.rest(10);
        rig.unix_ms = rig.unix_ms.checked_add_signed(shift).unwrap();
        let paused = rig.run(HOLD_AFTER_SAG_SECONDS - 11, SAGGED, 262_000);
        assert!(paused.iter().all(|a| !a.new_sag), "{shift}");
        // A second sag five minutes after the first one's end by the steady
        // clock (an hour and five minutes, or minus fifty-five, by the wall
        // clock) is proof, stamped with the wall clock.
        rig.rest(300 - HOLD_AFTER_SAG_SECONDS - SAG_SAMPLES + 1);
        let second = rig.run(SAG_SAMPLES, SAGGED, 250_000);
        let last = second.last().unwrap();
        assert!(last.new_sag, "{shift}");
        assert_eq!(last.proof, Some(GuardProof::SecondSag), "{shift}: {:?}", last.lines);
        let now_s = (rig.unix_ms - 1_000) / 1_000;
        assert_eq!(last.sag.unwrap().at_unix_s, now_s);
        assert!(last.lines.iter().any(|line| line.contains("300 s")), "{shift}: {:?}", last.lines);
    }
}

#[test]
fn a_second_sag_after_ten_minutes_is_no_proof() {
    let rig = two_sags(SECOND_SAG_SECONDS + 1, 262_000, 262_000);
    assert!(rig.proofs().is_empty());
    assert_eq!(rig.answers.iter().filter(|a| a.new_sag).count(), 2);
}

#[test]
fn a_sag_at_a_low_draw_is_not_recognised() {
    let mut rig = Rig::settled();
    let answers = rig.run(30, SAGGED, LOW_DRAW);
    assert!(answers.iter().all(|a| !a.new_sag && a.sign == SignNow::default() && a.proof.is_none()));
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
        assert_eq!((answer.status, answer.reason.as_deref()), (GuardStatus::CannotWatch, Some(ON_BATTERY)));
        assert!(answer.on_battery);
    }
    // Back on mains: discharging and sagged for the whole minute, judged
    // nothing.
    let back = rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) });
    assert_eq!(back.lines, ["on mains: the drain guard settles for 60 s."]);
    let until = rig.guard.settling_until_unix_s(rig.steady_ms, rig.unix_ms);
    assert_eq!(until, Some((rig.unix_ms - 1_000 + 60_000) / 1_000), "a minute from the reading back");
    for _ in 0..(SETTLE_SECONDS - 1) {
        let answer = rig.feed(GuardReading { discharging: Some(true), ..rig.mains(Some(SAGGED), Some(HIGH)) });
        assert!(answer.proof.is_none() && !answer.new_sag, "{answer:?}");
        assert_eq!(answer.status, GuardStatus::Watching);
    }
    assert!(rig.guard.settling_until_steady_ms().is_some(), "the last second of the minute");
    // Then the flag is counted again.
    let flagged = GuardReading { discharging: Some(true), ..rig.mains(Some(SAGGED), Some(HIGH)) };
    rig.feed(flagged);
    assert_eq!(rig.guard.settling_until_steady_ms(), None, "settled");
    rig.feed(flagged);
    assert!(rig.feed(flagged).proof.is_some());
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
        assert_eq!((answer.status, answer.reason.as_deref()), (GuardStatus::CannotWatch, Some(NO_BATTERY)));
    }
    let answers = rig.run(3, SAGGED, HIGH);
    assert!(rig.answers.iter().all(|a| !a.new_sag), "the low run was broken");
    assert!(answers.iter().all(|a| a.proof.is_none()));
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
    assert!(rig.proofs().is_empty());
    // A sag under way is not ended by five seconds without the battery.
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    for _ in 0..5 {
        assert!(rig.feed(missing(&rig)).sign.lasts);
    }
    assert!(rig.answers.iter().all(|a| !a.sag_ended));
    assert!(rig.run(1, SAGGED, HIGH)[0].sag.unwrap().ended_at_unix_s.is_none());
}

#[test]
fn a_sag_whose_voltage_cannot_be_read_ends_after_ten_seconds_and_on_battery_at_once() {
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    let unread: Vec<GuardAnswer> = (0..SAG_UNREAD_SECONDS).map(|_| rig.feed(rig.mains(None, Some(HIGH)))).collect();
    assert!(unread[..9].iter().all(|a| !a.sag_ended && a.sign.lasts));
    assert!(unread[9].sag_ended && !unread[9].sign.lasts, "{:?}", unread[9]);
    assert_eq!(unread[9].lines, ["the sag ended (no voltage for 10 s); deepest fall 0.207 V."]);
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    let off = rig.feed(GuardReading { on_ac: Some(false), ..rig.mains(Some(SAGGED), Some(HIGH)) });
    assert!(off.sag_ended && off.on_battery, "{off:?}");
    assert_eq!(off.lines, ["the sag ended (on battery); deepest fall 0.207 V."]);
    assert_eq!(off.status, GuardStatus::CannotWatch);
    assert!(!off.sign.lasts);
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
    assert!(rig.answers.iter().all(|a| !a.new_sag && a.sign == SignNow::default()));
}

#[test]
fn the_wobbles_seen_on_the_development_laptop_prove_nothing() {
    let mut rig = Rig::settled();
    rig.run(12, REST - 47, HIGH);
    rig.rest(20);
    rig.run(3, REST - 71, HIGH);
    rig.rest(20);
    assert!(rig.answers.iter().all(|a| !a.new_sag && a.sign == SignNow::default() && a.proof.is_none()));
    assert!(rig.answers.iter().skip(1).all(|a| a.lines.is_empty()), "nothing said after the settling's line");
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
    assert_eq!(rig.proofs(), [GuardProof::Discharging]);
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
    assert_eq!(rig.proofs(), [GuardProof::SecondSag]);
}

#[test]
fn a_machine_with_neither_cannot_be_watched_and_says_so() {
    let mut rig = Rig::new();
    let neither = GuardReading { discharging: None, ..rig.mains(None, Some(HIGH)) };
    let answer = rig.feed(neither);
    assert_eq!((answer.status, answer.reason.as_deref()), (GuardStatus::CannotWatch, Some(NEITHER)));
    assert_eq!(watch_status(Some(true), Some(true), None, None).0, GuardStatus::CannotWatch);
    assert_eq!(watch_status(Some(true), Some(true), Some(false), None), (GuardStatus::Watching, None));
    assert_eq!(watch_status(None, Some(true), Some(false), Some(REST)).1.as_deref(), Some(POWER_UNKNOWN));
    assert_eq!(watch_status(Some(false), Some(true), Some(false), Some(REST)).1.as_deref(), Some(ON_BATTERY));
}

#[test]
fn the_guard_says_when_its_newest_reading_was_taken() {
    let mut rig = Rig::new();
    assert_eq!((rig.guard.read_at_ms(), rig.guard.status()), (None, None));
    rig.rest(1);
    assert_eq!(rig.guard.read_at_ms(), Some(S0));
    assert_eq!(rig.guard.status(), Some((GuardStatus::Watching, None)));
}

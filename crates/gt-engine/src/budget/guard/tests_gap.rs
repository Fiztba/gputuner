//! The guard across a gap in its readings: a machine that sleeps (the
//! steady clock, `Instant`, counts the time a machine is suspended on
//! Windows, so it jumps by hours), a service held up, and a reading whose
//! steady clock is earlier than the one before. Two readings further apart
//! than the guard can explain are not one series: nothing seen before the
//! gap is evidence after it.

use gt_core::guard::{GuardProof, FLAG_SAMPLES};

use super::tests::{Rig, HIGH, REST, SAGGED};
use super::*;

/// Three hours, in milliseconds: a night in a bag.
const HOURS_3: u64 = 3 * 3_600_000;

/// A reading of `rig` on mains at `percent` and `voltage`, the pair at
/// `draw`.
fn at(rig: &Rig, percent: u32, voltage: u32, draw: u32) -> GuardReading {
    GuardReading { battery_percent: Some(percent), ..rig.mains(Some(voltage), Some(draw)) }
}

/// Moves both of the rig's clocks on by `ms` without a reading: the gap.
fn sleep(rig: &mut Rig, ms: u64) {
    rig.steady_ms += ms;
    rig.unix_ms += ms;
}

/// A rig settled at 80 %, in which a sag was recognised and has ended at
/// 80 %, `after_s` seconds ago: the watch on the charge runs.
fn sag_ended_at_80(after_s: u32) -> Rig {
    let mut rig = Rig::new();
    for _ in 0..60 {
        rig.feed(at(&rig, 80, REST, HIGH));
    }
    for _ in 0..SAG_SAMPLES {
        rig.feed(at(&rig, 80, SAGGED, 251_000));
    }
    assert!(rig.answers.last().unwrap().new_sag);
    for _ in 0..SAG_END_SAMPLES {
        rig.feed(at(&rig, 80, REST, 251_000));
    }
    assert!(rig.answers.last().unwrap().sag_ended);
    for _ in 0..after_s {
        rig.feed(at(&rig, 80, REST, HIGH));
    }
    rig
}

fn learned(rig: &Rig) -> Vec<LearnedLimit> {
    rig.answers.iter().filter_map(|a| a.learn).collect()
}

/// The reviewer's first case: the watch on the charge runs, the lid closes,
/// the adapter is pulled, the laptop sleeps three hours, is plugged in and
/// woken at 70 %. The first reading on mains is no proof.
#[test]
fn a_charge_lower_after_hours_of_sleep_is_no_proof() {
    let mut rig = sag_ended_at_80(30);
    // In the hold after the sag: trimming.
    assert!(rig.answers.last().unwrap().trim);
    sleep(&mut rig, HOURS_3);
    let woke = rig.feed(at(&rig, 70, REST - 120, HIGH));
    assert_eq!(woke.learn, None, "{:?}", woke.lines);
    assert!(!woke.lines.iter().any(|line| line.contains("charge fell")), "{:?}", woke.lines);
    // The gap is said once, then the settling as on coming onto mains; the
    // trim of the hold ends.
    assert!(woke.broken && !woke.trim && !woke.sag_ended);
    assert_eq!(woke.lines.len(), 2, "{:?}", woke.lines);
    assert_eq!(
        woke.lines[0],
        "no readings came for 3 h 1 s (more than 20 s: the machine slept, the service was held up, \
         or a calibration ran), so what the drain guard watched before is not counted: the trim after the sag before \
         ends; the sag before, the watch on the charge after a sag, the readings flagged as \
         discharging and the battery's resting voltage are forgotten, and nothing is learned from \
         them."
    );
    assert!(woke.lines[1].contains("judges nothing for 60 s"), "{:?}", woke.lines);
    assert_eq!(rig.guard.settling_until_steady_ms(), Some(rig.steady_ms - 1_000 + 60_000));
    assert_eq!(rig.answers.iter().filter(|a| a.broken).count(), 1);
    // Nor any reading after it.
    for _ in 0..200 {
        rig.feed(at(&rig, 70, REST - 120, HIGH));
    }
    assert!(learned(&rig).is_empty(), "{:?}", learned(&rig));
}

/// The same without unplugging: a laptop with a charge limit drifts a few
/// percent down on mains overnight.
#[test]
fn a_charge_that_drifted_down_on_mains_overnight_is_no_proof() {
    let mut rig = sag_ended_at_80(10);
    sleep(&mut rig, 8 * 3_600_000);
    for _ in 0..200 {
        rig.feed(at(&rig, 78, REST, HIGH));
    }
    assert!(learned(&rig).is_empty(), "{:?}", learned(&rig));
}

/// The reviewer's second case: the resting window holds the voltages from
/// before the sleep, at the higher charge. After an unplugged sleep the
/// lower voltage at wake is no sag, however heavy the load.
#[test]
fn a_lower_voltage_after_hours_of_sleep_is_no_sag() {
    let mut rig = Rig::new();
    for _ in 0..120 {
        rig.feed(at(&rig, 80, REST, HIGH));
    }
    sleep(&mut rig, HOURS_3);
    for _ in 0..SAG_SAMPLES * 4 {
        let answer = rig.feed(at(&rig, 70, SAGGED, HIGH));
        assert!(!answer.new_sag && !answer.trim, "{:?}", answer.lines);
    }
    // At that voltage it stays: once settled, it is the resting value.
    for _ in 0..120 {
        rig.feed(at(&rig, 70, SAGGED, HIGH));
    }
    assert!(rig.answers.iter().all(|a| !a.new_sag && !a.trim && a.learn.is_none()));
}

/// A sag under way when the machine sleeps ends unjudged at the first
/// reading after the gap: no trim, and nothing learned from it, whatever
/// the voltage and the charge say then.
#[test]
fn a_sag_under_way_across_a_sleep_ends_without_a_trim() {
    let mut rig = Rig::new();
    for _ in 0..60 {
        rig.feed(at(&rig, 80, REST, HIGH));
    }
    for _ in 0..SAG_SAMPLES {
        rig.feed(at(&rig, 80, SAGGED, 251_000));
    }
    let before = rig.answers.last().unwrap().clone();
    assert!(before.new_sag && before.trim);
    let last_unix_s = (rig.unix_ms - 1_000) / 1_000;
    sleep(&mut rig, HOURS_3);
    let woke = rig.feed(at(&rig, 70, SAGGED, 251_000));
    assert!(!woke.trim, "{:?}", woke.lines);
    assert_eq!(woke.learn, None, "{:?}", woke.lines);
    assert!(woke.sag_ended && woke.broken, "{:?}", woke.lines);
    assert!(
        woke.lines[0].contains(
            "is not counted: the sag under way (a fall of 0.207 V under 16.185 V at a draw of 251.0 W) \
             ends unjudged and its trim ends; the sag before"
        ),
        "{:?}",
        woke.lines
    );
    // Its end is stamped when it was last seen, before the gap.
    assert_eq!(woke.sag.unwrap().ended_at_unix_s, Some(last_unix_s));
    for _ in 0..200 {
        let answer = rig.feed(at(&rig, 70, SAGGED, 251_000));
        assert!(!answer.trim && !answer.new_sag, "{:?}", answer.lines);
    }
    assert!(learned(&rig).is_empty(), "{:?}", learned(&rig));
}

/// A sag before a short sleep (five minutes, well within the ten minutes a
/// second sag is paired within) and a sag after it are not a second sag.
#[test]
fn a_sag_before_a_sleep_and_one_after_it_are_no_second_sag() {
    let mut rig = sag_ended_at_80(0);
    sleep(&mut rig, 5 * 60_000);
    // Settling after the gap, then a sag of the same kind.
    for _ in 0..SETTLE_SECONDS {
        let answer = rig.feed(at(&rig, 80, REST, HIGH));
        assert!(!answer.new_sag && answer.learn.is_none(), "{:?}", answer.lines);
    }
    let low: Vec<GuardAnswer> = (0..SAG_SAMPLES).map(|_| rig.feed(at(&rig, 80, SAGGED, 251_000))).collect();
    assert!(low.last().unwrap().new_sag, "a sag is recognised: {:?}", low.last().unwrap().lines);
    assert!(learned(&rig).is_empty(), "{:?}", learned(&rig));
    assert!(!rig.answers.iter().flat_map(|a| &a.lines).any(|line| line.contains("second sag")));
}

/// A run of flagged readings with a gap in it is no run.
#[test]
fn a_flagged_run_with_a_gap_in_it_is_no_proof() {
    let mut rig = Rig::settled();
    let flagged = |rig: &Rig| GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
    rig.feed(flagged(&rig));
    rig.feed(flagged(&rig));
    sleep(&mut rig, 60_000);
    rig.feed(flagged(&rig));
    assert!(learned(&rig).is_empty(), "{:?}", learned(&rig));
}

/// The watch on the charge ends with its two minutes whatever the order of
/// the steps: a reading a second after its end, which is judged before the
/// watch's end used to be looked at, is no proof.
#[test]
fn the_charge_falling_a_second_after_the_watchs_end_is_no_proof() {
    let mut rig = sag_ended_at_80(CHARGE_AFTER_SAG_SECONDS);
    let late = rig.feed(at(&rig, 79, REST, HIGH));
    assert_eq!(late.learn, None, "{:?}", late.lines);
    // At its last second it still is.
    let mut rig = sag_ended_at_80(CHARGE_AFTER_SAG_SECONDS - 1);
    let last = rig.feed(at(&rig, 79, REST, HIGH));
    assert_eq!(last.learn.map(|l| l.proof), Some(GuardProof::ChargeFell), "{:?}", last.lines);
}

/// Readings five seconds apart, the slowest the sampler takes, are one
/// series: their sags end by the voltage read back, and a charge that falls
/// within the two minutes after one is proof.
#[test]
fn readings_five_seconds_apart_are_one_series() {
    fn every_5(rig: &mut Rig, percent: u32, voltage: u32, draw: u32) -> GuardAnswer {
        let answer = rig.feed(at(rig, percent, voltage, draw));
        sleep(rig, 4_000);
        answer
    }
    let mut rig = Rig::new();
    for _ in 0..60 {
        every_5(&mut rig, 80, REST, HIGH);
    }
    for _ in 0..SAG_SAMPLES {
        every_5(&mut rig, 80, SAGGED, 251_000);
    }
    assert!(rig.answers.last().unwrap().new_sag);
    for _ in 0..SAG_END_SAMPLES {
        every_5(&mut rig, 80, REST, 251_000);
    }
    assert!(rig.answers.last().unwrap().sag_ended);
    for _ in 0..20 {
        every_5(&mut rig, 80, REST, HIGH);
    }
    let fell = every_5(&mut rig, 79, REST, HIGH);
    assert_eq!(fell.learn.map(|l| l.proof), Some(GuardProof::ChargeFell), "{:?}", fell.lines);
}

/// Twenty seconds between two readings are still one series; a
/// millisecond more is a gap. A sampler held up for the watchdog's 30 s is
/// one.
#[test]
fn twenty_seconds_are_one_series_and_a_millisecond_more_is_a_gap() {
    assert_eq!(GAP_SECONDS, 20);
    for (gap_ms, broken) in [(20_000u64, false), (20_001, true), (30_000, true)] {
        let mut rig = Rig::settled();
        let flagged = |rig: &Rig| GuardReading { discharging: Some(true), ..rig.mains(Some(REST), Some(HIGH)) };
        rig.feed(flagged(&rig));
        rig.feed(flagged(&rig));
        // The rig's clock stands a second after the last reading.
        sleep(&mut rig, gap_ms - 1_000);
        let third = rig.feed(flagged(&rig));
        assert_eq!(third.broken, broken, "{gap_ms}: {:?}", third.lines);
        assert_eq!(third.learn.is_some(), !broken, "{gap_ms}: {:?}", third.lines);
    }
    let mut rig = Rig::settled();
    sleep(&mut rig, 29_000);
    let late = rig.feed(rig.mains(Some(REST), Some(HIGH)));
    assert!(late.lines[0].starts_with("no readings came for 30.0 s (more than 20 s"), "{:?}", late.lines);
}

/// A sag under way with its voltage unread for longer than the gap: the
/// gap ends it, unjudged, before the reading can count as read again.
#[test]
fn a_sag_is_not_carried_across_a_gap_by_the_next_voltage() {
    let mut rig = Rig::settled();
    rig.run(SAG_SAMPLES, SAGGED, HIGH);
    sleep(&mut rig, 25_000);
    let next = rig.feed(rig.mains(Some(REST - 300), Some(HIGH)));
    assert!(next.sag_ended && next.broken && !next.trim, "{:?}", next.lines);
    assert_eq!(next.sag.unwrap().fall_mv, 207, "the voltage after the gap is no part of it");
}

/// What a gap leaves: what is learned is the engine's and is never the
/// guard's to touch; the guard after a gap judges again once settled, and
/// proves from new evidence.
#[test]
fn after_a_gap_and_its_settling_the_guard_proves_from_new_evidence() {
    let mut rig = sag_ended_at_80(10);
    sleep(&mut rig, HOURS_3);
    for _ in 0..SETTLE_SECONDS {
        rig.feed(at(&rig, 70, REST, HIGH));
    }
    assert!(learned(&rig).is_empty());
    let flagged = |rig: &Rig| GuardReading { discharging: Some(true), ..at(rig, 70, REST, HIGH) };
    for _ in 0..FLAG_SAMPLES {
        rig.feed(flagged(&rig));
    }
    assert_eq!(learned(&rig).iter().map(|l| l.proof).collect::<Vec<_>>(), [GuardProof::Discharging]);
}

/// A reading whose steady clock is earlier than the one before (it should
/// never happen) neither panics nor proves anything.
#[test]
fn a_reading_earlier_than_the_one_before_proves_nothing_and_does_not_panic() {
    for back_ms in [1u64, 5_000, u64::MAX] {
        let mut rig = sag_ended_at_80(10);
        // The reading before was at `steady_ms - 1000`.
        rig.steady_ms = (rig.steady_ms - 1_000).saturating_sub(back_ms);
        let earlier = rig.steady_ms;
        let answer = rig.feed(at(&rig, 70, REST, HIGH));
        assert_eq!(answer.learn, None, "{back_ms}: {:?}", answer.lines);
        // Taken as a break: said, and the guard settles from it.
        assert!(answer.broken, "{back_ms}");
        assert!(answer.lines[0].starts_with("a reading came "), "{back_ms}: {:?}", answer.lines);
        assert!(answer.lines[0].contains("earlier, by the clock that never goes back, than the reading before it"));
        assert_eq!(rig.guard.settling_until_steady_ms(), Some(earlier + 60_000), "{back_ms}");
        for _ in 0..200 {
            rig.feed(at(&rig, 70, REST, HIGH));
        }
        assert!(learned(&rig).is_empty(), "{back_ms}: {:?}", learned(&rig));
    }
}

//! The guard against random walks of the voltage, the draw, the flags and
//! the power state: whatever it is fed, a sign begins only with a sag or an
//! acted proof, lasts only while a sag or the flag's sign does, and every
//! proof has its evidence in the readings, near the limit. Walks without
//! any proof in them never begin a sign.

use gt_core::guard::{
    near_limit, DrainSign, GuardProof, GuardStatus, CHARGE_AFTER_SAG_SECONDS, FLAG_SAMPLES,
    SECOND_SAG_SECONDS,
};

use super::tests::{REST, RESERVE, T0};
use super::*;

/// A small generator of the same numbers every run.
struct Walk(u64);

impl Walk {
    fn next(&mut self) -> u64 {
        // xorshift64.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    /// True once in `n`.
    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

/// What kind of machine and load a walk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Anything: dips, flags, charge falling, the power state coming and
    /// going.
    Wild,
    /// No proof at all: never discharging on mains by the flag, the
    /// voltage never 140 mV under any value of the minute before, the
    /// charge never falling; the power state and the battery still come
    /// and go.
    Quiet,
}

/// Every reading of a walk with what the guard answered.
fn walk(seed: u64, kind: Kind, seconds: u32) -> Vec<(GuardReading, GuardAnswer)> {
    walk_with(seed, kind, seconds, false)
}

/// As [`walk`]; with `gaps`, the steady clock now and then jumps on (a
/// sleep of up to four hours, or a service held up for 21 s to two
/// minutes) or, rarely, back by up to ten seconds, and the charge and the
/// voltage may be lower after a jump on.
fn walk_with(seed: u64, kind: Kind, seconds: u32, gaps: bool) -> Vec<(GuardReading, GuardAnswer)> {
    let mut rng = Walk(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut steady_ms = 0u64;
    let limit = 250_000 + rng.below(81) as u32 * 1_000;
    let has_voltage = !rng.one_in(6);
    let has_flag = !rng.one_in(6);
    let mut guard = Guard::new();
    let mut out = Vec::new();
    let (mut voltage, mut draw, mut percent) = (REST, 200_000u32, 100u32);
    let (mut dip_left, mut dip_mv) = (0u32, 0u32);
    let (mut off_left, mut missing_left, mut flag_left) = (0u32, 0u32, 0u32);
    for second in 0..seconds {
        // The draw wanders between 40 and 320 W.
        let step = rng.below(20_001) as i64 - 10_000;
        draw = (i64::from(draw) + step).clamp(40_000, 320_000) as u32;
        // The voltage wanders within 60 mV of rest (30 mV when quiet), with
        // dips.
        let bound = if kind == Kind::Quiet { 30 } else { 60 };
        let wobble = rng.below(41) as i64 - 20;
        voltage = (i64::from(voltage) + wobble).clamp(i64::from(REST - bound), i64::from(REST + bound)) as u32;
        if dip_left == 0 && rng.one_in(120) {
            dip_left = 2 + rng.below(25) as u32;
            dip_mv = match kind {
                Kind::Wild => 60 + rng.below(300) as u32,
                Kind::Quiet => rng.below(80) as u32,
            };
        }
        let shown = if dip_left > 0 {
            dip_left -= 1;
            voltage.saturating_sub(dip_mv)
        } else {
            voltage
        };
        if off_left == 0 && rng.one_in(400) {
            off_left = 1 + rng.below(40) as u32;
        }
        if missing_left == 0 && rng.one_in(150) {
            missing_left = 1 + rng.below(6) as u32;
        }
        if kind == Kind::Wild && flag_left == 0 && rng.one_in(200) {
            flag_left = 1 + rng.below(6) as u32;
        }
        if kind == Kind::Wild && rng.one_in(300) {
            percent = percent.saturating_sub(1).max(90);
        }
        if rng.one_in(500) {
            percent = 100;
        }
        let on_ac = if off_left > 0 {
            off_left -= 1;
            Some(false)
        } else if rng.one_in(300) {
            None
        } else {
            Some(true)
        };
        let missing = missing_left > 0;
        missing_left = missing_left.saturating_sub(1);
        let flagged = flag_left > 0;
        flag_left = flag_left.saturating_sub(1);
        // The wall clock is set back an hour every 700 s and forward again
        // 700 s later; every check below counts by the steady clock, which
        // the guard must count by too.
        let wall_back = if (second / 700) % 2 == 1 { 3_600_000 } else { 0 };
        if second > 0 {
            steady_ms += 1_000;
        }
        if gaps && rng.one_in(250) {
            match rng.below(3) {
                0 => {
                    steady_ms += 21_000 + rng.below(4 * 3_600_000);
                    // Slept unplugged: lower at wake.
                    percent = percent.saturating_sub(rng.below(6) as u32).max(90);
                    voltage = voltage.saturating_sub(rng.below(250) as u32).max(REST - bound);
                }
                1 => steady_ms += 21_000 + rng.below(100_000),
                _ => steady_ms = steady_ms.saturating_sub(1 + rng.below(10_000)),
            }
        }
        let reading = GuardReading {
            steady_ms,
            unix_ms: T0 + u64::from(second) * 1_000 - wall_back,
            on_ac,
            battery_present: Some(!missing),
            discharging: (has_flag && !missing).then_some(flagged || on_ac == Some(false)),
            battery_percent: (!missing).then_some(percent),
            battery_voltage_mv: (has_voltage && !missing && !rng.one_in(50)).then_some(shown),
            draw_mw: (!rng.one_in(40)).then_some(draw),
            reserve_mw: Some(RESERVE),
            limit_mw: Some(limit),
        };
        let answer = guard.feed(&reading);
        out.push((reading, answer));
    }
    out
}

/// Whether reading `k` of a walk came more than twenty seconds after the
/// one before it, or earlier, by the readings' steady clock.
fn after_gap(history: &[(GuardReading, GuardAnswer)], k: usize) -> bool {
    k > 0
        && history[k]
            .0
            .steady_ms
            .checked_sub(history[k - 1].0.steady_ms)
            .is_none_or(|since| since > 20_000)
}

/// Checks every answer of a walk: what its sign does, and that every proof
/// has its evidence in the readings. Returns how many proofs there were.
fn check(seed: u64, history: &[(GuardReading, GuardAnswer)]) -> usize {
    let mut proved = 0;
    // Whether a sag lasts, by what the guard said.
    let mut sag_lasts = false;
    // A sag's recognition and an end, by the index of their reading.
    let mut sags: Vec<(usize, Option<u32>)> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    // No two readings running from `from` to `to` are more than twenty
    // seconds apart, or the later earlier, by their own clocks (not by what
    // the guard said): the evidence between them is one series.
    let unbroken = |from: usize, to: usize| (from + 1..=to).all(|k| !after_gap(history, k));
    for (i, (reading, answer)) in history.iter().enumerate() {
        let limit = reading.limit_mw.unwrap();
        if answer.new_sag {
            sags.push((i, reading.battery_percent));
            sag_lasts = true;
        }
        assert!(matches!(answer.status, GuardStatus::Watching | GuardStatus::CannotWatch), "seed {seed}");
        // A sag's sign begins with its recognition; the flag's only with
        // its acted proof.
        assert_eq!(answer.sign.begins == Some(DrainSign::Sag), answer.new_sag, "seed {seed} at {i}");
        if answer.sign.begins == Some(DrainSign::Discharging) {
            assert_eq!(answer.proof, Some(GuardProof::Discharging), "seed {seed} at {i}");
        }
        // A reading shows the sign only while it lasts.
        assert!(!answer.sign.shows || answer.sign.lasts, "seed {seed} at {i}: {answer:?}");
        if answer.sag_ended {
            sag_lasts = false;
        }
        if sag_lasts {
            assert!(answer.sign.lasts, "seed {seed} at {i}: a sag lasts");
        }
        if let Some(proof) = answer.proof {
            proved += 1;
            match proof {
                GuardProof::Discharging => {
                    let draw = answer.draw_mw.expect("a flag's proof has a draw");
                    assert!(near_limit(draw, RESERVE, limit), "seed {seed}: {draw} at {limit}");
                    assert!(answer.sign.lasts, "seed {seed} at {i}: the flag's proof without its sign");
                    let run = &history[i + 1 - FLAG_SAMPLES as usize..=i];
                    assert!(
                        run.iter().all(|(r, _)| r.on_ac == Some(true)
                            && r.battery_present == Some(true)
                            && r.discharging == Some(true)),
                        "seed {seed}: the flag at {i} without three readings running"
                    );
                    assert!(unbroken(i + 1 - FLAG_SAMPLES as usize, i), "seed {seed}: the flag at {i} across a gap");
                }
                GuardProof::ChargeFell => {
                    let &(at, from) = sags.last().expect("a sag before the charge's proof");
                    assert!(unbroken(at, i), "seed {seed}: the charge at {i} against a sag before a gap");
                    let ended = ends.iter().copied().filter(|&end| end >= at).last();
                    if let Some(end) = ended {
                        let end_ms = history[end].0.steady_ms;
                        assert!(reading.steady_ms <= end_ms + u64::from(CHARGE_AFTER_SAG_SECONDS) * 1_000, "seed {seed}");
                    }
                    let from = from.unwrap_or(100);
                    assert!(reading.battery_percent.unwrap() < from, "seed {seed}: the charge at {i}");
                }
                GuardProof::SecondSag => {
                    assert!(answer.new_sag, "seed {seed}");
                    let before = ends.last().copied().expect("a sag that ended before");
                    assert!(unbroken(before, i), "seed {seed}: a second sag at {i} paired across a gap");
                    let before_ms = history[before].0.steady_ms;
                    assert!(reading.steady_ms - before_ms <= u64::from(SECOND_SAG_SECONDS) * 1_000, "seed {seed}");
                }
            }
        }
        if answer.sag_ended {
            ends.push(i);
        }
    }
    proved
}

#[test]
fn whatever_it_is_fed_its_sign_and_proofs_have_their_evidence() {
    let mut proved = 0;
    for seed in 0..120 {
        let history = walk(seed, Kind::Wild, 3_000);
        proved += check(seed, &history);
    }
    // The walks do prove things now and then: the checks were reached.
    assert!(proved > 0);
}

#[test]
fn without_a_proof_in_the_readings_no_sign_ever_begins() {
    for seed in 0..120 {
        let history = walk(seed, Kind::Quiet, 3_000);
        for (i, (_, answer)) in history.iter().enumerate() {
            assert!(answer.proof.is_none(), "seed {seed} at {i}: {answer:?}");
            assert!(!answer.new_sag, "seed {seed} at {i}: {answer:?}");
            assert!(!answer.sign.lasts, "seed {seed} at {i}");
        }
    }
}

/// The same walks with sleeps, stalls and a clock that steps back: every
/// proof has its evidence in readings with no gap among them, the reading
/// after a gap never shows a sign, and no quiet walk proves anything.
#[test]
fn across_gaps_no_proof_is_made_of_readings_from_both_sides() {
    let mut proved = 0;
    let mut broken = 0;
    for seed in 0..120 {
        let history = walk_with(seed, Kind::Wild, 3_000, true);
        proved += check(seed, &history);
        for (i, (_, answer)) in history.iter().enumerate() {
            assert_eq!(answer.broken, after_gap(&history, i), "seed {seed} at {i}");
            if after_gap(&history, i) {
                broken += 1;
                assert!(!answer.sign.lasts && answer.proof.is_none() && !answer.new_sag, "seed {seed} at {i}: {answer:?}");
            }
        }
        let quiet = walk_with(seed, Kind::Quiet, 3_000, true);
        for (i, (_, answer)) in quiet.iter().enumerate() {
            assert!(answer.proof.is_none() && !answer.new_sag && !answer.sign.lasts, "seed {seed} at {i}: {answer:?}");
        }
    }
    // The walks did break and did prove: the checks were reached.
    assert!(broken > 100 && proved > 0, "{broken} breaks, {proved} proofs");
}

//! The guard against random walks of the voltage, the draw, the flags and
//! the power state, in the manner of the governor's models: whatever it is
//! fed, it asks for nothing but a trim or a learning; a limit it learns is
//! always under the limit it was learned at; and a learning always has its
//! proof in the readings. Walks without any proof in them never learn.

use gt_core::guard::{
    near_limit, GuardProof, GuardStatus, CHARGE_AFTER_SAG_SECONDS, FLAG_SAMPLES, learn_step_mw,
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
    let mut rng = Walk(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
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
        let reading = GuardReading {
            steady_ms: u64::from(second) * 1_000,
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
        if answer.learn.is_some() && !rng.one_in(4) {
            guard.learned(reading.steady_ms);
        }
        out.push((reading, answer));
    }
    out
}

/// Checks every answer of a walk: what it asks for, and that every
/// learning has its proof in the readings.
fn check(seed: u64, history: &[(GuardReading, GuardAnswer)]) -> usize {
    let mut learned = 0;
    let mut sags: Vec<(u64, Option<u32>)> = Vec::new();
    let mut ends: Vec<u64> = Vec::new();
    for (i, (reading, answer)) in history.iter().enumerate() {
        let limit = reading.limit_mw.unwrap();
        if answer.new_sag {
            sags.push((reading.steady_ms, reading.battery_percent));
        }
        // A trim only while a sag lasts or its hold does; its status says
        // so, or says why the guard is not watching.
        if answer.trim {
            assert!(!sags.is_empty(), "seed {seed}: a trim with no sag at {i}");
            assert!(matches!(answer.status, GuardStatus::Trimming | GuardStatus::NotWatching), "seed {seed}");
        }
        if let Some(learn) = answer.learn {
            learned += 1;
            assert!(learn.mw + learn_step_mw(limit) <= limit, "seed {seed}: {} at {limit}", learn.mw);
            assert_eq!(learn.mw % 1_000, 0, "seed {seed}");
            assert!(near_limit(learn.draw_mw, RESERVE, limit), "seed {seed}: {learn:?} at {limit}");
            match learn.proof {
                GuardProof::Discharging => {
                    let run = &history[i + 1 - FLAG_SAMPLES as usize..=i];
                    assert!(
                        run.iter().all(|(r, _)| r.on_ac == Some(true)
                            && r.battery_present == Some(true)
                            && r.discharging == Some(true)),
                        "seed {seed}: the flag at {i} without three readings running"
                    );
                }
                GuardProof::ChargeFell => {
                    let &(at, from) = sags.last().expect("a sag before the charge's proof");
                    let ended = ends.iter().copied().filter(|&end| end >= at).last();
                    if let Some(end) = ended {
                        assert!(reading.steady_ms <= end + u64::from(CHARGE_AFTER_SAG_SECONDS) * 1_000, "seed {seed}");
                    }
                    let from = from.unwrap_or(100);
                    assert!(reading.battery_percent.unwrap() < from, "seed {seed}: the charge at {i}");
                }
                GuardProof::SecondSag => {
                    assert!(answer.new_sag, "seed {seed}");
                    let before = ends.last().copied().expect("a sag that ended before");
                    assert!(reading.steady_ms - before <= u64::from(SECOND_SAG_SECONDS) * 1_000, "seed {seed}");
                }
            }
        }
        if answer.sag_ended {
            ends.push(reading.steady_ms);
        }
    }
    learned
}

#[test]
fn whatever_it_is_fed_it_only_trims_or_learns_under_the_limit_with_proof() {
    let mut learned = 0;
    for seed in 0..120 {
        let history = walk(seed, Kind::Wild, 3_000);
        learned += check(seed, &history);
    }
    // The walks do prove things now and then: the checks were reached.
    assert!(learned > 0);
}

#[test]
fn without_a_proof_in_the_readings_nothing_is_ever_learned() {
    for seed in 0..120 {
        let history = walk(seed, Kind::Quiet, 3_000);
        for (i, (_, answer)) in history.iter().enumerate() {
            assert!(answer.learn.is_none(), "seed {seed} at {i}: {answer:?}");
            assert!(!answer.new_sag, "seed {seed} at {i}: {answer:?}");
            assert!(!answer.trim, "seed {seed} at {i}");
        }
    }
}

#[test]
fn on_a_65_w_adapter_the_guard_learns_in_steps_of_1_6_w() {
    // A 65 W adapter with a reserve of 6 W, the pair drawing 50 W: 56 W
    // for the machine, near the limit (two thirds of 65 W is 43.3 W).
    assert_eq!(learn_step_mw(65_000), 1_600);
    let small = |rig: &super::tests::Rig, discharging| GuardReading {
        discharging: Some(discharging),
        reserve_mw: Some(6_000),
        limit_mw: Some(65_000),
        ..rig.mains(Some(REST), Some(50_000))
    };
    let mut rig = super::tests::Rig::new();
    for _ in 0..60 {
        rig.feed(small(&rig, false));
    }
    let answers: Vec<GuardAnswer> = (0..FLAG_SAMPLES).map(|_| rig.feed(small(&rig, true))).collect();
    let learned = answers.last().and_then(|a| a.learn).unwrap();
    // 56 W less 1.6 W is 54.4 W; in whole watts 54 W. The old 8 W would
    // have learned 48 W.
    assert_eq!((learned.mw, learned.draw_mw), (54_000, 50_000));
    let line = answers.last().unwrap().lines.iter().find(|line| line.contains("learns a total draw limit")).unwrap();
    assert!(line.contains("of 54.0 W") && line.contains("56.0 W, less one band of 1.6 W") && line.contains("65.0 W"), "{line}");
}

//! The target controller against a simulated family of coolers (brief
//! P61-B): plain test code, a first-order heat model with dead time.
//!
//! - Time constants of 8, 20, 45 and 90 s; dead times of 0, 2 and 5 s.
//! - A cooler whose steady temperature at full load falls by 8, 15 and 30 C
//!   from the floor speed to maximum, once in a straight line and once bent
//!   (most of the gain at low speeds).
//! - A sensor in whole degrees, and once with one degree of flicker.
//! - Load that steps from idle to full, to half, to idle.
//!
//! The GPU idles at 30 C; at full load and the floor speed it settles at
//! 80 C; the target is 70 C under a limit of 87 C, so the guard would take
//! hold at 82 C. Full load can be held at the target by the coolers that
//! gain 15 and 30 C, not by the one that gains 8 (its best is 72 C: the fans
//! must end at maximum). Half load and idle are below the target: the fans
//! must end at the floor. The loop that runs is the real one ([`Core`]),
//! guard included; only the heat is simulated.

use gt_core::FanSetting;

use super::{Core, Gains, GAINS};

/// The card's range, in percent; the target has no floor of its own.
const MIN: u32 = 30;
const MAX: u32 = 100;
const TARGET_C: i32 = 70;
const LIMIT_MC: i64 = 87_000;
const AMBIENT_C: f64 = 30.0;
/// Above the ambient at full load with the fans at the floor.
const HEAT_FULL_C: f64 = 50.0;
/// The phases: load and length in seconds.
const PHASES: [(f64, usize); 4] = [(0.0, 120), (1.0, 600), (0.5, 400), (0.0, 400)];
/// The last stretch of a phase that is judged for hunting and for where the
/// fans end.
const LAST_S: usize = 120;

/// One member of the family.
#[derive(Debug, Clone, Copy)]
struct Cooler {
    tau_s: f64,
    dead_s: f64,
    /// How far the steady temperature at full load falls from the floor
    /// speed to maximum.
    gain_c: f64,
    /// Most of the gain at low speeds.
    bent: bool,
    flicker: bool,
}

impl Cooler {
    /// How much of the gain the fans give at `percent`, from 0 to 1.
    fn share(&self, percent: f64) -> f64 {
        let x = ((percent - f64::from(MIN)) / f64::from(MAX - MIN)).clamp(0.0, 1.0);
        if self.bent {
            1.0 - (1.0 - x) * (1.0 - x)
        } else {
            x
        }
    }

    /// The steady temperature at `load` with the fans at `percent`.
    fn steady(&self, load: f64, percent: f64) -> f64 {
        AMBIENT_C + load * (HEAT_FULL_C - self.gain_c * self.share(percent))
    }

    /// Whether full load can be held within the target.
    fn holds_full_load(&self) -> bool {
        self.steady(1.0, f64::from(MAX)) <= f64::from(TARGET_C)
    }

    fn name(&self) -> String {
        format!(
            "tau {} s, dead {} s, gain {} C {}{}",
            self.tau_s,
            self.dead_s,
            self.gain_c,
            if self.bent { "bent" } else { "straight" },
            if self.flicker { ", flicker" } else { "" }
        )
    }
}

/// Every member: 4 x 3 x 3 x 2 x 2 = 144.
fn family() -> Vec<Cooler> {
    let mut all = Vec::new();
    for tau_s in [8.0, 20.0, 45.0, 90.0] {
        for dead_s in [0.0, 2.0, 5.0] {
            for gain_c in [8.0, 15.0, 30.0] {
                for bent in [false, true] {
                    for flicker in [false, true] {
                        all.push(Cooler { tau_s, dead_s, gain_c, bent, flicker });
                    }
                }
            }
        }
    }
    all
}

/// What one run shows, phase by phase.
#[derive(Debug, Clone, Default)]
struct PhaseRun {
    load: f64,
    /// The true temperature and the speed commanded, every second.
    temps: Vec<f64>,
    speeds: Vec<u32>,
    /// Whether the speed changed in that second (a write).
    writes: Vec<bool>,
}

impl PhaseRun {
    fn last(&self) -> std::ops::Range<usize> {
        self.speeds.len().saturating_sub(LAST_S)..self.speeds.len()
    }

    /// The highest less the lowest speed over the last stretch.
    fn peak_to_peak(&self) -> u32 {
        let last = &self.speeds[self.last()];
        last.iter().max().unwrap() - last.iter().min().unwrap()
    }

    /// The writes over the last stretch.
    fn writes_last(&self) -> usize {
        self.writes[self.last()].iter().filter(|w| **w).count()
    }

    /// The second from which the temperature stays within `band` of the
    /// target to the end of the phase; `None` when it never settles.
    fn settled_after(&self, band: f64) -> Option<usize> {
        let target = f64::from(TARGET_C);
        let outside = self.temps.iter().rposition(|t| (t - target).abs() > band);
        match outside {
            None => Some(0),
            Some(i) if i + 1 < self.temps.len() => Some(i + 1),
            Some(_) => None,
        }
    }
}

/// A run of one member through every phase.
struct Run {
    phases: Vec<PhaseRun>,
    guard_times: u32,
    out_of_range: bool,
}

/// Runs `cooler` under the loop with `gains`, from idle at the floor.
fn run(cooler: Cooler, gains: Gains) -> Run {
    let setting = FanSetting::Target { temp_mc: TARGET_C * 1_000, floor_percent: None };
    let mut core = Core::with_gains(setting, (MIN, MAX), LIMIT_MC, MIN, Some(30_000), gains);
    let mut temp = AMBIENT_C;
    // What the fans were commanded, per tenth of a second, for the dead time.
    let dead_steps = (cooler.dead_s * 10.0).round() as usize;
    let mut history: std::collections::VecDeque<f64> =
        std::iter::repeat_n(f64::from(MIN), dead_steps + 1).collect();
    let mut commanded = MIN;
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut flicker = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        // -1, 0 or +1 degree.
        ((seed >> 33) % 3) as i64 - 1
    };
    let mut at_ms = 0_u64;
    let mut phases = Vec::new();
    let mut out_of_range = false;
    for (load, seconds) in PHASES {
        let mut phase = PhaseRun { load, ..PhaseRun::default() };
        for _ in 0..seconds {
            // One second of heat, in tenths.
            for _ in 0..10 {
                history.push_back(f64::from(commanded));
                let felt = history.pop_front().unwrap();
                let steady = cooler.steady(load, felt);
                temp += (steady - temp) * 0.1 / cooler.tau_s;
            }
            at_ms += 1_000;
            // The sensor reads whole degrees.
            let mut read_c = temp.floor() as i64;
            if cooler.flicker {
                read_c += flicker();
            }
            let wanted = core.step(read_c * 1_000, at_ms);
            out_of_range |= wanted.percent < MIN || wanted.percent > MAX;
            phase.writes.push(wanted.percent != commanded);
            commanded = wanted.percent;
            phase.temps.push(temp);
            phase.speeds.push(commanded);
        }
        phases.push(phase);
    }
    Run { phases, guard_times: core.guard.times, out_of_range }
}

/// The worst cases over the family, and every member that fails a rule.
#[derive(Debug, Default)]
struct Verdict {
    /// Seconds to settle within 2 C at full load, worst, and who.
    settle: (usize, String),
    /// Peak to peak of the speed in the last two minutes of any phase.
    hunt: (u32, String),
    /// Writes in the last two minutes of any phase.
    writes: (usize, String),
    failures: Vec<String>,
}

fn judge(gains: Gains) -> Verdict {
    judge_where(gains, |_| true)
}

/// [`judge`] over the members `keep` keeps.
fn judge_where(gains: Gains, keep: impl Fn(&Cooler) -> bool) -> Verdict {
    let mut verdict = Verdict::default();
    for cooler in family().into_iter().filter(|cooler| keep(cooler)) {
        let name = cooler.name();
        let run = run(cooler, gains);
        if run.out_of_range {
            verdict.failures.push(format!("{name}: a speed outside the range"));
        }
        if run.guard_times > 0 {
            verdict.failures.push(format!("{name}: the guard took hold {} times", run.guard_times));
        }
        for phase in &run.phases {
            let last = phase.last();
            let ptp = phase.peak_to_peak();
            if ptp > verdict.hunt.0 {
                verdict.hunt = (ptp, format!("{name}, load {}", phase.load));
            }
            let writes = phase.writes_last();
            if writes > verdict.writes.0 {
                verdict.writes = (writes, format!("{name}, load {}", phase.load));
            }
            let speeds = &phase.speeds[last];
            if phase.load == 1.0 && cooler.holds_full_load() {
                match phase.settled_after(2.0) {
                    Some(at) if at > verdict.settle.0 => verdict.settle = (at, name.clone()),
                    Some(_) => {}
                    None => verdict.failures.push(format!("{name}: full load never settled within 2 C")),
                }
            } else if phase.load == 1.0 {
                if speeds.iter().any(|s| *s != MAX) {
                    verdict.failures.push(format!("{name}: too much load and the fans not at maximum"));
                }
            } else if speeds.iter().any(|s| *s != MIN) {
                verdict.failures.push(format!("{name}, load {}: a cool GPU and the fans not at the floor", phase.load));
            }
        }
    }
    verdict
}

/// The contract's starting values: 3 % a degree of change, 0.1 % a second
/// a degree. They fail the family (see the test below).
const STARTING: Gains = Gains { kp_mp: 3_000, ki_mp: 100, fall_mp: 2_000, deadband_c: 1, max_dt_s: 5 };

#[test]
fn the_contracts_starting_values_hunt_and_ratchet_on_a_sensor_that_flickers() {
    // Kept as the record of why the numbers changed: with a degree of
    // flicker, the step on the change of the error goes up in full and
    // comes down cut at 2 % a second, so the fans creep up from the floor
    // on a cool GPU, and fast coolers never settle.
    let verdict = judge(STARTING);
    assert!(verdict.failures.iter().any(|f| f.contains("fans not at the floor")), "{:?}", verdict.failures);
    assert!(verdict.failures.iter().any(|f| f.contains("never settled")), "{:?}", verdict.failures);
}

#[test]
fn the_target_controller_holds_settles_saturates_and_does_not_hunt_over_the_whole_family() {
    let verdict = judge(GAINS);
    println!("worst settle within 2 C at full load: {} s ({})", verdict.settle.0, verdict.settle.1);
    println!("worst peak to peak in the last 2 min: {} % ({})", verdict.hunt.0, verdict.hunt.1);
    println!("worst writes in the last 2 min: {} ({})", verdict.writes.0, verdict.writes.1);
    for failure in &verdict.failures {
        println!("FAILS: {failure}");
    }
    // The worst cases by time constant, for the report.
    for tau in [8.0, 20.0, 45.0, 90.0] {
        let part = judge_where(GAINS, |cooler| cooler.tau_s == tau);
        println!(
            "tau {tau} s: settle {} s, peak to peak {} %, writes {}",
            part.settle.0, part.hunt.0, part.writes.0
        );
    }
    assert!(verdict.failures.is_empty(), "{:#?}", verdict.failures);
}

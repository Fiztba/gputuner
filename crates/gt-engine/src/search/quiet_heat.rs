//! A search for less power on a simulated GPU that is held back by heat: its
//! heat sink warms in seconds and the air it draws in minutes, so that how
//! fast a piece of a comparison runs depends on the one before it. The
//! figures are near those of a laptop GPU seen at work.

use gt_core::validation::{
    Comparison, Measured as Speeds, PieceSpeeds, Side, COMPARISON_ORDER, PIECE_SECONDS,
};

use super::*;

/// Where the core is held, and the air of the room, in degrees Celsius.
const HELD_AT: f64 = 87.0;
const ROOM: f64 = 25.0;

/// Degrees per watt from the core to the sink, from the sink to the air that
/// is drawn in, and of that air above the room.
const TO_SINK: f64 = 0.12;
const TO_AIR: f64 = 0.284;
const OF_AIR: f64 = 0.15;

#[derive(Clone, Copy)]
enum Work {
    Full,
    /// Most of the GPU idle, at its highest clock.
    Narrow,
    Memory,
}

/// A tune: what the curve is raised by in MHz, and the power limit in watts.
#[derive(Clone, Copy)]
struct Tuned(f64, f64);

const OWN: Tuned = Tuned(0.0, 175.0);

struct Laptop {
    sink: f64,
    air: f64,
    /// How well it is cooled: 1 as measured, less is better.
    cooling: f64,
}

impl Laptop {
    /// As it is after a while at `watts`.
    fn after(watts: f64, cooling: f64) -> Self {
        let air = ROOM + OF_AIR * cooling * watts;
        Self { sink: air + TO_AIR * cooling * watts, air, cooling }
    }

    /// The most watts that keep the core where it is held.
    fn allowed(&self) -> f64 {
        (HELD_AT - self.sink) / TO_SINK
    }

    /// The watts the full load draws at `mhz` with the curve raised by
    /// `raised`: a fixed part, and one that goes with the clock and the square
    /// of the voltage, which has a lowest.
    fn draws(mhz: f64, raised: f64) -> f64 {
        let volts = (0.665 + (mhz - raised - 1400.0) * 0.000_25).max(0.64);
        25.0 + 0.1405 * mhz * volts * volts
    }

    /// One second of `work`: the clock, the watts, and whether heat held it.
    fn second(&mut self, tuned: Tuned, work: Work) -> (f64, f64, bool) {
        let Tuned(raised, limit) = tuned;
        let most = self.allowed().min(limit);
        let (mhz, watts) = match work {
            Work::Full => {
                let mut mhz = 600.0;
                while mhz < 2340.0 && Self::draws(mhz + 1.0, raised) <= most {
                    mhz += 1.0;
                }
                (mhz, Self::draws(mhz, raised))
            }
            Work::Narrow => (2340.0, most.min(105.0)),
            Work::Memory => (2200.0, most.min(172.0)),
        };
        self.sink += (watts - (self.sink - self.air) / (TO_AIR * self.cooling)) / 45.0;
        self.air += (ROOM + OF_AIR * self.cooling * watts - self.air) / 200.0;
        (mhz, watts, self.allowed() < limit)
    }

    /// A comparison of `tuned` with the GPU's own settings: warmed up with
    /// the tune, then in turn.
    fn compared(&mut self, tuned: Tuned) -> (Comparison, Speeds) {
        for _ in 0..90 {
            self.second(tuned, Work::Full);
        }
        let mut pieces = Vec::new();
        // Of each side: the watts, how many seconds, and how many held by heat.
        let mut seen = [(0.0, 0_u32, 0_u32); 2];
        for side in COMPARISON_ORDER {
            let tuned = if side == Side::Own { OWN } else { tuned };
            let mut full = 0.0;
            for second in 0..PIECE_SECONDS {
                let work = match second / 6 {
                    0 => Work::Full,
                    1 => Work::Narrow,
                    _ => Work::Memory,
                };
                let (mhz, watts, hot) = self.second(tuned, work);
                if second < 6 {
                    let of = &mut seen[usize::from(side == Side::Tune)];
                    *of = (of.0 + watts, of.1 + 1, of.2 + u32::from(hot));
                    full += mhz;
                }
            }
            pieces.push(PieceSpeeds { side, full: (full * 1000.0) as u64, narrow: 50, memory: 90 });
        }
        let speeds = Speeds { warm_up_ms: 90_000, settled: true, pieces };
        let [full, narrow, memory] = speeds.differences().unwrap();
        let power = |of: (f64, u32, u32)| Some((of.0 / f64::from(of.1) * 1000.0) as u32);
        let found = Comparison {
            full,
            narrow,
            memory,
            power_own_mw: power(seen[0]),
            power_tune_mw: power(seen[1]),
            core_temp_own_mc: Some(87_000),
            core_temp_tune_mc: Some(86_000),
            warm_up_s: 90,
            settled: true,
            heat_limited: seen.iter().all(|of| of.2 * 2 > of.1),
        };
        (found, speeds)
    }

    /// The clock and the watts of a long run of the full load.
    fn long_run(cooling: f64, tuned: Tuned) -> (f64, f64) {
        let mut laptop = Self::after(120.0, cooling);
        for _ in 0..3600 {
            laptop.second(tuned, Work::Full);
        }
        let (mhz, watts, _) = laptop.second(tuned, Work::Full);
        (mhz, watts)
    }
}

/// Fits the curve raised by `raised`: the tries, and the power limit that is
/// taken, if any. Not `fairly`: each try only against the pieces beside it.
fn fitted(raised: f64, cooling: f64, fairly: bool) -> (Vec<String>, Option<f64>) {
    let mut laptop = Laptop::after(120.0, cooling);
    let mut quiet = Quiet::new(Some(PowerRange { least_mw: 5_000, step_mw: 1_000 }));
    let mut tries = Vec::new();
    loop {
        let limit = quiet.limits().1.map_or(OWN.1, |mw| f64::from(mw) / 1000.0);
        let (found, speeds) = laptop.compared(Tuned(raised, limit));
        let found = if fairly { quiet.fairly(found, &speeds) } else { found };
        let (own_mw, tune_mw) = (found.power_own_mw.unwrap(), found.power_tune_mw.unwrap());
        tries.push(format!("{limit} W: {} hundredths, {tune_mw} of {own_mw} mW", found.full.hundredths));
        let came_to = Measured { faster: found.full.hundredths, top_faster: 0, own_mw, tune_mw };
        match quiet.took(came_to).0 {
            After::Again => {}
            After::NoGain => return (tries, None),
            After::Settled => return (tries, Some(quiet.limits().1.map_or(OWN.1, |mw| f64::from(mw) / 1000.0))),
        }
    }
}

#[test]
fn what_is_found_is_as_fast_in_a_long_run_for_less_power() {
    for cooling in [0.85, 1.0] {
        for raised in [90.0, 120.0, 150.0, 210.0] {
            let (tries, limit) = fitted(raised, cooling, true);
            let limit = limit.unwrap_or_else(|| panic!("+{raised} at {cooling}: {tries:#?}"));
            let (own, tuned) = (Laptop::long_run(cooling, OWN), Laptop::long_run(cooling, Tuned(raised, limit)));
            assert!(tuned.0 >= own.0 * 0.99, "+{raised} at {cooling}: {tuned:?} beside {own:?}: {tries:#?}");
            assert!(tuned.1 <= own.1 * 0.98, "+{raised} at {cooling}: {tuned:?} beside {own:?}: {tries:#?}");
        }
    }
}

/// As it was at first, and as it was seen on hardware.
#[test]
fn against_the_pieces_beside_it_nothing_is_as_fast() {
    for raised in [150.0, 210.0] {
        let (tries, limit) = fitted(raised, 1.0, false);
        assert_eq!(limit, None, "+{raised}: {tries:#?}");
    }
}

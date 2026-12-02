//! The governor alone, reading by reading: each rule of "The clamp, second
//! design: a standing cap" with draws the test chooses. Nothing here touches
//! a power plan.

use gt_core::budget::{clamp_band_mw, ClampStatus, CurvePoint};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::*;

/// The total draw limit in use of these tests.
pub(super) const LIMIT: u32 = 330_000;
/// The allowance of these tests: 330 W less a reserve of 31 W.
pub(super) const ALLOWANCE: u32 = 299_000;
/// The band of a limit of 330 W: 8.3 W.
pub(super) const BAND: u32 = 8_300;
/// The GPU's highest limit.
pub(super) const GPU_LIMIT: u32 = 175_000;
/// The standing cap for a share of 124 W on [`laptop_curve`]: the target is
/// 119.85 W; 3200 MHz gives 100 W, read as 115 W with the margin of 15 %, and
/// 3300 MHz gives 106.5 W, read as 122.475 W.
pub(super) const STANDING: u32 = 3_200;

/// The experiment's table, as a stored curve.
pub(super) fn laptop_curve() -> Vec<CurvePoint> {
    [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)]
        .into_iter()
        .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
        .collect()
}

/// A governor with a clock, and the cap the control holds for it, which
/// follows every action as a cap control that never fails would.
pub(super) struct Rig {
    pub gov: Governor,
    pub steady_ms: u64,
    pub held: Option<u32>,
    pub highest: Option<u32>,
    pub allowance: Result<u32, String>,
    /// The band of the limit in use; `None`: no limit in use.
    pub band: Option<u32>,
    pub limits: Result<u32, String>,
    pub curve: Vec<CurvePoint>,
    /// Every action other than `Leave`, with the second it was asked in.
    pub actions: Vec<(u64, Action)>,
    /// Every draw handed back to be kept.
    pub seen: Vec<CurvePoint>,
    pub lines: Vec<String>,
}

pub(super) fn gpu(draw: u32, limit: u32) -> GpuDraw {
    GpuDraw { draw_mw: Some(draw), limit_mw: Some(limit) }
}

const T0: u64 = 1_764_050_000_000;

impl Rig {
    pub(super) fn new() -> Self {
        Self {
            gov: Governor::new(),
            steady_ms: T0,
            held: None,
            highest: None,
            allowance: Ok(ALLOWANCE),
            band: Some(clamp_band_mw(LIMIT)),
            limits: Ok(GPU_LIMIT),
            curve: laptop_curve(),
            actions: Vec::new(),
            seen: Vec::new(),
            lines: Vec::new(),
        }
    }

    pub(super) fn second(&self) -> u64 {
        (self.steady_ms - T0) / 1_000
    }

    fn reading(&self, on_ac: Option<bool>, cpu: Option<u32>, gpus: Vec<GpuDraw>) -> Reading {
        Reading {
            steady_ms: self.steady_ms,
            on_ac,
            cpu_mw: cpu,
            gpus,
            allowance_mw: self.allowance.clone(),
            band_mw: self.band,
            gpu_limits_mw: self.limits.clone(),
            curve: super::super::curve::in_use(&self.curve, &self.seen),
            held_mhz: self.held,
            highest_mhz: self.highest,
        }
    }

    /// One reading on mains with the package drawing `cpu` and one GPU
    /// drawing `gpu` under a limit of 175 W; the action is carried out.
    pub(super) fn on_mains(&mut self, cpu: u32, gpu_mw: u32) -> Action {
        self.feed(Some(true), Some(cpu), vec![gpu(gpu_mw, GPU_LIMIT)])
    }

    /// One reading as given; the action is carried out, a draw seen is
    /// kept, and the clock moves on a second.
    pub(super) fn feed(&mut self, on_ac: Option<bool>, cpu: Option<u32>, gpus: Vec<GpuDraw>) -> Action {
        let reading = self.reading(on_ac, cpu, gpus);
        let decision = self.gov.decide(&reading);
        self.carry(decision)
    }

    /// What a switch-on asks: the standing cap, whatever the power state.
    pub(super) fn stand(&mut self) -> Action {
        let reading = self.reading(None, None, Vec::new());
        let decision = self.gov.stand(&reading);
        self.carry(decision)
    }

    fn carry(&mut self, decision: Decision) -> Action {
        self.lines.extend(decision.lines);
        if let Some(seen) = decision.seen {
            let curve = self.curve.clone();
            super::super::curve::note_seen(&mut self.seen, &curve, seen);
        }
        let done = match decision.action {
            Action::Leave => None,
            Action::Set(mhz) => {
                self.held = Some(mhz);
                Some(Done::Set(mhz))
            }
        };
        if let Some(done) = done {
            self.actions.push((self.second(), decision.action));
            let lines = self.gov.done(self.steady_ms, done);
            self.lines.extend(lines);
        }
        self.steady_ms += 1_000;
        decision.action
    }

    pub(super) fn status(&self) -> ClampStatus {
        self.gov.state().status
    }
}

#[test]
fn a_switch_on_sets_the_standing_cap_at_once_whatever_the_power_state() {
    let mut rig = Rig::new();
    assert_eq!(rig.stand(), Action::Set(STANDING));
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::Holding);
    assert_eq!(state.gpu_limits_mw, Some(GPU_LIMIT));
    assert_eq!(state.cpu_share_mw, Some(ALLOWANCE - GPU_LIMIT));
    assert_eq!((state.standing_cap_mhz, state.cap_mhz), (Some(STANDING), Some(STANDING)));
    let line = rig.lines.last().unwrap();
    assert!(line.contains("share is 124.0 W") && line.contains("standing cap is 3200 MHz"), "{line}");
    // Within the allowance afterwards: nothing more.
    for _ in 0..60 {
        assert_eq!(rig.on_mains(119_000, 172_000), Action::Leave);
    }
    assert_eq!(rig.actions.len(), 1);
}

#[test]
fn at_a_start_the_standing_cap_waits_for_the_first_sample_on_mains() {
    let mut rig = Rig::new();
    for _ in 0..30 {
        assert_eq!(rig.feed(Some(false), Some(20_000), vec![gpu(30_000, GPU_LIMIT)]), Action::Leave);
        assert_eq!(rig.feed(None, Some(20_000), vec![gpu(30_000, GPU_LIMIT)]), Action::Leave);
    }
    assert_eq!(rig.status(), ClampStatus::OnBattery);
    assert!(rig.actions.is_empty());
    assert_eq!(rig.on_mains(20_000, 30_000), Action::Set(STANDING));
}

/// The fault of the first live run: the clamp stayed `holding` and moved
/// its cap while the machine was not on mains. Here a governor holding the
/// standing cap gets ninety seconds of samples that do not say mains (on
/// battery, and samples that do not know), mixed with samples that say
/// mains now and then, with draws far under the allowance and changing, as
/// in that run: the status is `on_battery` from the first such sample, and
/// nothing moves, not even a let-go after ten seconds without a power state.
#[test]
fn not_on_mains_is_on_battery_at_once_and_nothing_moves() {
    let mut rig = Rig::new();
    rig.stand();
    rig.on_mains(141_500, 174_400);
    rig.on_mains(141_500, 174_400);
    let moves = rig.actions.len();
    // Ninety seconds without a power state, the draws as in that run.
    for second in 0..90u32 {
        rig.feed(None, Some(31_000 + second * 1_000), vec![gpu(56_000, 56_000)]);
        assert_eq!(rig.status(), ClampStatus::OnBattery, "second {second}");
    }
    assert_eq!(rig.actions.len(), moves, "{:?}", rig.lines);
    // On battery as Windows says it.
    for _ in 0..90 {
        rig.feed(Some(false), Some(60_000), vec![gpu(56_000, 56_000)]);
    }
    assert_eq!(rig.actions.len(), moves);
    // Mains on one sample in two: never ten readings in a row under the
    // allowance on mains, so no raise and no trim.
    rig.gov = Governor::new();
    rig.held = None;
    rig.stand();
    // A trim, so that a raise would have somewhere to go: 126 W at 3200
    // MHz beside 175 W is 2 W over.
    rig.steady_ms += 3_000;
    rig.on_mains(126_000, 175_000);
    rig.on_mains(126_000, 175_000);
    assert!(rig.gov.trimmed());
    // The draw it saw is forgotten, so that the standing cap stays where it
    // was and the trim below it has somewhere to come back up to.
    rig.seen.clear();
    let moves = rig.actions.len();
    for second in 0..120 {
        if second % 2 == 0 {
            rig.on_mains(60_000, 56_000);
        } else {
            rig.feed(None, Some(60_000), vec![gpu(56_000, 56_000)]);
            assert_eq!(rig.status(), ClampStatus::OnBattery);
        }
    }
    assert_eq!(rig.actions.len(), moves, "{:?}", &rig.lines[rig.lines.len().saturating_sub(4)..]);
    // A change of the share on battery moves nothing either; mains sets it.
    rig.limits = Ok(150_000);
    for _ in 0..5 {
        rig.feed(Some(false), Some(60_000), vec![gpu(56_000, 56_000)]);
    }
    assert_eq!(rig.actions.len(), moves);
    rig.gov = Governor::new();
    rig.held = None;
    rig.seen.clear();
    rig.on_mains(60_000, 56_000);
    // 149 W of share, a target of 144.85 W (half a band of 8.3 W under
    // it): 3500 MHz gives 119.5 W, read as 137.4 W; 3600 MHz gives 126 W,
    // read as 144.9 W, just over it.
    assert_eq!(rig.held, Some(3_500));
}

#[test]
fn over_on_two_readings_in_a_row_trims_by_the_slope_and_keeps_the_draw_seen() {
    let mut rig = Rig::new();
    rig.stand();
    // The load draws more than the curve at 3200 MHz: 126 W beside 175 W is
    // 2 W over. One reading over is not enough.
    rig.steady_ms += 3_000;
    assert_eq!(rig.on_mains(126_000, 175_000), Action::Leave);
    assert_eq!(rig.on_mains(110_000, 175_000), Action::Leave);
    assert_eq!(rig.on_mains(126_000, 175_000), Action::Leave);
    // Two in a row: 6 W too many for the middle of the band at the curve's
    // real 65 W per 1000 MHz (no margin in a trim) is about 92 MHz: one step.
    assert_eq!(rig.on_mains(126_000, 175_000), Action::Set(3_100));
    let line = rig.lines.iter().find(|line| line.contains("trimmed")).unwrap();
    assert!(line.contains("from 3200 MHz to 3100 MHz") && line.contains("126.0 W was seen at 3200 MHz"), "{line}");
    // Kept as really seen, without the margin.
    assert_eq!(rig.seen, [CurvePoint { cap_mhz: 3_200, mw: 126_000 }]);
    assert!(rig.gov.trimmed());
    // The draw seen lowers the standing cap: 3200 MHz now reads as 144.9 W;
    // 3100 MHz, halfway to it from 87 W, gives 106.5 W, read as 122.475 W,
    // over the target; 3000 MHz's 87 W reads as 100.05 W. The standing cap
    // is 3000 MHz, below the trimmed cap, so the cap goes there.
    rig.steady_ms += 3_000;
    assert_eq!(rig.on_mains(90_000, 175_000), Action::Set(3_000));
    assert_eq!(rig.gov.state().standing_cap_mhz, Some(3_000));
    // A trim far over is at most five steps.
    let mut rig = Rig::new();
    rig.stand();
    rig.steady_ms += 3_000;
    // 335 W against a middle of the band of 295 W: 40 W at 65 W per 1000
    // MHz is about 615 MHz, six steps, held to five.
    rig.on_mains(160_000, 175_000);
    assert_eq!(rig.on_mains(160_000, 175_000), Action::Set(2_700));
}

#[test]
fn under_by_more_than_the_band_comes_back_up_a_step_at_a_time_never_above_the_standing_cap() {
    let mut rig = Rig::new();
    rig.stand();
    rig.steady_ms += 3_000;
    rig.on_mains(160_000, 175_000);
    rig.on_mains(160_000, 175_000);
    assert_eq!(rig.held, Some(2_700));
    rig.seen.clear();
    let mut raises = Vec::new();
    for _ in 0..200 {
        let before = rig.held;
        rig.on_mains(60_000, 175_000);
        if rig.held != before {
            raises.push(rig.held.unwrap());
        }
    }
    assert_eq!(raises, [2_800, 2_900, 3_000, 3_100, 3_200]);
    assert!(!rig.gov.trimmed());
    assert_eq!(rig.status(), ClampStatus::Holding);
}

#[test]
fn a_change_of_the_share_sets_the_standing_cap_again_and_a_share_above_the_curve_stands_at_its_last_rise() {
    let mut rig = Rig::new();
    rig.stand();
    // The override's ceiling raises the GPU's highest limit: less share.
    rig.limits = Ok(200_000);
    // 99 W of share, a target of 95 W: 2800 MHz gives 79 W, read as 90.85
    // W; 2900 MHz gives 83 W, read as 95.45 W.
    assert_eq!(rig.on_mains(60_000, 100_000), Action::Set(2_800), "99 W of share");
    assert!(rig.lines.last().unwrap().contains("share is 99.0 W"));
    // Lower again: more share, and the cap rises with it at once.
    rig.limits = Ok(GPU_LIMIT);
    rig.steady_ms += 3_000;
    assert_eq!(rig.on_mains(60_000, 100_000), Action::Set(STANDING));
    // A share above everything the curve reaches (199 W, a target of 195 W;
    // 152 W reads as 174.8 W): the cap stands where the curve stops rising,
    // 4000 MHz, and the log says so.
    rig.limits = Ok(100_000);
    rig.steady_ms += 3_000;
    assert_eq!(rig.on_mains(60_000, 100_000), Action::Set(4_000));
    assert_eq!(rig.status(), ClampStatus::Holding);
    assert_eq!(rig.gov.state().standing_cap_mhz, Some(4_000));
    let line = rig.lines.last().unwrap();
    assert!(line.contains("where the curve stops rising") && line.contains("stands all the same"), "{line}");
    // A trim from there, sized by the curve's slope at 4000 MHz ...
    rig.steady_ms += 3_000;
    rig.on_mains(160_000, 145_000);
    assert_eq!(rig.on_mains(160_000, 145_000), Action::Set(3_800));
    // ... comes back up a step at a time, never above the standing cap.
    for _ in 0..200 {
        rig.on_mains(60_000, 100_000);
    }
    assert_eq!(rig.held, Some(4_000));
    assert!(rig.actions.iter().all(|(_, action)| matches!(action, Action::Set(mhz) if *mhz <= 4_000)));
}

#[test]
fn a_rising_standing_cap_leaves_a_trim_where_it_is() {
    let mut rig = Rig::new();
    rig.stand();
    rig.steady_ms += 3_000;
    rig.on_mains(160_000, 175_000);
    rig.on_mains(160_000, 175_000);
    assert_eq!(rig.held, Some(2_700));
    rig.seen.clear();
    rig.limits = Ok(150_000);
    let moves = rig.actions.len();
    rig.steady_ms += 3_000;
    rig.on_mains(120_000, 150_000);
    assert_eq!(rig.actions.len(), moves, "the trim stays");
    assert!(rig.lines.last().unwrap().contains("comes back up by itself"));
    // 149 W of share: 3500 MHz, as above.
    assert_eq!(rig.gov.state().standing_cap_mhz, Some(3_500));
}

#[test]
fn at_the_floor_and_with_no_share_the_cap_stands_at_the_floor_and_says_by_how_much() {
    // A share of 24 W: the floor's 26 W, read as 29.9 W with the margin, is
    // over it by 5.9 W.
    let mut rig = Rig::new();
    rig.limits = Ok(ALLOWANCE - 24_000);
    assert_eq!(rig.stand(), Action::Set(CPU_CAP_FLOOR_MHZ));
    let state = rig.gov.state();
    assert_eq!((state.status, state.over_by_mw), (ClampStatus::AtFloor, Some(5_900)));
    assert!(rig.lines.last().unwrap().contains("cannot be met by 5.9 W"));
    // Over at the floor: nothing more is lowered, by how much the real
    // readings are over is said, and the floor's draw seen is kept.
    for _ in 0..10 {
        rig.on_mains(30_000, 280_000);
    }
    let state = rig.gov.state();
    assert_eq!((state.status, state.over_by_mw), (ClampStatus::AtFloor, Some(11_000)));
    assert_eq!(rig.actions.len(), 1);
    assert_eq!(rig.gov.floor_seen_mw(), Some(30_000));

    // No share at all: the GPUs' highest limits take the whole allowance.
    let mut rig = Rig::new();
    rig.limits = Ok(ALLOWANCE + 5_000);
    assert_eq!(rig.stand(), Action::Set(CPU_CAP_FLOOR_MHZ));
    let state = rig.gov.state();
    assert_eq!(state.cpu_share_mw, None);
    // The margined floor's 29.9 W and the 304 W of the GPUs, over 299 W.
    assert_eq!((state.status, state.over_by_mw), (ClampStatus::AtFloor, Some(34_900)));
    assert!(rig.lines.last().unwrap().contains("nothing is left for the CPU"));
}

#[test]
fn the_package_draw_missing_for_ten_seconds_lets_go_and_leaves_the_cap_standing() {
    let mut rig = Rig::new();
    rig.stand();
    let gpus = || vec![gpu(172_000, GPU_LIMIT)];
    for second in 0..10 {
        assert_eq!(rig.feed(Some(true), None, gpus()), Action::Leave, "second {second}");
    }
    assert_eq!(rig.status(), ClampStatus::Holding, "less than ten seconds changes nothing");
    assert_eq!(rig.feed(Some(true), None, gpus()), Action::Leave);
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::LetGo);
    assert!(state.reason.as_deref().unwrap().contains("CPU package's draw"), "{state:?}");
    assert_eq!(rig.held, Some(STANDING), "the standing cap stays");
    for _ in 0..20 {
        assert_eq!(rig.feed(Some(true), None, gpus()), Action::Leave);
    }
    rig.on_mains(100_000, 150_000);
    assert_eq!(rig.status(), ClampStatus::Holding);
    assert!(rig.lines.iter().any(|line| line.contains("readings are back")));
    // A GPU with neither its draw nor its limit is a reading missing too.
    let blind = GpuDraw { draw_mw: None, limit_mw: None };
    for _ in 0..11 {
        rig.feed(Some(true), Some(100_000), vec![blind]);
    }
    assert!(rig.gov.state().reason.as_deref().unwrap().contains("GPU"));
    assert_eq!(rig.actions.len(), 1);
}

#[test]
fn no_pass_at_all_for_ten_seconds_lets_go_on_the_tick_and_moves_nothing() {
    let mut rig = Rig::new();
    rig.stand();
    rig.on_mains(100_000, 150_000);
    let last = rig.steady_ms - 1_000;
    assert_eq!(rig.gov.tick(last + 9_000, rig.held).action, Action::Leave);
    assert_eq!(rig.status(), ClampStatus::Holding);
    let decision = rig.gov.tick(last + 10_000, rig.held);
    assert_eq!(decision.action, Action::Leave);
    assert!(decision.lines[0].contains("no reading has come"), "{:?}", decision.lines);
    assert_eq!(rig.status(), ClampStatus::LetGo);
}

#[test]
fn without_a_curve_a_highest_limit_or_an_allowance_it_is_unavailable_and_moves_nothing() {
    for (curve, limits, allowance, said) in [
        (Vec::new(), Ok(GPU_LIMIT), Ok(ALLOWANCE), "no curve of the CPU"),
        (laptop_curve(), Err("its controls cannot be read".to_owned()), Ok(ALLOWANCE), "cannot be read"),
        (laptop_curve(), Ok(GPU_LIMIT), Err("no system reserve is stored".to_owned()), "no system reserve"),
    ] {
        let mut rig = Rig::new();
        rig.held = Some(3_000);
        rig.curve = curve;
        rig.limits = limits;
        rig.allowance = allowance;
        for _ in 0..30 {
            assert_eq!(rig.on_mains(152_000, 172_000), Action::Leave);
        }
        let state = rig.gov.state();
        assert_eq!(state.status, ClampStatus::Unavailable);
        assert!(state.reason.as_deref().unwrap().contains(said), "{state:?}");
        assert_eq!(rig.held, Some(3_000), "the cap held stays");
    }
}

#[test]
fn a_cap_somebody_else_replaced_is_set_again_and_a_second_time_it_lets_go() {
    let mut rig = Rig::new();
    rig.stand();
    // The control dropped the cap: somebody else wrote the setting.
    rig.held = None;
    assert_eq!(rig.on_mains(100_000, 150_000), Action::Set(STANDING));
    assert!(rig.lines.iter().any(|line| line.contains("somebody else") && line.contains("again")));
    // Dropped again within ten minutes: it stops rather than fight.
    rig.held = None;
    rig.on_mains(100_000, 150_000);
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::LetGo);
    assert!(state.reason.as_deref().unwrap().contains("rather than fight"), "{state:?}");
    let moves = rig.actions.len();
    for _ in 0..120 {
        rig.on_mains(160_000, 175_000);
    }
    assert_eq!(rig.actions.len(), moves, "no move once it has stopped");
}

#[test]
fn a_move_that_failed_is_not_asked_again_for_a_minute_and_a_second_failure_stops_it() {
    let mut rig = Rig::new();
    let mut failures = 0;
    for _ in 0..200 {
        let reading = rig.reading(Some(true), Some(100_000), vec![gpu(150_000, GPU_LIMIT)]);
        if let Action::Set(_) = rig.gov.decide(&reading).action {
            failures += 1;
            let failed = Done::Failed { why: "Windows refused".to_owned(), held: None };
            rig.lines.extend(rig.gov.done(rig.steady_ms, failed));
        }
        rig.steady_ms += 1_000;
    }
    assert_eq!(failures, 2, "{:?}", rig.lines);
    assert_eq!(rig.status(), ClampStatus::LetGo);
}

#[test]
fn a_cap_the_plan_held_before_bounds_every_move() {
    let mut rig = Rig::new();
    rig.highest = Some(3_150);
    assert_eq!(rig.stand(), Action::Set(3_100));
}

#[test]
fn a_trim_is_sized_to_the_nearest_step_between_one_and_five() {
    let slope = Some((65_000, 1_000));
    assert_eq!(steps_for(6_500, slope), 1);
    assert_eq!(steps_for(9_800, slope), 2);
    assert_eq!(steps_for(500_000, slope), MOST_STEPS);
    assert_eq!(steps_for(1, slope), 1);
    assert_eq!(steps_for(50_000, None), 1);
    assert_eq!(MOST_STEPS, 5);
    assert_eq!(clamp_band_mw(LIMIT), BAND);
}

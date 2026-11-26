//! The governor against models of a processor whose package draw follows
//! the cap two seconds after it is set, shaped like the experiment's table
//! (the stored curve), starting from a standing cap: a load that draws as
//! the curve says, one a little above it, and the jump of the first live
//! run. Each runs for a long time, so that the moves can be counted.

use gt_core::budget::ClampStatus;
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::tests::{Rig, ALLOWANCE, GPU_LIMIT, STANDING};

/// The experiment's table joined by straight lines, level from 4000 MHz,
/// where the cores run below the cap already: the package's draw with
/// every core busy under a cap (`None`: no cap).
fn laptop(cap: Option<u32>) -> u32 {
    const POINTS: [(u32, u32); 5] =
        [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)];
    let cap = cap.unwrap_or(u32::MAX);
    if cap >= POINTS[4].0 {
        return POINTS[4].1;
    }
    let upper = POINTS.iter().position(|(mhz, _)| *mhz >= cap).unwrap_or(0).max(1);
    let ((x0, y0), (x1, y1)) = (POINTS[upper - 1], POINTS[upper]);
    let cap = cap.max(x0);
    y0 + (y1 - y0) * (cap - x0) / (x1 - x0)
}

/// The noise of a reading: plus or minus up to 1.5 W, the same every run.
const NOISE_MW: u32 = 1_500;

fn noise(second: usize) -> i64 {
    (second as u32 * 7_919 % (2 * NOISE_MW + 1)) as i64 - i64::from(NOISE_MW)
}

/// Runs `seconds` of readings: the CPU's load is `cpu_at(second, cap in
/// force)`, the GPU draws `gpu_at(second)`, each reading with noise. The
/// cap in force is the one held two seconds before. Returns the pair as it
/// really was each second.
fn run(
    rig: &mut Rig,
    seconds: u64,
    held: &mut Vec<Option<u32>>,
    cpu_at: impl Fn(u64, Option<u32>) -> u32,
    gpu_at: impl Fn(u64) -> u32,
) -> Vec<u32> {
    let mut pairs = Vec::new();
    for _ in 0..seconds {
        let second = held.len();
        let in_force = if second >= 2 { held[second - 2] } else { None };
        let cpu = (i64::from(cpu_at(second as u64, in_force)) + noise(second)).max(0) as u32;
        let gpu_mw = gpu_at(second as u64);
        rig.on_mains(cpu, gpu_mw);
        pairs.push(cpu + gpu_mw);
        held.push(rig.held);
    }
    pairs
}

fn moves_from(rig: &Rig, second: u64) -> usize {
    rig.actions.iter().filter(|(at, _)| *at >= second).count()
}

#[test]
fn a_load_as_the_curve_says_needs_no_trim_beside_a_gpu_at_its_limit() {
    let mut rig = Rig::new();
    rig.stand();
    let mut held = vec![rig.held, rig.held];
    let pairs = run(&mut rig, 600, &mut held, |_, cap| laptop(cap), |_| GPU_LIMIT);
    assert_eq!(rig.actions.len(), 1, "only the standing cap: {:#?}", rig.lines);
    assert!(pairs.iter().all(|&pair| pair <= ALLOWANCE), "{:?}", pairs.iter().max());
    assert_eq!(rig.status(), ClampStatus::Holding);
}

#[test]
fn a_load_a_little_above_the_curve_stays_within_the_margin_and_needs_no_trim() {
    let mut rig = Rig::new();
    rig.stand();
    let mut held = vec![rig.held, rig.held];
    // 7 W more than the curve at every cap: 107 W at 3200 MHz, beside the
    // GPU at its 175 W, is 282 W, under the allowance: the margin of 15 %
    // (100 W read as 115 W) covers it.
    let above = |_: u64, cap: Option<u32>| laptop(cap) + 7_000;
    let pairs = run(&mut rig, 600, &mut held, above, |_| GPU_LIMIT);
    assert_eq!(rig.actions.len(), 1, "only the standing cap: {:#?}", rig.lines);
    assert!(pairs.iter().all(|&pair| pair <= ALLOWANCE), "{:?}", pairs.iter().max());
}

#[test]
fn a_load_beyond_the_margin_is_trimmed_once_and_does_not_flap() {
    let mut rig = Rig::new();
    rig.stand();
    let mut held = vec![rig.held, rig.held];
    // 30 % more than the curve at every cap: 130 W at 3200 MHz, beside the
    // GPU at its 175 W, is over by 6 W.
    let above = |_: u64, cap: Option<u32>| laptop(cap) * 13 / 10;
    run(&mut rig, 120, &mut held, above, |_| GPU_LIMIT);
    let settled = rig.actions.len();
    assert!(settled <= 3, "{} moves: {:#?}", settled, rig.lines);
    assert!(rig.held < Some(STANDING), "{:?}", rig.held);
    // The draw seen at the cap lowered the standing cap itself.
    assert!(rig.gov.state().standing_cap_mhz < Some(STANDING));
    // An hour steady: no more moves.
    let pairs = run(&mut rig, 3_600, &mut held, above, |_| GPU_LIMIT);
    assert_eq!(moves_from(&rig, 120), 0, "{:#?}", &rig.lines[rig.lines.len().saturating_sub(6)..]);
    assert!(pairs.iter().all(|&pair| pair <= ALLOWANCE + NOISE_MW), "{:?}", pairs.iter().max());
}

/// The first live run: a GPU at its limit, then a load on every core that
/// arrives at once. With the cap standing before the jump, the pair is
/// never above the allowance by more than the curve's error (the noise of
/// the model).
#[test]
fn the_jump_of_the_first_live_run_stays_within_the_allowance() {
    let mut rig = Rig::new();
    rig.stand();
    let mut held = vec![rig.held, rig.held];
    let cpu = |second: u64, cap: Option<u32>| if second < 60 { 25_000 } else { laptop(cap) };
    let pairs = run(&mut rig, 400, &mut held, cpu, |_| 174_000);
    let worst = pairs.iter().max().copied().unwrap();
    assert!(worst <= ALLOWANCE + NOISE_MW, "{worst} mW");
    // And the other way: a busy CPU, then the GPU jumping from idle to its
    // limit.
    let mut rig = Rig::new();
    rig.stand();
    let mut held = vec![rig.held, rig.held];
    let gpu = |second: u64| if second < 60 { 40_000 } else { GPU_LIMIT };
    let pairs = run(&mut rig, 400, &mut held, |_, cap| laptop(cap), gpu);
    let worst = pairs.iter().max().copied().unwrap();
    assert!(worst <= ALLOWANCE + NOISE_MW, "{worst} mW");
    assert_eq!(rig.actions.len(), 1, "{:#?}", rig.lines);
}

#[test]
fn the_laptop_table_reads_as_measured() {
    assert_eq!(laptop(None), 152_000);
    assert_eq!(laptop(Some(4_000)), 152_000);
    assert_eq!(laptop(Some(3_500)), 119_500);
    assert_eq!(laptop(Some(1_000)), 26_000);
    assert_eq!(laptop(Some(CPU_CAP_FLOOR_MHZ)), 26_000);
}

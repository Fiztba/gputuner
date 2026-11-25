//! The governor against simple models of a processor whose package draw
//! follows the cap two seconds after it is set: a linear one, and one shaped
//! like the experiment's table, where a cap above what the cores reach does
//! nothing. Each runs for a long time, so that the moves can be counted.

use gt_core::budget::{ClampStatus, CLAMP_BAND_MW};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::tests::{Rig, ALLOWANCE};
use super::*;

/// A processor: its package draw under a cap (`None`: no cap), in
/// milliwatts.
type Draw = fn(Option<u32>) -> u32;

/// Linear: 0.05 W per MHz from 20 W at the floor, up to 170 W, which the
/// cores reach at 4000 MHz.
fn linear(cap: Option<u32>) -> u32 {
    let cap = cap.unwrap_or(u32::MAX).min(4_000);
    20_000 + (cap - CPU_CAP_FLOOR_MHZ) * 50
}

/// The experiment's table, joined by straight lines: 26 W at 1000 MHz, 34 W
/// at 1500, 47 W at 2000, 87 W at 3000, and 152 W from 3900 MHz up, where
/// the cores run below the cap already.
fn laptop(cap: Option<u32>) -> u32 {
    const POINTS: [(u32, u32); 5] =
        [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (3_900, 152_000)];
    let cap = cap.unwrap_or(u32::MAX);
    if cap >= POINTS[4].0 {
        return POINTS[4].1;
    }
    let upper = POINTS.iter().position(|(mhz, _)| *mhz >= cap).unwrap_or(0).max(1);
    let ((x0, y0), (x1, y1)) = (POINTS[upper - 1], POINTS[upper]);
    let cap = cap.max(x0);
    y0 + (y1 - y0) * (cap - x0) / (x1 - x0)
}

/// Runs `seconds` of readings against `draw`, the GPU drawing what
/// `gpu_at` says each second, with a little noise of its own, and returns
/// the rig. The draw follows the cap after two seconds.
fn run(rig: &mut Rig, draw: Draw, seconds: u64, gpu_at: impl Fn(u64) -> u32, held: &mut Vec<Option<u32>>) {
    for _ in 0..seconds {
        let second = held.len();
        let in_force = if second >= 2 { held[second - 2] } else { None };
        // Plus or minus up to 1.5 W, the same every run.
        let noise = (second as u32 * 7_919 % 3_001) as i64 - 1_500;
        let cpu = (i64::from(draw(in_force)) + noise).max(0) as u32;
        let gpu_mw = gpu_at(second as u64);
        rig.on_mains(cpu, gpu_mw);
        held.push(rig.held);
    }
}

/// The moves asked for from `second` on.
fn moves_from(rig: &Rig, second: u64) -> usize {
    rig.actions.iter().filter(|(at, _)| *at >= second).count()
}

/// Asserts that the draw `draw` gives under the cap held now, with the GPU
/// at `gpu`, is within the band under the allowance.
fn within_band(rig: &Rig, draw: Draw, gpu: u32) {
    let total = draw(rig.held) + gpu;
    assert!(
        total <= ALLOWANCE + 1_500 && total + CLAMP_BAND_MW >= ALLOWANCE - 1_500,
        "{total} mW with the cap at {:?}: {:#?}",
        rig.held,
        rig.lines
    );
}

#[test]
fn sized_moves_converge_on_the_allowance_with_a_linear_processor() {
    let mut rig = Rig::new();
    let mut held = Vec::new();
    // 170 W + 172 W is 43 W over; 127 W for the CPU is about 3140 MHz.
    run(&mut rig, linear, 120, |_| 172_000, &mut held);
    within_band(&rig, linear, 172_000);
    assert_eq!(rig.status(), ClampStatus::Holding);
    let converged = rig.actions.len();
    assert!(converged <= 8, "{} moves: {:#?}", converged, rig.lines);
    // A long steady run: no more moves, so no flapping around the allowance.
    run(&mut rig, linear, 3_600, |_| 172_000, &mut held);
    assert_eq!(moves_from(&rig, 120), 0, "{:#?}", &rig.lines[rig.lines.len().saturating_sub(6)..]);
    within_band(&rig, linear, 172_000);
}

#[test]
fn a_cap_above_what_the_cores_reach_does_nothing_and_the_search_finds_where_it_binds() {
    let mut rig = Rig::new();
    let mut held = Vec::new();
    run(&mut rig, laptop, 180, |_| 172_000, &mut held);
    within_band(&rig, laptop, 172_000);
    // The first move, at 4400 MHz, bought nothing; the next answered.
    assert_eq!(rig.actions[0].1, Action::Set(4_400));
    assert_eq!(rig.actions[1].1, Action::Set(3_400));
    let converged = rig.actions.len();
    assert!(converged <= 10, "{} moves: {:#?}", converged, rig.lines);
    run(&mut rig, laptop, 3_600, |_| 172_000, &mut held);
    assert_eq!(moves_from(&rig, 180), 0, "{:#?}", &rig.lines[rig.lines.len().saturating_sub(6)..]);
}

#[test]
fn a_gpu_that_jumps_from_idle_to_full_is_followed_within_seconds() {
    let mut rig = Rig::new();
    let mut held = Vec::new();
    let gpu = |second: u64| if second < 60 { 40_000 } else { 172_000 };
    // Idle GPU: 152 W + 40 W is far within; no cap.
    run(&mut rig, laptop, 60, gpu, &mut held);
    assert!(rig.actions.is_empty());
    assert_eq!(rig.status(), ClampStatus::Idle);
    // The GPU jumps: over the allowance until the cap has followed.
    run(&mut rig, laptop, 240, gpu, &mut held);
    within_band(&rig, laptop, 172_000);
    let over: Vec<usize> = (60..held.len())
        .filter(|&second| laptop(held[second.saturating_sub(2)]) + 172_000 > ALLOWANCE + 1_500)
        .collect();
    assert!(over.len() <= 30, "{} seconds over: {over:?}", over.len());
    // And back to idle: two raises change nothing much, then let go... or
    // raised until it no longer binds.
    run(&mut rig, laptop, 600, |_| 40_000, &mut held);
    assert_eq!(rig.held, None, "{:#?}", &rig.lines[rig.lines.len().saturating_sub(6)..]);
    assert_eq!(rig.status(), ClampStatus::Idle);
}

#[test]
fn the_laptop_table_reads_as_measured() {
    assert_eq!(laptop(None), 152_000);
    assert_eq!(laptop(Some(4_000)), 152_000);
    assert_eq!(laptop(Some(3_000)), 87_000);
    assert_eq!(laptop(Some(2_000)), 47_000);
    assert_eq!(laptop(Some(1_000)), 26_000);
    assert_eq!(laptop(Some(2_500)), 67_000);
    assert_eq!(linear(None), 170_000);
    assert_eq!(linear(Some(CPU_CAP_FLOOR_MHZ)), 20_000);
}

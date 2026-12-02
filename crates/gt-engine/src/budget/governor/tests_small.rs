//! The governor on a small machine: a 65 W adapter, whose band is 1.6 W
//! (2.5 % of the limit in use), beside a CPU that tops at 15 W. Nothing
//! here touches a power plan.

use gt_core::budget::{clamp_band_mw, ClampStatus, CurvePoint};

use super::tests::{gpu, Rig};
use super::*;

/// 65 W less a reserve of 10 W.
const ALLOWANCE: u32 = 55_000;
/// The GPU's highest limit, and its limit in force.
const GPU_LIMIT: u32 = 33_000;

/// A CPU that gains 1 to 2 W for every 500 MHz and tops near 15 W.
fn small_curve() -> Vec<CurvePoint> {
    [(1_000, 5_000), (1_500, 6_500), (2_000, 8_000), (2_500, 10_000), (3_000, 12_000), (3_500, 14_000), (4_000, 15_000)]
        .into_iter()
        .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
        .collect()
}

fn small_rig(band: Option<u32>) -> Rig {
    let mut rig = Rig::new();
    rig.allowance = Ok(ALLOWANCE);
    rig.band = band;
    rig.limits = Ok(GPU_LIMIT);
    rig.curve = small_curve();
    rig
}

/// A rig trimmed once from its standing cap of 4000 MHz to 3500 MHz, and
/// the draw it saw forgotten, so that the standing cap stays where it was.
fn trimmed(band: Option<u32>) -> Rig {
    let mut rig = small_rig(band);
    // A share of 22 W: with the band of 1.6 W the target is 21.2 W, with
    // 8 W it is 18 W; 4000 MHz (15 W) reads 17.25 W, within both.
    assert_eq!(rig.stand(), Action::Set(4_000));
    rig.steady_ms += 3_000;
    // 24 W beside 33 W is 2 W over: trimmed by the curve's 1 W per 500
    // MHz at 4000 MHz, five steps at the most.
    rig.feed(Some(true), Some(24_000), vec![gpu(GPU_LIMIT, GPU_LIMIT)]);
    assert_eq!(rig.feed(Some(true), Some(24_000), vec![gpu(GPU_LIMIT, GPU_LIMIT)]), Action::Set(3_500));
    assert!(rig.gov.trimmed());
    rig.seen.clear();
    rig.steady_ms += 3_000;
    rig
}

#[test]
fn at_a_limit_of_65_w_the_band_is_1_6_w_and_a_draw_5_w_under_comes_back_up() {
    assert_eq!(clamp_band_mw(65_000), 1_600);
    // 17 W beside 33 W is 50 W: 5 W under the allowance. More than the
    // band of 1.6 W, so after ten readings the cap comes back up a step.
    let mut rig = trimmed(Some(clamp_band_mw(65_000)));
    let mut actions = Vec::new();
    for _ in 0..10 {
        actions.push(rig.feed(Some(true), Some(17_000), vec![gpu(GPU_LIMIT, GPU_LIMIT)]));
    }
    assert_eq!(actions.last(), Some(&Action::Set(3_600)), "{:?}", rig.lines);
    let line = rig.lines.iter().find(|line| line.contains("comes back up")).unwrap();
    assert!(line.contains("under the allowance of 55.0 W by 5.0 W, more than the band of 1.6 W"), "{line}");
    assert_eq!(rig.status(), ClampStatus::Holding);
}

#[test]
fn the_old_8_w_would_have_left_that_draw_alone() {
    // The same machine with a fixed band of 8 W: 5 W under is within it,
    // and the trim stays for good.
    let mut rig = trimmed(Some(8_000));
    for _ in 0..200 {
        assert_eq!(rig.feed(Some(true), Some(17_000), vec![gpu(GPU_LIMIT, GPU_LIMIT)]), Action::Leave);
    }
    assert_eq!(rig.held, Some(3_500));
    assert!(rig.gov.trimmed());
}

#[test]
fn with_no_limit_in_use_there_is_no_band_and_nothing_moves() {
    // A reading with an allowance but no band cannot come from the engine
    // (an allowance is worked from the limit in use); if one did, the rule
    // is refused and nothing is moved, rather than steering within no band.
    let mut rig = small_rig(None);
    rig.held = Some(3_000);
    for _ in 0..30 {
        assert_eq!(rig.feed(Some(true), Some(24_000), vec![gpu(GPU_LIMIT, GPU_LIMIT)]), Action::Leave);
    }
    assert_eq!(rig.stand(), Action::Leave);
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::Unavailable);
    assert!(state.reason.as_deref().unwrap().contains("no total draw limit is in use"), "{state:?}");
    assert_eq!((rig.held, state.standing_cap_mhz), (Some(3_000), None));
}

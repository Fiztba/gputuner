//! The drain guard's ceiling on the governor: the cap lowered to it as a
//! trim, the governor's own trims and raises underneath it, the standing
//! cap held under it, and the way back once it is lifted. Nothing here
//! touches a power plan.

use gt_core::budget::ClampStatus;

use super::tests::{Rig, STANDING};
use super::*;

#[test]
fn a_ceiling_lowers_the_cap_and_nothing_lifts_it_above_until_it_is_lifted() {
    let mut rig = Rig::new();
    rig.stand();
    assert_eq!(rig.held, Some(STANDING));
    rig.gov.set_ceiling(Some(3_000));
    assert_eq!(rig.on_mains(100_000, 150_000), Action::Set(3_000));
    assert!(rig.lines.iter().any(|line| line.contains("drain guard holds the cap under 3000 MHz")), "{:?}", rig.lines);
    assert!(rig.gov.trimmed());
    assert_eq!(rig.status(), ClampStatus::Holding);
    // Far under the allowance for minutes: no raise above the ceiling.
    for _ in 0..300 {
        rig.on_mains(30_000, 60_000);
        assert!(rig.held <= Some(3_000), "{:?}", rig.held);
    }
    // Over the allowance: the governor's own trim goes beneath it.
    for _ in 0..6 {
        rig.on_mains(135_000, 175_000);
    }
    let trimmed = rig.held.unwrap();
    assert!(trimmed < 3_000, "{trimmed}");
    // Under the band again: its raises stop at the ceiling.
    for _ in 0..300 {
        rig.on_mains(30_000, 60_000);
        assert!(rig.held <= Some(3_000), "{:?}", rig.held);
    }
    // The draw seen there lowered the standing cap itself, perhaps under
    // the ceiling: the cap is back at the lower of the two.
    let standing = rig.gov.state().standing_cap_mhz.unwrap();
    assert_eq!(rig.held, Some(standing.min(3_000)));
    // Lifted: back up a step at a time to the standing cap, never above it.
    rig.gov.set_ceiling(None);
    let mut seen = vec![rig.held.unwrap()];
    for _ in 0..300 {
        rig.on_mains(30_000, 60_000);
        seen.push(rig.held.unwrap());
    }
    assert!(seen.windows(2).all(|pair| pair[1] >= pair[0] && pair[1] - pair[0] <= 100), "{seen:?}");
    assert_eq!(rig.held, Some(standing));
    assert!(rig.held <= Some(STANDING));
}

#[test]
fn a_lifted_ceiling_brings_the_cap_back_to_the_standing_cap_it_was_under() {
    let mut rig = Rig::new();
    rig.stand();
    rig.gov.set_ceiling(Some(3_000));
    rig.on_mains(100_000, 150_000);
    for _ in 0..20 {
        rig.on_mains(30_000, 60_000);
    }
    assert_eq!(rig.held, Some(3_000));
    rig.gov.set_ceiling(None);
    for _ in 0..100 {
        rig.on_mains(30_000, 60_000);
        assert!(rig.held <= Some(STANDING));
    }
    assert_eq!(rig.held, Some(STANDING));
    assert!(!rig.gov.trimmed());
}

#[test]
fn a_ceiling_above_the_cap_moves_nothing_and_a_standing_cap_set_under_it_comes_back_up() {
    let mut rig = Rig::new();
    rig.stand();
    rig.gov.set_ceiling(Some(3_500));
    assert_eq!(rig.on_mains(100_000, 150_000), Action::Leave);
    assert_eq!(rig.held, Some(STANDING));
    // A lower ceiling, then a new standing cap above it (no GPU limit to
    // share with): the standing cap is held to the ceiling.
    rig.gov.set_ceiling(Some(2_800));
    rig.on_mains(100_000, 150_000);
    assert_eq!(rig.held, Some(2_800));
    rig.limits = Ok(100_000);
    for _ in 0..5 {
        rig.on_mains(30_000, 60_000);
    }
    assert_eq!(rig.held, Some(2_800));
    rig.gov.set_ceiling(None);
    for _ in 0..600 {
        rig.on_mains(30_000, 60_000);
    }
    // The standing cap for a share of 199 W is where the curve stops
    // rising, 4000 MHz: reached a step at a time.
    assert_eq!(rig.held, Some(4_000));
}

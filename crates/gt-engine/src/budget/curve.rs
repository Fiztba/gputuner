//! The standing cap's pure rules ("The clamp, second design: a standing
//! cap"): the curve the rule uses, the CPU's share and the cap that stands
//! for it, the slope a trim is sized from, and the draws seen at each cap.
//! Reads and writes nothing.
//!
//! - *The curve in use* is the stored curve with, at each cap, the higher of
//!   its figure and the highest draw seen at that cap; every cap at which a
//!   draw was seen becomes a point of it. It is then made to rise or stay
//!   level from one cap to the next (a point is never below the one before
//!   it), so that a draw seen at one cap also holds every cap above it.
//! - *The margin* ([`CURVE_MARGIN_PERCENT`]) is applied once, by the rule,
//!   when it reads the curve in use for the standing cap and for what the
//!   floor's draw is over by (`gt_core::budget::standing_cap`, and here for
//!   no share left). Everything else is real draws: the stored curve and
//!   the draws seen are kept as measured, and the governor's trims and
//!   slopes work on real readings against the allowance.
//! - *The rule* gives the share (the allowance less the GPUs' highest
//!   limits) and the standing cap ([`Standing`]); with no share left the cap
//!   stands at the floor and says by how much the CPU's floor draw is over.
//!   There is no "no cap": a share above everything the curve reaches is
//!   held at the curve's last rise all the same
//!   ([`gt_core::budget::curve_rise_end_mhz`]), since a curve measured in one
//!   state of the machine proves nothing about another.

use gt_core::budget::{
    clamp_band_mw, cpu_share_mw, curve_draw_mw, curve_flaw, curve_rise_end_mhz, standing_cap, watts_text,
    with_curve_margin_mw, CurvePoint, StandingCap, CURVE_MARGIN_PERCENT,
};
use gt_core::cpu_cap::{CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};

/// How much higher than what is known at a cap a draw must be for it to be
/// stored as seen there, in milliwatts: as for the floor's draw seen.
pub const SEEN_STORE_STEP_MW: u32 = 1_000;

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// The bucket of one step a cap belongs to: the cap rounded down to a step.
pub fn bucket(cap_mhz: u32) -> u32 {
    cap_mhz / CPU_CAP_STEP_MHZ * CPU_CAP_STEP_MHZ
}

/// The curve the rule uses: `curve` with the draws `seen` taken in, made to
/// rise or stay level. Empty when `curve` is. Pure. Every figure is a real
/// draw, without the margin: the rule puts the margin on when it reads this
/// curve, the draws seen included.
pub fn in_use(curve: &[CurvePoint], seen: &[CurvePoint]) -> Vec<CurvePoint> {
    if curve.is_empty() {
        return Vec::new();
    }
    let mut caps: Vec<u32> = curve.iter().chain(seen).map(|point| point.cap_mhz).collect();
    caps.sort_unstable();
    caps.dedup();
    let mut highest = 0;
    caps.into_iter()
        .map(|cap_mhz| {
            let measured = curve_draw_mw(curve, cap_mhz).unwrap_or(0);
            let there = seen.iter().filter(|point| point.cap_mhz == cap_mhz).map(|point| point.mw);
            highest = there.fold(measured, u32::max).max(highest);
            CurvePoint { cap_mhz, mw: highest }
        })
        .collect()
}

/// Takes a draw seen at a cap into `seen` when it is at least
/// [`SEEN_STORE_STEP_MW`] above what the curve in use gives there. Returns
/// whether `seen` changed. Pure. The draw is stored as it was really seen,
/// and compared with the real curve: no margin here (the rule adds it when
/// it reads the curve in use).
pub fn note_seen(seen: &mut Vec<CurvePoint>, curve: &[CurvePoint], point: CurvePoint) -> bool {
    let cap_mhz = bucket(point.cap_mhz);
    // A draw or a cap the numbers' file would refuse when it is read next
    // (`gt_core::budget::curve_flaw`) is never stored: a meter's glitch
    // must not make the file unusable.
    if curve_flaw(&[CurvePoint { cap_mhz, mw: point.mw }], "").is_some() {
        return false;
    }
    let known = curve_draw_mw(&in_use(curve, seen), cap_mhz).unwrap_or(0);
    if point.mw < known.saturating_add(SEEN_STORE_STEP_MW) {
        return false;
    }
    match seen.iter_mut().find(|known| known.cap_mhz == cap_mhz) {
        Some(known) => known.mw = point.mw,
        None => {
            seen.push(CurvePoint { cap_mhz, mw: point.mw });
            seen.sort_unstable_by_key(|point| point.cap_mhz);
        }
    }
    true
}

/// Watts per megahertz at `cap_mhz` on `curve` (real draws, no margin: a
/// trim is sized against real readings), as the milliwatts a number of
/// megahertz buy: the segment the cap lies in (or the first, below the
/// curve), and where that segment is level, the curve as a whole. `None`
/// where the curve does not rise at all. Pure.
pub fn slope_at(curve: &[CurvePoint], cap_mhz: u32) -> Option<(u32, u32)> {
    let rise = |a: CurvePoint, b: CurvePoint| {
        (b.mw > a.mw && b.cap_mhz > a.cap_mhz).then(|| (b.mw - a.mw, b.cap_mhz - a.cap_mhz))
    };
    let segment = curve.windows(2).find(|pair| cap_mhz <= pair[1].cap_mhz).or(curve.windows(2).last());
    segment.and_then(|pair| rise(pair[0], pair[1])).or_else(|| rise(*curve.first()?, *curve.last()?))
}

/// Where the cap stands for the CPU's share: always somewhere, once there
/// is a curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// This cap, in megahertz.
    Cap(u32),
    /// The floor; the CPU's floor draw on the curve is over the share by
    /// this many milliwatts.
    Floor {
        /// By how much the share cannot be met.
        over_by_mw: u32,
    },
}

impl Standing {
    /// The cap, in megahertz.
    pub fn cap_mhz(self) -> u32 {
        match self {
            Standing::Cap(cap) => cap,
            Standing::Floor { .. } => CPU_CAP_FLOOR_MHZ,
        }
    }
}

/// What the rule says now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The allowance, in milliwatts.
    pub allowance_mw: u32,
    /// The GPUs' highest limits together, in milliwatts.
    pub gpu_limits_mw: u32,
    /// The CPU's share; `None` when nothing is left.
    pub share_mw: Option<u32>,
    /// Where the cap stands.
    pub standing: Standing,
    /// The curve in use.
    pub curve: Vec<CurvePoint>,
    /// The clamp's band, in milliwatts: [`clamp_band_mw`] of the total draw
    /// limit in use.
    pub band_mw: u32,
}

/// Why there is no curve to steer by.
pub const NO_CURVE: &str = "no curve of the CPU is stored, so there is no standing cap: switch the \
    budget off and run the calibration of the CPU minimum, which measures the curve";

/// Why there is no band: no total draw limit is in use. An allowance is
/// worked from that limit, so this is never said where there is one.
pub const NO_LIMIT: &str = "no total draw limit is in use, so there is no band to steer within";

/// The band of the total draw limit in use ([`clamp_band_mw`]); `None`
/// where no limit is in use. Pure.
pub fn band_of(limit_in_use_mw: Option<u32>) -> Option<u32> {
    limit_in_use_mw.map(clamp_band_mw)
}

/// The rule from the curve in use, the allowance, the GPUs' highest limits
/// and the band of the total draw limit in use ([`band_of`]), or why there
/// is none. Pure.
pub fn rule(
    curve: &[CurvePoint],
    allowance_mw: &Result<u32, String>,
    gpu_limits_mw: &Result<u32, String>,
    band_mw: Option<u32>,
) -> Result<Rule, String> {
    let allowance_mw = *allowance_mw.as_ref().map_err(Clone::clone)?;
    let gpu_limits_mw = *gpu_limits_mw.as_ref().map_err(Clone::clone)?;
    let band_mw = band_mw.ok_or_else(|| NO_LIMIT.to_owned())?;
    if curve.is_empty() {
        return Err(NO_CURVE.to_owned());
    }
    let share_mw = cpu_share_mw(allowance_mw, gpu_limits_mw);
    let standing = match share_mw {
        None => {
            // As gt-core reads the floor: with the margin.
            let floor = with_curve_margin_mw(curve_draw_mw(curve, CPU_CAP_FLOOR_MHZ).unwrap_or(0));
            let over = u64::from(floor) + u64::from(gpu_limits_mw) - u64::from(allowance_mw);
            Standing::Floor { over_by_mw: u32::try_from(over).unwrap_or(u32::MAX) }
        }
        Some(share) => match standing_cap(curve, share, band_mw).ok_or_else(|| NO_CURVE.to_owned())? {
            StandingCap::Cap(cap) => Standing::Cap(cap),
            StandingCap::AtFloor { over_by_mw } => Standing::Floor { over_by_mw },
        },
    };
    Ok(Rule { allowance_mw, gpu_limits_mw, share_mw, standing, curve: curve.to_vec(), band_mw })
}

/// The share and the standing cap with why, in the words of the log.
pub fn rule_words(rule: &Rule) -> String {
    let (allowance, limits) = (w(rule.allowance_mw), w(rule.gpu_limits_mw));
    let Some(share) = rule.share_mw else {
        let over = match rule.standing {
            Standing::Floor { over_by_mw } => w(over_by_mw),
            _ => w(0),
        };
        return format!(
            "nothing is left for the CPU: the GPUs' highest limits, {limits} W, take the whole \
             allowance of {allowance} W, so the cap stands at the floor, {CPU_CAP_FLOOR_MHZ} MHz, \
             and the budget cannot be met by {over} W"
        );
    };
    let head = format!(
        "the CPU's share is {} W (the allowance of {allowance} W less the GPUs' highest limits, \
         {limits} W)",
        w(share)
    );
    match rule.standing {
        Standing::Cap(cap) => {
            let draw = curve_draw_mw(&rule.curve, cap).unwrap_or(0);
            let read = with_curve_margin_mw(draw);
            let room = read < share.saturating_sub(rule.band_mw / 2);
            if room && curve_rise_end_mhz(&rule.curve) == Some(cap) {
                format!(
                    "{head}: the standing cap is {cap} MHz, where the curve stops rising, at {} W, \
                     read as {} W with the margin of {CURVE_MARGIN_PERCENT} %, within the share; it \
                     stands all the same, since a curve measured in one state of the machine \
                     proves nothing about another",
                    w(draw),
                    w(read)
                )
            } else {
                format!(
                    "{head}: the standing cap is {cap} MHz, where the curve gives {} W, read as {} W \
                     with the margin of {CURVE_MARGIN_PERCENT} %, the highest cap within the share \
                     less half the band of {} W",
                    w(draw),
                    w(read),
                    w(rule.band_mw)
                )
            }
        }
        Standing::Floor { over_by_mw } => {
            let floor = curve_draw_mw(&rule.curve, CPU_CAP_FLOOR_MHZ).unwrap_or(0);
            format!(
                "{head}: even at the floor the curve gives {} W, read as {} W with the margin of \
                 {CURVE_MARGIN_PERCENT} %, so the cap stands at the floor, {CPU_CAP_FLOOR_MHZ} MHz, \
                 and the share cannot be met by {} W",
                w(floor),
                w(with_curve_margin_mw(floor)),
                w(over_by_mw)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(list: &[(u32, u32)]) -> Vec<CurvePoint> {
        list.iter().map(|&(cap_mhz, mw)| CurvePoint { cap_mhz, mw }).collect()
    }

    fn laptop() -> Vec<CurvePoint> {
        points(&[(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)])
    }

    #[test]
    fn the_curve_in_use_takes_the_higher_figure_and_never_falls() {
        assert!(in_use(&[], &points(&[(3_000, 99_000)])).is_empty());
        let seen = points(&[(3_000, 100_000), (2_500, 40_000)]);
        let used = in_use(&laptop(), &seen);
        // 2500 MHz becomes a point at the curve's own 67 W (40 W is below
        // it); 3000 MHz takes the 100 W seen; 4000 MHz stays.
        assert_eq!(
            used,
            points(&[(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (2_500, 67_000), (3_000, 100_000), (4_000, 152_000)])
        );
        // A draw seen high at a low cap holds every cap above it.
        let used = in_use(&laptop(), &points(&[(1_500, 60_000)]));
        assert_eq!(used[1].mw, 60_000);
        assert_eq!(used[2].mw, 60_000);
        assert_eq!(used[3].mw, 87_000);
    }

    #[test]
    fn a_draw_is_noted_only_when_a_watt_above_what_is_known() {
        let mut seen = Vec::new();
        assert!(!note_seen(&mut seen, &laptop(), CurvePoint { cap_mhz: 3_000, mw: 87_900 }));
        assert!(note_seen(&mut seen, &laptop(), CurvePoint { cap_mhz: 3_050, mw: 90_000 }));
        assert_eq!(seen, points(&[(3_000, 90_000)]));
        assert!(!note_seen(&mut seen, &laptop(), CurvePoint { cap_mhz: 3_000, mw: 90_500 }));
        assert!(note_seen(&mut seen, &laptop(), CurvePoint { cap_mhz: 2_000, mw: 50_000 }));
        assert_eq!(seen, points(&[(2_000, 50_000), (3_000, 90_000)]));
    }

    #[test]
    fn the_slope_is_the_segments_or_the_whole_curves() {
        assert_eq!(slope_at(&laptop(), 3_500), Some((65_000, 1_000)));
        assert_eq!(slope_at(&laptop(), 3_000), Some((40_000, 1_000)));
        assert_eq!(slope_at(&laptop(), 900), Some((8_000, 500)));
        assert_eq!(slope_at(&laptop(), 9_000), Some((65_000, 1_000)));
        let level = points(&[(1_000, 20_000), (1_500, 40_000), (2_000, 40_000)]);
        assert_eq!(slope_at(&level, 1_800), Some((20_000, 1_000)));
        assert_eq!(slope_at(&points(&[(1_000, 20_000), (1_500, 20_000)]), 1_200), None);
    }

    #[test]
    fn the_rule_gives_the_share_and_the_standing_cap() {
        let ok = |mw: u32| Ok::<u32, String>(mw);
        // A limit of 330 W less a reserve of 27.8 W: a band of 8.3 W.
        let band = band_of(Some(330_000));
        assert_eq!(band, Some(8_300));
        let rule = rule(&laptop(), &ok(302_200), &ok(175_000), band).unwrap();
        // The target is 123.05 W: 3300 MHz gives 106.5 W, read as 122.475 W;
        // 3400 MHz gives 113 W, read as 129.95 W.
        assert_eq!((rule.share_mw, rule.standing), (Some(127_200), Standing::Cap(3_300)));
        assert_eq!(rule.band_mw, 8_300);
        let said = rule_words(&rule);
        assert!(said.contains("127.2 W") && said.contains("standing cap is 3300 MHz"), "{said}");
        assert!(said.contains("gives 106.5 W, read as 122.5 W with the margin of 15 %"), "{said}");
        assert!(said.contains("less half the band of 8.3 W"), "{said}");
        // A share above everything the curve reaches: the cap stands where
        // the curve stops rising, never nowhere, and the words say so.
        let rule = super::rule(&laptop(), &ok(302_200), &ok(100_000), band).unwrap();
        assert_eq!((rule.share_mw, rule.standing), (Some(202_200), Standing::Cap(4_000)));
        let said = rule_words(&rule);
        assert!(said.contains("4000 MHz, where the curve stops rising, at 152.0 W, read as 174.8 W"), "{said}");
        assert!(said.contains("within the share; it stands all the same"), "{said}");
        // A share of 20 W: the floor's 26 W reads as 29.9 W, over by 9.9 W.
        let rule = super::rule(&laptop(), &ok(200_000), &ok(180_000), band).unwrap();
        assert_eq!(rule.standing, Standing::Floor { over_by_mw: 9_900 });
        assert!(rule_words(&rule).contains("gives 26.0 W, read as 29.9 W"), "{}", rule_words(&rule));
        // No share: the floor, over by the margined floor draw and what the
        // GPUs take beyond the allowance: 29.9 + 175 - 170 W.
        let rule = super::rule(&laptop(), &ok(170_000), &ok(175_000), band).unwrap();
        assert_eq!((rule.share_mw, rule.standing), (None, Standing::Floor { over_by_mw: 34_900 }));
        assert!(rule_words(&rule).contains("nothing is left for the CPU"));
        assert_eq!(Standing::Floor { over_by_mw: 1 }.cap_mhz(), CPU_CAP_FLOOR_MHZ);
        // What is missing, in order.
        assert_eq!(super::rule(&[], &ok(1), &ok(1), band), Err(NO_CURVE.to_owned()));
        let no = Err::<u32, String>("no rating".to_owned());
        assert_eq!(super::rule(&laptop(), &no, &ok(1), band), Err("no rating".to_owned()));
        assert_eq!(super::rule(&laptop(), &ok(1), &no, band), Err("no rating".to_owned()));
        // No limit in use, so no band: no rule, never a band of nothing.
        assert_eq!(band_of(None), None);
        assert_eq!(super::rule(&laptop(), &ok(302_200), &ok(175_000), None), Err(NO_LIMIT.to_owned()));
    }

    #[test]
    fn the_band_moves_the_standing_cap_on_a_small_adapter() {
        // A 65 W adapter less a reserve of 10 W, beside a GPU of 35 W: a
        // share of 20 W and a band of 1.6 W, so the target is 19.2 W. On a
        // CPU that tops at 15 W, 3500 MHz (14 W) reads 16.1 W and 4000 MHz
        // (15 W) 17.25 W: both within it, and the curve's end is 4000 MHz.
        let small = points(&[(1_000, 5_000), (2_000, 8_000), (3_000, 12_000), (3_500, 14_000), (4_000, 15_000)]);
        let ok = |mw: u32| Ok::<u32, String>(mw);
        let rule = rule(&small, &ok(55_000), &ok(35_000), band_of(Some(65_000))).unwrap();
        assert_eq!((rule.band_mw, rule.standing), (1_600, Standing::Cap(4_000)));
        // A share of 16 W: the target is 15.2 W; 3000 MHz (12 W) reads 13.8
        // W, 3100 MHz (12.4 W) 14.26 W, 3200 MHz (12.8 W) 14.72 W, 3300 MHz
        // (13.2 W) 15.18 W, 3400 MHz (13.6 W) 15.64 W. The old 8 W would
        // have aimed at 12 W: 2600 MHz (10.4 W) reads 11.96 W, 2700 MHz
        // (10.8 W) 12.42 W.
        let rule = super::rule(&small, &ok(51_000), &ok(35_000), band_of(Some(65_000))).unwrap();
        assert_eq!(rule.standing, Standing::Cap(3_300));
        let old = super::rule(&small, &ok(51_000), &ok(35_000), Some(8_000)).unwrap();
        assert_eq!(old.standing, Standing::Cap(2_600));
    }
}

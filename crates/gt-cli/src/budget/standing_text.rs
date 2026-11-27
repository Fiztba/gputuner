//! What the `budget` commands print of the standing cap (`docs/ARCHITECTURE.md`,
//! "The clamp, second design: a standing cap"): the CPU's curve, the CPU's
//! share of the allowance with its arithmetic, the standing cap the curve
//! gives for that share, and a cap the governor has trimmed below it.
//! Rendered from the state the service or the engine answered. The shared
//! rules of `gt-core` are used only to read the curve between its points and
//! to tell a cap at the floor that cannot meet the share from one that can;
//! the figures said are the service's.

use std::fmt::Write as _;

use gt_core::budget::{
    allowance_mw, clamp_band_mw, curve_draw_mw, curve_rise_end_mhz, standing_cap, with_curve_margin_mw,
    BudgetState, CurvePoint, StandingCap, CURVE_MARGIN_PERCENT,
};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;
use gt_core::guard::GuardStatus;

use super::guard_text;
use super::text::{moment, watts};
use super::CALIBRATE_CPU;

/// Why the CPU is held to its share whether or not the GPU is busy.
pub(crate) const WHY_HELD: &str = "the CPU is held to it whether or not the GPU is busy, because \
                                   the adapter is lost within seconds of being passed";

/// The curve's points in rising order of cap, as the wire is meant to give
/// them; sorted here so that a state in another order still reads right.
pub(crate) fn rising(curve: &[CurvePoint]) -> Vec<CurvePoint> {
    let mut points = curve.to_vec();
    points.sort_by_key(|point| point.cap_mhz);
    points
}

/// One point as `1500 MHz 34.0 W`.
pub(crate) fn point_text(point: &CurvePoint) -> String {
    format!("{} MHz {}", point.cap_mhz, watts(point.mw))
}

/// When the curve was measured. The curve's points carry no time of their
/// own; its calibration stores its first point as the CPU minimum, so the
/// CPU minimum's time is the curve's where the two agree on the cap.
fn measured(state: &BudgetState, first: &CurvePoint, now_unix_s: u64) -> String {
    match &state.cpu_minimum {
        Some(minimum) if minimum.cap_mhz == first.cap_mhz => {
            format!("measured {}", moment(minimum.at_unix_s, now_unix_s))
        }
        _ => "when it was measured is not given".to_owned(),
    }
}

/// The line of the CPU's curve: its points in rising order, when it was
/// measured and that the first is the CPU minimum; or that it is not
/// measured, with the command that measures it.
pub(crate) fn curve_line(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    let points = rising(&state.cpu_curve);
    let Some(first) = points.first() else {
        let _ = writeln!(
            out,
            "  CPU's curve: not measured (measure it on mains with: gputuner {CALIBRATE_CPU})"
        );
        return;
    };
    let listed: Vec<String> = points.iter().map(point_text).collect();
    let _ = writeln!(
        out,
        "  CPU's curve (the package's draw with every core busy at each cap): {}; {}; the first \
         of them is the CPU minimum",
        listed.join(", "),
        measured(state, first, now_unix_s)
    );
}

/// The allowance the share is taken from: the service's figure, or the same
/// rule where it gave none.
fn allowance_of(state: &BudgetState) -> Option<u32> {
    let limit = guard_text::limit_in_use(state);
    let reserve = state.reserve.as_ref().map(|reserve| reserve.mw);
    state.clamp.allowance_mw.or_else(|| allowance_mw(limit?, reserve?))
}

/// Whether anything about the share is said: while the budget is on, or
/// whenever the service gave a figure of it. While the budget is off a
/// service of today says what would hold if it were switched on; an older
/// one works nothing out, and nothing is said.
fn share_said(state: &BudgetState) -> bool {
    let clamp = &state.clamp;
    state.enabled
        || clamp.cpu_share_mw.is_some()
        || clamp.gpu_limits_mw.is_some()
        || clamp.standing_cap_mhz.is_some()
}

/// The lines of the CPU's share: the figure with its arithmetic and why the
/// CPU is held to it; or why there is none.
fn share_lines(out: &mut String, state: &BudgetState) {
    let clamp = &state.clamp;
    let allowance = allowance_of(state);
    match (clamp.cpu_share_mw, allowance, clamp.gpu_limits_mw) {
        (Some(share), Some(allowance), Some(limits)) => {
            let _ = writeln!(
                out,
                "  CPU's share: {}: the allowance of {} less {}, the highest limit the GPUs can be \
                 given",
                watts(share),
                watts(allowance),
                watts(limits)
            );
        }
        (Some(share), _, _) => {
            let _ = writeln!(
                out,
                "  CPU's share: {} (the service did not give its arithmetic)",
                watts(share)
            );
        }
        (None, None, _) => {
            let _ = writeln!(out, "  CPU's share: not known: the allowance is not known");
            return;
        }
        (None, Some(_), None) => {
            let _ = writeln!(
                out,
                "  CPU's share: not known: the highest limit a GPU can be given is not known"
            );
            return;
        }
        (None, Some(allowance), Some(limits)) => {
            let _ = writeln!(
                out,
                "  CPU's share: none: {}, the highest limit the GPUs can be given, takes the whole \
                 allowance of {}",
                watts(limits),
                watts(allowance)
            );
            return;
        }
    }
    if state.enabled {
        let _ = writeln!(out, "    {WHY_HELD}");
    } else {
        let _ = writeln!(out, "    while the budget is on, {WHY_HELD}");
    }
}

/// The line of the standing cap: the cap with the curve's draw at it; that
/// it stands at the floor and by how much the share cannot be met; that
/// none is needed; or why there is none.
fn standing_line(out: &mut String, state: &BudgetState) {
    // A draw from the curve, and what the rule reads it as.
    let read_as = |draw: u32| {
        format!(
            "{} with every core busy, read as {} with the margin of {CURVE_MARGIN_PERCENT} %",
            watts(draw),
            watts(with_curve_margin_mw(draw))
        )
    };
    let clamp = &state.clamp;
    // While the budget is off the service says what would stand; no cap does.
    let label = if state.enabled { "standing cap" } else { "standing cap once the budget is on" };
    let curve = rising(&state.cpu_curve);
    // The band of the limit in use; with no limit there is no share either.
    let band = guard_text::limit_in_use(state).map(clamp_band_mw);
    let rule = clamp.cpu_share_mw.zip(band).and_then(|(share, band)| standing_cap(&curve, share, band));
    match clamp.standing_cap_mhz {
        Some(cap) => {
            let draw = curve_draw_mw(&curve, cap);
            match (rule, draw) {
                (Some(StandingCap::AtFloor { over_by_mw }), Some(draw))
                    if cap <= CPU_CAP_FLOOR_MHZ =>
                {
                    let met = if over_by_mw > 0 {
                        format!("the share cannot be met, by {}", watts(over_by_mw))
                    } else {
                        "the share is only just met".to_owned()
                    };
                    let _ = writeln!(
                        out,
                        "  {label}: {cap} MHz, the floor, where the curve puts the CPU at {}: {met}",
                        read_as(draw)
                    );
                }
                (_, Some(draw))
                    if curve_rise_end_mhz(&curve) == Some(cap)
                        && clamp
                            .cpu_share_mw
                            .is_some_and(|share| with_curve_margin_mw(draw) < share) =>
                {
                    let _ = writeln!(
                        out,
                        "  {label}: {cap} MHz, where the curve stops rising, at {}\n    that is \
                         within the share; the cap stands all the same, because the machine may \
                         draw more in another state than the one the curve was measured in",
                        read_as(draw)
                    );
                }
                (_, Some(draw)) => {
                    let _ = writeln!(
                        out,
                        "  {label}: {cap} MHz, which the curve puts at {}",
                        read_as(draw)
                    );
                }
                (_, None) => {
                    let _ = writeln!(out, "  {label}: {cap} MHz");
                }
            }
        }
        None if curve.is_empty() => {
            let _ = writeln!(
                out,
                "  standing cap: none: the CPU's curve is not measured (gputuner {CALIBRATE_CPU})"
            );
        }
        None if clamp.cpu_share_mw.is_none() => {
            let _ = writeln!(out, "  standing cap: none: the CPU's share is not known");
        }
        None => {
            let _ = writeln!(out, "  standing cap: none (the service holds none)");
        }
    }
}

/// The lines of the share and the standing cap, after the allowance. While
/// the budget is off and the service gave none of their figures, nothing.
pub(crate) fn share_and_standing_lines(out: &mut String, state: &BudgetState) {
    if !share_said(state) {
        return;
    }
    share_lines(out, state);
    standing_line(out, state);
}

/// The line of the cap the budget holds: the cap, and, when the governor or
/// the drain guard has trimmed it below the standing cap, both, with which
/// of the two did.
pub(crate) fn held_cap_line(out: &mut String, state: &BudgetState) {
    let clamp = &state.clamp;
    match (clamp.cap_mhz, clamp.standing_cap_mhz) {
        (Some(cap), Some(standing))
            if cap < standing && state.guard.status == GuardStatus::Trimming =>
        {
            let _ = writeln!(
                out,
                "  cap it holds: {cap} MHz on mains, trimmed below the standing cap of {standing} \
                 MHz by the drain guard while the battery's voltage sags"
            );
        }
        (Some(cap), Some(standing)) if cap < standing => {
            let _ = writeln!(
                out,
                "  cap it holds: {cap} MHz on mains, trimmed below the standing cap of {standing} \
                 MHz because the draw went over the allowance all the same"
            );
        }
        (Some(cap), _) => {
            let _ = writeln!(out, "  cap it holds: {cap} MHz on mains");
        }
        (None, _) if state.enabled => {
            let _ = writeln!(out, "  cap it holds: none");
        }
        (None, _) => {}
    }
}

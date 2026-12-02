//! The adapter power budget's numbers and their calibration
//! (`docs/ARCHITECTURE.md`, "Adapter power budget", "The calibration").
//!
//! Two numbers come from the machine itself: the *CPU minimum*, what the CPU
//! package draws with every core busy and the cap at its floor, measured on
//! mains; and the *system reserve*, what everything draws that is neither the
//! CPU package nor a GPU, measured on battery, where the battery's discharge
//! is the whole machine's draw. This module holds what every crate agrees on:
//! the state on the wire, how long a calibration takes, and the pure rules
//! for a reading and for a result. It reads and writes nothing.

use serde::{Deserialize, Serialize};

/// How long the CPU minimum is measured, in seconds: every core busy with
/// the cap at its floor.
pub const CPU_MINIMUM_SECONDS: u32 = 20;
/// How many of the last seconds of that time count towards the CPU minimum.
pub const CPU_MINIMUM_COUNTED_SECONDS: u32 = 10;
/// How long each of the reserve's two phases lasts, in seconds.
pub const RESERVE_PHASE_SECONDS: u32 = 45;
/// How many seconds at the start of each of the reserve's phases are left
/// out: a battery reports its rate with a delay.
pub const RESERVE_SETTLE_SECONDS: u32 = 15;
/// The least charge the battery must hold for the reserve to be measured, in
/// percent. This app's choice.
pub const CALIBRATION_BATTERY_MIN_PERCENT: u32 = 30;
/// The smallest reserve taken for a result, in milliwatts: below it the
/// readings do not add up. A sanity bound, not a hardware value.
pub const RESERVE_MIN_MW: u32 = 2_000;
/// The largest reserve taken for a result or from the user, in milliwatts.
/// A sanity bound, not a hardware value.
pub const RESERVE_MAX_MW: u32 = 150_000;

/// One of the two things a calibration measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationStep {
    /// The CPU package's draw under load with the cap at its floor; on mains.
    CpuMinimum,
    /// The system reserve; on battery.
    Reserve,
}

/// What a calibration is doing at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationPhase {
    /// The machine is left idle and read.
    Idle,
    /// The service keeps every core busy and reads.
    Loaded,
}

/// Where the stored reserve came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReserveOrigin {
    /// A calibration measured it.
    Measured,
    /// The user typed it in, or adjusted a measured one.
    Entered,
}

/// The system reserve as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reserve {
    /// The reserve the budget uses, in milliwatts.
    pub mw: u32,
    /// Measured or entered.
    pub origin: ReserveOrigin,
    /// When it was stored, in seconds since 1970.
    pub at_unix_s: u64,
    /// What the calibration measured with the machine idle; `None` for a
    /// reserve that was only ever entered.
    pub idle_mw: Option<u32>,
    /// What the calibration measured with every core busy.
    pub loaded_mw: Option<u32>,
    /// True when a GPU's draw could not be read during the calibration, so
    /// that it is counted into the reserve, which is then too high.
    pub gpu_uncounted: bool,
}

/// The CPU minimum as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuMinimum {
    /// The package's draw with every core busy and the cap at its floor, in
    /// milliwatts.
    pub mw: u32,
    /// When it was measured, in seconds since 1970.
    pub at_unix_s: u64,
    /// The cap it was measured at, in megahertz.
    pub cap_mhz: u32,
    /// The package's draw with every core busy and no cap of this app's,
    /// read just before, in milliwatts.
    pub uncapped_mw: u32,
}

/// A calibration that is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalibrationRun {
    /// What is measured.
    pub step: CalibrationStep,
    /// What it is doing now.
    pub phase: CalibrationPhase,
    /// When it began, in seconds since 1970.
    pub started_at_unix_s: u64,
    /// When it will have ended, in seconds since 1970. For the CPU's curve
    /// this is the latest it can end; it ends sooner as a rule.
    pub ends_at_unix_s: u64,
    /// The cap the point under way is measured at, in megahertz; none for
    /// the reserve, and none from an older service.
    #[serde(default)]
    pub cap_mhz: Option<u32>,
    /// The newest point of the curve this run has measured; none before the
    /// first, for the reserve, and from an older service.
    #[serde(default)]
    pub last_point: Option<CurvePoint>,
}

/// How the newest calibration ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalibrationOutcome {
    /// What was measured.
    pub step: CalibrationStep,
    /// When it ended, in seconds since 1970.
    pub at_unix_s: u64,
    /// Whether a number was stored.
    pub stored: bool,
    /// What came of it, as a plain sentence with its numbers.
    pub text: String,
}

/// How many readings the clamp averages over.
pub const CLAMP_AVERAGE_READINGS: usize = 3;
/// How many readings in a row the draw must be over the allowance before
/// the cap is trimmed. A starting value, to be chosen by testing.
pub const CLAMP_OVER_SECONDS: u32 = 2;
/// The distance between two caps of the curve's calibration, in megahertz.
pub const CURVE_STEP_MHZ: u32 = 500;
/// How long the curve's first point, at the floor, is measured, in seconds.
pub const CURVE_FIRST_POINT_SECONDS: u32 = 8;
/// How long each later point of the curve is measured, in seconds.
pub const CURVE_POINT_SECONDS: u32 = 6;
/// How many of the last seconds of a point count towards its figure.
pub const CURVE_COUNTED_SECONDS: u32 = 3;
/// How far below the allowance the curve's calibration stops raising the
/// cap, in milliwatts, so that it never takes the machine over itself: two
/// bands ([`clamp_band_mw`]) of the total draw limit in use, which is 5 % of
/// it and at least 2 W (15 W at 300 W, 3.2 W at 65 W).
pub fn curve_headroom_mw(limit_in_use_mw: u32) -> u32 {
    clamp_band_mw(limit_in_use_mw).saturating_mul(2)
}

/// What counts as a rise, or as a fall, between two draws of a CPU's curve,
/// as a share of the highest draw the curve has reached, in ten-thousandths:
/// 5 %. A share, because CPUs differ by a factor of ten in what they draw: a
/// fixed 8 W, which this was, is more than a low-power CPU gains over 500
/// MHz anywhere on its curve.
pub const CURVE_RISE_PER_10000: u32 = 500;
/// The least a rise is, in milliwatts: under it the meter's own unrest
/// would pass for one.
pub const CURVE_RISE_MIN_MW: u32 = 500;

/// `per_10000` ten-thousandths of `mw`, to the nearest 100 mW.
fn share_to_tenth_of_a_watt(mw: u32, per_10000: u32) -> u32 {
    let share = u64::from(mw) * u64::from(per_10000) / 10_000;
    u32::try_from((share + 50) / 100 * 100).unwrap_or(u32::MAX)
}

/// What counts as a rise or a fall on a curve whose highest draw is
/// `highest_mw`, in milliwatts: [`CURVE_RISE_PER_10000`] of it to the
/// nearest 0.1 W, at least [`CURVE_RISE_MIN_MW`] (7.5 W for a curve that
/// tops at 149.3 W, 0.8 W for one that tops at 15 W).
pub fn curve_rise_mw(highest_mw: u32) -> u32 {
    share_to_tenth_of_a_watt(highest_mw, CURVE_RISE_PER_10000).max(CURVE_RISE_MIN_MW)
}
/// The curve's calibration is refused while a GPU draws more than its
/// highest limit divided by this.
pub const CURVE_GPU_IDLE_DIVISOR: u32 = 3;

/// One point of the CPU's curve: what the package draws with every core busy
/// at one cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoint {
    /// The cap on the processor's frequency, in megahertz.
    pub cap_mhz: u32,
    /// The package's draw at it, in milliwatts.
    pub mw: u32,
}

/// The draw the curve gives at `cap_mhz`, read between its points. Below the
/// first point it is the first point's draw; above the last it is the last
/// point's, because a cap above where the curve ends no longer binds. `None`
/// for an empty curve. The points must be in rising order of cap.
pub fn curve_draw_mw(curve: &[CurvePoint], cap_mhz: u32) -> Option<u32> {
    let (first, last) = (curve.first()?, curve.last()?);
    if cap_mhz <= first.cap_mhz {
        return Some(first.mw);
    }
    if cap_mhz >= last.cap_mhz {
        return Some(last.mw);
    }
    let pair = curve.windows(2).find(|pair| cap_mhz <= pair[1].cap_mhz)?;
    let (a, b) = (pair[0], pair[1]);
    let span = i128::from(b.cap_mhz.saturating_sub(a.cap_mhz)).max(1);
    let along = i128::from(cap_mhz.saturating_sub(a.cap_mhz)).min(span);
    let (low, high) = (i128::from(a.mw), i128::from(b.mw));
    // In `i128` every product of two `u32` differences fits, whatever the
    // file held; the result lies between the two draws, so it fits a `u32`.
    let mw = low + (high - low) * along / span;
    Some(u32::try_from(mw.max(0)).unwrap_or(u32::MAX))
}

/// The highest draw a point of the CPU's curve, or a draw seen at a cap,
/// may hold in the numbers' file, in milliwatts: 2 kW. A sanity bound, not
/// a hardware value: far above what any processor package draws, and far
/// enough inside the arithmetic that no sum or product of the rule's can
/// overflow with it.
pub const CURVE_DRAW_SANITY_MW: u32 = 2_000_000;

/// Why a curve, or the draws seen at each cap, as read from the numbers'
/// file cannot be used: a cap outside the cap's floor to
/// [`crate::cpu_cap::CPU_CAP_SANITY_MHZ`], a draw above
/// [`CURVE_DRAW_SANITY_MW`], or caps not in rising order. `None` when it can.
/// `what` names it in the sentence. Pure.
pub fn curve_flaw(points: &[CurvePoint], what: &str) -> Option<String> {
    let (floor, sanity) = (crate::cpu_cap::CPU_CAP_FLOOR_MHZ, crate::cpu_cap::CPU_CAP_SANITY_MHZ);
    if let Some(point) = points.iter().find(|point| !(floor..=sanity).contains(&point.cap_mhz)) {
        return Some(format!(
            "{what} holds a cap of {} MHz, outside {floor} to {sanity} MHz",
            point.cap_mhz
        ));
    }
    if let Some(point) = points.iter().find(|point| point.mw > CURVE_DRAW_SANITY_MW) {
        return Some(format!(
            "{what} holds a draw of {} mW at {} MHz, above {CURVE_DRAW_SANITY_MW} mW",
            point.mw, point.cap_mhz
        ));
    }
    if !points.windows(2).all(|pair| pair[0].cap_mhz < pair[1].cap_mhz) {
        return Some(format!("{what} is not in rising order of cap"));
    }
    None
}

/// The cap at which the curve stops rising: the first point after which no
/// later point is a rise ([`curve_rise_mw`] of the curve's highest draw) or
/// more above it; the last point of a curve that rises to its end. `None`
/// for an empty curve.
///
/// Where a curve stops rising, something other than the cap was holding the
/// CPU when it was measured: the end of what the cores can do, or a limit of
/// the machine's that may be lifted another day (a manufacturer's mode, a
/// cooler that is attached or not). The two cannot be told apart, so above
/// this cap the curve says nothing about what the CPU can draw.
pub fn curve_rise_end_mhz(curve: &[CurvePoint]) -> Option<u32> {
    let rise = curve_rise_mw(curve.iter().map(|point| point.mw).max()?);
    curve
        .iter()
        .enumerate()
        .find(|(index, point)| {
            let reach = point.mw.saturating_add(rise);
            curve[index + 1..].iter().all(|later| later.mw < reach)
        })
        .map(|(_, point)| point.cap_mhz)
}

/// What the curve says about holding the CPU to a share. There is no "no cap
/// is needed" (since the first live curve, 2026-11-25): a curve that stays
/// under the share proves nothing about the machine in another state, so a
/// cap stands at the curve's last rise instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandingCap {
    /// This cap holds the CPU within the share.
    Cap(u32),
    /// Even at the floor the curve's draw is above the share, by this many
    /// milliwatts. The cap stands at the floor.
    AtFloor {
        /// By how much the share cannot be met.
        over_by_mw: u32,
    },
}

/// How much higher than the curve the rule reads every draw, in percent.
///
/// The curve is what this app's load drew. Measured against the heaviest
/// work known on the development laptop (2026-11-25, "The curve with the new
/// load"), that load was 2 to 14 % under at every cap; the owner chose 15 %.
pub const CURVE_MARGIN_PERCENT: u32 = 15;

/// A draw from the curve as the rule reads it: with the margin
/// ([`CURVE_MARGIN_PERCENT`]) on top.
pub fn with_curve_margin_mw(mw: u32) -> u32 {
    let with = u64::from(mw) * u64::from(100 + CURVE_MARGIN_PERCENT) / 100;
    u32::try_from(with).unwrap_or(u32::MAX)
}

/// The standing cap for a CPU share of `share_mw`: the highest cap, in whole
/// steps from the floor up to where the curve stops rising
/// ([`curve_rise_end_mhz`]), whose draw on the curve, read with the margin
/// ([`with_curve_margin_mw`]), is at or below the share less half the band
/// `band_mw` ([`clamp_band_mw`] of the limit in use). A share above everything the curve reaches is held at
/// the curve's last rise all the same: there the cap costs nothing in the
/// state the curve was measured in, and it is the only thing that stands if
/// the machine is in another. `None` for an empty curve. Whatever the curve
/// holds, no cap above [`crate::cpu_cap::CPU_CAP_SANITY_MHZ`] is looked at.
pub fn standing_cap(curve: &[CurvePoint], share_mw: u32, band_mw: u32) -> Option<StandingCap> {
    let top = curve_rise_end_mhz(curve)?.min(crate::cpu_cap::CPU_CAP_SANITY_MHZ);
    let floor = crate::cpu_cap::CPU_CAP_FLOOR_MHZ;
    let step = crate::cpu_cap::CPU_CAP_STEP_MHZ;
    let target = share_mw.saturating_sub(band_mw / 2);
    let at_floor = with_curve_margin_mw(curve_draw_mw(curve, floor)?);
    if at_floor > target {
        return Some(StandingCap::AtFloor { over_by_mw: at_floor.saturating_sub(share_mw) });
    }
    let mut best = floor;
    let mut cap = floor;
    while cap <= top.max(floor) {
        if with_curve_margin_mw(curve_draw_mw(curve, cap)?) <= target {
            best = cap;
        }
        cap += step;
    }
    Some(StandingCap::Cap(best))
}

/// The CPU's share: the allowance less the highest limit each GPU can be
/// given now, summed. `None` when nothing is left.
pub fn cpu_share_mw(allowance_mw: u32, gpu_limits_mw: u32) -> Option<u32> {
    allowance_mw.checked_sub(gpu_limits_mw).filter(|&left| left > 0)
}
/// How long the draw must be under the allowance by more than the band
/// before the cap is raised, in seconds. A starting value.
pub const CLAMP_UNDER_SECONDS: u32 = 10;
/// The band under the allowance within which the cap is left as it is, as
/// a share of the total draw limit in use, in ten-thousandths: 2.5 %. A
/// share, because adapters run from 45 W to 330 W and more: the fixed 8 W
/// this was is an eighth of a 65 W adapter. A starting value: it is the
/// development laptop's 8 W of 300 W to 330 W, and no small machine has
/// been measured.
pub const CLAMP_BAND_PER_10000: u32 = 250;
/// The least the band is, in milliwatts.
pub const CLAMP_BAND_MIN_MW: u32 = 1_000;

/// The clamp's band for a total draw limit in use of `limit_in_use_mw`, in
/// milliwatts: [`CLAMP_BAND_PER_10000`] of it to the nearest 0.1 W, at
/// least [`CLAMP_BAND_MIN_MW`] (7.5 W at 300 W, 8.3 W at 330 W, 1.6 W at
/// 65 W). The governor leaves the cap alone within it under the allowance,
/// the standing cap aims half of it under the CPU's share, a sag's trim is
/// worth one of it on the curve, and the drain guard learns in steps of it.
pub fn clamp_band_mw(limit_in_use_mw: u32) -> u32 {
    share_to_tenth_of_a_watt(limit_in_use_mw, CLAMP_BAND_PER_10000).max(CLAMP_BAND_MIN_MW)
}
/// How long the CPU package's draw may be missing before the clamp lets go,
/// in seconds.
pub const CLAMP_MISSING_SECONDS: u32 = 10;

/// What the clamp is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClampStatus {
    /// The budget is switched off.
    Off,
    /// The budget is on and cannot act here; the state's `reason` says why.
    Unavailable,
    /// The machine runs on battery: the cap is a mains value and nothing is
    /// done.
    OnBattery,
    /// On, and the draw is within the allowance with no cap.
    Idle,
    /// On, and the cap is holding the CPU down.
    Holding,
    /// The cap is at its floor and the draw is still over the allowance.
    AtFloor,
    /// A reading the clamp needs has been missing: the cap was taken away
    /// and nothing is steered until it is back. `reason` says which.
    LetGo,
}

/// The clamp as the service sees it now. Every draw is the average the clamp
/// steers by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClampState {
    /// What the clamp is doing.
    pub status: ClampStatus,
    /// Why, for `unavailable` and `let_go`; `None` otherwise.
    pub reason: Option<String>,
    /// The total draw limit less the system reserve, in milliwatts; `None`
    /// while one of the two is not known.
    pub allowance_mw: Option<u32>,
    /// The CPU package's draw, in milliwatts.
    pub cpu_mw: Option<u32>,
    /// The GPUs' draw together, in milliwatts; a GPU whose draw cannot be
    /// read counts at its limit in force.
    pub gpus_mw: Option<u32>,
    /// The cap the budget holds, in megahertz; `None` when it holds none.
    pub cap_mhz: Option<u32>,
    /// By how much the draw is over the allowance with the cap at its floor,
    /// in milliwatts; `None` unless the status is `at_floor`.
    pub over_by_mw: Option<u32>,
    /// The sustained CPU limit that would fit beside the GPUs' limits in
    /// force: the allowance less those limits. `None` while the allowance or
    /// a limit is not known, and when nothing is left.
    pub fitting_sustained_mw: Option<u32>,
    /// The highest limit each GPU can be given now, summed, in milliwatts;
    /// `None` while one of them is not known.
    pub gpu_limits_mw: Option<u32>,
    /// The CPU's share: the allowance less those limits. `None` while either
    /// is not known, and when nothing is left.
    pub cpu_share_mw: Option<u32>,
    /// The cap that stands for that share, from the curve; `None` when none
    /// is needed or the curve is not there.
    pub standing_cap_mhz: Option<u32>,
    /// Why `fitting_sustained_mw` is `None`: nothing is left beside the
    /// GPUs' limits, or a figure it is worked out from is not known. `None`
    /// while it holds a figure, and from an older service (which did not
    /// tell the cases apart).
    #[serde(default)]
    pub fitting_none: Option<FittingNone>,
}

/// Why no sustained CPU limit is given ([`ClampState::fitting_none`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FittingNone {
    /// Both are known, and the GPUs' limits in force leave nothing of the
    /// allowance: no sustained limit fits.
    NothingLeft,
    /// A GPU's power limit in force is not known.
    LimitNotKnown,
    /// The allowance is not known (no rating or no reserve).
    AllowanceNotKnown,
}

/// The sustained CPU limit that fits beside the GPUs' limits in force
/// (`limits_mw`, their sum) in the allowance, or why none is given. Pure.
pub fn fitting_sustained(
    allowance_mw: Option<u32>,
    limits_mw: Option<u32>,
) -> Result<u32, FittingNone> {
    let allowance = allowance_mw.ok_or(FittingNone::AllowanceNotKnown)?;
    let limits = limits_mw.ok_or(FittingNone::LimitNotKnown)?;
    allowance.checked_sub(limits).filter(|&left| left > 0).ok_or(FittingNone::NothingLeft)
}

impl ClampState {
    /// Sets the fitting sustained limit and why it is none, from the
    /// allowance and the sum of the GPUs' limits in force.
    pub fn set_fitting(&mut self, allowance_mw: Option<u32>, limits_mw: Option<u32>) {
        let fitting = fitting_sustained(allowance_mw, limits_mw);
        self.fitting_sustained_mw = fitting.ok();
        self.fitting_none = fitting.err();
    }

    /// The state of a budget that is switched off.
    pub fn off() -> Self {
        Self {
            status: ClampStatus::Off,
            reason: None,
            allowance_mw: None,
            cpu_mw: None,
            gpus_mw: None,
            cap_mhz: None,
            over_by_mw: None,
            fitting_sustained_mw: None,
            gpu_limits_mw: None,
            cpu_share_mw: None,
            standing_cap_mhz: None,
            fitting_none: None,
        }
    }
}

/// The allowance: the total draw limit less the system reserve. `None` when
/// the reserve is the limit or more: nothing is left for the CPU and the GPUs.
pub fn allowance_mw(total_draw_limit_mw: u32, reserve_mw: u32) -> Option<u32> {
    total_draw_limit_mw.checked_sub(reserve_mw).filter(|&left| left > 0)
}

/// The total draw limit in use: the user's own limit where one is set, else
/// the adapter's rating.
pub fn total_draw_limit_in_use(adapter_rating_mw: Option<u32>, limit_mw: Option<u32>) -> Option<u32> {
    limit_mw.or(adapter_rating_mw)
}

/// Why a total draw limit is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LimitRefusal {
    /// No adapter rating is stored to hold it against.
    #[error("no adapter rating is stored, so a total draw limit has nothing to stay within")]
    NoRating,
    /// Above the adapter's rating.
    #[error("a total draw limit of {asked} W is above the adapter's rating of {rating} W")]
    AboveRating {
        /// The limit asked for, in watts with one decimal.
        asked: String,
        /// The rating, in watts with one decimal.
        rating: String,
    },
    /// Not above the reserve.
    #[error("a total draw limit of {asked} W leaves nothing beside the system reserve of {reserve} W")]
    NothingLeft {
        /// The limit asked for.
        asked: String,
        /// The reserve.
        reserve: String,
    },
}

/// Checks a total draw limit the user enters: at most the adapter's rating,
/// and above the reserve where one is stored.
pub fn check_total_draw_limit(
    asked_mw: u32,
    adapter_rating_mw: Option<u32>,
    reserve_mw: Option<u32>,
) -> Result<(), LimitRefusal> {
    let rating = adapter_rating_mw.ok_or(LimitRefusal::NoRating)?;
    if asked_mw > rating {
        return Err(LimitRefusal::AboveRating {
            asked: watts_text(i64::from(asked_mw)),
            rating: watts_text(i64::from(rating)),
        });
    }
    match reserve_mw {
        Some(reserve) if asked_mw <= reserve => Err(LimitRefusal::NothingLeft {
            asked: watts_text(i64::from(asked_mw)),
            reserve: watts_text(i64::from(reserve)),
        }),
        _ => Ok(()),
    }
}

/// The CPU's floor draw wherever the budget says what fits: the higher of
/// the measured CPU minimum and the highest draw seen with the cap at its
/// floor. `None` when neither is known.
pub fn cpu_floor_draw_mw(cpu_minimum_mw: Option<u32>, seen_at_floor_mw: Option<u32>) -> Option<u32> {
    match (cpu_minimum_mw, seen_at_floor_mw) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// The adapter power budget's numbers, as the service holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetState {
    /// Whether the budget is switched on.
    pub enabled: bool,
    /// The adapter rating the user entered, in milliwatts.
    pub adapter_rating_mw: Option<u32>,
    /// The user's own total draw limit, in milliwatts; `None`: the rating.
    pub total_draw_limit_mw: Option<u32>,
    /// The highest CPU package draw seen while the cap sat at its floor, in
    /// milliwatts.
    pub floor_draw_seen_mw: Option<u32>,
    /// What the clamp is doing. While the budget is off its status is `off`
    /// and its allowance, the GPUs' limits, the share, the standing cap, the
    /// fitting sustained limit and the over-by figure say **what would hold
    /// if the budget were switched on now**, as far as the numbers are known;
    /// the cap held and the draws are empty.
    pub clamp: ClampState,
    /// The system reserve, once one is stored.
    pub reserve: Option<Reserve>,
    /// The CPU minimum, once it has been measured.
    pub cpu_minimum: Option<CpuMinimum>,
    /// The CPU's curve: the package's draw with every core busy at a row of
    /// caps, in rising order of cap. Empty until it has been measured.
    pub cpu_curve: Vec<CurvePoint>,
    /// How much higher than the curve the rule reads every draw, in percent
    /// ([`CURVE_MARGIN_PERCENT`]), so that a client can show the curve as the
    /// rule reads it without a rule of its own. 0 from an older service.
    #[serde(default)]
    pub curve_margin_percent: u32,
    /// The cap at which the curve in use stops rising
    /// ([`curve_rise_end_mhz`]); none without a curve, and from an older
    /// service.
    #[serde(default)]
    pub curve_rise_end_mhz: Option<u32>,
    /// The calibration under way, if one is.
    pub calibration: Option<CalibrationRun>,
    /// How the newest calibration ended, if one ever ran.
    pub last_calibration: Option<CalibrationOutcome>,
    /// The total draw limit in use: the lower of the user's own (or the
    /// rating) and the limit the drain guard learned
    /// ([`crate::guard::limit_in_use_mw`]). The allowance is worked from
    /// it. None without a rating and a limit, and from an older service.
    #[serde(default)]
    pub limit_in_use_mw: Option<u32>,
    /// The drain guard: what it is doing, what it learned, the newest sag.
    /// From an older service: off, with nothing learned.
    #[serde(default)]
    pub guard: crate::guard::GuardState,
    /// Why the numbers' file (`budget.json`) could not be read, as a plain
    /// sentence, while it cannot: the figures it holds (whether the budget
    /// is on, the user's own limit, the reserve, the CPU's curve, the learned
    /// limit, the newest calibration) are then not known, and every field
    /// above that comes from it reads as if nothing were stored. The service
    /// reads the file again by itself, and nothing is written over it
    /// meanwhile. Absent when the file was read, and from an older service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_unread: Option<String>,
}

/// One second's figure for the reserve, in milliwatts: the battery's
/// discharge, less the CPU package's draw, less the GPUs' draw. `None` when
/// the battery is not discharging or a reading is missing. The figure can be
/// negative when the readings of one second do not belong together; the
/// median over a phase is what is judged.
pub fn reserve_figure_mw(battery_rate_mw: Option<i32>, cpu_mw: Option<u32>, gpus_mw: u32) -> Option<i64> {
    let rate = battery_rate_mw?;
    if rate >= 0 {
        return None;
    }
    Some(-i64::from(rate) - i64::from(cpu_mw?) - i64::from(gpus_mw))
}

/// The median of `values`: the middle one, or the mean of the middle two.
/// `None` for none.
pub fn median(values: &[i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 { sorted[mid] } else { (sorted[mid - 1] + sorted[mid]).div_euclid(2) })
}

/// Why a calibration's result is not stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResultRefusal {
    /// The reserve is outside what can be one.
    #[error(
        "the readings do not add up: they give a system reserve of {watts} W, and one below \
         {min} W or above {max} W is not taken for a result"
    )]
    ReserveOutOfRange {
        /// The reserve the readings give, in watts with one decimal.
        watts: String,
        /// The lower bound in whole watts.
        min: u32,
        /// The upper bound in whole watts.
        max: u32,
    },
    /// The cap did not lower the draw.
    #[error(
        "the cap did not lower the draw: the CPU package drew {capped} W with the cap at its \
         floor and {uncapped} W without it"
    )]
    CapDidNothing {
        /// The draw under the cap, in watts with one decimal.
        capped: String,
        /// The draw without it.
        uncapped: String,
    },
}

/// Milliwatts as watts with one decimal, for a sentence.
pub fn watts_text(mw: i64) -> String {
    let sign = if mw < 0 { "-" } else { "" };
    let tenths = (mw.abs() + 50) / 100;
    format!("{sign}{}.{}", tenths / 10, tenths % 10)
}

/// The reserve to store from the two phases' medians: the higher of the two,
/// when it is one a machine can have.
pub fn reserve_result(idle_mw: i64, loaded_mw: i64) -> Result<u32, ResultRefusal> {
    let higher = idle_mw.max(loaded_mw);
    check_reserve_mw(higher)
}

/// A reserve in milliwatts that is within the bounds, as a `u32`.
pub fn check_reserve_mw(mw: i64) -> Result<u32, ResultRefusal> {
    if (i64::from(RESERVE_MIN_MW)..=i64::from(RESERVE_MAX_MW)).contains(&mw) {
        // In range, so it fits.
        Ok(mw as u32)
    } else {
        Err(ResultRefusal::ReserveOutOfRange {
            watts: watts_text(mw),
            min: RESERVE_MIN_MW / 1000,
            max: RESERVE_MAX_MW / 1000,
        })
    }
}

/// The CPU minimum to store: the draw under the cap, when it is below the
/// draw without it.
pub fn cpu_minimum_result(capped_mw: u32, uncapped_mw: u32) -> Result<u32, ResultRefusal> {
    if capped_mw < uncapped_mw {
        Ok(capped_mw)
    } else {
        Err(ResultRefusal::CapDidNothing {
            capped: watts_text(i64::from(capped_mw)),
            uncapped: watts_text(i64::from(uncapped_mw)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserve_figure_needs_a_discharge_and_a_cpu_reading() {
        assert_eq!(reserve_figure_mw(Some(-60_000), Some(20_000), 12_000), Some(28_000));
        assert_eq!(reserve_figure_mw(Some(-60_000), Some(20_000), 0), Some(40_000));
        // Charging or idle is no discharge; a missing reading is no figure.
        assert_eq!(reserve_figure_mw(Some(0), Some(20_000), 0), None);
        assert_eq!(reserve_figure_mw(Some(5_000), Some(20_000), 0), None);
        assert_eq!(reserve_figure_mw(None, Some(20_000), 0), None);
        assert_eq!(reserve_figure_mw(Some(-60_000), None, 0), None);
        // Readings that do not belong together can go below zero.
        assert_eq!(reserve_figure_mw(Some(-10_000), Some(20_000), 0), Some(-10_000));
    }

    #[test]
    fn the_median_is_the_middle_or_the_mean_of_the_middle_two() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[7]), Some(7));
        assert_eq!(median(&[9, 1, 5]), Some(5));
        assert_eq!(median(&[4, 1, 3, 2]), Some(2));
        assert_eq!(median(&[-3, 10, 1_000_000, 4]), Some(7));
    }

    #[test]
    fn the_stored_reserve_is_the_higher_figure_within_the_bounds() {
        assert_eq!(reserve_result(24_000, 31_000), Ok(31_000));
        assert_eq!(reserve_result(31_000, 24_000), Ok(31_000));
        assert_eq!(reserve_result(2_000, 1_000), Ok(2_000));
        let low = reserve_result(1_500, -4_000).unwrap_err().to_string();
        assert!(low.contains("1.5 W") && low.contains("2 W") && low.contains("150 W"), "{low}");
        assert!(reserve_result(150_001, 0).is_err());
        assert_eq!(check_reserve_mw(150_000), Ok(150_000));
    }

    #[test]
    fn the_cpu_minimum_must_be_below_the_draw_without_the_cap() {
        assert_eq!(cpu_minimum_result(26_000, 152_000), Ok(26_000));
        let text = cpu_minimum_result(150_000, 150_000).unwrap_err().to_string();
        assert!(text.contains("150.0 W") && text.contains("did not lower"), "{text}");
        assert!(cpu_minimum_result(160_000, 150_000).is_err());
    }

    #[test]
    fn the_allowance_is_the_limit_less_the_reserve() {
        assert_eq!(allowance_mw(330_000, 27_800), Some(302_200));
        assert_eq!(allowance_mw(27_800, 27_800), None);
        assert_eq!(allowance_mw(20_000, 27_800), None);
        assert_eq!(total_draw_limit_in_use(Some(330_000), None), Some(330_000));
        assert_eq!(total_draw_limit_in_use(Some(330_000), Some(300_000)), Some(300_000));
        assert_eq!(total_draw_limit_in_use(None, None), None);
    }

    #[test]
    fn a_total_draw_limit_stays_within_the_rating_and_above_the_reserve() {
        assert_eq!(check_total_draw_limit(300_000, Some(330_000), Some(27_800)), Ok(()));
        assert_eq!(check_total_draw_limit(330_000, Some(330_000), None), Ok(()));
        assert_eq!(check_total_draw_limit(300_000, None, None), Err(LimitRefusal::NoRating));
        let above = check_total_draw_limit(331_000, Some(330_000), None).unwrap_err().to_string();
        assert!(above.contains("331.0 W") && above.contains("330.0 W"), "{above}");
        let nothing = check_total_draw_limit(27_800, Some(330_000), Some(27_800)).unwrap_err().to_string();
        assert!(nothing.contains("27.8 W") && nothing.contains("leaves nothing"), "{nothing}");
    }

    #[test]
    fn the_cpu_floor_draw_is_the_higher_of_what_was_measured_and_what_was_seen() {
        assert_eq!(cpu_floor_draw_mw(Some(20_300), Some(26_400)), Some(26_400));
        assert_eq!(cpu_floor_draw_mw(Some(20_300), Some(19_000)), Some(20_300));
        assert_eq!(cpu_floor_draw_mw(Some(20_300), None), Some(20_300));
        assert_eq!(cpu_floor_draw_mw(None, Some(26_400)), Some(26_400));
        assert_eq!(cpu_floor_draw_mw(None, None), None);
    }

    fn laptop_curve() -> Vec<CurvePoint> {
        [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)]
            .into_iter()
            .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
            .collect()
    }

    #[test]
    fn the_curve_is_read_between_its_points_and_flat_beyond_them() {
        let curve = laptop_curve();
        assert_eq!(curve_draw_mw(&curve, 1_000), Some(26_000));
        assert_eq!(curve_draw_mw(&curve, 500), Some(26_000));
        assert_eq!(curve_draw_mw(&curve, 2_500), Some(67_000));
        assert_eq!(curve_draw_mw(&curve, 3_500), Some(119_500));
        assert_eq!(curve_draw_mw(&curve, 4_000), Some(152_000));
        assert_eq!(curve_draw_mw(&curve, 5_000), Some(152_000));
        assert_eq!(curve_draw_mw(&[], 3_000), None);
    }

    #[test]
    fn the_standing_cap_is_the_highest_cap_within_the_share() {
        let curve = laptop_curve();
        // A limit of 330 W: a band of 8.3 W. A share of 127.2 W: the target
        // is 123.05 W. With the margin of 15 %, 3300 MHz (106.5 W on the
        // curve) reads 122.5 W and 3400 MHz (113 W) reads 130 W.
        let band = clamp_band_mw(330_000);
        assert_eq!(band, 8_300);
        assert_eq!(with_curve_margin_mw(106_500), 122_475);
        assert_eq!(standing_cap(&curve, 127_200, band), Some(StandingCap::Cap(3_300)));
        // A share the curve never reaches is held at the curve's last rise
        // all the same: its end is where the measuring stopped.
        assert_eq!(standing_cap(&curve, 200_000, band), Some(StandingCap::Cap(4_000)));
        // A share below the floor's draw is held at the floor and says by how much.
        // The floor's 26 W reads 29.9 W.
        assert_eq!(standing_cap(&curve, 20_000, band), Some(StandingCap::AtFloor { over_by_mw: 9_900 }));
        assert_eq!(standing_cap(&curve, 35_000, band), Some(StandingCap::Cap(1_000)));
        assert_eq!(standing_cap(&[], 127_200, band), None);
        // The band moves the target: with none at all 3300 MHz still holds,
        // and with one of 12 W (the target 121.2 W) it no longer does.
        assert_eq!(standing_cap(&curve, 127_200, 0), Some(StandingCap::Cap(3_300)));
        assert_eq!(standing_cap(&curve, 127_200, 12_000), Some(StandingCap::Cap(3_200)));
        assert_eq!(cpu_share_mw(302_200, 175_000), Some(127_200));
        assert_eq!(cpu_share_mw(150_000, 175_000), None);
    }

    #[test]
    fn a_curve_that_stops_rising_is_never_read_as_no_cap_needed() {
        // The first live curve (2026-11-25, the machine held to about 100 W
        // by itself): it stops rising at 3500 MHz.
        let live: Vec<CurvePoint> = [
            (1_000, 22_900),
            (1_500, 28_100),
            (2_000, 37_800),
            (2_500, 50_400),
            (3_000, 69_900),
            (3_500, 93_300),
            (4_000, 95_800),
            (4_500, 93_200),
        ]
        .into_iter()
        .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
        .collect();
        // A rise is 5 % of its top of 95.8 W: 4.8 W.
        assert_eq!(curve_rise_mw(95_800), 4_800);
        assert_eq!(curve_rise_end_mhz(&live), Some(3_500));
        let band = clamp_band_mw(330_000);
        // The share of 127.2 W is above everything it reaches, and the cap
        // stands at 3500 MHz, not nowhere.
        assert_eq!(standing_cap(&live, 127_200, band), Some(StandingCap::Cap(3_500)));
        // A lower share is met on the rising part as before.
        assert_eq!(standing_cap(&live, 60_000, band), Some(StandingCap::Cap(2_400)));
        // A curve that rises to its end stops there; one point is its own end.
        assert_eq!(curve_rise_end_mhz(&laptop_curve()), Some(4_000));
        assert_eq!(curve_rise_end_mhz(&live[..1]), Some(1_000));
        assert_eq!(curve_rise_end_mhz(&[]), None);
        // A draw seen later that lifts the curve beyond the old rise moves
        // the end with it.
        let mut lifted = live.clone();
        lifted[6].mw = 150_000;
        lifted[7].mw = 150_000;
        assert_eq!(curve_rise_end_mhz(&lifted), Some(4_000));
        assert_eq!(standing_cap(&lifted, 127_200, band), Some(StandingCap::Cap(3_600)));
    }

    #[test]
    fn the_band_and_the_headroom_are_shares_of_the_limit_in_use() {
        // 2.5 % to the nearest tenth of a watt, never under 1 W.
        assert_eq!(clamp_band_mw(300_000), 7_500);
        assert_eq!(clamp_band_mw(330_000), 8_300);
        assert_eq!(clamp_band_mw(140_000), 3_500);
        assert_eq!(clamp_band_mw(65_000), 1_600);
        assert_eq!(clamp_band_mw(45_000), 1_100);
        assert_eq!(clamp_band_mw(30_000), 1_000);
        assert_eq!(clamp_band_mw(0), 1_000);
        // The headroom is two bands: 5 %, never under 2 W.
        assert_eq!(curve_headroom_mw(300_000), 15_000);
        assert_eq!(curve_headroom_mw(65_000), 3_200);
        assert_eq!(curve_headroom_mw(20_000), 2_000);
    }

    #[test]
    fn a_curve_with_absurd_figures_ends_the_rule_and_cannot_overflow() {
        // A point at the top of `u32`: the loop used to wrap past it (in a
        // release build) and never end; it stops at the sanity bound now.
        let absurd = vec![
            CurvePoint { cap_mhz: 1_000, mw: 26_000 },
            CurvePoint { cap_mhz: u32::MAX - 50, mw: 30_000 },
            CurvePoint { cap_mhz: u32::MAX, mw: u32::MAX },
        ];
        assert_eq!(curve_rise_end_mhz(&absurd), Some(u32::MAX));
        let cap = standing_cap(&absurd, 1_000_000, 7_500);
        assert_eq!(cap, Some(StandingCap::Cap(crate::cpu_cap::CPU_CAP_SANITY_MHZ)));
        // The interpolation of the widest span and the widest fall or rise
        // there is (the product overflowed `i64`) gives a draw between the two.
        let wide = [CurvePoint { cap_mhz: 0, mw: 0 }, CurvePoint { cap_mhz: u32::MAX, mw: u32::MAX }];
        assert_eq!(curve_draw_mw(&wide, u32::MAX - 1), Some(u32::MAX - 1));
        assert_eq!(curve_draw_mw(&wide, u32::MAX / 2), Some(u32::MAX / 2));
        let falling = [CurvePoint { cap_mhz: 0, mw: u32::MAX }, CurvePoint { cap_mhz: u32::MAX, mw: 0 }];
        assert_eq!(curve_draw_mw(&falling, u32::MAX - 1), Some(1));
    }

    #[test]
    fn a_curve_outside_its_sanity_bounds_or_out_of_order_has_a_flaw() {
        let at = |cap_mhz: u32, mw: u32| CurvePoint { cap_mhz, mw };
        let floor = crate::cpu_cap::CPU_CAP_FLOOR_MHZ;
        let sanity = crate::cpu_cap::CPU_CAP_SANITY_MHZ;
        assert_eq!(curve_flaw(&[], "the curve"), None);
        assert_eq!(curve_flaw(&laptop_curve(), "the curve"), None);
        assert_eq!(curve_flaw(&[at(floor, 1), at(sanity, CURVE_DRAW_SANITY_MW)], "the curve"), None);
        let above = curve_flaw(&[at(floor, 1), at(sanity + 100, 2)], "the curve").unwrap();
        assert!(above.contains("20100 MHz") && above.contains("1000 to 20000 MHz"), "{above}");
        assert!(curve_flaw(&[at(floor - 100, 1)], "the curve").is_some());
        assert!(curve_flaw(&[at(u32::MAX, 1)], "the curve").is_some());
        let draw = curve_flaw(&[at(floor, CURVE_DRAW_SANITY_MW + 1)], "the curve").unwrap();
        assert!(draw.contains("2000001 mW") && draw.contains("above 2000000 mW"), "{draw}");
        let order = curve_flaw(&[at(2_000, 1), at(2_000, 2)], "the draws seen").unwrap();
        assert_eq!(order, "the draws seen is not in rising order of cap");
        // Within the bounds every sum and product of the rule fits: the
        // margin, the rise and a whole share of the highest draw.
        assert!(u64::from(CURVE_DRAW_SANITY_MW) * 115 / 100 < u64::from(u32::MAX));
        assert!(CURVE_DRAW_SANITY_MW.checked_mul(2).is_some());
    }

    #[test]
    fn a_low_power_cpus_curve_rises_to_its_end_and_gives_a_cap_above_the_floor() {
        // A CPU that tops at 15 W gains 1 to 2 W for every 500 MHz: under
        // the 8 W that used to count as a rise at every step, which ended
        // its curve at its first point and stood its cap at the floor.
        let small: Vec<CurvePoint> = [
            (1_000, 5_000),
            (1_500, 6_500),
            (2_000, 8_000),
            (2_500, 10_000),
            (3_000, 12_000),
            (3_500, 14_000),
            (4_000, 15_000),
        ]
        .into_iter()
        .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
        .collect();
        // A rise is 5 % of the curve's top to the nearest tenth of a watt,
        // never under half a watt.
        assert_eq!(curve_rise_mw(15_000), 800);
        assert_eq!(curve_rise_mw(149_300), 7_500);
        assert_eq!(curve_rise_mw(4_000), 500);
        assert_eq!(curve_rise_end_mhz(&small), Some(4_000));
        // On a 65 W adapter (a band of 1.6 W) a share of 12 W aims at 11.2 W:
        // 2400 MHz (9.6 W on the curve) reads 11.04 W, 2500 MHz 11.5 W.
        assert_eq!(standing_cap(&small, 12_000, clamp_band_mw(65_000)), Some(StandingCap::Cap(2_400)));
        // Where it stops rising, it ends: three points within 0.6 W of each
        // other (5 % of 12.5 W) end the curve at the first of them.
        let mut held = small.clone();
        held[5].mw = 12_300;
        held[6].mw = 12_500;
        assert_eq!(curve_rise_mw(12_500), 600);
        assert_eq!(curve_rise_end_mhz(&held), Some(3_000));
    }

    #[test]
    fn watts_are_written_with_one_decimal() {
        assert_eq!(watts_text(26_040), "26.0");
        assert_eq!(watts_text(26_050), "26.1");
        assert_eq!(watts_text(-1_500), "-1.5");
        assert_eq!(watts_text(0), "0.0");
    }

    #[test]
    fn the_state_round_trips() {
        let state = BudgetState {
            enabled: true,
            adapter_rating_mw: Some(330_000),
            total_draw_limit_mw: None,
            floor_draw_seen_mw: Some(26_400),
            clamp: ClampState {
                status: ClampStatus::Holding,
                reason: None,
                allowance_mw: allowance_mw(330_000, 31_000),
                cpu_mw: Some(118_000),
                gpus_mw: Some(172_000),
                cap_mhz: Some(3_300),
                over_by_mw: None,
                fitting_sustained_mw: Some(124_000),
                gpu_limits_mw: Some(175_000),
                cpu_share_mw: cpu_share_mw(299_000, 175_000),
                standing_cap_mhz: Some(3_300),
                fitting_none: None,
            },
            reserve: Some(Reserve {
                mw: 31_000,
                origin: ReserveOrigin::Measured,
                at_unix_s: 1_764_050_000,
                idle_mw: Some(24_000),
                loaded_mw: Some(31_000),
                gpu_uncounted: false,
            }),
            cpu_minimum: Some(CpuMinimum { mw: 26_000, at_unix_s: 1_764_049_000, cap_mhz: 1_000, uncapped_mw: 152_000 }),
            cpu_curve: vec![
                CurvePoint { cap_mhz: 1_000, mw: 26_000 },
                CurvePoint { cap_mhz: 3_000, mw: 87_000 },
                CurvePoint { cap_mhz: 4_000, mw: 152_000 },
            ],
            curve_margin_percent: CURVE_MARGIN_PERCENT,
            curve_rise_end_mhz: Some(4_000),
            calibration: Some(CalibrationRun {
                step: CalibrationStep::Reserve,
                phase: CalibrationPhase::Loaded,
                started_at_unix_s: 1_764_050_100,
                ends_at_unix_s: 1_764_050_190,
                cap_mhz: None,
                last_point: None,
            }),
            last_calibration: None,
            limit_in_use_mw: Some(330_000),
            guard: crate::guard::GuardState {
                status: crate::guard::GuardStatus::Watching,
                ..Default::default()
            },
            file_unread: None,
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["guard"]["status"], "watching");
        assert_eq!(json["limit_in_use_mw"], 330_000);
        assert_eq!(json["reserve"]["origin"], "measured");
        assert_eq!(json["calibration"]["step"], "reserve");
        assert_eq!(json["clamp"]["status"], "holding");
        assert_eq!(json["clamp"]["allowance_mw"], 299_000);
        // A file that was read: no such field on the wire at all.
        assert!(json.get("file_unread").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<BudgetState>(json).unwrap(), state);
        // A file that could not be read: the reason, and back.
        let unread = BudgetState { file_unread: Some("it is held by another program".to_owned()), ..state };
        let json = serde_json::to_value(&unread).unwrap();
        assert_eq!(json["file_unread"], "it is held by another program");
        assert_eq!(serde_json::from_value::<BudgetState>(json).unwrap(), unread);
    }

    #[test]
    fn no_fitting_sustained_limit_says_why() {
        assert_eq!(fitting_sustained(Some(299_000), Some(175_000)), Ok(124_000));
        assert_eq!(fitting_sustained(Some(299_000), Some(299_000)), Err(FittingNone::NothingLeft));
        assert_eq!(fitting_sustained(Some(299_000), Some(320_000)), Err(FittingNone::NothingLeft));
        assert_eq!(fitting_sustained(Some(299_000), None), Err(FittingNone::LimitNotKnown));
        assert_eq!(fitting_sustained(None, None), Err(FittingNone::AllowanceNotKnown));
        let mut clamp = ClampState::off();
        clamp.set_fitting(Some(299_000), None);
        assert_eq!((clamp.fitting_sustained_mw, clamp.fitting_none), (None, Some(FittingNone::LimitNotKnown)));
        let json = serde_json::to_value(&clamp).unwrap();
        assert_eq!(json["fitting_none"], "limit_not_known");
        clamp.set_fitting(Some(299_000), Some(175_000));
        assert_eq!((clamp.fitting_sustained_mw, clamp.fitting_none), (Some(124_000), None));
        // An older service sends no reason.
        let mut older = serde_json::to_value(ClampState::off()).unwrap();
        older.as_object_mut().unwrap().remove("fitting_none");
        assert_eq!(serde_json::from_value::<ClampState>(older).unwrap().fitting_none, None);
    }
}

//! The plan of a power-ceiling override: what a request would write, every
//! soft limit it passes, and everything that stands in the way now ("The
//! power-ceiling override" in `docs/ARCHITECTURE.md`).
//!
//! The work is pure: [`plan`] takes the override's state as
//! [`crate::Engine::override_state`] gives it (a fresh map and a fresh read
//! of the key), the request, the two gates and the adapter's figures of
//! [`Gates`], and the backend's
//! encoder, and reads and writes nothing else. The engine's call is
//! [`crate::Engine::plan_override`].
//!
//! In order:
//!
//! 1. A request that fails [`OverrideRequest::check_shape`] is
//!    [`PlanError::Invalid`].
//! 2. Without a map nothing can be worked out: no values and no warnings,
//!    the blocker `no_map` with the reason, and the blockers that need no
//!    map.
//! 3. The proof touches the maximum of the `total_board_power` policy, with
//!    [`proof_value`]. Each ceiling touches the maximum of the policy with
//!    its role, checked with [`check_ceiling`].
//! 4. The backend encodes one value per touched field, in the order of the
//!    request.
//! 5. The warnings (soft limits) and the blockers follow. A proof that
//!    failed on this GPU (the state's `proof`) is the blocker
//!    `proof_failed` for every plan, the proof's included, and comes first;
//!    so is a record of proofs that cannot be read ([`Gates::proof_unread`]),
//!    which may hold such a failure.

use gt_core::{
    check_ceiling, far_above_factory, format_policy_value, proof_value, proportional_current_ma,
    GpuError, MapFieldKind, MapPolicy, OverridePlan, OverrideRequest, OverrideState,
    OverrideValue, OverrideWarning, OverrideWarningId, PlanBlocker, PlanBlockerId, PlannedValue,
    PowerMap, PowerPolicyRole, PowerPolicyUnit, TouchedField, PROOF_STEP_MW,
};

use super::NO_IMAGE;

/// Why no plan could be made. Each variant's text is the sentence for the
/// client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    /// There is no GPU with this id.
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(gt_core::GpuId),
    /// The request cannot be worked out on this GPU: its shape, a policy
    /// the map does not hold, no room for a proof, or a backend that could
    /// not encode the values.
    #[error("{0}")]
    Invalid(String),
    /// A ceiling is not one that can be written: not above the factory
    /// maximum, or not on the step of its unit.
    #[error("{0}")]
    OutOfRange(String),
}

/// What a plan asks besides the state. The engine answers it from the
/// record of proofs and from the machine settings, both read for each plan;
/// it is a parameter so that the rules can be tested either way.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gates {
    /// Whether a proof has passed for this GPU.
    pub proof_passed: bool,
    /// Why the record of proofs cannot be read now, when it cannot. It is
    /// then not known whether a proof failed here, and every plan, the
    /// proof's included, is blocked by `proof_failed` with a sentence that
    /// says the record cannot be read and why ("no record" is a file that is
    /// not there, never one that could not be read).
    pub proof_unread: Option<String>,
    /// Whether "allow unvalidated overrides" is switched on.
    pub unvalidated_allowed: bool,
    /// What the soft limit `adapter_rating` is worked out from. Nothing
    /// else reads it.
    pub adapter: AdapterFigures,
}

/// What the soft limit `adapter_rating` holds a power ceiling against: the
/// adapter budget's numbers and the machine's other GPUs, all in
/// milliwatts. A figure that is missing is named in the warning, never
/// assumed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AdapterFigures {
    /// The power adapter's rating stored for this machine.
    pub rating_mw: Option<u32>,
    /// The user's own total draw limit, where one is set.
    pub own_limit_mw: Option<u32>,
    /// The total draw limit the drain guard learned, if any.
    pub learned_limit_mw: Option<u32>,
    /// The system reserve, once one is stored.
    pub reserve_mw: Option<u32>,
    /// The CPU's floor draw ([`gt_core::budget::cpu_floor_draw_mw`]): the
    /// higher of the measured CPU minimum and the highest package draw
    /// seen with the cap at its floor.
    pub cpu_floor_mw: Option<u32>,
    /// The highest power limits of the machine's other GPUs together, as
    /// far as they are known; 0 with no other GPU.
    pub other_gpus_mw: u32,
    /// Whether another GPU's highest power limit is not known.
    pub other_gpu_unknown: bool,
    /// Whether the adapter budget is switched on: only then is the CPU held
    /// to what the GPUs' limits leave it.
    pub budget_on: bool,
}

impl AdapterFigures {
    /// The total draw limit in use and whose it is, as the adapter budget
    /// works it out: the user's own limit or the rating, never above the
    /// rating, and the learned limit where that is lower. `None` without a
    /// rating.
    fn limit(&self) -> Option<(u32, &'static str)> {
        let rating = self.rating_mw?;
        let own = self.own_limit_mw.filter(|&own| own < rating);
        let base = own.unwrap_or(rating);
        let limit = gt_core::guard::limit_in_use_mw(Some(base), self.learned_limit_mw)?;
        Some(match (limit < base, own) {
            (true, _) => (limit, "that the drain guard learned"),
            (false, Some(_)) => (limit, "set for this machine"),
            (false, None) => (limit, ""),
        })
    }
}

/// How the rating is stored, for the warning `adapter_rating` when none is:
/// the command line's own words for it.
pub const STORE_ADAPTER_RATING: &str = "gputuner adapter set <watts>";

/// The blocker `proof_needed`'s sentence.
pub const PROOF_NEEDED: &str = "no proof has passed on this GPU model, firmware version and \
    driver yet; the first override raises nothing";

/// The blocker `unvalidated_not_allowed`'s sentence.
pub const UNVALIDATED_NOT_ALLOWED: &str =
    "raising a ceiling needs \"allow unvalidated overrides\" switched on for this machine";

/// Works out the plan of `request` from `state`. Pure: `encode` is the
/// backend's encoder ([`gt_core::GpuBackend::encode_override_values`]),
/// asked once, and only when there is a map and every touched field is
/// known.
pub fn plan(
    state: &OverrideState,
    request: &OverrideRequest,
    gates: Gates,
    encode: impl FnOnce(&PowerMap, &[(u32, u32)]) -> Result<Vec<OverrideValue>, GpuError>,
) -> Result<OverridePlan, PlanError> {
    plan_encoded(state, request, gates, encode).map(|(plan, _)| plan)
}

/// As [`plan`], with the values as the backend encoded them, one for each
/// of the plan's values and in the same order: what an apply hands to the
/// backend to write. Pure.
pub(crate) fn plan_encoded(
    state: &OverrideState,
    request: &OverrideRequest,
    gates: Gates,
    encode: impl FnOnce(&PowerMap, &[(u32, u32)]) -> Result<Vec<OverrideValue>, GpuError>,
) -> Result<(OverridePlan, Vec<OverrideValue>), PlanError> {
    request.check_shape().map_err(|error| PlanError::Invalid(error.to_string()))?;
    // A failed proof stands in the way of every plan, the proof's included,
    // and comes first: nothing more is written on that GPU.
    // A record of proofs that cannot be read may hold a failure: it stands
    // in the way as one would, until a read succeeds.
    let unread = gates.proof_unread.as_deref().map(proof_record_unread);
    let failed = unread.or_else(|| proof_failed(state));
    let foreign = failed.into_iter().chain(foreign_values(state));
    let ceiling_gates = |blockers: &mut Vec<PlanBlocker>| {
        if request.proof {
            return;
        }
        // Not suggested while the record that may hold a failed one is not read.
        if !gates.proof_passed && gates.proof_unread.is_none() {
            blockers.push(blocker(PlanBlockerId::ProofNeeded, PROOF_NEEDED.to_owned()));
        }
        if !gates.unvalidated_allowed {
            let text = UNVALIDATED_NOT_ALLOWED.to_owned();
            blockers.push(blocker(PlanBlockerId::UnvalidatedNotAllowed, text));
        }
    };
    let empty = |blockers| OverridePlan {
        gpu: state.gpu.clone(),
        proof: request.proof,
        values: Vec::new(),
        warnings: Vec::new(),
        blockers,
    };
    let Some(map) = &state.map else {
        let why = state.no_map_reason.clone().filter(|why| !why.trim().is_empty());
        let why = why.unwrap_or_else(|| NO_IMAGE.to_owned());
        let mut blockers: Vec<PlanBlocker> = foreign.collect();
        let at = usize::from(blockers.first().is_some_and(|b| b.id == PlanBlockerId::ProofFailed));
        blockers.insert(at, blocker(PlanBlockerId::NoMap, why));
        ceiling_gates(&mut blockers);
        return Ok((empty(blockers), Vec::new()));
    };

    let touched = touched_fields(map, request)?;
    let changes: Vec<(u32, u32)> =
        touched.iter().map(|(policy, value)| (policy.max.offset, *value)).collect();
    let encoded = encode(map, &changes).map_err(|error| PlanError::Invalid(error.to_string()))?;
    if encoded.len() != changes.len() {
        return Err(PlanError::Invalid(format!(
            "the GPU's backend encoded {} override values for {} fields, so no plan can be made",
            encoded.len(),
            changes.len()
        )));
    }
    let values = encoded
        .iter()
        .zip(&touched)
        .map(|(encoded, (policy, value))| PlannedValue {
            name: encoded.name.clone(),
            data_hex: encoded.data_hex.clone(),
            touches: maximum_of(policy),
            value: *value,
        })
        .collect();

    let warnings =
        if request.proof { Vec::new() } else { warnings(map, request, &gates.adapter) };
    let mut blockers: Vec<PlanBlocker> = foreign.collect();
    for (policy, _) in touched.iter().filter(|(policy, _)| !policy.max.confirmed) {
        blockers.push(blocker(PlanBlockerId::UnconfirmedField, unconfirmed_text(policy)));
    }
    ceiling_gates(&mut blockers);
    for warning in warnings.iter().filter(|warning| !warning.acknowledged) {
        let text = format!("the request does not acknowledge the warning {}", warning.id.as_str());
        blockers.push(blocker(PlanBlockerId::UnacknowledgedWarning, text));
    }
    let plan =
        OverridePlan { gpu: state.gpu.clone(), proof: request.proof, values, warnings, blockers };
    Ok((plan, encoded))
}

fn blocker(id: PlanBlockerId, text: String) -> PlanBlocker {
    PlanBlocker { id, text }
}

/// The policy whose maximum each part of the request replaces, with the
/// value it puts there, in the order of the request.
fn touched_fields<'m>(
    map: &'m PowerMap,
    request: &OverrideRequest,
) -> Result<Vec<(&'m MapPolicy, u32)>, PlanError> {
    if request.proof {
        let Some(board) = map.policy_with_role(PowerPolicyRole::TotalBoardPower) else {
            return Err(PlanError::Invalid(
                "the map of the firmware image holds no total board power policy, so there is no \
                 maximum for the proof to move"
                    .to_owned(),
            ));
        };
        let (default, max) = (board.default.factory, board.max.factory);
        let Some(value) = proof_value(default, max) else {
            return Err(PlanError::Invalid(format!(
                "there is no room for a proof: the factory maximum of the total board power, {}, \
                 cannot be moved down by {} and stay above its factory default of {}",
                format_policy_value(board.unit, max),
                format_policy_value(PowerPolicyUnit::Milliwatt, PROOF_STEP_MW),
                format_policy_value(board.unit, default)
            )));
        };
        return Ok(vec![(board, value)]);
    }
    let mut touched = Vec::new();
    for (role, value) in request.ceilings() {
        let what = ceiling_name(role);
        let Some(policy) = map.policy_with_role(role) else {
            return Err(PlanError::Invalid(format!(
                "the map of the firmware image holds no {} policy, so the {what} cannot be raised",
                policy_name(role)
            )));
        };
        check_ceiling(policy.unit, value, policy.max.factory)
            .map_err(|error| PlanError::OutOfRange(format!("for the {what}, {error}")))?;
        touched.push((policy, value));
    }
    Ok(touched)
}

/// The maximum field of `policy`, with its factory value.
fn maximum_of(policy: &MapPolicy) -> TouchedField {
    TouchedField {
        policy: policy.index,
        role: policy.role,
        unit: policy.unit,
        field: MapFieldKind::Maximum,
        factory: policy.max.factory,
    }
}

/// What a ceiling of `role` is called: "power ceiling", "core rail
/// ceiling", "input current ceiling".
fn ceiling_name(role: PowerPolicyRole) -> &'static str {
    match role {
        PowerPolicyRole::TotalBoardPower => "power ceiling",
        PowerPolicyRole::CoreRail => "core rail ceiling",
        PowerPolicyRole::BoardInputCurrent => "input current ceiling",
        PowerPolicyRole::MemoryRail => "memory rail ceiling",
        PowerPolicyRole::Other => "ceiling",
    }
}

/// `name` with its indefinite article.
fn with_article(name: &str) -> String {
    let vowel = name.starts_with(['a', 'e', 'i', 'o', 'u']);
    format!("{} {name}", if vowel { "an" } else { "a" })
}

/// What the policy of `role` is called in a sentence.
fn policy_name(role: PowerPolicyRole) -> &'static str {
    match role {
        PowerPolicyRole::TotalBoardPower => "total board power",
        PowerPolicyRole::CoreRail => "core rail",
        PowerPolicyRole::BoardInputCurrent => "board input current",
        PowerPolicyRole::MemoryRail => "memory rail",
        PowerPolicyRole::Other => "unnamed",
    }
}

/// The blocker `foreign_values`, when the key holds any override value
/// that is not the app's own (`own` is false: no open override journal
/// names it with exactly its bytes), or when the key could not be read.
fn foreign_values(state: &OverrideState) -> Option<PlanBlocker> {
    let others = state.key_values.iter().filter(|value| !value.own).count();
    let text = match (&state.key_error, others) {
        (Some(why), _) => format!(
            "the GPU's driver key could not be read ({why}), so it is not known whether it holds \
             override values that GPUTuner did not write; GPUTuner writes none until the key \
             can be read"
        ),
        (None, 0) => return None,
        (None, 1) => "the GPU's driver key holds 1 override value that GPUTuner did not write; it \
                      has to be removed, and the driver loaded again, before GPUTuner writes any"
            .to_owned(),
        (None, count) => format!(
            "the GPU's driver key holds {count} override values that GPUTuner did not write; they \
             have to be removed, and the driver loaded again, before GPUTuner writes any"
        ),
    };
    Some(blocker(PlanBlockerId::ForeignValues, text))
}

/// What the blocker `proof_failed` says before the proof's own evidence.
pub const PROOF_FAILED: &str = "a proof failed on this GPU model, firmware version and driver, so \
    GPUTuner writes no override here";

/// The blocker `proof_failed`, when the state's record of the proof for
/// this GPU says it failed, with the evidence.
fn proof_failed(state: &OverrideState) -> Option<PlanBlocker> {
    let record = state.proof.as_ref().filter(|record| !record.passed)?;
    Some(blocker(PlanBlockerId::ProofFailed, format!("{PROOF_FAILED}: {}", record.text)))
}

/// The blocker `proof_failed` while the record of proofs cannot be read
/// (`why`): a failure it holds is not forgotten for that. The wire has no
/// blocker of its own for it; `proof_failed` is the one that stops every
/// plan, the proof's included, and suggests no proof.
fn proof_record_unread(why: &str) -> PlanBlocker {
    blocker(
        PlanBlockerId::ProofFailed,
        format!(
            "the record of proofs cannot be read ({why}), so it is not known whether a proof \
             failed on this GPU model, firmware version and driver; GPUTuner writes no override \
             here, the proof included, until it can be read"
        ),
    )
}

fn unconfirmed_text(policy: &MapPolicy) -> String {
    format!(
        "the driver does not report the factory {} of the {} now ({} in the firmware image), so \
         that field is not written",
        MapFieldKind::Maximum.label(),
        policy_name(policy.role),
        format_policy_value(policy.unit, policy.max.factory)
    )
}

/// `numerator / denominator` to two decimals, rounded half up.
fn ratio_text(numerator: u32, denominator: u32) -> String {
    let hundredths =
        (u64::from(numerator) * 100 + u64::from(denominator) / 2) / u64::from(denominator);
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// `parts` as a list in a sentence: "a", "a and b", "a, b and c".
fn listed(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// The sentence of the soft limit `adapter_rating` for a power ceiling of
/// `ceiling_mw`, or `None` when the ceiling is shown to fit: the ceiling,
/// the other GPUs' highest limits, the CPU's floor draw and the system
/// reserve together are at most the total draw limit in use, none of
/// them is missing, and the adapter budget is switched on.
///
/// Otherwise it says which case it is, with its numbers: no rating stored;
/// everything known and the sum above the limit; what is known already
/// above the limit, before what is not known is counted; what is known
/// within the limit, with what is not known named, so that the ceiling is
/// not shown to fit; or everything known and within the limit while the
/// budget is off, when nothing holds the CPU at its lowest draw (owner,
/// 2026-11-26). The limit is named as what it is: the adapter's
/// rating, the user's own limit, or the one the drain guard learned.
///
/// The two measured figures, the CPU's floor draw and the reserve, are
/// counted to the nearest tenth of a watt, as every page shows them, so
/// that the sum in the sentence is the sum of the parts it names. Pure.
pub fn adapter_rating_text(ceiling_mw: u32, figures: &AdapterFigures) -> Option<String> {
    let watts = |mw: u32| format_policy_value(PowerPolicyUnit::Milliwatt, mw);
    let shown = watts(ceiling_mw);
    let Some((limit, whose)) = figures.limit() else {
        return Some(format!(
            "no power adapter rating is stored for this machine, so it cannot be told whether a \
             power ceiling of {shown} fits the power adapter; the rating on the adapter's label \
             is stored with \"{STORE_ADAPTER_RATING}\""
        ));
    };
    let limit_text = match whose {
        "" => format!("the power adapter's stored rating of {}", watts(limit)),
        whose => format!("the total draw limit of {} {whose}", watts(limit)),
    };
    let mut counted = vec![format!("a power ceiling of {shown}")];
    let mut sum = ceiling_mw;
    let mut missing = Vec::new();
    let mut measurable = Vec::new();
    if figures.other_gpus_mw > 0 {
        let others = watts(figures.other_gpus_mw);
        counted.push(format!("the other GPUs' highest power limits of {others}"));
        sum = sum.saturating_add(figures.other_gpus_mw);
    }
    if figures.other_gpu_unknown {
        missing.push("another GPU's highest power limit".to_owned());
    }
    let named = [("the CPU's lowest draw", figures.cpu_floor_mw), ("the system reserve", figures.reserve_mw)];
    for (name, figure) in named {
        match figure {
            Some(mw) => {
                let mw = mw.saturating_add(50) / 100 * 100;
                counted.push(format!("{name} of {}", watts(mw)));
                sum = sum.saturating_add(mw);
            }
            None => {
                missing.push(name.to_owned());
                measurable.push(name.to_owned());
            }
        }
    }
    let over = sum.checked_sub(limit).filter(|&over| over > 0);
    let subject = listed(&counted);
    if over.is_none() && missing.is_empty() {
        if figures.budget_on {
            return None;
        }
        return Some(format!(
            "{subject} come to {}, within {limit_text}, but only with the CPU held at its lowest draw, \
             and the adapter budget, which holds it there, is switched off",
            watts(sum)
        ));
    }
    let alone = counted.len() == 1;
    let verb = if missing.len() == 1 { "is" } else { "are" };
    let unknown = listed(&missing);
    Some(match (over, missing.is_empty()) {
        (Some(over), true) => {
            format!("{subject} come to {}, {} above {limit_text}", watts(sum), watts(over))
        }
        (Some(over), false) => {
            let head = if alone {
                format!("{subject} is {} above {limit_text}", watts(over))
            } else {
                format!("{subject} come to {}, {} above {limit_text}", watts(sum), watts(over))
            };
            format!("{head}, before {unknown}, which {verb} not known, {verb} counted")
        }
        (None, _) => {
            let head = if alone {
                format!("{subject} is within {limit_text}")
            } else {
                format!("{subject} come to {}, within {limit_text}", watts(sum))
            };
            let how = if measurable.is_empty() {
                String::new()
            } else {
                format!("; the adapter budget's calibration measures {}", listed(&measurable))
            };
            format!("{head}, but {unknown} {verb} not known, so it is not shown to fit{how}")
        }
    })
}

/// The soft limits the ceilings of `request` pass, each with whether the
/// request acknowledges it, in the contract's order: far above factory,
/// the adapter rating (unless the ceiling is shown to fit), then the
/// currents. Every ceiling has been checked against `map`; `adapter` is
/// what the adapter's warning is worked out from.
fn warnings(
    map: &PowerMap,
    request: &OverrideRequest,
    adapter: &AdapterFigures,
) -> Vec<OverrideWarning> {
    let warning = |id: OverrideWarningId, text: String| OverrideWarning {
        id,
        text,
        acknowledged: request.acknowledged.contains(&id),
    };
    let board = map.policy_with_role(PowerPolicyRole::TotalBoardPower);
    let mut found = Vec::new();
    if let (Some(ceiling), Some(board)) = (request.power_ceiling_mw, board) {
        let factory = board.max.factory;
        if far_above_factory(ceiling, factory) {
            let shown = format_policy_value(board.unit, ceiling);
            let factory_shown = format_policy_value(board.unit, factory);
            let text = if factory == 0 {
                format!(
                    "a power ceiling of {shown} is far above the factory maximum of {factory_shown}"
                )
            } else {
                format!(
                    "a power ceiling of {shown} is {} times the factory maximum of {factory_shown}",
                    ratio_text(ceiling, factory)
                )
            };
            found.push(warning(OverrideWarningId::FarAboveFactory, text));
        }
        if let Some(text) = adapter_rating_text(ceiling, adapter) {
            found.push(warning(OverrideWarningId::AdapterRating, text));
        }
    }
    let currents = [
        (PowerPolicyRole::CoreRail, request.core_rail_ceiling_ma),
        (PowerPolicyRole::BoardInputCurrent, request.input_current_ceiling_ma),
    ];
    for (role, ceiling) in currents {
        let (Some(ceiling), Some(policy)) = (ceiling, map.policy_with_role(role)) else { continue };
        // Without a board power policy the proportion is one.
        let power = board.and(request.power_ceiling_mw);
        let board_max = board.map_or(0, |board| board.max.factory);
        let limit = proportional_current_ma(policy.max.factory, power, board_max);
        if ceiling <= limit {
            continue;
        }
        let (unit, factory) = (policy.unit, policy.max.factory);
        let subject = format!(
            "{} of {}",
            with_article(ceiling_name(role)),
            format_policy_value(unit, ceiling)
        );
        let limit_shown = format_policy_value(unit, limit);
        let text = match (power, board) {
            (Some(power), Some(board)) if power > board.max.factory => format!(
                "{subject} is more than the {limit_shown} that raising the power from {} to {} \
                 comes to",
                format_policy_value(board.unit, board.max.factory),
                format_policy_value(board.unit, power)
            ),
            _ => format!(
                "{subject} is more than the {limit_shown} that its factory maximum of {} comes to \
                 while the power is not raised",
                format_policy_value(unit, factory)
            ),
        };
        found.push(warning(OverrideWarningId::CurrentBeyondProportion, text));
    }
    found
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plan_rating_tests.rs"]
mod rating_tests;

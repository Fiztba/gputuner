//! The plan of a power-ceiling override: what a client asks for, and what
//! the service answers before anything is written ("The power-ceiling
//! override" in `docs/ARCHITECTURE.md`).
//!
//! A request is either the proof, which raises nothing, or ceilings: new
//! maximum values for the board power and, optionally, for two current
//! rails. The plan lists the exact registry values that would be written,
//! every soft limit the request passes (a warning the request has to
//! acknowledge by name), and everything that stands in the way now (a
//! blocker). Making a plan writes nothing.
//!
//! The rules here are pure: the shape of a request, what a ceiling has to
//! be, the proof's value, and the two soft limits this build knows.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ceiling::TouchedField;
use crate::control::{ControlUnit, CURRENT_STEP_MA, POWER_STEP_MW};
use crate::identity::GpuId;
use crate::power_policy::{PlatformPowerReading, PowerPolicyRole, PowerPolicyUnit};

/// How far the proof moves the board power maximum down, in milliwatts.
pub const PROOF_STEP_MW: u32 = 1_000;

/// A soft limit: a warning a request has to acknowledge by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideWarningId {
    /// The power ceiling is above 1.5 times the factory maximum.
    FarAboveFactory,
    /// A current ceiling is raised by more than the power ceiling's
    /// proportion.
    CurrentBeyondProportion,
    /// The power ceiling cannot be shown to fit the power adapter: no
    /// adapter rating is stored; or the ceiling with the CPU's lowest draw
    /// and the system reserve is above the total draw limit in use; or one
    /// of those figures is not known, which the warning names.
    AdapterRating,
}

impl OverrideWarningId {
    /// Every soft limit this build knows.
    pub const ALL: [OverrideWarningId; 3] = [
        OverrideWarningId::FarAboveFactory,
        OverrideWarningId::CurrentBeyondProportion,
        OverrideWarningId::AdapterRating,
    ];

    /// The wire name, identical to the JSON string.
    pub const fn as_str(self) -> &'static str {
        match self {
            OverrideWarningId::FarAboveFactory => "far_above_factory",
            OverrideWarningId::CurrentBeyondProportion => "current_beyond_proportion",
            OverrideWarningId::AdapterRating => "adapter_rating",
        }
    }
}

/// One soft limit a request passes, in a sentence that states the numbers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideWarning {
    /// Which soft limit.
    pub id: OverrideWarningId,
    /// The warning, as the user reads it.
    pub text: String,
    /// Whether the request acknowledged it by name.
    pub acknowledged: bool,
}

/// What an override is asked to do: the proof, or ceilings. A field this
/// build does not know is refused rather than ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverrideRequest {
    /// True for the proof: the board power maximum goes down by
    /// [`PROOF_STEP_MW`], and nothing is raised. It names no ceiling.
    #[serde(default)]
    pub proof: bool,
    /// The new maximum of the board power, in milliwatts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_ceiling_mw: Option<u32>,
    /// The new maximum of the core rail's current, in milliamperes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_rail_ceiling_ma: Option<u32>,
    /// The new maximum of the board input current, in milliamperes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_current_ceiling_ma: Option<u32>,
    /// The soft limits the client acknowledges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acknowledged: Vec<OverrideWarningId>,
}

/// Why a request has no meaning, whatever the machine. The texts are what
/// the client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RequestError {
    /// The proof was asked for together with a ceiling.
    #[error("the proof raises nothing, so it cannot be asked for together with a ceiling")]
    ProofWithCeilings,
    /// Neither the proof nor any ceiling was named.
    #[error("the request names neither the proof nor a ceiling")]
    NothingNamed,
}

impl OverrideRequest {
    /// The proof, and nothing else.
    pub fn proof() -> Self {
        Self { proof: true, ..Self::default() }
    }

    /// The ceilings that are named, each with the role of the policy whose
    /// maximum it replaces, in the order the values are written in.
    pub fn ceilings(&self) -> Vec<(PowerPolicyRole, u32)> {
        let named = [
            (PowerPolicyRole::TotalBoardPower, self.power_ceiling_mw),
            (PowerPolicyRole::CoreRail, self.core_rail_ceiling_ma),
            (PowerPolicyRole::BoardInputCurrent, self.input_current_ceiling_ma),
        ];
        named.into_iter().filter_map(|(role, value)| Some((role, value?))).collect()
    }

    /// Checks that the request is either the proof or at least one ceiling.
    pub fn check_shape(&self) -> Result<(), RequestError> {
        match (self.proof, self.ceilings().is_empty()) {
            (true, false) => Err(RequestError::ProofWithCeilings),
            (false, true) => Err(RequestError::NothingNamed),
            _ => Ok(()),
        }
    }
}

/// A raw policy value as text in the unit people use: `175.0 W`, `12.434 A`.
/// A value in a unit this build does not know is shown as the bare number.
pub fn format_policy_value(unit: PowerPolicyUnit, value: u32) -> String {
    match unit {
        PowerPolicyUnit::Milliwatt => ControlUnit::Milliwatts.format(i64::from(value)),
        PowerPolicyUnit::Milliampere => ControlUnit::Milliamperes.format(i64::from(value)),
        PowerPolicyUnit::Other => value.to_string(),
    }
}

/// The step a ceiling in `unit` lies on: whole watts, or tenths of an
/// ampere. `None` for a unit this build does not know.
pub fn ceiling_step(unit: PowerPolicyUnit) -> Option<u32> {
    match unit {
        PowerPolicyUnit::Milliwatt => u32::try_from(POWER_STEP_MW).ok(),
        PowerPolicyUnit::Milliampere => u32::try_from(CURRENT_STEP_MA).ok(),
        PowerPolicyUnit::Other => None,
    }
}

/// Why a ceiling is refused. The texts are what the client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CeilingError {
    /// A ceiling is a raise: it has to lie above the factory maximum.
    #[error(
        "a ceiling of {} is not above the factory maximum of {}; there is nothing to raise",
        format_policy_value(*.unit, *.value), format_policy_value(*.unit, *.factory_max)
    )]
    NotAboveFactory {
        /// The unit of both numbers.
        unit: PowerPolicyUnit,
        /// The ceiling that was asked for.
        value: u32,
        /// The factory maximum, from the map.
        factory_max: u32,
    },
    /// The ceiling is not a whole multiple of the step.
    #[error(
        "a ceiling of {} is not a whole multiple of {}",
        format_policy_value(*.unit, *.value), format_policy_value(*.unit, *.step)
    )]
    NotOnStep {
        /// The unit of both numbers.
        unit: PowerPolicyUnit,
        /// The ceiling that was asked for.
        value: u32,
        /// The step.
        step: u32,
    },
    /// The policy is in a unit this build does not know.
    #[error("the policy is in a unit this version does not know, so no ceiling is written for it")]
    UnknownUnit,
}

/// Checks a ceiling against the factory maximum of its policy: above it,
/// and on the step of its unit. There is no upper bound here: the soft
/// limits take its place.
pub fn check_ceiling(
    unit: PowerPolicyUnit,
    value: u32,
    factory_max: u32,
) -> Result<(), CeilingError> {
    let step = ceiling_step(unit).ok_or(CeilingError::UnknownUnit)?;
    if value <= factory_max {
        return Err(CeilingError::NotAboveFactory { unit, value, factory_max });
    }
    if value % step != 0 {
        return Err(CeilingError::NotOnStep { unit, value, step });
    }
    Ok(())
}

/// The value the proof writes in place of the board power maximum: the
/// factory maximum less [`PROOF_STEP_MW`]. `None` when that would not stay
/// above the factory default, where the driver could not take it for a
/// maximum.
pub fn proof_value(factory_default_mw: u32, factory_max_mw: u32) -> Option<u32> {
    let value = factory_max_mw.checked_sub(PROOF_STEP_MW)?;
    (value > factory_default_mw).then_some(value)
}

/// True when a power ceiling is above 1.5 times the factory maximum.
pub fn far_above_factory(ceiling_mw: u32, factory_max_mw: u32) -> bool {
    u64::from(ceiling_mw) * 2 > u64::from(factory_max_mw) * 3
}

/// The highest current ceiling that stays within the power ceiling's
/// proportion: the factory current scaled as the power is raised, rounded
/// up to a tenth of an ampere. Without a power ceiling the power is not
/// raised, and the answer is the factory current itself.
pub fn proportional_current_ma(
    factory_current_ma: u32,
    power_ceiling_mw: Option<u32>,
    factory_power_max_mw: u32,
) -> u32 {
    let step = u64::try_from(CURRENT_STEP_MA).unwrap_or(1).max(1);
    let scaled = match power_ceiling_mw {
        Some(ceiling_mw) if factory_power_max_mw > 0 && ceiling_mw > factory_power_max_mw => {
            let raised = u64::from(factory_current_ma) * u64::from(ceiling_mw);
            raised.div_ceil(u64::from(factory_power_max_mw))
        }
        _ => u64::from(factory_current_ma),
    };
    u32::try_from(scaled.div_ceil(step) * step).unwrap_or(u32::MAX)
}

/// Something that keeps a plan from being applied now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanBlockerId {
    /// There is no map: no firmware image was given, or it does not
    /// reconcile with what the driver reports.
    NoMap,
    /// The key holds `romOverride` values this app did not write.
    ForeignValues,
    /// A field the plan touches is not confirmed: the driver does not
    /// report the factory value there now.
    UnconfirmedField,
    /// No proof has passed on this GPU model, firmware version and driver
    /// branch.
    ProofNeeded,
    /// A proof failed on this GPU model, firmware version and driver: the
    /// override does not work here, and nothing more is written.
    ProofFailed,
    /// "Allow unvalidated overrides" is not switched on.
    UnvalidatedNotAllowed,
    /// The request passes a soft limit it does not acknowledge.
    UnacknowledgedWarning,
}

/// One blocker, in a sentence that says what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanBlocker {
    /// Which blocker.
    pub id: PlanBlockerId,
    /// The sentence, as the user reads it.
    pub text: String,
}

/// One registry value a plan would write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedValue {
    /// The value's name in the driver key.
    pub name: String,
    /// Its bytes, as lower-case hexadecimal text.
    pub data_hex: String,
    /// The field of the firmware image it replaces, with the factory value.
    pub touches: TouchedField,
    /// The value it puts there, raw, in the policy's unit.
    pub value: u32,
}

/// What would be written for a request, and what stands in the way. Without
/// a map nothing can be worked out, and `values` is empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverridePlan {
    /// The GPU.
    pub gpu: GpuId,
    /// True when this is the plan of the proof.
    pub proof: bool,
    /// The values that would be written, in order.
    pub values: Vec<PlannedValue>,
    /// Every soft limit the request passes.
    pub warnings: Vec<OverrideWarning>,
    /// Everything that keeps it from being applied now. Empty when it could
    /// be applied.
    pub blockers: Vec<PlanBlocker>,
}

/// What this app wrote to a GPU's driver key, as its override journal holds
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnOverride {
    /// True when what was written is the proof.
    pub proof: bool,
    /// The values, as they were planned and written.
    pub values: Vec<PlannedValue>,
    /// When they were written, in seconds since the Unix epoch.
    pub written_at_unix_s: u64,
    /// True while Windows has not been restarted since: the driver has not
    /// loaded with the values, so nothing has changed for the GPU.
    pub restart_needed: bool,
}

/// The check made after the driver loaded with this app's values in the
/// key: did it report each touched maximum at its new value, and every
/// other minimum, default and maximum as before?
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideCheck {
    /// When the check was made, in seconds since the Unix epoch.
    pub at_unix_s: u64,
    /// True when exactly the planned change was found and no other.
    pub passed: bool,
    /// What was found, in sentences that state the numbers.
    pub text: String,
    /// The platform controller's values when the values were written, on a
    /// machine that has that controller.
    pub platform_before: Option<PlatformPowerReading>,
    /// The platform controller's values at the check.
    pub platform_after: Option<PlatformPowerReading>,
    /// The limit the driver reported as enforced at the check, in
    /// milliwatts.
    pub enforced_limit_mw: Option<u32>,
}

/// The outcome of the proof on one GPU model, firmware version and driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRecord {
    /// True when the proof passed. False makes the override unavailable
    /// there.
    pub passed: bool,
    /// When the check that decided it was made, in seconds since the Unix
    /// epoch.
    pub at_unix_s: u64,
    /// The evidence, in sentences.
    pub text: String,
}

impl OverridePlan {
    /// True when nothing stands in the way.
    pub fn can_apply(&self) -> bool {
        self.blockers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_the_proof_or_at_least_one_ceiling() {
        assert_eq!(OverrideRequest::proof().check_shape(), Ok(()));
        assert_eq!(OverrideRequest::default().check_shape(), Err(RequestError::NothingNamed));
        let power = OverrideRequest { power_ceiling_mw: Some(200_000), ..Default::default() };
        assert_eq!(power.check_shape(), Ok(()));
        let both = OverrideRequest { proof: true, ..power.clone() };
        assert_eq!(both.check_shape(), Err(RequestError::ProofWithCeilings));
        let all = OverrideRequest {
            core_rail_ceiling_ma: Some(216_000),
            input_current_ceiling_ma: Some(14_300),
            ..power
        };
        let expected = [
            (PowerPolicyRole::TotalBoardPower, 200_000),
            (PowerPolicyRole::CoreRail, 216_000),
            (PowerPolicyRole::BoardInputCurrent, 14_300),
        ];
        assert_eq!(all.ceilings(), expected);
    }

    #[test]
    fn a_request_is_plain_on_the_wire_and_refuses_what_it_does_not_know() {
        let proof = serde_json::to_string(&OverrideRequest::proof()).unwrap();
        assert_eq!(proof, r#"{"proof":true}"#);
        let request = OverrideRequest {
            power_ceiling_mw: Some(280_000),
            acknowledged: vec![OverrideWarningId::FarAboveFactory],
            ..Default::default()
        };
        let json = serde_json::to_string(&request).unwrap();
        let expected =
            r#"{"proof":false,"power_ceiling_mw":280000,"acknowledged":["far_above_factory"]}"#;
        assert_eq!(json, expected);
        assert_eq!(serde_json::from_str::<OverrideRequest>(&json).unwrap(), request);
        let short = r#"{"power_ceiling_mw":200000}"#;
        assert_eq!(serde_json::from_str::<OverrideRequest>(short).unwrap().power_ceiling_mw, Some(200_000));
        assert!(serde_json::from_str::<OverrideRequest>(r#"{"memory_rail_ceiling_ma":1}"#).is_err());
        for id in OverrideWarningId::ALL {
            assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{}\"", id.as_str()));
        }
        let blocker = serde_json::to_string(&PlanBlockerId::UnvalidatedNotAllowed).unwrap();
        assert_eq!(blocker, r#""unvalidated_not_allowed""#);
    }

    #[test]
    fn a_ceiling_lies_above_the_factory_maximum_and_on_its_step() {
        use PowerPolicyUnit::{Milliampere, Milliwatt, Other};
        assert_eq!(check_ceiling(Milliwatt, 176_000, 175_000), Ok(()));
        assert_eq!(check_ceiling(Milliwatt, 1_000_000, 175_000), Ok(()));
        assert_eq!(check_ceiling(Milliampere, 12_500, 12_434), Ok(()));
        let same = check_ceiling(Milliwatt, 175_000, 175_000).unwrap_err();
        let text = "a ceiling of 175.0 W is not above the factory maximum of 175.0 W; there is \
                    nothing to raise";
        assert_eq!(same.to_string(), text);
        assert!(matches!(check_ceiling(Milliwatt, 150_000, 175_000), Err(CeilingError::NotAboveFactory { .. })));
        let odd = check_ceiling(Milliwatt, 200_500, 175_000).unwrap_err();
        assert_eq!(odd.to_string(), "a ceiling of 200.5 W is not a whole multiple of 1.0 W");
        let odd = check_ceiling(Milliampere, 12_450, 12_434).unwrap_err();
        assert_eq!(odd.to_string(), "a ceiling of 12.45 A is not a whole multiple of 0.1 A");
        assert_eq!(check_ceiling(Other, 10, 5), Err(CeilingError::UnknownUnit));
    }

    #[test]
    fn the_proof_takes_one_watt_off_the_maximum_and_stays_above_the_default() {
        assert_eq!(proof_value(150_000, 175_000), Some(174_000));
        // Default and maximum alike, or a watt apart: no room for a proof.
        assert_eq!(proof_value(175_000, 175_000), None);
        assert_eq!(proof_value(174_000, 175_000), None);
        assert_eq!(proof_value(0, 500), None);
    }

    #[test]
    fn the_soft_limits_are_one_and_a_half_times_and_the_powers_proportion() {
        // On the development laptop the first begins above 262 W.
        assert!(!far_above_factory(262_000, 175_000));
        assert!(!far_above_factory(262_500, 175_000));
        assert!(far_above_factory(263_000, 175_000));
        assert!(!far_above_factory(u32::MAX, u32::MAX));
        // What the old app applied, 250 W on 175 W with 270 A and 17.8 A, is
        // within proportion: 189 A and 12.434 A scale to 270 A and 17.8 A.
        assert_eq!(proportional_current_ma(189_000, Some(250_000), 175_000), 270_000);
        assert_eq!(proportional_current_ma(12_434, Some(250_000), 175_000), 17_800);
        // Without a raised power the proportion is one, rounded up to a
        // tenth of an ampere.
        assert_eq!(proportional_current_ma(12_434, None, 175_000), 12_500);
        assert_eq!(proportional_current_ma(189_000, None, 175_000), 189_000);
        assert_eq!(proportional_current_ma(189_000, Some(170_000), 175_000), 189_000);
        assert_eq!(proportional_current_ma(189_000, Some(200_000), 0), 189_000);
    }

    #[test]
    fn a_plan_can_be_applied_when_nothing_stands_in_the_way() {
        let mut plan = OverridePlan {
            gpu: GpuId::new("g0"),
            proof: true,
            values: Vec::new(),
            warnings: Vec::new(),
            blockers: Vec::new(),
        };
        assert!(plan.can_apply());
        plan.blockers.push(PlanBlocker { id: PlanBlockerId::NoMap, text: "no image".into() });
        assert!(!plan.can_apply());
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["blockers"][0]["id"], "no_map");
        assert_eq!(serde_json::from_value::<OverridePlan>(json).unwrap(), plan);
        assert_eq!(format_policy_value(PowerPolicyUnit::Milliampere, 12_434), "12.434 A");
        assert_eq!(format_policy_value(PowerPolicyUnit::Other, 7), "7");
    }
}

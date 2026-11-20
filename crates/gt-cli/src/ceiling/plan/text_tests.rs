//! Tests of what `override plan` prints for people: the wire example, a
//! plan of the proof that can be applied, and the order of the parts.

use gt_core::{
    MapFieldKind, OverridePlan, OverrideRequest, PlannedValue, PowerPolicyRole, PowerPolicyUnit,
    TouchedField,
};

use super::tests::{example_plan, example_request, planning};
use super::text::{field_words, WRITES_NOTHING};
use crate::ceiling::{run as run_override, Action, Override};
use crate::tune::tests::{NVIDIA, NVIDIA_LABEL};

fn printed(plan: &OverridePlan, request: OverrideRequest) -> String {
    let mut fake = planning(plan);
    let command = Override { action: Action::Plan(request), gpu: None };
    run_override(&mut fake, &command, false).unwrap()
}

/// A plan of the proof that can be applied: the board power maximum of
/// 175 W goes to 174 W, and nothing stands in the way.
fn applicable_proof() -> OverridePlan {
    OverridePlan {
        gpu: gt_core::GpuId::new(NVIDIA),
        proof: true,
        values: vec![PlannedValue {
            name: "romOverride00".into(),
            data_hex: "9503400012277209000430500200".into(),
            touches: TouchedField {
                policy: 2,
                role: PowerPolicyRole::TotalBoardPower,
                unit: PowerPolicyUnit::Milliwatt,
                field: MapFieldKind::Maximum,
                factory: 175_000,
            },
            value: 174_000,
        }],
        warnings: Vec::new(),
        blockers: Vec::new(),
    }
}

#[test]
fn the_wire_example_is_shown_in_order_with_how_to_acknowledge_a_warning() {
    let text = printed(&example_plan(), example_request());
    let expected = format!(
        "GPUTuner power-ceiling override plan (source: service)

GPU {NVIDIA_LABEL}
  plan: ceilings: raises the total board power maximum to 230.0 W and the core rail maximum to \
250.0 A
  values that would be written to the GPU's driver key:
    romOverride00: total board power maximum: 140.0 W -> 230.0 W
      bytes 950625004af4a308000470820300, in place of the maximum of policy 2
    romOverride01: core rail maximum: 150.0 A -> 250.0 A
      bytes 950625004adda708000490d00300, in place of the maximum of policy 13
  warnings:
    far_above_factory: a power ceiling of 230.0 W is 1.64 times the factory maximum of 140.0 W
      acknowledged
    adapter_rating: no power adapter rating is stored for this machine, so it cannot be told \
whether a power ceiling of 230.0 W fits the power adapter; the rating on the adapter's label is \
stored with \"gputuner adapter set <watts>\"
      not acknowledged: add --acknowledge adapter_rating to acknowledge it
    current_beyond_proportion: a core rail ceiling of 250.0 A is more than the 246.5 A that \
raising the power from 140.0 W to 230.0 W comes to
      not acknowledged: add --acknowledge current_beyond_proportion to acknowledge it
  in the way:
    the GPU's driver key holds 2 override values that GPUTuner did not write; they have to be \
removed, and the driver loaded again, before GPUTuner writes any
    the driver does not report the factory maximum of the total board power now (140.0 W in the \
firmware image), so that field is not written
    no proof has passed on this GPU model, firmware version and driver yet; the first override \
raises nothing
    raising a ceiling needs \"allow unvalidated overrides\" switched on for this machine
    the request does not acknowledge the warning adapter_rating
    the request does not acknowledge the warning current_beyond_proportion

This plan could not be applied now: 6 things stand in the way.
{WRITES_NOTHING}
"
    );
    assert_eq!(text, expected);
}

#[test]
fn a_plan_of_the_proof_that_can_be_applied_says_so_and_still_writes_nothing() {
    let text = printed(&applicable_proof(), OverrideRequest::proof());
    let expected = format!(
        "GPUTuner power-ceiling override plan (source: service)

GPU {NVIDIA_LABEL}
  plan: the proof, which raises nothing: the total board power maximum goes down by 1.0 W
  values that would be written to the GPU's driver key:
    romOverride00: total board power maximum: 175.0 W -> 174.0 W
      bytes 9503400012277209000430500200, in place of the maximum of policy 2
  warnings: none
  in the way: nothing

This plan could be applied now: nothing stands in the way.
{WRITES_NOTHING}
"
    );
    assert_eq!(text, expected);
    assert!(text.ends_with(
        "A plan writes nothing: no registry value, no file and no hardware was changed.\n"
    ));
}

#[test]
fn a_plan_without_values_says_none_could_be_worked_out_and_one_blocker_is_counted_once() {
    let mut plan = applicable_proof();
    plan.values.clear();
    plan.blockers.push(gt_core::PlanBlocker {
        id: gt_core::PlanBlockerId::NoMap,
        text: "there is no map".into(),
    });
    let text = printed(&plan, OverrideRequest::proof());
    assert!(text.contains(
        "\n  values that would be written: none could be worked out (see what stands in the way)\n"
    ));
    assert!(text.contains("\n  in the way:\n    there is no map\n"), "{text}");
    assert!(text.contains("\nThis plan could not be applied now: one thing stands in the way.\n"));
}

#[test]
fn a_failed_proof_is_printed_like_the_other_blockers() {
    let mut plan = applicable_proof();
    plan.proof = false;
    plan.values.clear();
    let failed = "a proof failed on this GPU model, firmware version and driver: the override \
                  does not work here, and nothing more is written";
    plan.blockers.push(gt_core::PlanBlocker {
        id: gt_core::PlanBlockerId::ProofFailed,
        text: failed.into(),
    });
    plan.blockers.push(gt_core::PlanBlocker {
        id: gt_core::PlanBlockerId::UnvalidatedNotAllowed,
        text: "raising a ceiling needs \"allow unvalidated overrides\" switched on".into(),
    });
    let request = OverrideRequest { power_ceiling_mw: Some(150_000), ..Default::default() };
    let text = printed(&plan, request);
    assert!(
        text.contains(&format!(
            "\n  in the way:\n    {failed}\n    raising a ceiling needs \"allow unvalidated \
             overrides\" switched on\n\nThis plan could not be applied now: 2 things stand in the \
             way.\n{WRITES_NOTHING}\n"
        )),
        "{text}"
    );
    // The wire name is the contract's.
    let id = serde_json::to_value(gt_core::PlanBlockerId::ProofFailed).unwrap();
    assert_eq!(id, "proof_failed");
}

/// A sentence of the kind the service sends for the adapter's warning. The
/// service writes the sentence; this program only prints it.
pub(crate) const ADAPTER_TEXT: &str = "a power ceiling of 230.0 W cannot be shown to fit the \
                                       power adapter: no adapter rating is stored";

#[test]
fn the_adapter_warning_is_shown_with_how_to_acknowledge_it() {
    let mut plan = example_plan();
    plan.warnings = vec![gt_core::OverrideWarning {
        id: gt_core::OverrideWarningId::AdapterRating,
        text: ADAPTER_TEXT.into(),
        acknowledged: false,
    }];
    let text = printed(&plan, example_request());
    assert!(
        text.contains(&format!(
            "\n  warnings:\n    adapter_rating: {ADAPTER_TEXT}\n      not acknowledged: add \
             --acknowledge adapter_rating to acknowledge it\n  in the way:\n"
        )),
        "{text}"
    );
    plan.warnings[0].acknowledged = true;
    let text = printed(&plan, example_request());
    assert!(
        text.contains(&format!("\n    adapter_rating: {ADAPTER_TEXT}\n      acknowledged\n")),
        "{text}"
    );
}

#[test]
fn a_single_ceiling_and_a_policy_without_a_role_are_named_in_words() {
    let request = OverrideRequest { input_current_ceiling_ma: Some(14_300), ..Default::default() };
    let mut plan = applicable_proof();
    plan.proof = false;
    let text = printed(&plan, request);
    assert!(text.contains("\n  plan: ceilings: raises the board input current maximum to 14.3 A\n"));
    let mut other = applicable_proof().values.remove(0);
    other.touches.role = PowerPolicyRole::Other;
    other.touches.policy = 5;
    assert_eq!(field_words(&other), "policy 5 maximum");
}

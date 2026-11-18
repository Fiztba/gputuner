//! What `gputuner override plan` prints for people, in this order: what
//! kind of plan it is; each value that would be written, with its bytes,
//! the field it replaces and the factory and new values in their unit; each
//! warning and whether it is acknowledged; each blocker; whether the plan
//! could be applied now; and that a plan writes nothing.

use std::fmt::Write as _;

use gt_core::{
    OverridePlan, OverrideRequest, PlannedValue, PowerPolicyRole, PowerPolicyUnit, PROOF_STEP_MW,
};

use crate::policies::text::{in_unit, role_words};

/// The line that ends the text.
pub(crate) const WRITES_NOTHING: &str =
    "A plan writes nothing: no registry value, no file and no hardware was changed.";

/// Direct mode, with no firmware image held for the GPU.
pub(crate) const DIRECT_NO_IMAGE: &str =
    "the in-process engine of --direct has no firmware image for this GPU, so it has no map: it \
     keeps no image of its own, and it could use none that the service keeps in the data folder \
     (why is said above). 'gputuner --direct override image <file>' shows what a file gives, for \
     that command only; the service keeps the image it is given ('gputuner override image \
     <file>', administrator terminal), and 'gputuner override plan' through it plans with that";

/// Direct mode, with an image held that gives no map.
pub(crate) const DIRECT_NO_MAP: &str =
    "the in-process engine of --direct holds a firmware image for this GPU, but it gives no map";

/// Direct mode, when what the engine holds could not be read.
pub(crate) const DIRECT_UNKNOWN: &str =
    "the in-process engine of --direct has no map for this GPU, and what it holds could not be \
     read";

/// The name of the field a value replaces, in words: `total board power
/// maximum`, or `policy 5 maximum` for a policy without a role.
pub(crate) fn field_words(value: &PlannedValue) -> String {
    let touched = &value.touches;
    match touched.role {
        PowerPolicyRole::Other => format!("policy {} {}", touched.policy, touched.field.label()),
        role => format!("{} {}", role_words(role), touched.field.label()),
    }
}

/// What kind of plan it is, in words. The numbers are the request's.
fn kind_words(plan: &OverridePlan, request: &OverrideRequest) -> String {
    if plan.proof {
        return format!(
            "the proof, which raises nothing: the total board power maximum goes down by {}",
            in_unit(PowerPolicyUnit::Milliwatt, Some(PROOF_STEP_MW))
        );
    }
    let raised: Vec<String> = request
        .ceilings()
        .into_iter()
        .map(|(role, value)| {
            let unit = match role {
                PowerPolicyRole::TotalBoardPower => PowerPolicyUnit::Milliwatt,
                _ => PowerPolicyUnit::Milliampere,
            };
            format!("the {} maximum to {}", role_words(role), in_unit(unit, Some(value)))
        })
        .collect();
    match raised.as_slice() {
        [] => "ceilings".to_owned(),
        [one] => format!("ceilings: raises {one}"),
        [first @ .., last] => format!("ceilings: raises {} and {last}", first.join(", ")),
    }
}

/// The values that would be written.
fn value_lines(out: &mut String, plan: &OverridePlan) {
    if plan.values.is_empty() {
        let _ = writeln!(
            out,
            "  values that would be written: none could be worked out (see what stands in the \
             way)"
        );
        return;
    }
    let _ = writeln!(out, "  values that would be written to the GPU's driver key:");
    for value in &plan.values {
        let unit = value.touches.unit;
        let _ = writeln!(
            out,
            "    {}: {}: {} -> {}",
            value.name,
            field_words(value),
            in_unit(unit, Some(value.touches.factory)),
            in_unit(unit, Some(value.value)),
        );
        let _ = writeln!(
            out,
            "      bytes {}, in place of the {} of policy {}",
            value.data_hex,
            value.touches.field.label(),
            value.touches.policy
        );
    }
}

/// The warnings, each with whether it is acknowledged and how to.
fn warning_lines(out: &mut String, plan: &OverridePlan) {
    if plan.warnings.is_empty() {
        let _ = writeln!(out, "  warnings: none");
        return;
    }
    let _ = writeln!(out, "  warnings:");
    for warning in &plan.warnings {
        let name = warning.id.as_str();
        let _ = writeln!(out, "    {name}: {}", warning.text);
        if warning.acknowledged {
            let _ = writeln!(out, "      acknowledged");
        } else {
            let _ = writeln!(
                out,
                "      not acknowledged: add --acknowledge {name} to acknowledge it"
            );
        }
    }
}

/// What stands in the way.
fn blocker_lines(out: &mut String, plan: &OverridePlan) {
    if plan.blockers.is_empty() {
        let _ = writeln!(out, "  in the way: nothing");
        return;
    }
    let _ = writeln!(out, "  in the way:");
    for blocker in &plan.blockers {
        let _ = writeln!(out, "    {}", blocker.text);
    }
}

/// The line that says whether the plan could be applied now.
pub(crate) fn verdict(plan: &OverridePlan) -> String {
    match plan.blockers.len() {
        0 => "This plan could be applied now: nothing stands in the way.".to_owned(),
        1 => "This plan could not be applied now: one thing stands in the way.".to_owned(),
        count => format!("This plan could not be applied now: {count} things stand in the way."),
    }
}

/// The GPU's heading, then what kind of plan it is, the values, the
/// warnings and what stands in the way.
pub(crate) fn body(out: &mut String, label: &str, request: &OverrideRequest, plan: &OverridePlan) {
    let _ = writeln!(out, "\nGPU {label}");
    let _ = writeln!(out, "  plan: {}", kind_words(plan, request));
    value_lines(out, plan);
    warning_lines(out, plan);
    blocker_lines(out, plan);
}

/// The plan of `request` on the GPU `label`, read through `source`.
/// `missing` is what the in-process engine of direct mode lacks, when it
/// has no map.
pub fn plan(
    source: &str,
    label: &str,
    request: &OverrideRequest,
    plan: &OverridePlan,
    missing: Option<&str>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override plan (source: {source})");
    body(&mut out, label, request, plan);
    if let Some(missing) = missing {
        let _ = writeln!(out, "  direct mode: {missing}");
    }
    let _ = writeln!(out, "\n{}", verdict(plan));
    let _ = writeln!(out, "{WRITES_NOTHING}");
    out
}

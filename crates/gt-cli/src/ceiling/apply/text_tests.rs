//! Tests of what `override apply` prints for people: the plan without
//! `--yes`, with the steps for a machine that does not come back and the
//! command that writes it, and what was written with `--yes`, from the wire
//! example. No hardware.

use gt_core::{OverrideRequest, OverrideWarningId};

use super::tests::{applying, apply_command, written_state};
use super::text::{command_line, written, RECOVERY, TAKE_BACK};
use crate::ceiling::plan::tests::{example_plan, example_request, planning};
use crate::ceiling::run as run_override;
use crate::tune::tests::{NVIDIA, NVIDIA_LABEL};

#[test]
fn what_was_written_from_the_wire_example() {
    let mut fake = applying();
    let text =
        run_override(&mut fake, &apply_command(OverrideRequest::proof(), true, None), false).unwrap();
    let expected = format!(
        "GPUTuner power-ceiling override apply (source: service)

GPU {NVIDIA_LABEL}
  what this app has done: written: its override values are in the GPU's driver key, byte for \
byte as it wrote them (written)
  written to the GPU's driver key: the proof, which raises nothing, at 2025-11-18 12:00:00 UTC
    romOverride00: total board power maximum: factory value 140.0 W, new value 139.0 W
      bytes 950625004af4a3080004f81e0200

Nothing changes for the GPU until the driver loads again: it reads these values only when it \
loads. It loads again with gputuner override reload, which reloads the graphics driver now (the \
screen may go black for a moment), or the next restart of Windows.
{TAKE_BACK}

{RECOVERY}
"
    );
    assert_eq!(text, expected);
}

#[test]
fn an_answer_without_what_was_written_still_says_the_restart_and_how_to_take_it_back() {
    let mut state = written_state();
    state.own = None;
    let text = written("service", NVIDIA_LABEL, &state);
    assert!(text.contains("  the service's answer does not say what was written;"), "{text}");
    assert!(text.contains("\nNothing changes for the GPU until the driver loads again"), "{text}");
    assert!(text.contains(crate::ceiling::text::BOTH_WAYS), "{text}");
    assert!(text.contains(TAKE_BACK) && text.ends_with(&format!("\n{RECOVERY}\n")), "{text}");
    let mut state = written_state();
    state.own.as_mut().unwrap().restart_needed = false;
    let text = written("service", NVIDIA_LABEL, &state);
    assert!(text.contains("\nLoad of the driver: done: the driver has loaded again"), "{text}");
}

#[test]
fn without_yes_the_plan_the_steps_and_the_command_that_writes_it() {
    // The wire example's plan, which cannot be written now.
    let mut fake = planning(&example_plan());
    let command = apply_command(example_request(), false, None);
    let text = run_override(&mut fake, &command, false).unwrap();
    let start = format!(
        "GPUTuner power-ceiling override apply (source: service)

GPU {NVIDIA_LABEL}
  plan: ceilings: raises the total board power maximum to 230.0 W and the core rail maximum to \
250.0 A
  values that would be written to the GPU's driver key:
    romOverride00: total board power maximum: 140.0 W -> 230.0 W
"
    );
    assert!(text.starts_with(&start), "{text}");
    let end = format!(
        "
This plan could not be applied now: 6 things stand in the way.

{RECOVERY}

Nothing was written. Once nothing stands in the way, this writes it:
  gputuner override apply --power 230 --core-amps 250 --acknowledge far_above_factory --yes
"
    );
    assert!(text.ends_with(&end), "{text}");
    assert!(!text.contains("A plan writes nothing"), "{text}");

    // A plan that could be written now, for a GPU that was named.
    let mut plan = example_plan();
    plan.blockers.clear();
    let mut fake = planning(&plan);
    let command = apply_command(OverrideRequest::proof(), false, Some(NVIDIA));
    let text = run_override(&mut fake, &command, false).unwrap();
    let end = format!(
        "
This plan could be applied now: nothing stands in the way.

{RECOVERY}

Nothing was written. To write it, run from this terminal:
  gputuner override apply --proof --gpu {NVIDIA} --yes
"
    );
    assert!(text.ends_with(&end), "{text}");
}

#[test]
fn the_steps_name_safe_mode_the_removal_and_the_registry_editor() {
    for part in [
        "  1. Start Windows in Safe Mode",
        "The\n     NVIDIA driver is not loaded there.",
        "The GPUTuner service, when it is registered for Safe\n     Mode",
        "removes the override there by itself",
        "  2. Where the service does not run, from an administrator terminal, in Safe Mode or \
         not:\n       gputuner override remove --offline --yes\n",
        "  3. Or by hand, in the registry editor: delete the romOverride values under the \
         display\n     adapter's class key",
    ] {
        assert!(RECOVERY.contains(part), "{part:?} missing from:\n{RECOVERY}");
    }
    // The registry editor stays the last step.
    let last = RECOVERY.lines().filter(|line| line.starts_with("  ") && !line.starts_with("   "));
    assert!(last.last().unwrap().starts_with("  3. Or by hand, in the registry editor"));
    // The class key is the display adapters' class, as the platform knows it.
    let class = gt_platform::devices::DISPLAY_CLASS_GUID.to_u128();
    assert!(RECOVERY.contains(&format!(
        "HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Class\\\n     \
         {{{:08x}-{:04x}-{:04x}-{:04x}-{:012x}}}. Delete nothing else there.",
        class >> 96,
        (class >> 80) & 0xffff,
        (class >> 64) & 0xffff,
        (class >> 48) & 0xffff,
        class & 0xffff_ffff_ffff
    )));
    let widest = RECOVERY.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the steps is {widest} columns wide");
}

#[test]
fn the_adapter_warning_reads_well_in_the_preview_and_its_acknowledgement_is_carried() {
    use crate::ceiling::plan::text_tests::ADAPTER_TEXT;
    let mut plan = example_plan();
    plan.blockers.clear();
    plan.warnings = vec![gt_core::OverrideWarning {
        id: OverrideWarningId::AdapterRating,
        text: ADAPTER_TEXT.into(),
        acknowledged: true,
    }];
    let request = OverrideRequest {
        power_ceiling_mw: Some(230_000),
        acknowledged: vec![OverrideWarningId::AdapterRating],
        ..Default::default()
    };
    let mut fake = planning(&plan);
    let text = run_override(&mut fake, &apply_command(request.clone(), false, None), false).unwrap();
    assert!(
        text.contains(&format!("\n    adapter_rating: {ADAPTER_TEXT}\n      acknowledged\n")),
        "{text}"
    );
    assert!(
        text.ends_with("\n  gputuner override apply --power 230 --acknowledge adapter_rating --yes\n"),
        "{text}"
    );
    // Not acknowledged: the preview says how.
    plan.warnings[0].acknowledged = false;
    let mut fake = planning(&plan);
    let text = run_override(&mut fake, &apply_command(request, false, None), false).unwrap();
    assert!(
        text.contains("\n      not acknowledged: add --acknowledge adapter_rating to acknowledge it\n"),
        "{text}"
    );
    // The command line reads back with the acknowledgement.
    let line = "gputuner override apply --power 230 --acknowledge adapter_rating --yes";
    let args: Vec<String> = line.split(' ').skip(1).map(str::to_owned).collect();
    let Ok(crate::Invocation::Client(parsed)) = crate::parse(&args) else { panic!("{line}") };
    let expected = OverrideRequest {
        power_ceiling_mw: Some(230_000),
        acknowledged: vec![OverrideWarningId::AdapterRating],
        ..Default::default()
    };
    assert_eq!(parsed.command, crate::Command::Override(apply_command(expected, true, None)));
}

#[test]
fn the_command_that_writes_it_reads_back_as_the_same_request() {
    let request = OverrideRequest {
        proof: false,
        power_ceiling_mw: Some(280_500),
        core_rail_ceiling_ma: Some(300_000),
        input_current_ceiling_ma: Some(20_125),
        acknowledged: vec![
            OverrideWarningId::CurrentBeyondProportion,
            OverrideWarningId::FarAboveFactory,
        ],
    };
    let line = command_line(&request, Some("g1"));
    assert_eq!(
        line,
        "gputuner override apply --power 280.5 --core-amps 300 --input-amps 20.125 --acknowledge \
         current_beyond_proportion --acknowledge far_above_factory --gpu g1 --yes"
    );
    let args: Vec<String> = line.split(' ').skip(1).map(str::to_owned).collect();
    let Ok(crate::Invocation::Client(parsed)) = crate::parse(&args) else { panic!("{line}") };
    let expected = apply_command(request, true, Some("g1"));
    assert_eq!(parsed.command, crate::Command::Override(expected));
    assert_eq!(command_line(&OverrideRequest::proof(), None), "gputuner override apply --proof --yes");
    let small = OverrideRequest { input_current_ceiling_ma: Some(14_050), ..Default::default() };
    assert_eq!(command_line(&small, None), "gputuner override apply --input-amps 14.05 --yes");
}

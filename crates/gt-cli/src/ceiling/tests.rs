//! Tests of `override` against a fake source that answers with the examples
//! in `schemas/`: what is asked, which GPUs are shown, `--json`, the
//! older-service message, how the command line is read and how the
//! command is routed. Nothing here reaches a service or any hardware.

use std::cell::Cell;

use gt_core::{KeyEffect, OverrideState};

use super::*;
use crate::tune::tests::{example, Fake, INTEL, NVIDIA, NVIDIA_LABEL};
use crate::{failure_code, open_checked, open_with, parse as parse_line, pipe};
use crate::{Command, Invocation, USAGE};

/// The state of the `get_override` example: board power's maximum covered
/// by a value in the key that is in effect, and a value the map does not
/// describe.
pub(crate) fn example_state() -> OverrideState {
    let reply = example("get_override.response.json")["result"].clone();
    serde_json::from_value(reply["state"].clone()).unwrap()
}

/// The same state for the GPU `gpu`.
pub(crate) fn state_for(gpu: &str) -> OverrideState {
    let mut state = example_state();
    state.gpu = gt_core::GpuId::new(gpu);
    state
}

/// A clean state: the example's map with nothing in the key, so every field
/// is confirmed.
pub(crate) fn clean_state() -> OverrideState {
    let mut state = example_state();
    state.key_values.clear();
    let map = state.map.as_mut().unwrap();
    map.key_effect = KeyEffect::NoValues;
    map.policies[0].max.confirmed = true;
    state
}

/// The reply of `get_override` that carries `state`.
pub(crate) fn reply(state: &OverrideState) -> Value {
    json!({ "state": state })
}

/// A source with one GPU (the examples' NVIDIA GPU) whose state is `state`.
pub(crate) fn one_gpu(state: &OverrideState) -> Fake {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetOverride, crate::tune::tests::Answer::Result(reply(state)));
    fake
}

pub(crate) fn show_command(gpu: Option<&str>) -> Override {
    Override { action: Action::Show, gpu: gpu.map(str::to_owned) }
}

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    parse_line(&args)
}

fn command(words: &[&str]) -> Command {
    match parsed(words).unwrap() {
        Invocation::Client(args) => args.command,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_command_line_is_read() {
    assert_eq!(command(&["override"]), Command::Override(show_command(None)));
    assert_eq!(command(&["override", "--gpu", "g1"]), Command::Override(show_command(Some("g1"))));
    let image = Override { action: Action::Image("a.rom".into()), gpu: Some("g1".into()) };
    assert_eq!(command(&["--gpu=g1", "override", "image", "a.rom"]), Command::Override(image));
    let error = |words: &[&str]| match parsed(words) {
        Err(CliError::Usage(message)) => message,
        other => panic!("{words:?}: {other:?}"),
    };
    // Without a file, `override image` asks the service to read the image
    // from the driver (it was a usage error before the service could).
    let read = Override { action: Action::ReadImage, gpu: None };
    assert_eq!(command(&["override", "image"]), Command::Override(read));
    assert_eq!(error(&["override", "image", "a", "b"]), "too many arguments for 'override image'");
    let unknown = "unknown override action 'nope' (use: image [<file>], plan, apply, remove, \
                   remove-foreign, keep, reload, allow-unvalidated <on|off>)";
    assert_eq!(error(&["override", "nope"]), unknown);
    assert_eq!(
        error(&["status", "--gpu", "g1"]),
        "--gpu applies only to the 'tune', 'profile', 'policies', 'override' and 'test' commands"
    );
    // Showing only reads; handing an image over needs the service, at the
    // `override` level, unless --direct takes it.
    let show = command(&["override"]);
    assert!(show.without_service().is_none() && !show.needs_override() && !show.direct_answers());
    let image = command(&["override", "image", "a.rom"]);
    assert!(matches!(
        image.without_service(),
        Some(CliError::OverrideNeedsService { command: "override image" })
    ));
    assert!(image.needs_override() && image.direct_answers() && !image.needs_configure());
    // The read needs the service at the `override` level, and has no
    // --direct form: only the service reads the image.
    let read = command(&["override", "image"]);
    assert!(matches!(
        read.without_service(),
        Some(CliError::OverrideNeedsService { command: "override image" })
    ));
    assert!(read.needs_override() && !read.direct_answers() && !read.needs_configure());
}

#[test]
fn the_usage_text_lists_the_override_commands() {
    for part in [
        "\n  override           the power-ceiling override of every GPU",
        "\n  override image <file>\n",
        "\n  override image     ask the service to read the GPU's firmware image from the driver",
        "elevated\n                     administrator terminal",
        "With --direct\n                     nothing is stored",
        "--gpu <id> the GPU a tune, profile, policies or override command is about",
        "3 administrator rights needed",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
    let widest = USAGE.lines().map(str::len).max().unwrap();
    assert!(widest <= 100, "a line of the usage text is {widest} columns wide");
}

#[test]
fn showing_asks_get_override_for_the_gpu_and_prints_its_state() {
    let mut fake = one_gpu(&example_state());
    let text = run(&mut fake, &show_command(None), false).unwrap();
    assert!(text.starts_with("GPUTuner power-ceiling override (source: service)\n"), "{text}");
    assert!(text.contains(&format!("\nGPU {NVIDIA_LABEL}\n")), "{text}");
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetOverride, Method::GetSettings]);
    assert_eq!(fake.calls[1].1, json!({ "gpu": NVIDIA }));
    assert_eq!(fake.calls[2].1, json!({}));
}

#[test]
fn several_gpus_are_each_shown_and_gpu_picks_one() {
    let mut fake = Fake::service();
    fake.for_gpu.insert((Method::GetOverride, NVIDIA.into()), reply(&state_for(NVIDIA)));
    let mut intel = state_for(INTEL);
    intel.map = None;
    intel.image = None;
    intel.no_map_reason = Some("this GPU's backend builds no map".into());
    intel.key_values.clear();
    intel.key_error = Some("this GPU has no such key".into());
    fake.for_gpu.insert((Method::GetOverride, INTEL.into()), reply(&intel));
    let text = run(&mut fake, &show_command(None), false).unwrap();
    let nvidia_at = text.find(&format!("\nGPU {NVIDIA_LABEL}\n")).expect("the NVIDIA GPU");
    let intel_at = text.find(&format!("\nGPU {INTEL}")).expect("the Intel GPU");
    assert!(nvidia_at < intel_at, "{text}");
    let no_map = "  factory values: no map (this GPU's backend builds no map)\n";
    assert!(text.contains(no_map), "{text}");
    assert_eq!(text.matches("The offsets are in the output of").count(), 1, "{text}");

    fake.calls.clear();
    let one = run(&mut fake, &show_command(Some(INTEL)), false).unwrap();
    assert!(!one.contains(NVIDIA), "{one}");
    assert_eq!(fake.calls[1], (Method::GetOverride, json!({ "gpu": INTEL })));
    // An id that is not there is refused with the ids that are, and nothing
    // more is asked.
    fake.calls.clear();
    let error = run(&mut fake, &show_command(Some("nope")), false).unwrap_err();
    assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
    assert!(error.to_string().contains(NVIDIA_LABEL), "{error}");
    assert_eq!(fake.methods(), [Method::GetSystem]);
}

#[test]
fn json_is_one_get_override_state_per_gpu_as_the_wire_carries_it() {
    let mut fake = Fake::service();
    fake.for_gpu.insert((Method::GetOverride, NVIDIA.into()), reply(&state_for(NVIDIA)));
    fake.for_gpu.insert((Method::GetOverride, INTEL.into()), reply(&state_for(INTEL)));
    let printed = run(&mut fake, &show_command(None), true).unwrap();
    let out: Value = serde_json::from_str(&printed).unwrap();
    let gpus = out["gpus"].as_array().unwrap();
    assert_eq!(gpus.len(), 2);
    assert_eq!(gpus[0], json!(state_for(NVIDIA)));
    assert_eq!(gpus[1]["gpu"], INTEL);
    assert_eq!(gpus[0]["key_values"][1]["record"]["offset"], 566_337);
    // The machine settings as `get_settings` carries them.
    assert_eq!(out["settings"], example("get_settings.response.json")["result"]["settings"]);
    assert_eq!(out["settings_error"], Value::Null);
    assert_eq!(out.as_object().unwrap().len(), 3, "{out}");
}

#[test]
fn an_older_service_is_named_with_how_to_upgrade_it() {
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::GetOverride, "unknown_method", "unknown method 'get_override'");
    let error = run(&mut fake, &show_command(None), false).unwrap_err();
    assert!(matches!(error, CliError::OverrideServiceTooOld { .. }), "{error:?}");
    let text = error.to_string();
    for part in [
        "an older version than this program",
        "does not know 'get_override'",
        "run 'gputuner service install' again from an administrator terminal",
        "gputuner --direct override",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    assert_eq!(failure_code(&error), 1);
    // Anything else is passed on as it was.
    fake.refuse(Method::GetOverride, "internal", "broke");
    let error = run(&mut fake, &show_command(None), false).unwrap_err();
    assert!(matches!(error, CliError::Service { .. }), "{error:?}");
}

#[test]
fn showing_reads_at_the_identification_level_and_falls_back_like_the_other_reads() {
    let show = Command::Override(show_command(None));
    let level = Cell::new(None);
    let started = Cell::new(false);
    let opened = open_with(
        false,
        &show,
        |asked| {
            level.set(Some(asked));
            Err(CliError::ServiceNotRunning)
        },
        || {
            started.set(true);
            Ok(Box::new(Fake::one_gpu()))
        },
    );
    assert!(opened.is_ok());
    assert_eq!(level.get(), Some(pipe::Level::Identification));
    assert!(started.get());
}

#[test]
fn an_image_goes_at_the_impersonation_level_and_never_falls_back() {
    let image = Command::Override(Override { action: Action::Image("a.rom".into()), gpu: None });
    let level = Cell::new(None);
    let opened = open_checked(
        false,
        &image,
        || Some(true),
        |asked| {
            level.set(Some(asked));
            Err(CliError::ServiceNotRunning)
        },
        || panic!("the in-process engine must not take over by itself"),
    );
    assert!(matches!(opened, Err(CliError::OverrideNeedsService { .. })));
    assert_eq!(level.get(), Some(pipe::Level::Impersonation));
    let text = CliError::OverrideNeedsService { command: IMAGE_COMMAND }.to_string();
    assert!(text.contains("gputuner service install") && text.contains("--direct override image"));
    // With --direct the engine takes it, and neither the service nor the
    // terminal's rights are asked about.
    let opened = open_checked(
        true,
        &image,
        || panic!("--direct needs no rights"),
        |_| panic!("the service must not be asked"),
        || Ok(Box::new(Fake::one_gpu())),
    );
    assert!(opened.is_ok());
    // When Windows does not say whether the terminal is elevated, the
    // service decides.
    let opened = open_checked(
        false,
        &image,
        || None,
        |asked| {
            assert_eq!(asked, pipe::Level::Impersonation);
            Ok(Box::new(Fake::one_gpu()))
        },
        || panic!("no fallback"),
    );
    assert!(opened.is_ok());
}

#[test]
fn an_image_from_a_terminal_that_is_not_elevated_stops_with_exit_code_3_before_connecting() {
    let image = Command::Override(Override { action: Action::Image("a.rom".into()), gpu: None });
    let opened = open_checked(
        false,
        &image,
        || Some(false),
        |_| panic!("nothing may be connected"),
        || panic!("no engine may be started"),
    );
    let Err(error) = opened else { panic!("an unelevated terminal was let through") };
    assert!(
        matches!(error, CliError::OverrideNeedsElevation { command: IMAGE_COMMAND, said: None }),
        "{error:?}"
    );
    assert_eq!(failure_code(&error), 3);
    let text = error.to_string();
    for part in [
        "needs an elevated administrator terminal",
        "Run it from an administrator terminal",
        "'gputuner --direct override image <file>' shows what the image gives without storing it",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    assert!(!text.contains("the service said"), "{text}");
    // Showing needs no rights at all.
    let show = Command::Override(show_command(None));
    let opened = open_checked(
        false,
        &show,
        || panic!("reading needs no rights"),
        |_| Ok(Box::new(Fake::one_gpu())),
        || panic!("no fallback was needed"),
    );
    assert!(opened.is_ok());
}

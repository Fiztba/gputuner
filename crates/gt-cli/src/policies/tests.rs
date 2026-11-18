//! Tests of `policies` from fixed readings: a fake source that answers with
//! the examples in `schemas/` (and readings built here), and the engine's
//! fake backend for direct mode. Nothing here reaches a service or any
//! hardware.

use std::cell::Cell;
use std::sync::Arc;

use gt_core::{
    CpuInfo, GpuError, ItemError, MachineInfo, Partial, PlatformPowerReading, PowerReading,
    PowerSource, SystemInfo,
};
use gt_engine::discovery::{DiscoveredGpu, Discovery, Guarded};
use gt_engine::testing::{identity, Fake as FakeBackend, FakeSystem};
use gt_engine::{BaselineStore, Engine, JournalFinding, SamplerConfig};

use super::text::{amperes, policy_watts, watts, JSON_NOTE};
use super::*;
use crate::source::Direct;
use crate::tune::tests::{example, Answer, Fake, INTEL, NVIDIA, NVIDIA_LABEL};
use crate::{open_with, parse, pipe, Command, Invocation, USAGE};

/// The `result` of the `get_power_policies` example: a laptop.
fn laptop() -> Value {
    example("get_power_policies.response.json")["result"].clone()
}

/// A source with one GPU (the example's NVIDIA GPU) that answers
/// `get_power_policies` with `reading`.
fn one_gpu(reading: Value) -> Fake {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::GetPowerPolicies, Answer::Result(reading));
    fake
}

/// The same with the GPU's capability list replaced by `capabilities`.
fn one_gpu_with(reading: Value, capabilities: Value) -> Fake {
    let mut fake = one_gpu(reading);
    let mut system = example("get_system.response.json")["result"].clone();
    system["gpus"].as_array_mut().unwrap().truncate(1);
    system["gpus"][0]["capabilities"] = capabilities;
    fake.answer(Method::GetSystem, Answer::Result(system));
    fake
}

fn policies(gpu: Option<&str>) -> Policies {
    Policies { gpu: gpu.map(str::to_owned) }
}

fn shown(fake: &mut Fake, gpu: Option<&str>) -> String {
    run(fake, &policies(gpu), false).unwrap()
}

/// A reading as the wire carries it, from typed parts.
fn reading(gpu: &str, power: &PowerReading, errors: &[ItemError]) -> Value {
    json!({ "gpu": gpu, "power": power, "errors": errors })
}

/// One policy, as the wire carries it.
fn policy(index: u32, unit: &str, role: &str, values: [Option<u32>; 4]) -> Value {
    let [min, default, max, current] = values;
    json!({
        "index": index, "policy_type": 0, "unit": unit, "min_raw": min, "default_raw": default,
        "max_raw": max, "current_raw": current, "channel": 0, "monitor_kind": 1,
        "monitor_id": 245, "role": role, "placeholder": false,
    })
}

#[test]
fn a_laptop_reading_shows_the_controller_in_force_the_table_and_the_placeholders() {
    let mut fake = one_gpu(laptop());
    let text = shown(&mut fake, None);
    let expected = format!(
        "GPUTuner power policies (source: service)\n\
         \n\
         GPU {NVIDIA_LABEL}\n  \
         power limit in force: 115.0 W, read from the platform controller's GPU target\n  \
         limit the driver enforces now: 115.0 W\n    \
         the limit after every limiter is counted\n  \
         platform power budget:\n    \
         budget for CPU and GPU together (envelope): 190.0 W\n    \
         GPU target: 115.0 W\n    \
         the two values beside the target: 115.0 W and 140.0 W\n      \
         believed to be the bounds the controller keeps the target between; that is not \
         confirmed\n  \
         power policies:\n    \
         index  role                 minimum  default  maximum  limit in force\n    \
         2      total board power    35.0 W   115.0 W  140.0 W  none of its own\n    \
         9      board input current  1.0 A    9.8 A    9.8 A    9.8 A\n    \
         13     core rail            0.001 A  150.0 A  150.0 A  150.0 A\n    \
         16                          10000    210000   320000   210000\n    \
         placeholders, meaning no limit: 0\n    \
         policy 16: the unit is not known, so its values are the driver's raw numbers\n  \
         could not be read:\n    \
         policy_16: channel 40 is not among the channels the driver describes\n\
         \n\
         {JSON_NOTE}\n"
    );
    assert_eq!(text, expected, "\n{text}");
    assert_eq!(fake.methods(), [Method::GetSystem, Method::GetPowerPolicies]);
    assert_eq!(fake.calls[1].1, json!({ "gpu": NVIDIA }));
}

#[test]
fn a_desktop_reading_shows_the_management_limit_and_why_there_is_no_platform_budget() {
    let power = json!({
        "policies": [policy(0, "milliwatt", "total_board_power",
            [Some(100_000), Some(285_000), Some(320_000), Some(300_000)])],
        "platform": null,
        "limit_mw": 300_000,
        "limit_source": "management",
        "enforced_limit_mw": 300_000,
    });
    let capabilities = json!([
        { "id": "platform_power_budget", "state": "unavailable",
          "reason": "this machine has no platform power controller" },
        { "id": "power_policies", "state": "read_only" },
    ]);
    let mut fake =
        one_gpu_with(json!({ "gpu": NVIDIA, "power": power, "errors": [] }), capabilities);
    let text = shown(&mut fake, None);
    for part in [
        "  power limit in force: 300.0 W, read from the driver's power management limit\n",
        "  limit the driver enforces now: 300.0 W\n",
        "  platform power budget: none (this machine has no platform power controller)\n",
        "    index  role               minimum  default  maximum  limit in force\n    \
         0      total board power  100.0 W  285.0 W  320.0 W  300.0 W\n  \
         could not be read: nothing\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    assert!(!text.contains("placeholders") && !text.contains("envelope"), "{text}");
}

#[test]
fn every_source_of_the_limit_in_force_is_named_in_words() {
    for (source, words) in [
        ("policy", "the total board power policy"),
        ("enforced", "the limit the driver enforces"),
    ] {
        let power = json!({
            "policies": [], "platform": null, "limit_mw": 150_000, "limit_source": source,
            "enforced_limit_mw": null,
        });
        let mut fake = one_gpu(json!({ "gpu": NVIDIA, "power": power, "errors": [] }));
        let text = shown(&mut fake, None);
        let line = format!("  power limit in force: 150.0 W, read from {words}\n");
        assert!(text.contains(&line), "{line:?} missing from:\n{text}");
        assert!(text.contains("  limit the driver enforces now: n/a\n"), "{text}");
    }
}

#[test]
fn a_gpu_with_no_policies_says_why_from_its_capabilities() {
    let empty = reading(NVIDIA, &PowerReading::default(), &[]);
    let capabilities = json!([
        { "id": "platform_power_budget", "state": "unavailable",
          "reason": "the platform controller is not reached yet" },
        { "id": "power_policies", "state": "unavailable",
          "reason": "the driver does not describe its power policies" },
    ]);
    let mut fake = one_gpu_with(empty.clone(), capabilities);
    let text = shown(&mut fake, None);
    for part in [
        "  power limit in force: not known\n",
        "  limit the driver enforces now: n/a\n",
        "  platform power budget: none (the platform controller is not reached yet)\n",
        "  power policies: none (the driver does not describe its power policies)\n",
        "  could not be read: nothing\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    assert!(!text.contains("index  role"), "{text}");
    // A capability that gives no reason, and one that is not listed: that
    // is said, and no reason is made up.
    let reasonless = json!([{ "id": "power_policies", "state": "unavailable" }]);
    let mut fake = one_gpu_with(empty.clone(), reasonless);
    let text = shown(&mut fake, None);
    assert!(
        text.contains("  power policies: none (the power_policies capability gives no reason)\n"),
        "{text}"
    );
    let mut fake = one_gpu_with(empty, json!([]));
    let text = shown(&mut fake, None);
    assert!(
        text.contains(
            "  power policies: none (this GPU does not list the power_policies capability)\n"
        ),
        "{text}"
    );
}

#[test]
fn a_controller_reading_with_missing_values_shows_them_as_na() {
    let power = PowerReading {
        platform: Some(PlatformPowerReading { envelope_mw: Some(230_000), ..Default::default() }),
        ..PowerReading::default()
    };
    let error = ItemError::new(
        "platform_target",
        GpuError::NotSupported { what: "the GPU target".into() },
    );
    let mut fake = one_gpu(reading(NVIDIA, &power, &[error]));
    let text = shown(&mut fake, None);
    for part in [
        "    budget for CPU and GPU together (envelope): 230.0 W\n    GPU target: n/a\n    \
         the two values beside the target: n/a\n  power policies:",
        "  could not be read:\n    platform_target: not supported on this hardware: the GPU \
         target\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    assert!(!text.contains("believed"), "{text}");
}

#[test]
fn a_table_of_placeholders_only_says_so() {
    let mut placeholder = policy(0, "milliwatt", "other", [Some(1), Some(5_001_000), None, None]);
    placeholder["placeholder"] = json!(true);
    let mut other = placeholder.clone();
    other["index"] = json!(3);
    let power = json!({
        "policies": [placeholder, other], "platform": null, "limit_mw": null,
        "limit_source": null, "enforced_limit_mw": null,
    });
    let mut fake = one_gpu(json!({ "gpu": NVIDIA, "power": power, "errors": [] }));
    let text = shown(&mut fake, None);
    assert!(
        text.contains(
            "  power policies:\n    none but placeholders\n    \
             placeholders, meaning no limit: 0, 3\n"
        ),
        "{text}"
    );
}

#[test]
fn several_gpus_are_all_shown_in_order_and_gpu_picks_one() {
    let mut fake = Fake::service();
    let intel = reading(INTEL, &PowerReading::default(), &[]);
    fake.for_gpu.insert((Method::GetPowerPolicies, NVIDIA.to_owned()), laptop());
    fake.for_gpu.insert((Method::GetPowerPolicies, INTEL.to_owned()), intel);
    let text = shown(&mut fake, None);
    let nvidia_at = text.find(&format!("\nGPU {NVIDIA_LABEL}\n")).expect(&text);
    let intel_at = text.find(&format!("\nGPU {INTEL} (Intel(R) UHD Graphics)\n")).expect(&text);
    assert!(nvidia_at < intel_at, "{text}");
    // The Intel GPU lists neither capability: the text says so rather than
    // invent a reason.
    assert!(
        text.contains(
            "  platform power budget: none (this GPU does not list the platform_power_budget \
             capability)\n"
        ),
        "{text}"
    );
    assert_eq!(text.matches(JSON_NOTE).count(), 1, "{text}");
    let asked: Vec<&Value> = fake.calls.iter().skip(1).map(|(_, params)| &params["gpu"]).collect();
    assert_eq!(asked, [&json!(NVIDIA), &json!(INTEL)]);

    fake.calls.clear();
    let text = shown(&mut fake, Some(INTEL));
    assert!(text.contains(&format!("\nGPU {INTEL} ")) && !text.contains(NVIDIA), "{text}");
    assert_eq!(fake.calls[1], (Method::GetPowerPolicies, json!({ "gpu": INTEL })));
    assert_eq!(fake.calls.len(), 2);

    // A GPU that is not there is refused before anything else is asked.
    fake.calls.clear();
    let refused = run(&mut fake, &policies(Some("pci-1002-0000-0000")), false).unwrap_err();
    assert!(matches!(refused, CliError::WhichGpu(_)), "{refused:?}");
    assert!(refused.to_string().contains(INTEL), "{refused}");
    assert_eq!(fake.methods(), [Method::GetSystem]);
}

#[test]
fn no_gpus_is_said_in_one_line() {
    let mut fake = Fake::service();
    fake.answer(Method::GetSystem, Answer::Result(json!({ "gpus": [] })));
    let text = shown(&mut fake, None);
    assert_eq!(text, "GPUTuner power policies (source: service)\nNo GPUs found.\n");
}

#[test]
fn json_is_one_get_power_policies_result_per_gpu() {
    let mut fake = Fake::service();
    let intel = reading(INTEL, &PowerReading::default(), &[]);
    fake.for_gpu.insert((Method::GetPowerPolicies, NVIDIA.to_owned()), laptop());
    fake.for_gpu.insert((Method::GetPowerPolicies, INTEL.to_owned()), intel.clone());
    let printed = run(&mut fake, &policies(None), true).unwrap();
    assert!(printed.ends_with("}\n"), "{printed}");
    let json: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(json, json!({ "gpus": [laptop(), intel] }));
    // The pieces the text leaves to the JSON are there.
    let first = &json["gpus"][0]["power"]["policies"][1];
    for key in ["policy_type", "channel", "monitor_kind", "monitor_id"] {
        assert!(first.get(key).is_some(), "{key} missing from {first}");
    }
}

#[test]
fn a_reply_that_is_not_a_reading_is_refused() {
    let mut fake = one_gpu(json!({ "gpu": NVIDIA }));
    let refused = run(&mut fake, &policies(None), false).unwrap_err();
    assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
}

#[test]
fn an_older_service_is_said_to_be_older_with_how_to_upgrade_it() {
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::GetPowerPolicies, "unknown_method", "unknown method 'get_power_policies'");
    for json in [false, true] {
        let told = run(&mut fake, &policies(None), json).unwrap_err();
        let older = matches!(&told, CliError::PoliciesServiceTooOld { method }
            if method == "get_power_policies");
        assert!(older, "{told:?}");
        assert_eq!(
            told.to_string(),
            "the GPUTuner service that answered is an older version than this program: it does \
             not know 'get_power_policies' and cannot show the power policies. To replace it with \
             this version, run 'gputuner service install' again from an administrator terminal. \
             Until then they can be read without the service: gputuner --direct policies"
        );
    }
    // Any other refusal stays what it was.
    fake.refuse(Method::GetPowerPolicies, "internal", "the driver went away");
    let told = run(&mut fake, &policies(None), false).unwrap_err();
    assert!(matches!(told, CliError::Service { ref code, .. } if code == "internal"), "{told:?}");
}

#[test]
fn units_are_shown_exactly() {
    assert_eq!(watts(175_000), "175.0 W");
    assert_eq!(watts(5_001_000), "5001.0 W");
    assert_eq!(amperes(12_434), "12.434 A");
    assert_eq!(amperes(189_000), "189.0 A");
    assert_eq!(amperes(9_800), "9.8 A");
    assert_eq!(amperes(17_850), "17.85 A");
    assert_eq!(amperes(1), "0.001 A");
    assert_eq!(amperes(0), "0.0 A");
    // A policy's watts are exact: a minimum of one milliwatt is not zero.
    assert_eq!(policy_watts(175_000), "175.0 W");
    assert_eq!(policy_watts(1), "0.001 W");
    assert_eq!(policy_watts(150_500), "150.5 W");
}

fn parsed(words: &[&str]) -> Result<Invocation, CliError> {
    let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    parse(&args)
}

#[test]
fn the_command_line_reads_policies_with_its_options() {
    let read = |words: &[&str]| match parsed(words) {
        Ok(Invocation::Client(args)) => args,
        other => panic!("{words:?}: {other:?}"),
    };
    let plain = read(&["policies"]);
    assert_eq!(plain.command, Command::Policies(policies(None)));
    assert!(!plain.json && !plain.direct);
    let all = read(&["policies", "--gpu", NVIDIA, "--json", "--direct"]);
    assert_eq!(all.command, Command::Policies(policies(Some(NVIDIA))));
    assert!(all.json && all.direct);
    assert_eq!(read(&["--gpu=g1", "policies"]).command, Command::Policies(policies(Some("g1"))));
    let error = |words: &[&str]| match parsed(words) {
        Err(CliError::Usage(message)) => message,
        other => panic!("{words:?}: {other:?}"),
    };
    assert_eq!(error(&["policies", "all"]), "too many arguments for 'policies'");
    let refused = error(&["policies", "--temp-limit", "80"]);
    assert_eq!(refused, "--temp-limit applies only to 'profile save'");
    // It only reads: no service is needed and no level beyond reading.
    let command = read(&["policies"]).command;
    assert!(command.without_service().is_none() && !command.needs_configure());
}

#[test]
fn policies_asks_at_the_reading_level_and_falls_back_like_the_other_reads() {
    let command = Command::Policies(policies(None));
    let level = Cell::new(None);
    let engine_started = Cell::new(false);
    let opened = open_with(
        false,
        &command,
        |asked| {
            level.set(Some(asked));
            Err(CliError::ServiceNotRunning)
        },
        || {
            engine_started.set(true);
            Ok(Box::new(Fake::one_gpu()))
        },
    );
    assert!(opened.is_ok());
    assert_eq!(level.get(), Some(pipe::Level::Identification));
    assert!(engine_started.get());
    // With --direct the service is not asked at all.
    let opened = open_with(
        true,
        &command,
        |_| panic!("the service must not be asked"),
        || Ok(Box::new(Fake::one_gpu())),
    );
    assert!(opened.is_ok());
}

#[test]
fn the_usage_text_lists_policies() {
    for part in [
        "\n  policies           what decides each GPU's power limit",
        "the platform power budget and\n                     the driver's power policies; \
         --gpu <id> shows one GPU\n",
        "--gpu <id> the GPU a tune, profile, policies or override command is about",
    ] {
        assert!(USAGE.contains(part), "{part:?} missing from the usage text:\n{USAGE}");
    }
}

/// Direct mode over one GPU, `g0`, whose backend reads `power`.
fn direct(power: Option<Partial<PowerReading>>) -> Direct {
    let backend = FakeBackend { name: "fake", power, ..FakeBackend::default() };
    let gpu = DiscoveredGpu {
        identity: identity("g0", 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    let cpu = CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
    let system = SystemInfo {
        machine: MachineInfo::default(),
        cpu,
        power_source: PowerSource::Unknown,
        gpus: vec![gpu.identity.clone()],
    };
    let discovery = Discovery { system, gpus: vec![gpu], errors: Vec::new() };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let system = Arc::new(FakeSystem::default());
    let engine =
        Engine::read_only_with(discovery, BaselineStore::Memory, journal, config, system).unwrap();
    let trust = gt_platform::secure_dir::Trust::with_current_user().unwrap();
    Direct::over(engine, &trust)
}

#[test]
fn direct_mode_reads_the_engines_power_reading() {
    let wire: GetPowerPoliciesResult = serde_json::from_value(laptop()).unwrap();
    let read = Partial { value: wire.power.clone(), errors: wire.errors.clone() };
    let mut source = direct(Some(read));
    let text = run(&mut source, &policies(None), false).unwrap();
    for part in [
        "GPUTuner power policies (source: direct)\n\nGPU g0 (g0)\n",
        "  power limit in force: 115.0 W, read from the platform controller's GPU target\n",
        "    2      total board power    35.0 W   115.0 W  140.0 W  none of its own\n",
        "    placeholders, meaning no limit: 0\n",
        "    policy_16: channel 40 is not among the channels the driver describes\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    let printed = run(&mut source, &policies(None), true).unwrap();
    let json: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(json["gpus"][0]["gpu"], "g0");
    assert_eq!(json["gpus"][0]["power"], laptop()["power"]);
    assert_eq!(json["gpus"][0]["errors"], laptop()["errors"]);
    // A GPU the engine does not know is an error, never an empty reading.
    let refused = source.call(Method::GetPowerPolicies, json!({ "gpu": "g9" })).unwrap_err();
    assert!(matches!(refused, CliError::Data(_)), "{refused:?}");
}

#[test]
fn direct_mode_over_a_backend_with_nothing_to_read() {
    let mut source = direct(None);
    let text = run(&mut source, &policies(None), false).unwrap();
    for part in [
        "  power limit in force: not known\n",
        "  limit the driver enforces now: n/a\n",
        "  platform power budget: none (",
        "  power policies: none (",
        "  could not be read: nothing\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
}

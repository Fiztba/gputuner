use super::*;
use crate::discovery::Discovery;
use crate::settings_store;
use crate::testing::{identity, Fake, FakeCpuMeter, FakeSystem};
use gt_core::identity::{CpuInfo, MachineInfo};
use gt_core::ModificationKind;

fn modification() -> ExternalModification {
    ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "A ROM override is installed".into(),
        evidence: "registry value present".into(),
    }
}

pub(super) fn gpu(id: &str, fake: Fake) -> DiscoveredGpu {
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(fake)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

fn engine(gpus: Vec<DiscoveredGpu>, with_baselines: bool) -> Engine {
    engine_with(gpus, with_baselines, Arc::new(FakeSystem::default()))
}

/// A discovery that found `gpus` and met no problem.
pub(super) fn discovery_of(gpus: Vec<DiscoveredGpu>) -> Discovery {
    let cpu = CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
    let system = SystemInfo {
        machine: MachineInfo::default(),
        cpu,
        power_source: PowerSource::Unknown,
        gpus: gpus.iter().map(|g| g.identity.clone()).collect(),
    };
    Discovery { system, gpus, errors: Vec::new() }
}

fn engine_with(
    gpus: Vec<DiscoveredGpu>,
    with_baselines: bool,
    source: Arc<dyn SystemSource>,
) -> Engine {
    let baselines = if with_baselines {
        gpus.iter()
            .map(|g| baseline_store::build_baseline(&g.backend, &g.identity, None, None, 7).baseline)
            .collect()
    } else {
        Vec::new()
    };
    Engine::from_parts_with_system(discovery_of(gpus), baselines, SamplerConfig::fast(5), source)
        .unwrap()
}

#[test]
fn driver_update_while_running_gets_a_new_baseline() {
    let driver = Arc::new(Mutex::new(String::from("1.0")));
    let fake = Fake { name: "fake", driver_now: Some(driver.clone()), ..Fake::default() };
    let engine = engine(vec![gpu("g0", fake)], true);
    let id = GpuId::new("g0");
    let old = engine.baseline(&id).unwrap();
    *driver.lock().unwrap() = "2.0".into();
    engine.live().checked = None; // skip the re-check interval
    let new = engine.baseline(&id).unwrap();
    assert_ne!(new.key, old.key);
    assert_eq!(engine.identity(&id).unwrap().driver.version.as_deref(), Some("2.0"));
    assert_eq!(engine.report("t").gpus[0].identity.driver.version.as_deref(), Some("2.0"));
    // Going back finds the first baseline again instead of taking a third.
    *driver.lock().unwrap() = "1.0".into();
    engine.live().checked = None;
    assert_eq!(engine.baseline(&id).unwrap().key, old.key);
    assert_eq!(engine.live().book.len(), 2);
    // Built from parts: there is no folder, so both stay in memory.
    assert!(engine.store_dir().is_none() && engine.refresh_failures().is_empty());
}

#[test]
fn serves_system_latest_history_and_subscriptions() {
    let mut engine = engine(vec![gpu("g0", Fake { name: "fake", ..Fake::default() })], true);
    let id = GpuId::new("g0");
    assert_eq!(engine.system().gpus.len(), 1);
    assert_eq!(engine.sampler_config().interval_ms(), 5);
    let rx = engine.subscribe();
    let (mut gpu_events, mut system_events) = (0, 0);
    while gpu_events < 3 || system_events < 3 {
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            SampleEvent::Gpu { gpu, .. } => {
                assert_eq!(gpu, id);
                gpu_events += 1;
            }
            SampleEvent::System { sample } => {
                assert_eq!(sample.battery_present, Some(false));
                system_events += 1;
            }
        }
    }
    assert_eq!(engine.latest_system().unwrap().on_ac, Some(true));
    assert!(engine.latest(&id).is_some());
    assert!(engine.history(&id, None, 100).len() >= 3);
    assert_eq!(engine.history(&id, None, 1).len(), 1);
    assert!(engine.latest(&GpuId::new("nope")).is_none());
    assert!(engine.baseline(&GpuId::new("nope")).is_none());
    engine.shutdown();
    // Queued samples drain, then the channel reports the sampler gone.
    let _ = rx.iter().count();
    assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
}

#[test]
fn report_describes_a_clean_gpu() {
    let engine = engine(vec![gpu("g0", Fake { name: "fake", ..Fake::default() })], true);
    assert!(engine.baseline(&GpuId::new("g0")).is_some_and(|b| b.is_trusted()));
    let report = engine.report("0.1.0");
    assert!(report.is_supported_format());
    assert_eq!(report.app_version, "0.1.0");
    assert_eq!(report.backends.len(), 1);
    let g = &report.gpus[0];
    assert_eq!(g.backend.as_deref(), Some("fake"));
    assert_eq!(g.baseline_trusted, Some(true));
    assert!(g.limits.power.is_some());
    assert!(g.errors.is_empty() && !report.any_modified());
    assert_eq!(g.last_incident, None);
    assert_eq!(g.controls, engine.controls(&GpuId::new("g0")).unwrap());

    // With readings once the first pass has been, and none in the overview.
    let waited = std::time::Instant::now();
    while engine.latest(&GpuId::new("g0")).is_none() || engine.latest_system().is_none() {
        assert!(waited.elapsed() < Duration::from_secs(10), "no first pass");
        std::thread::sleep(Duration::from_millis(5));
    }
    let report = engine.report("0.1.0");
    assert!(!report.gpus[0].samples.is_empty() && report.system_sample.is_some());
    let overview = engine.overview("0.1.0");
    let g = &overview.gpus[0];
    assert!(g.samples.is_empty() && g.controls.is_empty() && overview.system_sample.is_none());
    assert_eq!((&g.capabilities, &g.limits), (&report.gpus[0].capabilities, &report.gpus[0].limits));
}

/// A power reading as a laptop gives it: one policy with a role and no
/// limit of its own, and the platform controller's target in force.
fn laptop_power() -> gt_core::PowerReading {
    use gt_core::{PlatformPowerReading, PowerLimitSource, PowerPolicyEntry, PowerPolicyRole};
    gt_core::PowerReading {
        policies: vec![PowerPolicyEntry {
            index: 2,
            policy_type: 0,
            unit: gt_core::PowerPolicyUnit::Milliwatt,
            min_raw: Some(5_000),
            default_raw: Some(150_000),
            max_raw: Some(175_000),
            current_raw: None,
            channel: Some(0),
            monitor_kind: Some(1),
            monitor_id: Some(0xF5),
            role: PowerPolicyRole::TotalBoardPower,
            placeholder: false,
        }],
        platform: Some(PlatformPowerReading {
            envelope_mw: Some(230_000),
            target_mw: Some(175_000),
            target_low_mw: Some(150_000),
            target_high_mw: Some(175_000),
        }),
        limit_mw: Some(175_000),
        limit_source: Some(PowerLimitSource::PlatformController),
        enforced_limit_mw: Some(175_000),
    }
}

#[test]
fn the_power_reading_is_the_backends_and_is_read_when_asked() {
    let mut partial = gt_core::Partial::complete(laptop_power());
    partial.push_error("monitor_info", GpuError::other("could not be read"));
    let reading = Fake { name: "fake", power: Some(partial.clone()), ..Fake::default() };
    let plain = Fake { name: "fake", ..Fake::default() };
    let broken = Fake { name: "broken", panics: true, ..Fake::default() };
    let engine = engine(vec![gpu("g0", reading), gpu("g1", plain), gpu("g2", broken)], false);

    assert_eq!(engine.power(&GpuId::new("g0")), Some(partial));
    // A backend with nothing to report gives an empty reading and no error.
    let nothing = engine.power(&GpuId::new("g1")).unwrap();
    assert!(nothing.value.is_empty() && nothing.is_complete());
    // A backend that panics is an error, never a crash.
    let failed = engine.power(&GpuId::new("g2")).unwrap();
    assert!(failed.value.is_empty());
    assert!(failed.error_for("power").is_some_and(|e| e.to_string().contains("panicked")));
    assert_eq!(engine.power(&GpuId::new("nobody")), None);

    // The report carries the same reading, and its errors with the others.
    let report = engine.report("0.1.0");
    assert_eq!(report.gpus[0].power, laptop_power());
    assert!(report.gpus[0].errors.iter().any(|e| e.item == "monitor_info"));
    assert!(report.gpus[1].power.is_empty());
    let text = serde_json::to_string(&report).unwrap();
    assert_eq!(serde_json::from_str::<gt_core::CompatibilityReport>(&text).unwrap(), report);
}

#[test]
fn report_flags_modifications_and_survives_a_panicking_backend() {
    let modified = Fake { name: "fake", modifications: vec![modification()], ..Fake::default() };
    let broken = Fake { name: "broken", panics: true, ..Fake::default() };
    let engine = engine(vec![gpu("g0", modified), gpu("g1", broken)], false);
    assert!(engine.baseline(&GpuId::new("g0")).is_none());
    let report = engine.report("0.1.0");
    assert_eq!(report.backends.len(), 2);
    assert_eq!(report.gpus[0].modifications, vec![modification()]);
    assert_eq!(report.gpus[0].baseline_trusted, None);
    assert!(report.any_modified());
    assert!(!report.gpus[1].errors.is_empty());
    assert!(serde_json::to_string(&report).is_ok());
}

/// Answers from a script, one entry per read, then fails for good.
struct Scripted(Mutex<std::collections::VecDeque<SystemSample>>);

impl SystemSource for Scripted {
    fn read(&self, _: u64) -> Result<SystemSample, String> {
        self.0.lock().unwrap().pop_front().ok_or_else(|| "script ended".to_string())
    }
}

fn reading(on_ac: Option<bool>, discharging: Option<bool>) -> SystemSample {
    SystemSample { on_ac, discharging, battery_present: Some(true), ..SystemSample::empty(0) }
}

fn no_gpus(source: Arc<dyn SystemSource>) -> Engine {
    engine_with(Vec::new(), false, source)
}

/// The machine rule plus the account running the tests.
pub(super) fn test_trust() -> Trust {
    Trust::with_current_user().unwrap()
}

#[test]
fn the_power_source_follows_the_newest_sample_not_the_start_value() {
    let ac = PowerSource::Ac { adapter_power_mw: Some(330_000) };
    let sample = |on_ac, percent| SystemSample {
        on_ac,
        battery_percent: percent,
        ..SystemSample::empty(1)
    };
    // No sample yet: the start value is all there is.
    assert_eq!(power_source_from(ac, None), ac);
    // Unplugged after start: battery, with the sample's charge.
    let battery = power_source_from(ac, Some(&sample(Some(false), Some(74))));
    assert_eq!(battery, PowerSource::Battery { charge_percent: Some(74) });
    let no_charge = power_source_from(ac, Some(&sample(Some(false), None)));
    assert_eq!(no_charge, PowerSource::Battery { charge_percent: None });
    // Still plugged in: what the machine reported at start is kept.
    assert_eq!(power_source_from(ac, Some(&sample(Some(true), Some(74)))), ac);
    let plugged = power_source_from(PowerSource::Unknown, Some(&sample(Some(true), None)));
    assert_eq!(plugged, PowerSource::Ac { adapter_power_mw: None });
    let was_battery = PowerSource::Battery { charge_percent: Some(20) };
    assert_eq!(power_source_from(was_battery, Some(&sample(Some(true), None))), plugged);
    // A sample that does not know is unknown, never the stale value.
    assert_eq!(power_source_from(ac, Some(&sample(None, Some(74)))), PowerSource::Unknown);

    // The engine applies it to its own newest sample.
    let system = Arc::new(FakeSystem::default());
    let engine = no_gpus(system.clone());
    let on_battery = SystemSample {
        on_ac: Some(false),
        battery_present: Some(true),
        battery_percent: Some(61),
        ..SystemSample::empty(0)
    };
    system.set(Ok(on_battery));
    let deadline = Instant::now() + Duration::from_secs(10);
    while engine.latest_system().and_then(|s| s.on_ac) != Some(false) {
        assert!(Instant::now() < deadline, "sampler too slow");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(engine.system().power_source, PowerSource::Unknown, "the start value");
    assert_eq!(engine.power_source_now(), PowerSource::Battery { charge_percent: Some(61) });
}

#[test]
fn a_backend_cannot_put_system_capabilities_under_a_gpu() {
    let mut claimed = CapabilitySet::new();
    claimed.set(CapabilityId::Fans, CapabilityState::ReadOnly);
    claimed.set(CapabilityId::AdapterBudget, CapabilityState::Available);
    claimed.set(CapabilityId::BatteryTelemetry, CapabilityState::ReadOnly);
    let fake = Fake { name: "fake", capabilities: claimed, ..Fake::default() };
    let engine = engine_with(vec![gpu("g0", fake)], true, Arc::new(FakeSystem::on_ac_discharging()));
    let report = engine.report("0.1.0");
    let listed: Vec<CapabilityId> = report.gpus[0].capabilities.iter().map(|c| c.id).collect();
    assert_eq!(listed, [CapabilityId::Fans]);
    assert!(report.gpus[0].capabilities.is_scoped_to(CapabilityScope::Gpu));
    // The system list is the engine's own and is not affected by it.
    assert!(report.system_capabilities.is_scoped_to(CapabilityScope::System));
    assert!(!report.system_capabilities.is_writable(CapabilityId::AdapterBudget));
    assert_eq!(report.system_capabilities.len(), CapabilityId::SYSTEM.len());
}

pub(super) fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("gt-engine-engine-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn system_history_counts_the_battery_assist_share() {
    let (yes, no) = (Some(true), Some(false));
    let script = [
        reading(yes, yes), // assist
        reading(yes, yes), // assist
        reading(yes, no),  // on mains, not discharging
        reading(None, yes), // unknown: not counted either way
        reading(yes, yes), // assist
        reading(no, yes),  // on battery: discharging is not assist
    ];
    let engine = no_gpus(Arc::new(Scripted(Mutex::new(script.into()))));
    // The script, then at least one failed read (all null, not counted).
    let deadline = Instant::now() + Duration::from_secs(10);
    while engine.system_history(None, usize::MAX).samples.len() <= script.len() {
        assert!(Instant::now() < deadline, "sampler too slow");
        std::thread::sleep(Duration::from_millis(5));
    }
    let all = engine.system_history(None, usize::MAX);
    let flags: Vec<Option<bool>> = all.samples.iter().map(|s| s.battery_assist).collect();
    assert_eq!(flags[..6], [yes, yes, no, None, yes, no]);
    assert!(flags[6..].iter().all(Option::is_none));
    assert_eq!(all.battery_assist, BatteryAssistStats { samples: 5, assist_samples: 3 });
    assert_eq!(all.battery_assist.assist_share(), Some(0.6));
    // The count covers exactly the samples returned, not the whole buffer.
    let later = engine.system_history(Some(all.samples[1].timestamp_ms), usize::MAX);
    assert_eq!(later.samples.len(), all.samples.len() - 2);
    assert_eq!(later.battery_assist, BatteryAssistStats { samples: 3, assist_samples: 1 });
    let tail = engine.system_history(Some(all.samples[5].timestamp_ms), usize::MAX);
    assert_eq!(tail.battery_assist.assist_share(), None);
    assert_eq!(engine.system_history(None, 0), SystemHistory::default());
    assert_eq!(engine.latest_system().unwrap().battery_assist, None);
}

#[test]
fn system_capabilities_follow_the_battery_and_fill_the_report() {
    let states = |engine: &Engine| -> Vec<(CapabilityId, CapabilityState)> {
        engine.system_capabilities().iter().map(|c| (c.id, c.state.clone())).collect()
    };
    // The CPU package's draw does not depend on the battery: its meter
    // stays open whatever the battery does.
    let both = |state: CapabilityState| {
        vec![
            (CapabilityId::BatteryTelemetry, state.clone()),
            (CapabilityId::AdapterBudget, state),
            (CapabilityId::CpuPower, CapabilityState::ReadOnly),
        ]
    };

    let meter = FakeCpuMeter::reading(Some(43_070));
    let system = Arc::new(FakeSystem::on_ac_discharging().with_cpu_meter(&meter));
    let engine = engine_with(Vec::new(), false, system.clone());
    assert_eq!(states(&engine), both(CapabilityState::ReadOnly));
    let report = engine.report("0.1.0");
    assert_eq!(report.system_capabilities, engine.system_capabilities());
    assert!(report.system_capabilities.is_scoped_to(gt_core::CapabilityScope::System));
    assert!(!report.system_capabilities.is_writable(CapabilityId::AdapterBudget));

    // The same engine notices the answer changing: nothing is cached.
    system.set(Ok(FakeSystem::default().sample()));
    assert_eq!(states(&engine), both(CapabilityState::unavailable("no battery")));
    let unknown = SystemSample { on_ac: Some(true), ..SystemSample::empty(0) };
    system.set(Ok(unknown));
    // Unknown is not absent: it gets its own reason.
    assert_eq!(states(&engine), both(CapabilityState::unavailable("battery presence unknown")));
    system.set(Err("battery state unreadable".into()));
    assert_eq!(states(&engine), both(CapabilityState::unavailable("battery state unreadable")));
    let json = serde_json::to_value(engine.report("0.1.0")).unwrap();
    assert_eq!(json["system_capabilities"][1]["id"], "adapter_budget");
    assert_eq!(json["system_capabilities"][1]["reason"], "battery state unreadable");
}

#[test]
fn adapter_rating_is_validated_persisted_and_reloaded() {
    let dir = temp_dir("settings");
    let file = dir.join(settings_store::SETTINGS_FILE);
    let start = || {
        let mut engine = no_gpus(Arc::new(FakeSystem::default()));
        engine.use_settings_dir(dir.clone(), test_trust());
        engine
    };
    let engine = start();
    assert_eq!(engine.settings(), MachineSettings::default());
    assert!(engine.settings_failures().is_empty() && !file.exists());

    let stored = engine.set_adapter_rating(Some(330_000)).unwrap();
    assert_eq!(stored.adapter_rating_mw, Some(330_000));
    assert_eq!(engine.settings(), stored);
    // A rating typed in watts is refused; memory and file keep the old one.
    let refused = engine.set_adapter_rating(Some(330)).unwrap_err();
    assert!(matches!(refused, SetAdapterRatingError::Refused(_)), "{refused}");
    assert_eq!(engine.settings(), stored);
    assert_eq!(settings_store::read(&dir, &test_trust()).unwrap(), Some(stored));
    drop(engine);

    // A new engine finds the rating; clearing it survives a restart too.
    let engine = start();
    assert_eq!(engine.settings(), stored);
    assert_eq!(engine.set_adapter_rating(None).unwrap(), MachineSettings::default());
    drop(engine);
    assert_eq!(start().settings(), MachineSettings::default());

    // A corrupt file reads as empty settings and is kept aside.
    std::fs::write(&file, b"{broken").unwrap();
    let engine = start();
    assert_eq!(engine.settings(), MachineSettings::default());
    assert!(matches!(engine.settings_failures()[..], [SettingsStoreError::Corrupt { .. }]));
    let aside = dir.join(settings_store::CORRUPT_FILE);
    assert_eq!(std::fs::read(&aside).unwrap(), b"{broken");
    engine.set_adapter_rating(Some(280_000)).unwrap();
    assert_eq!(start().settings().adapter_rating_mw, Some(280_000));
    assert_eq!(std::fs::read(&aside).unwrap(), b"{broken");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unsaved_rating_is_not_taken_into_use() {
    let root = temp_dir("unsaved");
    std::fs::create_dir_all(&root).unwrap();
    // A file where the directory should be makes the save fail.
    let blocked = root.join("blocked");
    std::fs::write(&blocked, b"x").unwrap();
    let mut engine = no_gpus(Arc::new(FakeSystem::default()));
    engine.use_settings_dir(blocked, test_trust());
    let error = engine.set_adapter_rating(Some(330_000)).unwrap_err();
    assert!(matches!(error, SetAdapterRatingError::NotSaved(_)));
    assert!(error.to_string().starts_with("the settings could not be saved: "), "{error}");
    assert_eq!(engine.settings(), MachineSettings::default());
    // A folder anyone can write, holding the window's own settings file:
    // the rating is not saved there, not kept, and the file is not touched.
    let foreign = root.join("user");
    std::fs::create_dir_all(&foreign).unwrap();
    let window = br#"{"warning_acknowledged_for":"abc"}"#;
    std::fs::write(foreign.join(settings_store::SETTINGS_FILE), window).unwrap();
    let mut engine = no_gpus(Arc::new(FakeSystem::default()));
    engine.use_settings_dir(foreign.clone(), Trust::machine());
    assert!(matches!(engine.settings_failures()[..], [SettingsStoreError::Untrusted { .. }]));
    let error = engine.set_adapter_rating(Some(330_000)).unwrap_err();
    assert!(matches!(error, SetAdapterRatingError::NotSaved(SettingsStoreError::Untrusted { .. })));
    assert_eq!(engine.settings(), MachineSettings::default());
    assert_eq!(std::fs::read(foreign.join(settings_store::SETTINGS_FILE)).unwrap(), window);
    // With no directory configured the rating is kept in memory only.
    let memory = no_gpus(Arc::new(FakeSystem::default()));
    assert_eq!(memory.set_adapter_rating(Some(90_000)).unwrap().adapter_rating_mw, Some(90_000));
    assert_eq!(memory.settings().adapter_rating_mw, Some(90_000));
    std::fs::remove_dir_all(&root).unwrap();
}

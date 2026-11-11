//! The engine facade used by the service and by the CLI's direct mode.
//!
//! It owns the discovered GPUs, the baselines recorded at start and the
//! background sampler. Everything here reads; nothing writes to hardware.
//! The one thing it stores besides baselines is the app's own settings file.

use std::sync::mpsc::Receiver;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::identity::{PowerSource, SystemInfo};
use gt_core::{
    BackendDescription, Baseline, BaselineKey, BatteryAssistStats, CapabilityId, CapabilityScope,
    CapabilitySet, CapabilityState, CompatibilityReport, ExternalModification, GpuBackend, GpuError, GpuId,
    GpuIdentity, GpuReport, ItemError, MachineSettings, SettingsError, SystemSample,
    TelemetrySample,
};

use crate::baseline_store::{self, StoreError};
use crate::discovery::{self, Discovery, Guarded};
use crate::sampler::{
    GpuSource, PlatformSystemSource, SampleEvent, Sampler, SamplerConfig, SystemSource,
};
use crate::settings_store::{self, SettingsStoreError, Trust};

/// The reason both system capabilities carry on a machine with no battery.
pub const NO_BATTERY_REASON: &str = "no battery";
/// The reason they carry when Windows did not say whether one is fitted.
pub const BATTERY_UNKNOWN_REASON: &str = "battery presence unknown";

/// System samples from the ring buffer with their battery-assist count.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemHistory {
    /// The samples, oldest first.
    pub samples: Vec<SystemSample>,
    /// How many of exactly these samples had `battery_assist` known, and set.
    pub battery_assist: BatteryAssistStats,
}

/// Why [`Engine::set_adapter_rating`] changed nothing.
#[derive(Debug, thiserror::Error)]
pub enum SetAdapterRatingError {
    /// The rating is outside the accepted input range.
    #[error(transparent)]
    Refused(#[from] SettingsError),
    /// The settings file could not be written in the machine data
    /// directory. There is no other place it may go.
    #[error("the settings could not be saved: {0}")]
    NotSaved(SettingsStoreError),
}

struct EngineGpu {
    identity: GpuIdentity,
    backend: Arc<Guarded>,
    fallback_reason: Option<GpuError>,
    identity_errors: Vec<ItemError>,
}

/// Discovery, baselines and sampling behind one object.
pub struct Engine {
    system: SystemInfo,
    gpus: Vec<EngineGpu>,
    live: Mutex<Live>,
    /// Where a baseline taken after start is stored; empty keeps it in memory.
    store_dirs: Vec<PathBuf>,
    hint: Option<ExternalModification>,
    errors: Vec<ItemError>,
    store_failures: Vec<StoreError>,
    system_source: Arc<dyn SystemSource>,
    settings: Mutex<MachineSettings>,
    /// Where the settings file is stored, and who may own and write that
    /// directory; `None` keeps settings in memory.
    settings_dir: Option<(PathBuf, Trust)>,
    settings_failures: Vec<SettingsStoreError>,
    sampler: Sampler,
}

/// How often driver and VBIOS versions are re-read at most.
const IDENTITY_RECHECK: Duration = Duration::from_secs(2);

/// What can change while the engine runs.
struct Live {
    /// Current identities, in the order of `Engine::gpus`.
    identities: Vec<GpuIdentity>,
    baselines: Vec<Baseline>,
    checked: Option<Instant>,
    refresh_failures: Vec<StoreError>,
}

/// What the machine runs on according to the newest system sample. `start`
/// is what was read once at discovery and is used only until a first sample
/// exists; after that the sample decides, and a sample that does not know
/// gives `Unknown` rather than the stale start value. Pure.
pub fn power_source_from(start: PowerSource, latest: Option<&SystemSample>) -> PowerSource {
    let Some(sample) = latest else { return start };
    match sample.on_ac {
        Some(true) => match start {
            // Keeps an adapter rating the machine itself reported at start.
            PowerSource::Ac { .. } => start,
            _ => PowerSource::Ac { adapter_power_mw: None },
        },
        Some(false) => PowerSource::Battery {
            charge_percent: sample.battery_percent.and_then(|p| u8::try_from(p).ok()),
        },
        None => PowerSource::Unknown,
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn unix_now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

impl Engine {
    /// Discovers the GPUs, records baselines for new ones and starts sampling.
    pub fn start(config: SamplerConfig) -> std::io::Result<Self> {
        let discovery = discovery::discover();
        let record = baseline_store::record_at_start(&discovery.gpus);
        let mut engine = Self::from_parts(discovery, record.persisted.baselines, config)?;
        engine.errors.extend(record.errors);
        engine.store_failures = record.persisted.failures;
        engine.store_dirs = baseline_store::data_dirs();
        engine.hint = baseline_store::legacy_journal_hint(&gt_platform::dirs::legacy_data_dirs());
        // The machine directory only: the per-user one holds the window's
        // own `settings.json`, which is a different file.
        engine.use_settings_dir(gt_platform::dirs::machine_data_dir(), Trust::machine());
        Ok(engine)
    }

    /// Builds an engine from an existing discovery and set of baselines,
    /// reading the system sample from Windows. Settings start empty and stay
    /// in memory until [`Engine::use_settings_dir`] is called.
    pub fn from_parts(
        discovery: Discovery,
        baselines: Vec<Baseline>,
        config: SamplerConfig,
    ) -> std::io::Result<Self> {
        Self::from_parts_with_system(discovery, baselines, config, Arc::new(PlatformSystemSource))
    }

    /// As [`Engine::from_parts`], with the system sample read from `system`.
    pub fn from_parts_with_system(
        discovery: Discovery,
        baselines: Vec<Baseline>,
        config: SamplerConfig,
        system: Arc<dyn SystemSource>,
    ) -> std::io::Result<Self> {
        let gpus: Vec<EngineGpu> = discovery
            .gpus
            .into_iter()
            .map(|gpu| EngineGpu {
                identity: gpu.identity,
                backend: Arc::new(gpu.backend),
                fallback_reason: gpu.fallback_reason,
                identity_errors: gpu.identity_errors,
            })
            .collect();
        let sources = gpus
            .iter()
            .map(|gpu| {
                let backend: Arc<dyn GpuBackend> = gpu.backend.clone();
                GpuSource { id: gpu.identity.id.clone(), backend }
            })
            .collect();
        let live = Live {
            identities: gpus.iter().map(|g| g.identity.clone()).collect(),
            baselines,
            checked: None,
            refresh_failures: Vec::new(),
        };
        Ok(Self {
            system: discovery.system,
            gpus,
            live: Mutex::new(live),
            store_dirs: Vec::new(),
            hint: None,
            errors: discovery.errors,
            store_failures: Vec::new(),
            system_source: Arc::clone(&system),
            settings: Mutex::new(MachineSettings::default()),
            settings_dir: None,
            settings_failures: Vec::new(),
            sampler: Sampler::start(sources, system, config)?,
        })
    }

    /// Loads the machine settings from `dir` and stores later changes
    /// there, and only there. `trust` says who may own and write the
    /// directory; the service uses [`Trust::machine`]. A directory or file
    /// that fails that check is not read, and settings start empty. A
    /// corrupt file is treated as empty settings and moved aside. See
    /// [`settings_store::load`]; what went wrong is kept for
    /// [`Engine::settings_failures`].
    pub fn use_settings_dir(&mut self, dir: PathBuf, trust: Trust) {
        let loaded = settings_store::load(&dir, &trust);
        *self.settings.get_mut().unwrap_or_else(PoisonError::into_inner) = loaded.settings;
        self.settings_failures = loaded.failures;
        self.settings_dir = Some((dir, trust));
    }

    /// Machine facts and the GPU list read at start.
    pub fn system(&self) -> &SystemInfo {
        &self.system
    }

    /// What the machine is running on now, from the newest system sample
    /// (see [`power_source_from`]). [`Engine::system`] holds the value read
    /// once at start, which goes stale when the adapter is unplugged.
    pub fn power_source_now(&self) -> PowerSource {
        power_source_from(self.system.power_source, self.latest_system().as_ref())
    }

    /// Problems met at start that are not tied to one report section.
    pub fn errors(&self) -> &[ItemError] {
        &self.errors
    }

    /// Why baselines could not be loaded or saved, if that happened.
    pub fn store_failures(&self) -> &[StoreError] {
        &self.store_failures
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Re-reads driver and VBIOS versions, at most once per
    /// [`IDENTITY_RECHECK`]. When a GPU's baseline key has changed (a driver
    /// update while running), the cached identity is updated and a baseline
    /// for the new key is built and stored. A field the re-read could not
    /// provide keeps its old value, so a transient failure changes nothing.
    fn refresh(&self, live: &mut Live) {
        if live.checked.is_some_and(|t| t.elapsed() < IDENTITY_RECHECK) {
            return;
        }
        live.checked = Some(Instant::now());
        let mut fresh = Vec::new();
        for (gpu, identity) in self.gpus.iter().zip(live.identities.iter_mut()) {
            let Some(now) = gpu.backend.current_identity(&identity.id) else { continue };
            let old_key = BaselineKey::from_identity(identity);
            if now.vbios_version.is_some() {
                identity.vbios_version = now.vbios_version;
            }
            if now.driver.version.is_some() {
                identity.driver = now.driver;
            }
            let key = BaselineKey::from_identity(identity);
            if key != old_key && !live.baselines.iter().any(|b| b.key == key) {
                let hint = self.hint.as_ref();
                let backend: &dyn GpuBackend = gpu.backend.as_ref();
                fresh.push(baseline_store::build_baseline(backend, identity, hint, unix_now()).value);
            }
        }
        if fresh.is_empty() {
            return;
        }
        if self.store_dirs.is_empty() {
            let added = baseline_store::merge_new(&live.baselines, fresh);
            live.baselines.extend(added);
        } else {
            let persisted = baseline_store::persist(&self.store_dirs, fresh);
            live.baselines = persisted.baselines;
            live.refresh_failures = persisted.failures;
        }
    }

    /// The identity of a GPU as last re-read.
    pub fn identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        let mut live = self.live();
        self.refresh(&mut live);
        live.identities.iter().find(|i| &i.id == gpu).cloned()
    }

    /// The baseline recorded for a GPU's hardware, VBIOS and current driver.
    pub fn baseline(&self, gpu: &GpuId) -> Option<Baseline> {
        let mut live = self.live();
        self.refresh(&mut live);
        let identity = live.identities.iter().find(|i| &i.id == gpu)?;
        let key = BaselineKey::from_identity(identity);
        live.baselines.iter().find(|b| b.key == key).cloned()
    }

    /// Store failures met while recording a baseline after start.
    pub fn refresh_failures(&self) -> Vec<String> {
        self.live().refresh_failures.iter().map(|e| format!("{e:?}")).collect()
    }

    /// The newest sample for a GPU.
    pub fn latest(&self, gpu: &GpuId) -> Option<TelemetrySample> {
        self.sampler.latest(gpu)
    }

    /// Samples newer than `since_ms`, oldest first, at most the newest `max`.
    pub fn history(&self, gpu: &GpuId, since_ms: Option<u64>, max: usize) -> Vec<TelemetrySample> {
        self.sampler.history(gpu, since_ms, max)
    }

    /// The newest system sample (mains and battery), if one has been taken.
    pub fn latest_system(&self) -> Option<SystemSample> {
        self.sampler.latest_system()
    }

    /// System samples newer than `since_ms`, oldest first, at most the newest
    /// `max`, with the battery-assist count over exactly those samples.
    pub fn system_history(&self, since_ms: Option<u64>, max: usize) -> SystemHistory {
        let samples = self.sampler.system_history(since_ms, max);
        let battery_assist = BatteryAssistStats::from_samples(&samples);
        SystemHistory { samples, battery_assist }
    }

    /// What the machine as a whole can do, from a fresh read-only battery
    /// query. Both ids are always present.
    ///
    /// `battery_telemetry` is `read_only` when a battery is fitted and its
    /// state can be read. `adapter_budget` is then `read_only` too, which
    /// here means detect and report only: battery assist is detected and the
    /// stored adapter rating is reported, and no limit is changed. Otherwise
    /// both are `unavailable`, with the reason "no battery" only when
    /// Windows said there is none, "battery presence unknown" when it did
    /// not say (unknown is not absent), or the read error. The set holds
    /// system-scoped ids only.
    pub fn system_capabilities(&self) -> CapabilitySet {
        let mut set = CapabilitySet::new();
        match self.system_source.read(unix_now_ms()).map(|sample| sample.battery_present) {
            Ok(Some(true)) => {
                set.set(CapabilityId::BatteryTelemetry, CapabilityState::ReadOnly);
                set.set(CapabilityId::AdapterBudget, CapabilityState::ReadOnly);
            }
            Ok(Some(false)) => set.fill_missing_system(NO_BATTERY_REASON),
            Ok(None) => set.fill_missing_system(BATTERY_UNKNOWN_REASON),
            Err(reason) => set.fill_missing_system(&reason),
        }
        set.retain_scope(CapabilityScope::System);
        set
    }

    /// The machine settings as they stand now.
    pub fn settings(&self) -> MachineSettings {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Problems met while loading the settings file at start.
    pub fn settings_failures(&self) -> &[SettingsStoreError] {
        &self.settings_failures
    }

    /// Stores (`Some`) or clears (`None`) the adapter rating and returns the
    /// settings now in force. The rating is validated first; it is then
    /// written to the settings file and only after that taken into use, so a
    /// refused or unsaved rating leaves both the file and the engine as they
    /// were. This changes the app's own settings file and nothing else. The
    /// file goes to the one settings directory or the call fails: it is
    /// never written anywhere else.
    pub fn set_adapter_rating(
        &self,
        rating_mw: Option<u32>,
    ) -> Result<MachineSettings, SetAdapterRatingError> {
        // Held across the write so two callers cannot interleave their saves.
        let mut current = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = *current;
        next.set_adapter_rating_mw(rating_mw)?;
        if let Some((dir, trust)) = &self.settings_dir {
            settings_store::save(dir, trust, &next).map_err(SetAdapterRatingError::NotSaved)?;
        }
        *current = next;
        Ok(next)
    }

    /// Receives every sample taken from now on.
    pub fn subscribe(&self) -> Receiver<SampleEvent> {
        self.sampler.subscribe()
    }

    /// The sampler settings in use.
    pub fn sampler_config(&self) -> SamplerConfig {
        self.sampler.config()
    }

    /// Stops sampling. Dropping the engine does the same.
    pub fn shutdown(&mut self) {
        self.sampler.shutdown();
    }

    /// Builds the compatibility report from fresh read-only queries.
    pub fn report(&self, app_version: &str) -> CompatibilityReport {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut report = CompatibilityReport::new(
            app_version,
            now,
            self.system.machine.clone(),
            self.system.cpu.clone(),
        );
        report.system_capabilities = self.system_capabilities();
        for gpu in &self.gpus {
            let description = gpu.backend.describe();
            report.gpus.push(self.gpu_report(gpu, &description));
            if !report.backends.contains(&description) {
                report.backends.push(description);
            }
        }
        report
    }

    fn gpu_report(&self, gpu: &EngineGpu, description: &BackendDescription) -> GpuReport {
        let id = &gpu.identity.id;
        let current = self.identity(id).unwrap_or_else(|| gpu.identity.clone());
        let mut out = GpuReport::new(current);
        out.backend = Some(description.name.clone());
        out.errors.extend(gpu.identity_errors.iter().cloned());
        if let Some(reason) = &gpu.fallback_reason {
            out.errors.push(ItemError::new("vendor_backend", reason.clone()));
        }
        let capabilities = gpu.backend.capabilities(id);
        out.capabilities = capabilities.value;
        // System-scoped ids never appear under a GPU, whatever a backend says.
        out.capabilities.retain_scope(CapabilityScope::Gpu);
        out.errors.extend(capabilities.errors);
        let limits = gpu.backend.read_limits(id);
        out.limits = limits.value;
        out.errors.extend(limits.errors);
        if let Some(baseline) = self.baseline(id) {
            out.apply_baseline(&baseline);
        }
        let found = gpu.backend.detect_modifications(id);
        out.errors.extend(found.errors);
        for modification in found.value {
            out.add_modification(modification);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::DiscoveredGpu;
    use crate::testing::{identity, Fake, FakeSystem};
    use gt_core::identity::{CpuInfo, MachineInfo};
    use gt_core::{ExternalModification, ModificationKind};
    use std::time::Duration;

    fn modification() -> ExternalModification {
        ExternalModification {
            kind: ModificationKind::RomOverridePresent,
            description: "A ROM override is installed".into(),
            evidence: "registry value present".into(),
        }
    }

    fn gpu(id: &str, fake: Fake) -> DiscoveredGpu {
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

    fn engine_with(
        gpus: Vec<DiscoveredGpu>,
        with_baselines: bool,
        source: Arc<dyn SystemSource>,
    ) -> Engine {
        let cpu = CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
        let system = SystemInfo {
            machine: MachineInfo::default(),
            cpu,
            power_source: PowerSource::Unknown,
            gpus: gpus.iter().map(|g| g.identity.clone()).collect(),
        };
        let baselines = if with_baselines {
            gpus.iter()
                .map(|g| baseline_store::build_baseline(&g.backend, &g.identity, None, 7).value)
                .collect()
        } else {
            Vec::new()
        };
        let discovery = Discovery { system, gpus, errors: Vec::new() };
        Engine::from_parts_with_system(discovery, baselines, SamplerConfig::fast(5), source)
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
        assert_eq!(engine.live().baselines.len(), 2);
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
    fn test_trust() -> Trust {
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

    fn temp_dir(name: &str) -> PathBuf {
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
        let both = |state: CapabilityState| {
            vec![(CapabilityId::BatteryTelemetry, state.clone()), (CapabilityId::AdapterBudget, state)]
        };

        let system = Arc::new(FakeSystem::on_ac_discharging());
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
}

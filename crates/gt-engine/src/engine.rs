//! The engine facade used by the service and by the CLI's direct mode.
//!
//! It owns the discovered GPUs, the baselines recorded at start and the
//! background sampler. Everything here reads; nothing writes to hardware.

use std::sync::mpsc::Receiver;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::identity::SystemInfo;
use gt_core::{
    BackendDescription, Baseline, BaselineKey, CompatibilityReport, ExternalModification,
    GpuBackend, GpuError, GpuId, GpuIdentity, GpuReport, ItemError, TelemetrySample,
};

use crate::baseline_store::{self, StoreError};
use crate::discovery::{self, Discovery, Guarded};
use crate::sampler::{GpuSource, SampleEvent, Sampler, SamplerConfig};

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

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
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
        Ok(engine)
    }

    /// Builds an engine from an existing discovery and set of baselines.
    pub fn from_parts(
        discovery: Discovery,
        baselines: Vec<Baseline>,
        config: SamplerConfig,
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
            sampler: Sampler::start(sources, config)?,
        })
    }

    /// Machine facts and the GPU list read at start.
    pub fn system(&self) -> &SystemInfo {
        &self.system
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
    use crate::testing::{identity, Fake};
    use gt_core::identity::{CpuInfo, MachineInfo, PowerSource};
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
        Engine::from_parts(discovery, baselines, SamplerConfig::fast(5)).unwrap()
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
        for _ in 0..3 {
            let event = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(event.gpu, id);
        }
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
}

//! The engine facade used by the service and by the CLI's direct mode.
//!
//! It owns the discovered GPUs, the baselines recorded at start and the
//! background sampler. Everything here reads; nothing writes to hardware.

use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::identity::SystemInfo;
use gt_core::{
    BackendDescription, Baseline, BaselineKey, CompatibilityReport, GpuBackend, GpuError, GpuId,
    GpuIdentity, GpuReport, ItemError, TelemetrySample,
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
    baselines: Vec<Baseline>,
    errors: Vec<ItemError>,
    store_failures: Vec<StoreError>,
    sampler: Sampler,
}

impl Engine {
    /// Discovers the GPUs, records baselines for new ones and starts sampling.
    pub fn start(config: SamplerConfig) -> std::io::Result<Self> {
        let discovery = discovery::discover();
        let record = baseline_store::record_at_start(&discovery.gpus);
        let mut engine = Self::from_parts(discovery, record.persisted.baselines, config)?;
        engine.errors.extend(record.errors);
        engine.store_failures = record.persisted.failures;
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
        Ok(Self {
            system: discovery.system,
            gpus,
            baselines,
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

    fn gpu(&self, gpu: &GpuId) -> Option<&EngineGpu> {
        self.gpus.iter().find(|g| &g.identity.id == gpu)
    }

    /// The baseline recorded for a GPU's hardware, VBIOS and driver.
    pub fn baseline(&self, gpu: &GpuId) -> Option<&Baseline> {
        let key = BaselineKey::from_identity(&self.gpu(gpu)?.identity);
        self.baselines.iter().find(|b| b.key == key)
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
        let mut out = GpuReport::new(gpu.identity.clone());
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
            out.apply_baseline(baseline);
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
        assert!(engine.baseline(&GpuId::new("g0")).is_some_and(Baseline::is_trusted));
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

//! Where the data comes from: the service over its pipe, or an in-process
//! engine. Both answer the same method names with the same JSON shapes, so the
//! commands never care which one they talk to.

use std::time::{Duration, Instant};

use gt_engine::{baseline_store, discovery, Engine, SamplerConfig};
use gt_ipc::Method;
use serde_json::{json, Value};

/// Everything that can go wrong in the client.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Usage(String),
    #[error("the GPUTuner service is not running (use --direct to read the hardware in-process)")]
    ServiceNotRunning,
    #[error("could not talk to the service: {0}")]
    Pipe(String),
    #[error("the service refused '{method}': {message} ({code})")]
    Service { method: String, code: String, message: String },
    #[error("could not start the in-process engine: {0}")]
    Engine(String),
    #[error("unexpected data: {0}")]
    Data(String),
}

/// One telemetry sample for one GPU, as JSON.
pub type OnSample<'a> = &'a mut dyn FnMut(&str, &Value);

/// A provider of read-only answers.
pub trait Source {
    /// Short name shown to the user: `service` or `direct`.
    fn name(&self) -> &'static str;
    /// Calls one read-only method and returns its `result` object.
    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError>;
    /// Feeds telemetry to `on_sample` for `duration`; returns the interval in ms.
    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError>;
}

/// The engine running inside this process. Never writes anything: baselines
/// are read from disk if present and otherwise built in memory only.
pub struct Direct {
    engine: Engine,
}

impl Direct {
    pub fn start() -> Result<Self, CliError> {
        let found = discovery::discover();
        let hint = baseline_store::legacy_journal_hint(&gt_platform::dirs::legacy_data_dirs());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        // Stored baselines win; the first data directory that loads is used.
        let mut baselines = baseline_store::data_dirs()
            .iter()
            .find_map(|dir| baseline_store::load(dir).ok().filter(|b| !b.is_empty()))
            .unwrap_or_default();
        let fresh = found
            .gpus
            .iter()
            .map(|g| baseline_store::build_baseline(&g.backend, &g.identity, hint.as_ref(), now).value)
            .collect();
        let added = baseline_store::merge_new(&baselines, fresh);
        baselines.extend(added);
        let config = SamplerConfig::new(gt_engine::sampler::DEFAULT_INTERVAL_MS);
        let engine = Engine::from_parts(found, baselines, config)
            .map_err(|e| CliError::Engine(e.to_string()))?;
        Ok(Self { engine })
    }

    /// Waits until every GPU has a first sample, or two intervals have passed.
    fn wait_for_first_samples(&self) {
        let limit = Duration::from_millis(self.engine.sampler_config().interval_ms() * 2 + 500);
        let start = Instant::now();
        let gpus = &self.engine.system().gpus;
        while start.elapsed() < limit && gpus.iter().any(|g| self.engine.latest(&g.id).is_none()) {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Source for Direct {
    fn name(&self) -> &'static str {
        "direct"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        let engine = &self.engine;
        let gpu_param = || -> Result<gt_core::GpuId, CliError> {
            let id = params.get("gpu").and_then(Value::as_str);
            id.map(gt_core::GpuId::new).ok_or_else(|| CliError::Data("missing 'gpu'".into()))
        };
        Ok(match method {
            Method::Hello => json!({
                "protocol_version": gt_ipc::PROTOCOL_VERSION,
                "service_version": env!("CARGO_PKG_VERSION"),
                "build": "in-process",
            }),
            Method::GetSystem => {
                // Capabilities live in the report; reuse it so both modes agree.
                let report = json!(engine.report(env!("CARGO_PKG_VERSION")));
                let gpus: Vec<Value> = report["gpus"]
                    .as_array()
                    .map(|list| list.iter().map(|g| json!({
                        "identity": g["identity"],
                        "backend": g["backend"],
                        "capabilities": g["capabilities"],
                    })).collect())
                    .unwrap_or_default();
                let system = engine.system();
                json!({
                    "machine": system.machine,
                    "cpu": system.cpu,
                    "power_source": system.power_source,
                    "gpus": gpus,
                })
            }
            Method::GetBaseline => {
                let gpu = gpu_param()?;
                json!({ "gpu": gpu, "baseline": engine.baseline(&gpu) })
            }
            Method::GetTelemetry => {
                self.wait_for_first_samples();
                let gpus: Vec<Value> = engine
                    .system()
                    .gpus
                    .iter()
                    .map(|g| json!({ "gpu": g.id, "sample": engine.latest(&g.id) }))
                    .collect();
                json!({ "gpus": gpus })
            }
            Method::GetReport => json!({ "report": engine.report(env!("CARGO_PKG_VERSION")) }),
            other => {
                return Err(CliError::Data(format!("'{}' is not used in direct mode", other.name())))
            }
        })
    }

    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError> {
        let events = self.engine.subscribe();
        let end = Instant::now() + duration;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match events.recv_timeout(left) {
                Ok(event) => on_sample(event.gpu.as_str(), &json!(event.sample)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                Err(_) => return Err(CliError::Engine("the sampler stopped".into())),
            }
        }
        Ok(self.engine.sampler_config().interval_ms())
    }
}

//! Where the data comes from: the service over its pipe, or an in-process
//! engine. Both answer the same method names with the same JSON shapes, so the
//! commands never care which one they talk to.

use std::time::{Duration, Instant};

use gt_engine::settings_store::SettingsStoreError;
use gt_engine::{Engine, SamplerConfig, StoreError};
use gt_ipc::Method;
use serde_json::{json, Value};

/// Everything that can go wrong in the client.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Usage(String),
    #[error(
        "the GPUTuner service is not running. To install it, run 'gputuner service install' \
         from an administrator terminal (use --direct to read the hardware without the service)"
    )]
    ServiceNotRunning,
    #[error("could not talk to the service: {0}")]
    Pipe(String),
    #[error(
        "the pipe {pipe} is owned by {owner} and served by {server}, which is not the GPUTuner \
         service: its pipe is owned by SYSTEM, Administrators or your own account. Nothing was \
         sent to it. 'gputuner service status' shows more (use --direct to read the hardware \
         without the service)",
        pipe = gt_ipc::PIPE_NAME
    )]
    UntrustedPipe {
        /// String SID of the pipe's owner.
        owner: String,
        /// The server process, as "process 1234" or "an unknown process".
        server: String,
    },
    #[error(
        "the GPUTuner service is still finding the hardware and did not finish within 30 s. \
         Try again shortly; 'gputuner service status' shows what the service is doing"
    )]
    ServiceStarting,
    #[error("the GPUTuner service is busy: every client slot is taken. Try again shortly")]
    ServiceBusy,
    #[error("the service refused '{method}': {message} ({code})")]
    Service { method: String, code: String, message: String },
    #[error(
        "'{0}' needs the running GPUTuner service: the settings file is written only by the \
         service, and --direct (or running without the service) only reads. To install the \
         service, run 'gputuner service install' from an administrator terminal"
    )]
    NeedsService(String),
    #[error(
        "changing the adapter rating was not permitted for this Windows account.\n\
         It may be changed by a member of this computer's Administrators group (no elevated \
         prompt is needed), by SYSTEM, or by the account the service runs as.\n\
         Any local user may read it: gputuner adapter\n\
         (the service said: {0})"
    )]
    NotPermitted(String),
    #[error(
        "The adapter rating is stored for the whole machine, and the GPUTuner service that \
         answered runs without administrator rights, so it cannot store it. Install the \
         service: run 'gputuner service install' from an administrator terminal. Reading works \
         without the service: gputuner --direct adapter"
    )]
    ServiceNotElevated,
    #[error("could not start the in-process engine: {0}")]
    Engine(String),
    #[error(
        "the data folder cannot be located: {0}. The command stops here, because machine state \
         is never read from another place"
    )]
    DataFolder(String),
    #[error("unexpected data: {0}")]
    Data(String),
}

/// The commands that change the service's settings, as the user types them.
/// Only the running service can do what they ask.
pub const SETTINGS_COMMANDS: &str = "adapter set / adapter clear";

/// One sample from a telemetry stream, as JSON.
pub enum Sampled<'a> {
    /// A sample of the GPU with this id.
    Gpu(&'a str, &'a Value),
    /// The system sample (mains and battery) of one sampling pass.
    System(&'a Value),
}

/// Receives every sample of a stream.
pub type OnSample<'a> = &'a mut dyn FnMut(Sampled<'_>);

/// A provider of answers. Only the service can change anything, and only its
/// own settings file.
pub trait Source {
    /// Short name shown to the user: `service` or `direct`.
    fn name(&self) -> &'static str;
    /// Calls one method and returns its `result` object.
    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError>;
    /// Feeds telemetry to `on_sample` for `duration`; returns the interval in ms.
    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError>;
}

/// The engine running inside this process. Never writes anything: the
/// baselines and settings the service stored are read from the data folder
/// through the trust check, and a GPU without a stored baseline gets one
/// built in memory only. There is no per-user place for either.
pub struct Direct {
    engine: Engine,
}

/// What direct mode says once on standard error about stored state it could
/// not read. `settings_need_rights` is `None` when the settings were read,
/// and otherwise whether administrator rights would cure the failure. A data
/// folder whose path cannot be worked out is not handled here: the command
/// stops then. Pure.
fn stored_state_notes(store: &[StoreError], settings_need_rights: Option<bool>) -> Vec<String> {
    const IN_MEMORY: &str = "baselines shown are built now, in memory";
    let mut notes = Vec::new();
    let baselines_need_rights = store.iter().any(StoreError::needs_administrator_rights);
    if baselines_need_rights || settings_need_rights == Some(true) {
        notes.push(format!(
            "the baselines and settings the service stored can be read only with \
             administrator rights or through the service; {IN_MEMORY}."
        ));
    }
    for failure in store.iter().filter(|failure| !failure.needs_administrator_rights()) {
        notes.push(format!("{failure}; {IN_MEMORY}."));
    }
    notes
}

impl Direct {
    /// Discovers the hardware and starts sampling in this process. Stops
    /// when the data folder's path cannot be worked out. A data folder that
    /// is not trusted, or that this account may not read, is reported once
    /// on standard error and treated as "nothing stored".
    pub fn start() -> Result<Self, CliError> {
        // Asked first, so that the command stops before any hardware is read.
        gt_platform::dirs::machine_data_dir().map_err(|e| CliError::DataFolder(e.to_string()))?;
        let config = SamplerConfig::new(gt_engine::sampler::DEFAULT_INTERVAL_MS);
        let engine =
            Engine::start_read_only(config).map_err(|e| CliError::Engine(e.to_string()))?;
        // The engine asks again; its answer is the one it worked with.
        for failure in engine.store_failures() {
            if let StoreError::Unresolved(reason) = failure {
                return Err(CliError::DataFolder(reason.to_string()));
            }
        }
        let settings_need_rights =
            engine.settings_failures().first().map(SettingsStoreError::needs_administrator_rights);
        for note in stored_state_notes(engine.store_failures(), settings_need_rights) {
            eprintln!("gputuner: {note}");
        }
        Ok(Self { engine })
    }

    /// Waits until every GPU and the system have a first sample, or two
    /// intervals have passed.
    fn wait_for_first_samples(&self) {
        let limit = Duration::from_millis(self.engine.sampler_config().interval_ms() * 2 + 500);
        let start = Instant::now();
        let gpus = &self.engine.system().gpus;
        let missing = || {
            self.engine.latest_system().is_none()
                || gpus.iter().any(|g| self.engine.latest(&g.id).is_none())
        };
        while start.elapsed() < limit && missing() {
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
                    "power_source": engine.power_source_now(),
                    "gpus": gpus,
                    "system_capabilities": report["system_capabilities"],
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
                json!({ "gpus": gpus, "system": engine.latest_system() })
            }
            Method::GetReport => json!({ "report": engine.report(env!("CARGO_PKG_VERSION")) }),
            // The engine read the machine settings through the trust check
            // when it started, and changed nothing. What it could not read
            // is an error here, never empty settings.
            Method::GetSettings => match engine.settings_failures().first() {
                None => json!({ "settings": engine.settings() }),
                Some(failure) if failure.needs_administrator_rights() => {
                    return Err(CliError::Data(
                        "the stored settings can be read only with administrator rights or \
                         through the service"
                            .into(),
                    ))
                }
                Some(failure) => return Err(CliError::Data(failure.to_string())),
            },
            Method::SetAdapterRating => {
                return Err(CliError::NeedsService(SETTINGS_COMMANDS.to_owned()))
            }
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
                Ok(gt_engine::SampleEvent::Gpu { gpu, sample }) => {
                    on_sample(Sampled::Gpu(gpu.as_str(), &json!(sample)));
                }
                Ok(gt_engine::SampleEvent::System { sample }) => {
                    on_sample(Sampled::System(&json!(sample)));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                Err(_) => return Err(CliError::Engine("the sampler stopped".into())),
            }
        }
        Ok(self.engine.sampler_config().interval_ms())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gt_platform::secure_dir::SecureDirError;

    use super::*;

    fn denied() -> std::io::Error {
        std::io::Error::from(std::io::ErrorKind::PermissionDenied)
    }

    #[test]
    fn unreadable_stored_state_is_worded_as_needing_rights_and_said_once() {
        let path = PathBuf::from(r"C:\ProgramData\GPUTuner2\baselines.json");
        let store = [StoreError::Io { path, source: SecureDirError::Open(denied()) }];
        let notes = stored_state_notes(&store, Some(true));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("only with administrator rights"), "{notes:?}");
        assert!(notes[0].contains("built now, in memory"), "{notes:?}");
        assert!(!notes[0].contains("trusted"), "{notes:?}");
        // Settings alone being unreadable says the same.
        assert_eq!(stored_state_notes(&[], Some(true)), notes);
    }

    #[test]
    fn an_untrusted_data_folder_is_reported_with_its_reason_and_never_as_repairable() {
        let path = PathBuf::from(r"C:\ProgramData\GPUTuner2");
        let source = SecureDirError::Owner { sid: "S-1-5-21-1-2-3-1001".to_owned() };
        let notes = stored_state_notes(&[StoreError::Untrusted { path, source }], Some(false));
        assert_eq!(notes.len(), 1, "{notes:?}");
        for part in ["is not trusted", "S-1-5-21-1-2-3-1001", "gputuner service install", "in memory"]
        {
            assert!(notes[0].contains(part), "{part:?} missing from {notes:?}");
        }
        assert!(!notes[0].to_lowercase().contains("repair"), "{notes:?}");
    }

    #[test]
    fn nothing_is_said_when_everything_could_be_read_or_nothing_is_stored() {
        assert!(stored_state_notes(&[], None).is_empty());
        assert!(stored_state_notes(&[], Some(false)).is_empty());
    }

    #[test]
    fn the_messages_about_a_missing_service_point_to_service_install() {
        for text in [
            CliError::ServiceNotRunning.to_string(),
            CliError::ServiceNotElevated.to_string(),
            CliError::NeedsService("adapter set".into()).to_string(),
        ] {
            assert!(text.contains("gputuner service install"), "{text}");
            assert!(text.contains("administrator terminal"), "{text}");
            assert!(text.contains("--direct"), "{text}");
            assert!(!text.contains("  "), "{text}");
        }
    }
}

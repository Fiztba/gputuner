//! Where the data comes from: the service over its pipe, or an in-process
//! engine. Both answer the same method names with the same JSON shapes, so the
//! commands never care which one they talk to.

use std::path::Path;
use std::time::{Duration, Instant};

use gt_engine::settings_store::SettingsStoreError;
use gt_engine::{Engine, SamplerConfig, StoreError};
use gt_ipc::Method;
use gt_platform::secure_dir::Trust;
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
    /// `tune set` or `tune revert` (the field says which) without the
    /// service: nothing but the service changes hardware.
    #[error(
        "'{0}' needs the installed GPUTuner service: a GPU's settings are changed only by the \
         service, which writes its journal first and watches what is applied, and --direct (or \
         running without the service) only reads. To install the service, run 'gputuner service \
         install' from an administrator terminal. The controls can be seen without it: gputuner \
         --direct tune"
    )]
    TuningNeedsService(&'static str),
    /// The service refused a change with a sentence that says it all:
    /// `out_of_range`, `not_available`, `readback_mismatch`, `gpu_mismatch`.
    #[error("{0}")]
    Refused(String),
    /// The service answered `access_denied` to `apply` or `revert`: this
    /// account does not hold `tune`. The field is the service's sentence.
    #[error(
        "changing a GPU's settings was not permitted for this Windows account.\n\
         Tuning is open to a member of this computer's Administrators group (no elevated prompt \
         is needed), to SYSTEM, and to the account the service runs as.\n\
         Any local user may look at the controls: gputuner tune\n\
         (the service said: {0})"
    )]
    TuneNotPermitted(String),
    /// The service answered `unknown_method` to a method this program knows.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot tune. To replace it with this version, run 'gputuner service \
         install' again from an administrator terminal. Until then the controls can be seen \
         without the service: gputuner --direct tune"
    )]
    ServiceTooOld { method: String },
    /// The service answered `service_not_elevated` to `apply` or `revert`:
    /// it cannot use its data folder, so it has no journal to write first.
    #[error(
        "The GPUTuner service that answered runs without administrator rights, so it cannot use \
         the journal that every change is written to first, and nothing was changed. Install the \
         service: run 'gputuner service install' from an administrator terminal. The controls \
         can be seen without it: gputuner --direct tune"
    )]
    TuningServiceNotElevated,
    /// Any other failure of `apply` or `revert`. What the hardware holds
    /// afterwards is for the tuning state and its newest incident to say.
    #[error(
        "the service could not complete the change: {message} ({code}). 'gputuner tune' shows \
         what is applied now and the newest incident"
    )]
    ChangeFailed { code: String, message: String },
    /// A command was not told which GPU it is about, or was told one that is
    /// not there. Wrong usage; the message lists the ids.
    #[error("{0}")]
    WhichGpu(String),
    /// `tune set` or `tune revert` on a machine where no GPU was found.
    #[error(
        "no GPU was found on this machine, so there is nothing to tune ('gputuner status' shows \
         what was found)"
    )]
    NoGpu,
    /// What is applied could not be read (direct mode only: the service
    /// always knows). Never reported as "nothing applied".
    #[error("what is applied is not known: {0}")]
    StateUnknown(String),
    /// A `profile` command that changes something (the field says which)
    /// without the service: profiles are changed only by the service.
    #[error(
        "'{0}' needs the installed GPUTuner service: profiles are stored and changed only by the \
         service, and --direct (or running without the service) only reads. To install the \
         service, run 'gputuner service install' from an administrator terminal. The stored \
         profiles can be listed with: gputuner profile"
    )]
    ProfilesNeedService(&'static str),
    /// The service answered `access_denied` to `put_profile` or
    /// `delete_profile`. The field is the service's sentence.
    #[error(
        "changing the stored profiles was not permitted for this Windows account.\n\
         Profiles may be changed by a member of this computer's Administrators group (no \
         elevated prompt is needed), by SYSTEM, and by the account the service runs as.\n\
         Any local user may list them: gputuner profile\n\
         (the service said: {0})"
    )]
    ProfilesNotPermitted(String),
    /// The service answered `unknown_method` to a profile method: it was
    /// built before profiles existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and has no profiles. To replace it with this version, run 'gputuner \
         service install' again from an administrator terminal"
    )]
    ProfilesServiceTooOld { method: String },
    /// The service answered `unknown_method` to `get_power_policies`: it
    /// was built before `gputuner policies` existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot show the power policies. To replace it with this version, \
         run 'gputuner service install' again from an administrator terminal. Until then they \
         can be read without the service: gputuner --direct policies"
    )]
    PoliciesServiceTooOld { method: String },
    /// The service answered `service_not_elevated` to a profile change: it
    /// cannot write its data folder, where the profiles are kept.
    #[error(
        "The GPUTuner service that answered runs without administrator rights, so it cannot \
         store profiles, and nothing was changed. Install the service: run 'gputuner service \
         install' from an administrator terminal"
    )]
    ProfilesServiceNotElevated,
    /// Any other failure of `put_profile` or `delete_profile`.
    #[error(
        "the service could not complete the change: {message} ({code}). 'gputuner profile' shows \
         the stored profiles"
    )]
    ProfileChangeFailed { code: String, message: String },
    /// No stored profile has the name that was typed. The field says what
    /// was looked through and what is there.
    #[error("{0}")]
    NoSuchProfile(String),
    /// The stored profiles could not be read (direct mode only: the
    /// service always knows). Never reported as "no profiles".
    #[error("the stored profiles are not known: {0}")]
    ProfilesUnknown(String),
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

/// Why direct mode cannot list the profiles without administrator rights.
pub const PROFILES_NEED_RIGHTS: &str = "the profiles the service stored can be read only with \
                                        administrator rights or through the service";

/// The name of the in-process engine as a source: what [`Source::name`]
/// answers in direct mode.
pub const DIRECT: &str = "direct";

/// One sample from a telemetry stream, as JSON.
pub enum Sampled<'a> {
    /// A sample of the GPU with this id.
    Gpu(&'a str, &'a Value),
    /// The system sample (mains and battery) of one sampling pass.
    System(&'a Value),
}

/// Receives every sample of a stream.
pub type OnSample<'a> = &'a mut dyn FnMut(Sampled<'_>);

/// A provider of answers. Only the service can change anything: its own
/// settings file, and (`apply`, `revert`) a GPU's settings within the
/// machine's own limits.
pub trait Source {
    /// Short name shown to the user: `service` or `direct`.
    fn name(&self) -> &'static str;
    /// Calls one method and returns its `result` object.
    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError>;
    /// Feeds telemetry to `on_sample` for `duration`; returns the interval in ms.
    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError>;
}

/// The engine running inside this process. Never writes anything, to the
/// data folder or to hardware: the baselines, the settings and the tuning
/// journal the service stored are read from the data folder through the
/// trust check, and a GPU without a stored baseline gets one built in memory
/// only. There is no per-user place for any of them.
pub struct Direct {
    engine: Engine,
    /// Why this process does not know what is applied, when it does not.
    state_unknown: Option<String>,
}

/// Why this process does not know what is applied, when it does not: the
/// tuning journal in the data folder `dir` is there and could not be read.
/// `None` when it was read, and when there is no folder or no journal (then
/// nothing is applied from there).
///
/// The engine reads the same file when it starts and answers "nothing
/// applied" when it cannot, so direct mode looks for itself, with the
/// engine's own read-only, trust-checked loader. Nothing is created.
fn unread_journal(dir: Option<&Path>, trust: &Trust) -> Option<String> {
    match gt_engine::tuning::store::load_journal(dir?, trust) {
        Ok(_) => None,
        Err(error) if error.needs_administrator_rights() => Some(
            "what the service has applied can be read only with administrator rights or \
             through the service"
                .to_owned(),
        ),
        Err(error) => Some(error.to_string()),
    }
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
        Ok(Self::over(engine, &Trust::machine()))
    }

    /// Wraps an engine that only reads. `trust` is the rule its data folder
    /// is judged by: the machine's, except in tests.
    pub(crate) fn over(engine: Engine, trust: &Trust) -> Self {
        let state_unknown = unread_journal(engine.store_dir(), trust);
        Self { engine, state_unknown }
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
        DIRECT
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
            // A fresh read of the hardware. This engine cannot apply
            // anything, so every control comes back read-only at most, with
            // that as its note.
            Method::GetControls => {
                let gpu = gpu_param()?;
                let controls = engine.controls(&gpu).map_err(|e| CliError::Data(e.to_string()))?;
                json!({ "gpu": gpu, "controls": controls })
            }
            // A fresh read of what decides the GPU's power limit. Only reads.
            Method::GetPowerPolicies => {
                let gpu = gpu_param()?;
                let read = engine.power(&gpu).ok_or_else(|| {
                    CliError::Data(format!("the engine knows no GPU with the id '{gpu}'"))
                })?;
                json!(gt_ipc::methods::GetPowerPoliciesResult {
                    gpu,
                    power: read.value,
                    errors: read.errors,
                })
            }
            // What the journal said when the engine started. A journal that
            // could not be read is an error here, never "nothing applied".
            Method::GetTuningState => {
                if let Some(reason) = &self.state_unknown {
                    return Err(CliError::StateUnknown(reason.clone()));
                }
                json!({ "state": engine.tuning_state(&gpu_param()?) })
            }
            // What the engine read from the profiles file when it started.
            // A file it could not read is an error here, never "no
            // profiles".
            Method::ListProfiles => match engine.profiles_unreadable() {
                None => json!({ "profiles": engine.profiles() }),
                Some(unreadable) if unreadable.needs_administrator_rights => {
                    return Err(CliError::ProfilesUnknown(PROFILES_NEED_RIGHTS.to_owned()))
                }
                Some(unreadable) => return Err(CliError::ProfilesUnknown(unreadable.reason)),
            },
            // Hardware and profiles are changed by the service and by
            // nothing else. The engine is not even asked.
            Method::Apply if params.get("profile").is_some() => {
                return Err(CliError::ProfilesNeedService("profile apply"))
            }
            Method::Apply => return Err(CliError::TuningNeedsService("tune set")),
            Method::Revert => return Err(CliError::TuningNeedsService("tune revert")),
            Method::Keep => return Err(CliError::ProfilesNeedService("profile keep")),
            Method::PutProfile => return Err(CliError::ProfilesNeedService("profile save")),
            Method::DeleteProfile => return Err(CliError::ProfilesNeedService("profile delete")),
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
mod tests;

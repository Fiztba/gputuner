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

mod ceiling;
mod error;

pub use error::CliError;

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
    /// Calls one method once, as [`Source::call`] does, but without waiting
    /// while the service answers `starting`: that answer comes back as the
    /// service's refusal with the code `starting`. For a caller that keeps
    /// its own clock, such as the wait for a reload of the graphics driver.
    fn call_once(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        self.call(method, params)
    }
    /// Feeds telemetry to `on_sample` for `duration`; returns the interval in ms.
    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError>;
    /// Hands the firmware image `image` over for the GPU `gpu` and returns
    /// the override's state afterwards, as `get_override` carries it. The
    /// service gets it in pieces (`put_firmware_image`); the in-process
    /// engine takes it whole and stores nothing.
    fn put_firmware_image(&mut self, gpu: &str, image: &[u8]) -> Result<Value, CliError> {
        crate::ceiling::image::send_in_pieces(self, gpu, image)
    }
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
            Method::GetOverride => self.override_state(&gpu_param()?)?,
            // A plan only reads; the engine makes it from what it holds.
            Method::PlanOverride => self.plan(&gpu_param()?, &params["request"])?,
            // This engine takes an image whole, through `put_firmware_image`
            // below, and never in pieces.
            // Only the service writes or removes an override.
            Method::ApplyOverride => {
                return Err(CliError::OverrideNeedsService { command: "override apply" })
            }
            Method::RemoveOverride => {
                return Err(CliError::OverrideNeedsService { command: "override remove" })
            }
            Method::KeepOverride => {
                return Err(CliError::OverrideNeedsService { command: "override keep" })
            }
            Method::RemoveForeignOverride => {
                return Err(CliError::OverrideNeedsService { command: "override remove-foreign" })
            }
            // The machine settings are stored by the service alone.
            Method::SetAllowUnvalidatedOverrides => {
                return Err(CliError::OverrideNeedsService {
                    command: "override allow-unvalidated",
                })
            }
            // The cap as this engine sees it: it reads the power plan and,
            // having no data folder it writes, answers `unavailable`.
            Method::GetCpuCap => json!({ "state": engine.cpu_cap_state() }),
            // The cap on the processor's frequency is set and put back by
            // the service alone. The engine is not even asked.
            Method::SetCpuCap => return Err(CliError::CpuCapNeedsService(crate::cpu_cap::SET)),
            Method::ClearCpuCap => {
                return Err(CliError::CpuCapNeedsService(crate::cpu_cap::CLEAR))
            }
            // The budget's numbers as this engine has them: it runs no
            // calibration and stores nothing. The adapter rating in them
            // comes from the machine settings, and the numbers' file lies
            // beside them in the data folder: where the settings could not
            // be read, that is an error here, never "not stored".
            Method::GetBudget => match engine.settings_failures().first() {
                None => json!({ "state": engine.budget_state() }),
                Some(failure) if failure.needs_administrator_rights() => {
                    return Err(CliError::Data(
                        "the budget's numbers the service stored can be read only with \
                         administrator rights or through the service"
                            .into(),
                    ))
                }
                Some(failure) => return Err(CliError::Data(failure.to_string())),
            },
            // Calibrations are run, and the numbers stored, by the service
            // alone. The engine is not even asked.
            Method::StartCalibration => {
                let step = match params["step"].as_str() {
                    Some("cpu_minimum") => crate::budget::CALIBRATE_CPU,
                    _ => crate::budget::CALIBRATE_RESERVE,
                };
                return Err(CliError::BudgetNeedsService(step));
            }
            Method::CancelCalibration => {
                return Err(CliError::BudgetNeedsService(crate::budget::CANCEL))
            }
            Method::SetSystemReserve => {
                return Err(CliError::BudgetNeedsService(crate::budget::RESERVE))
            }
            // The budget is switched on and off, and its total draw limit
            // stored, by the service alone.
            Method::SetBudgetEnabled => {
                let typed = if params["enabled"] == json!(true) {
                    crate::budget::ON
                } else {
                    crate::budget::OFF
                };
                return Err(CliError::BudgetNeedsService(typed));
            }
            Method::SetTotalDrawLimit => {
                return Err(CliError::BudgetNeedsService(crate::budget::LIMIT))
            }
            // The learned limit is forgotten by the service alone: this
            // engine stores nothing, and has no operation of its own for it.
            Method::ForgetLearnedLimit => {
                return Err(CliError::BudgetNeedsService(crate::budget::FORGET))
            }
            Method::PutFirmwareImage => {
                return Err(CliError::Data(
                    "direct mode takes a firmware image whole, not in pieces".into(),
                ))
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

    fn put_firmware_image(&mut self, gpu: &str, image: &[u8]) -> Result<Value, CliError> {
        self.take_image(gpu, image)
    }
}

#[cfg(test)]
mod tests;

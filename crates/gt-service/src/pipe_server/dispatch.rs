//! What each method answers.
//!
//! `hello` needs no engine. Every other method is answered from the engine
//! in the slot, and with `starting` while there is none yet. The engine is
//! looked up for each request: after a better discovery replaced it, every
//! session is told to leave, so no session keeps talking to a retired one.
//!
//! The four tuning methods are answered in `tuning`, the profile methods in
//! `profiles`, `get_power_policies` in `power`, and `get_override`,
//! `plan_override`, `put_firmware_image`, `read_firmware_image`, `apply_override`,
//! `remove_override`, `keep_override` and `remove_foreign_override` in
//! `ceiling`, and `get_cpu_cap`,
//! `set_cpu_cap` and `clear_cpu_cap` in `cpu_cap`, and `get_budget`,
//! `start_calibration`, `cancel_calibration`, `set_system_reserve`,
//! `set_budget_enabled` and `set_total_draw_limit` in `budget`, and
//! `get_test`, `start_test`, `report_test`, `end_test` and `cancel_test` in
//! `validation`, the auto-tuner's search in `search`.

use gt_core::BatteryAssistStats;
use gt_engine::{Engine, SetAdapterRatingError};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method, MethodSpec};
use serde_json::Value;

use super::budget::get_budget;
use super::ceiling::{get_override, plan_override};
use super::cpu_cap::get_cpu_cap;
use super::history::{fit_history, history_cap, system_history_cap};
use super::power::get_power_policies;
use super::profiles::list_profiles;
use super::session::{Failure, Session};
use super::search::get_search;
use super::validation::get_test;
use super::STARTING_MESSAGE;
use crate::access;
use crate::log::Throttle;

/// Decodes the params of method `S`; a missing `params` means no arguments.
pub(super) fn parse<S: MethodSpec>(params: Value) -> Result<S::Params, Failure> {
    let params = if params.is_null() { Value::Object(Default::default()) } else { params };
    serde_json::from_value(params).map_err(|e| (ErrorCode::InvalidParams, e.to_string()))
}

/// Encodes the result of method `S`.
pub fn reply<S: MethodSpec>(result: S::Result) -> Result<Value, Failure> {
    serde_json::to_value(result).map_err(|e| (ErrorCode::Internal, e.to_string()))
}

/// The answer while hardware discovery has not finished.
pub(super) fn starting() -> Failure {
    (ErrorCode::Starting, STARTING_MESSAGE.to_owned())
}

fn known_gpu(engine: &Engine, gpu: &gt_core::GpuId) -> Result<(), Failure> {
    match engine.system().gpu(gpu) {
        Some(_) => Ok(()),
        None => Err((ErrorCode::NotFound, format!("no GPU with id `{}`", gpu.as_str()))),
    }
}

fn interval_ms(engine: &Engine) -> u32 {
    u32::try_from(engine.sampler_config().interval_ms()).unwrap_or(u32::MAX)
}

impl Session {
    /// Answers `get_frames`: a program of the client's own Windows session,
    /// and no other, whoever asks.
    fn get_frames(&self, params: Value) -> Result<Value, Failure> {
        let p = parse::<m::GetFrames>(params)?;
        let session = gt_platform::process::session_of(p.pid);
        if session.is_none() || session != self.pipe.client_session() {
            let message = format!("no program with the process id {} runs in your session", p.pid);
            return Err((ErrorCode::NotFound, message));
        }
        let asked = self.ctx.frames.ask(self.number, p.pid, p.series, p.after);
        let (new, lost) = asked.map_err(|why| (ErrorCode::NotAvailable, why))?;
        let (series, next, frames_us) = (new.series, new.next, new.frames_us);
        reply::<m::GetFrames>(m::GetFramesResult { series, next, frames_us, lost })
    }
}

fn hello(params: Value) -> Result<Value, Failure> {
    let p = parse::<m::Hello>(params)?;
    if p.protocol_version != gt_ipc::PROTOCOL_VERSION {
        let message = format!(
            "client speaks protocol {}, this service speaks {}",
            p.protocol_version,
            gt_ipc::PROTOCOL_VERSION
        );
        return Err((ErrorCode::UnsupportedProtocol, message));
    }
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    reply::<m::Hello>(m::HelloResult {
        protocol_version: gt_ipc::PROTOCOL_VERSION,
        service_version: env!("CARGO_PKG_VERSION").to_owned(),
        build: Some(build.to_owned()),
    })
}

/// Turns the outcome of a change to the adapter rating into the answer.
fn rating_answer(
    outcome: Result<gt_core::MachineSettings, SetAdapterRatingError>,
) -> Result<Value, Failure> {
    match outcome {
        Ok(settings) => reply::<m::SetAdapterRating>(m::SetAdapterRatingResult { settings }),
        // Out of the accepted input range: nothing was changed.
        Err(error @ SetAdapterRatingError::Refused(_)) => {
            Err((ErrorCode::InvalidParams, error.to_string()))
        }
        // Not saved, so not taken into use either. The technical cause goes
        // to the service log; a service that merely lacks administrator
        // rights says that and nothing more.
        Err(SetAdapterRatingError::NotSaved(cause)) => {
            // A client that may configure can ask as often as it likes.
            static NOT_SAVED: Throttle = Throttle::new();
            let service = access::service_token_facts();
            let blocked = access::save_blocked_by_rights(&cause, service.as_ref());
            NOT_SAVED.line(|| match blocked {
                Some(blocked) => format!(
                    "set_adapter_rating: not saved: {cause}; the client was told: {blocked}"
                ),
                None => format!("set_adapter_rating: not saved: {cause}"),
            });
            match blocked {
                Some(blocked) => Err((ErrorCode::ServiceNotElevated, blocked.to_string())),
                None => {
                    Err((ErrorCode::Internal, SetAdapterRatingError::NotSaved(cause).to_string()))
                }
            }
        }
    }
}

impl Session {
    /// Answers one request whose method the client may call.
    pub(super) fn dispatch(&mut self, method: Method, params: Value) -> Result<Value, Failure> {
        match method {
            // Never answers `starting`: it is how a client finds out that
            // the service is there at all.
            Method::Hello => hello(params),
            // Reached only by a client found to hold `configure`. Writes the
            // service's own settings file and nothing else, on the engine in
            // use, while that engine cannot be replaced.
            Method::SetAdapterRating => {
                if self.engine().is_none() {
                    return Err(starting());
                }
                let p = parse::<m::SetAdapterRating>(params)?;
                let outcome = self.change_settings(|engine| engine.store_adapter_rating(p.rating_mw));
                // A new rating forgets the drain guard's learned limit: the
                // engine says so, and the log keeps it.
                let outcome = outcome.ok_or_else(starting)?.map(|(settings, lines)| {
                    for line in &lines {
                        crate::log::line(line);
                    }
                    settings
                });
                rating_answer(outcome)
            }
            // Reached only by a client found to hold `tune`. The first two
            // write to hardware, through the engine in use and nowhere else;
            // the other three change the profiles the service stores.
            Method::Apply
            | Method::Revert
            | Method::PutProfile
            | Method::DeleteProfile
            | Method::Keep => self.tuning_write(method, params),
            // Reached only by a client found to hold `override`. Changes
            // nothing but, with the last piece of an image, the app's own
            // copy of the file.
            Method::PutFirmwareImage => self.put_firmware_image(params),
            // Reached only by a client found to hold `override`. Reads the
            // GPU's firmware image from the driver, which sets nothing
            // there, and keeps the app's own copy of it; nothing else.
            Method::ReadFirmwareImage => self.read_firmware_image(params),
            // Reached only by a client found to hold `override`. **Write
            // the registry**: the GPU's driver key, through the engine in
            // use and nowhere else, override journal first.
            Method::ApplyOverride | Method::RemoveOverride => self.override_write(method, params),
            // Reached only by a client found to hold `override`. **Writes
            // the registry**: deletes the values in the GPU's driver key
            // that this app did not write, once they are saved to a file in
            // the data folder, through the engine in use and nowhere else.
            Method::RemoveForeignOverride => self.override_write(method, params),
            // Reached only by a client found to hold `override`. Writes the
            // override journal and nothing else.
            Method::KeepOverride => self.override_write(method, params),
            // Reached only by a client found to hold `override`. **Restarts
            // the GPU's display adapter**, through the watch's seam, once
            // the engine has recorded the reload and closed.
            Method::ReloadDriver => self.reload_driver(params),
            // Reached only by a client found to hold `tune`. **Write the
            // power plan**: the mains cap on the processor's frequency,
            // through the engine in use and nowhere else, journal first.
            Method::SetCpuCap | Method::ClearCpuCap => self.cpu_cap_write(method, params),
            // Reached only by a client found to hold `configure`. The first
            // two **keep every core busy** (a start ends a hold of the
            // guard's, which **writes the power plan**), through the engine
            // in use and the gate for changes; `set_budget_enabled` passes the same gate
            // (switching off **writes the power plan**); the others write
            // the service's own numbers' file and nothing else.
            Method::StartCalibration
            | Method::CancelCalibration
            | Method::SetSystemReserve
            | Method::SetBudgetEnabled
            | Method::SetTotalDrawLimit => self.budget_write(method, params),
            // Reached only by a client found to hold `tune`. They write the
            // record of tests; two **write to hardware**: `end_test` of a test
            // that failed puts back what is applied, and `switch_test` switches
            // it off and on for a comparison.
            Method::StartTest
            | Method::ReportTest
            | Method::SwitchTest
            | Method::EndTest
            | Method::CancelTest => self.test_write(method, params),
            // Reached only by a client found to hold `tune`. A step **writes
            // to hardware** the values it tries; the end of a search applies
            // what was found, or what was applied before.
            Method::StartSearch
            | Method::NextSearchStep
            | Method::CancelSearch
            | Method::DiscardSearch => self.search_write(method, params),
            _ => {
                let engine = self.engine().ok_or_else(starting)?;
                self.read(&engine, method, params)
            }
        }
    }

    /// Answers a method that only reads, from `engine`.
    fn read(&mut self, engine: &Engine, method: Method, params: Value) -> Result<Value, Failure> {
        match method {
            Method::GetSystem => {
                parse::<m::GetSystem>(params)?;
                let system = engine.system();
                // Backend names and capabilities come from the overview,
                // which asks each backend with read-only queries.
                let report = engine.overview(env!("CARGO_PKG_VERSION"));
                let gpus = report
                    .gpus
                    .into_iter()
                    .map(|g| m::SystemGpu {
                        identity: g.identity,
                        backend: g.backend,
                        capabilities: g.capabilities,
                    })
                    .collect();
                reply::<m::GetSystem>(m::GetSystemResult {
                    machine: system.machine.clone(),
                    cpu: system.cpu.clone(),
                    // From the newest system sample: the value read at start
                    // goes stale when the adapter is unplugged.
                    power_source: engine.power_source_now(),
                    gpus,
                    system_capabilities: report.system_capabilities,
                })
            }
            Method::GetBaseline => {
                let p = parse::<m::GetBaseline>(params)?;
                known_gpu(engine, &p.gpu)?;
                let baseline = engine.baseline(&p.gpu);
                reply::<m::GetBaseline>(m::GetBaselineResult { gpu: p.gpu, baseline })
            }
            Method::GetTelemetry => {
                let p = parse::<m::GetTelemetry>(params)?;
                let ids: Vec<gt_core::GpuId> = match p.gpu {
                    Some(gpu) => {
                        known_gpu(engine, &gpu)?;
                        vec![gpu]
                    }
                    None => engine.system().gpus.iter().map(|g| g.id.clone()).collect(),
                };
                let gpus = ids
                    .into_iter()
                    .map(|gpu| m::GpuTelemetry { sample: engine.latest(&gpu), gpu })
                    .collect();
                // `null` before the first sampling pass, never a made-up sample.
                let system = engine.latest_system();
                reply::<m::GetTelemetry>(m::GetTelemetryResult { gpus, system })
            }
            Method::GetHistory => {
                let p = parse::<m::GetHistory>(params)?;
                known_gpu(engine, &p.gpu)?;
                let max = history_cap(p.max_samples);
                // Ask for one extra sample to learn whether more exist.
                let mut samples = engine.history(&p.gpu, p.since_ms, max + 1);
                let truncated = samples.len() > max;
                if truncated {
                    // Keep the newest `max`; samples arrive oldest first.
                    samples.drain(..samples.len() - max);
                }
                reply::<m::GetHistory>(fit_history(m::GetHistoryResult {
                    gpu: p.gpu,
                    interval_ms: interval_ms(engine),
                    samples,
                    truncated,
                }))
            }
            Method::GetTrend => {
                let p = parse::<m::GetTrend>(params)?;
                known_gpu(engine, &p.gpu)?;
                let (points, until_ms) = engine.trends().points(&p.gpu, p.span, p.since_ms);
                reply::<m::GetTrend>(m::GetTrendResult::of(p.gpu, p.span, &points, until_ms))
            }
            Method::Subscribe => {
                let p = parse::<m::Subscribe>(params)?;
                for gpu in p.gpus.iter().flatten() {
                    known_gpu(engine, gpu)?;
                }
                self.start_stream(engine, p.gpus)?;
                reply::<m::Subscribe>(m::SubscribeResult {
                    event: gt_ipc::TELEMETRY_EVENT.to_owned(),
                    interval_ms: interval_ms(engine),
                })
            }
            Method::Unsubscribe => {
                parse::<m::Unsubscribe>(params)?;
                let was_subscribed = self.end_stream();
                reply::<m::Unsubscribe>(m::UnsubscribeResult { was_subscribed })
            }
            Method::GetReport => {
                parse::<m::GetReport>(params)?;
                let report = engine.report(env!("CARGO_PKG_VERSION"));
                reply::<m::GetReport>(m::GetReportResult { report })
            }
            Method::GetSystemHistory => {
                let p = parse::<m::GetSystemHistory>(params)?;
                let max = system_history_cap(p.max_samples);
                // Ask for one extra sample to learn whether more exist.
                let mut samples = engine.system_history(p.since_ms, max + 1).samples;
                let truncated = samples.len() > max;
                if truncated {
                    // Keep the newest `max`; samples arrive oldest first.
                    samples.drain(..samples.len() - max);
                }
                reply::<m::GetSystemHistory>(fit_history(m::GetSystemHistoryResult {
                    interval_ms: interval_ms(engine),
                    // Counted over exactly the samples that are returned.
                    battery_assist: BatteryAssistStats::from_samples(&samples),
                    samples,
                    truncated,
                }))
            }
            Method::GetSettings => {
                parse::<m::GetSettings>(params)?;
                reply::<m::GetSettings>(m::GetSettingsResult { settings: engine.settings() })
            }
            Method::GetControls | Method::GetTuningState => {
                self.tuning_read(engine, method, params)
            }
            Method::ListProfiles => list_profiles(engine, params),
            // A fresh read of the hardware, on this session's thread.
            Method::GetPowerPolicies => get_power_policies(engine, params),
            // A fresh read of the hardware and the app's image, on this
            // session's thread.
            Method::GetOverride => get_override(engine, params),
            // Works out what a request would write, from a fresh read on
            // this session's thread. Writes nothing.
            Method::PlanOverride => plan_override(engine, params),
            // A fresh read of the power plan, on this session's thread.
            Method::GetCpuCap => get_cpu_cap(engine, params),
            // From memory, on or off.
            Method::GetBudget => get_budget(engine, params),
            // From memory.
            Method::GetTest => get_test(engine, params),
            // From memory.
            Method::GetSearch => get_search(engine, params),
            // From the trace of presents, which runs while it is asked for.
            Method::GetFrames => self.get_frames(params),
            // Answered by `dispatch` before an engine is looked up.
            Method::Hello
            | Method::SetAdapterRating
            | Method::Apply
            | Method::Revert
            | Method::PutProfile
            | Method::DeleteProfile
            | Method::Keep
            | Method::PutFirmwareImage
            | Method::ReadFirmwareImage
            | Method::ApplyOverride
            | Method::RemoveOverride
            | Method::KeepOverride
            | Method::RemoveForeignOverride
            | Method::ReloadDriver
            | Method::SetCpuCap
            | Method::ClearCpuCap
            | Method::StartCalibration
            | Method::CancelCalibration
            | Method::SetSystemReserve
            | Method::SetBudgetEnabled
            | Method::SetTotalDrawLimit
            | Method::StartTest
            | Method::ReportTest
            | Method::SwitchTest
            | Method::EndTest
            | Method::CancelTest
            | Method::StartSearch
            | Method::NextSearchStep
            | Method::CancelSearch
            | Method::DiscardSearch => {
                Err((ErrorCode::Internal, "this method is answered elsewhere".to_owned()))
            }
        }
    }
}

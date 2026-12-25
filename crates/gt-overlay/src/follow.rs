//! Follows one program: asks the service, a few times a second, for its
//! frame times, and now and then for the GPU's readings and what is
//! applied. The asking is behind [`Ask`], so that the tests stand in for the
//! service.

use std::time::{Duration, Instant};

use gt_core::frames::FrameTimes;
use gt_core::{GpuId, IncidentKind, TuningStatus};
use gt_ipc::methods::{
    GetFramesParams, GetFramesResult, GetTelemetryResult, GetTuningStateParams,
    GetTuningStateResult, ListProfilesResult,
};
use gt_ipc::{ErrorCode, Method};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::view::{Layout, Readings};

/// How often the readings change: the service samples once a second.
const SAMPLES_EVERY: Duration = Duration::from_secs(1);
/// How often it is asked what is applied.
const STATE_EVERY: Duration = Duration::from_secs(2);
/// How long the profiles' names are taken as they were.
const NAMES_FOR: Duration = Duration::from_secs(30);
/// An older sample is of a GPU that is asleep, or that is not read.
const FRESH_MS: u64 = 5_000;
/// How long the overlay speaks of a tune that was lost.
const TROUBLE_FOR_S: u64 = 60;
/// The line covers five seconds in this many stretches.
const COLUMNS: usize = 100;
const COLUMN_US: u64 = 50_000;
/// Another GPU is shown when it is this much busier, this often in a row.
const BUSIER_BY: u32 = 20;
const BUSIER_FOR: u32 = 3;

/// Why the service gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It answered, with an error.
    Said(ErrorCode, String),
    /// The connection is gone.
    Gone,
}

/// Something that answers as the service does.
pub trait Ask {
    /// Asks and waits for the answer.
    fn ask(&mut self, method: Method, params: Value) -> Result<Value, Refusal>;
}

/// Asks and reads the answer.
pub fn asked<P: Serialize, R: DeserializeOwned>(
    service: &mut dyn Ask,
    method: Method,
    params: &P,
) -> Result<R, Refusal> {
    let params = serde_json::to_value(params).map_err(|_| Refusal::Gone)?;
    // An answer of another shape is not from the service this was made with.
    serde_json::from_value(service.ask(method, params)?).map_err(|_| Refusal::Gone)
}

/// The time of a look.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    /// For what is done every so often.
    pub at: Instant,
    /// Milliseconds since 1970, as the service stamps its samples.
    pub unix_ms: u64,
}

/// What is known of the program followed.
pub struct Follow {
    /// Its process id.
    pub pid: u32,
    frames: FrameTimes,
    series: u32,
    after: u64,
    readings: Readings,
    /// The GPU shown, and how often in a row another was much busier.
    gpu: Option<GpuId>,
    busier: u32,
    samples_at: Option<Instant>,
    state_at: Option<Instant>,
    names: Option<(Instant, ListProfilesResult)>,
    no_frames: Option<String>,
}

fn due(last: &mut Option<Instant>, every: Duration, now: Now) -> bool {
    let due = last.is_none_or(|last| now.at.duration_since(last) >= every);
    if due {
        *last = Some(now.at);
    }
    due
}

impl Follow {
    /// Begins with a program.
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            frames: FrameTimes::default(),
            series: 0,
            after: 0,
            readings: Readings::default(),
            gpu: None,
            busier: 0,
            samples_at: None,
            state_at: None,
            names: None,
            no_frames: None,
        }
    }

    /// Why there are no frame times, as the service said it.
    pub fn no_frames(&self) -> Option<&str> {
        self.no_frames.as_deref()
    }

    /// Asks for what is due and gives the readings as they are now. `cpu`
    /// is called once a second for how busy the processor is.
    pub fn look(
        &mut self,
        service: &mut dyn Ask,
        layout: Layout,
        now: Now,
        cpu: impl FnOnce() -> Option<u32>,
    ) -> Result<Readings, Refusal> {
        self.look_at_frames(service)?;
        if due(&mut self.samples_at, SAMPLES_EVERY, now) {
            self.readings.cpu_percent = cpu();
            self.look_at_samples(service, now)?;
        }
        if layout != Layout::Minimal && due(&mut self.state_at, STATE_EVERY, now) {
            self.look_at_state(service, layout, now)?;
        }
        Ok(self.readings.clone())
    }

    fn look_at_frames(&mut self, service: &mut dyn Ask) -> Result<(), Refusal> {
        let params = GetFramesParams { pid: self.pid, series: self.series, after: self.after };
        match asked::<_, GetFramesResult>(service, Method::GetFrames, &params) {
            Ok(new) => {
                self.no_frames = None;
                if new.series != self.series {
                    self.frames.clear();
                }
                (self.series, self.after) = (new.series, new.next);
                self.frames.add(&new.frames_us);
            }
            Err(Refusal::Gone) => return Err(Refusal::Gone),
            Err(Refusal::Said(code, message)) => {
                self.frames.clear();
                (self.series, self.after) = (0, 0);
                // A program that has just ended is not a failure.
                self.no_frames = (code != ErrorCode::NotFound).then_some(message);
            }
        }
        let frames = &self.frames;
        self.readings.fps = frames.fps();
        self.readings.low_fps = frames.low_fps();
        self.readings.mean_us = frames.mean_us();
        self.readings.line =
            if frames.is_empty() { Vec::new() } else { frames.line(COLUMNS, COLUMN_US) };
        Ok(())
    }

    fn look_at_samples(&mut self, service: &mut dyn Ask, now: Now) -> Result<(), Refusal> {
        let answer: GetTelemetryResult =
            match asked(service, Method::GetTelemetry, &serde_json::json!({})) {
                Ok(answer) => answer,
                Err(Refusal::Gone) => return Err(Refusal::Gone),
                Err(Refusal::Said(..)) => GetTelemetryResult::default(),
            };
        let fresh = |at: u64| now.unix_ms.abs_diff(at) <= FRESH_MS;
        self.readings.cpu_mw = answer
            .system
            .filter(|system| fresh(system.timestamp_ms))
            .and_then(|system| system.cpu_package_power_mw);
        let mut samples: Vec<_> = answer
            .gpus
            .into_iter()
            .filter_map(|gpu| Some((gpu.gpu, gpu.sample.filter(|now| fresh(now.timestamp_ms))?)))
            .collect();
        let busy = |sample: &gt_core::TelemetrySample| sample.gpu_util_percent.unwrap_or(0);
        let most = samples.iter().enumerate().max_by_key(|(index, (_, sample))| {
            // The first of two that are as busy.
            (busy(sample), std::cmp::Reverse(*index))
        });
        let Some(most) = most.map(|(index, _)| index) else {
            self.readings.gpu = None;
            return Ok(());
        };
        let shown = samples.iter().position(|(gpu, _)| Some(gpu) == self.gpu.as_ref());
        let take = match shown {
            Some(shown) if busy(&samples[most].1) < busy(&samples[shown].1) + BUSIER_BY => {
                self.busier = 0;
                shown
            }
            Some(shown) => {
                self.busier += 1;
                if self.busier < BUSIER_FOR { shown } else { most }
            }
            None => most,
        };
        let (gpu, sample) = samples.swap_remove(take);
        if self.gpu.as_ref() != Some(&gpu) {
            self.busier = 0;
            self.gpu = Some(gpu);
            // What is applied is another GPU's.
            (self.state_at, self.readings.profile, self.readings.trouble) = (None, None, None);
        }
        self.readings.gpu = Some(sample);
        Ok(())
    }

    fn look_at_state(
        &mut self,
        service: &mut dyn Ask,
        layout: Layout,
        now: Now,
    ) -> Result<(), Refusal> {
        let Some(gpu) = self.gpu.clone() else {
            // Asked again as soon as there is a GPU.
            self.state_at = None;
            return Ok(());
        };
        let params = GetTuningStateParams { gpu };
        let state = match asked::<_, GetTuningStateResult>(service, Method::GetTuningState, &params)
        {
            Ok(answer) => answer.state,
            Err(Refusal::Gone) => return Err(Refusal::Gone),
            Err(Refusal::Said(..)) => return Ok(()),
        };
        let lost = state.last_incident.as_ref().is_some_and(|incident| {
            incident.kind == IncidentKind::Dropped
                && (now.unix_ms / 1000).abs_diff(incident.at_unix_s) < TROUBLE_FOR_S
        });
        self.readings.trouble = (lost && state.status == TuningStatus::None)
            .then(|| "Profile no longer applied".to_owned());
        self.readings.profile = match state.profile {
            Some(id) if layout == Layout::Tuning => self.name_of(service, &id, now)?,
            _ => None,
        };
        Ok(())
    }

    /// The name of a profile.
    fn name_of(
        &mut self,
        service: &mut dyn Ask,
        id: &str,
        now: Now,
    ) -> Result<Option<String>, Refusal> {
        let find = |list: &ListProfilesResult| {
            list.profiles.iter().find(|profile| profile.id == id).map(|found| found.name.clone())
        };
        if let Some((at, list)) = &self.names {
            let name = find(list).filter(|_| now.at.duration_since(*at) < NAMES_FOR);
            if name.is_some() {
                return Ok(name);
            }
        }
        match asked(service, Method::ListProfiles, &serde_json::json!({})) {
            Ok(list) => {
                let name = find(&list);
                self.names = Some((now.at, list));
                Ok(name)
            }
            Err(Refusal::Gone) => Err(Refusal::Gone),
            Err(Refusal::Said(..)) => Ok(None),
        }
    }
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;

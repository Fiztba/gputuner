//! Fitting history results into one frame, and turning what the engine
//! publishes (samples, changes of a GPU's tuning state, changes of the
//! stored profiles, and changes of a GPU's power-ceiling override) into
//! events.

use gt_core::{BatteryAssistStats, OverrideState, Profile, TuningState};
use gt_engine::{EngineEvent, SampleEvent};
use gt_ipc::methods as m;
use gt_ipc::Event;

/// Default and upper bound for `get_history` when the client names no limit.
pub const MAX_HISTORY_SAMPLES: usize = 4096;
/// Default and upper bound for `get_system_history`: lower than for a GPU's,
/// so that the widest system samples the wire allows (with the battery's
/// voltage and the cores' speeds among their fields) still fit one frame
/// untrimmed: more than the thirty minutes the service keeps at the default
/// pace of one a second. It was 3600 until the speeds came (2026-12-03).
pub const MAX_SYSTEM_HISTORY_SAMPLES: usize = 3_200;
/// Room left in a frame for the response envelope around a history result.
const HISTORY_ENVELOPE_BYTES: usize = 4096;

/// A history result that can shed its oldest samples to fit one frame.
pub trait Trim {
    /// Bytes of the result as JSON.
    fn encoded_len(&self) -> usize;
    /// Samples it holds.
    fn sample_count(&self) -> usize;
    /// Drops the `count` oldest samples and marks the result truncated.
    /// Anything derived from the samples is derived again.
    fn drop_oldest(&mut self, count: usize);
}

impl Trim for m::GetHistoryResult {
    fn encoded_len(&self) -> usize {
        serde_json::to_vec(self).map_or(0, |bytes| bytes.len())
    }

    fn sample_count(&self) -> usize {
        self.samples.len()
    }

    fn drop_oldest(&mut self, count: usize) {
        self.samples.drain(..count);
        self.truncated = true;
    }
}

impl Trim for m::GetSystemHistoryResult {
    fn encoded_len(&self) -> usize {
        serde_json::to_vec(self).map_or(0, |bytes| bytes.len())
    }

    fn sample_count(&self) -> usize {
        self.samples.len()
    }

    fn drop_oldest(&mut self, count: usize) {
        self.samples.drain(..count);
        self.truncated = true;
        // The count always covers exactly the samples that are returned.
        self.battery_assist = BatteryAssistStats::from_samples(&self.samples);
    }
}

/// Drops the oldest samples until the result fits one frame, setting
/// `truncated` when any were dropped. The newest samples are kept.
pub fn fit_history<R: Trim>(mut result: R) -> R {
    let budget = gt_ipc::MAX_FRAME_LEN - HISTORY_ENVELOPE_BYTES;
    loop {
        let size = result.encoded_len();
        let count = result.sample_count();
        if size <= budget || count == 0 {
            return result;
        }
        // Keep a share in proportion to the overshoot, less a margin, and
        // always at least one sample fewer so the loop ends.
        let keep = (count * budget / size * 9 / 10).min(count - 1);
        result.drop_oldest(count - keep);
    }
}

/// How many samples a history call returns at most: what the client asked
/// for, at least one, and never more than [`MAX_HISTORY_SAMPLES`].
pub fn history_cap(max_samples: Option<u32>) -> usize {
    max_samples.map_or(MAX_HISTORY_SAMPLES, |n| n as usize).clamp(1, MAX_HISTORY_SAMPLES)
}

/// As [`history_cap`], for `get_system_history`, never more than
/// [`MAX_SYSTEM_HISTORY_SAMPLES`].
pub fn system_history_cap(max_samples: Option<u32>) -> usize {
    max_samples
        .map_or(MAX_SYSTEM_HISTORY_SAMPLES, |n| n as usize)
        .clamp(1, MAX_SYSTEM_HISTORY_SAMPLES)
}

/// The event a subscriber is sent for one sample, or `None` when it is a
/// sample of a GPU the client did not ask for. `filter` only narrows the GPU
/// events: the system sample of every pass goes to every subscriber.
pub fn event_for(sample: SampleEvent, filter: Option<&[gt_core::GpuId]>) -> Option<Event> {
    let (name, data) = match sample {
        SampleEvent::Gpu { gpu, sample } => {
            if filter.is_some_and(|wanted| !wanted.contains(&gpu)) {
                return None;
            }
            (gt_ipc::TELEMETRY_EVENT, serde_json::to_value(m::TelemetryEvent { gpu, sample }))
        }
        SampleEvent::System { sample } => (
            gt_ipc::SYSTEM_TELEMETRY_EVENT,
            serde_json::to_value(m::SystemTelemetryEvent { sample }),
        ),
    };
    Some(Event::new(name, data.ok()?))
}

/// The `tuning` event a subscriber is sent when the tuning state of a GPU
/// has changed (see `schemas/tuning.event.json`), or `None` when it is the
/// state of a GPU the client did not ask for: like the GPU's samples, it is
/// an event of that GPU, and `filter` narrows it the same way.
pub fn tuning_event(state: TuningState, filter: Option<&[gt_core::GpuId]>) -> Option<Event> {
    if filter.is_some_and(|wanted| !wanted.contains(&state.gpu)) {
        return None;
    }
    let data = serde_json::to_value(m::TuningEvent { state }).ok()?;
    Some(Event::new(gt_ipc::TUNING_EVENT, data))
}

/// The `profiles` event a subscriber is sent when the stored profiles have
/// changed (see `schemas/profiles.event.json`): the whole list. It is not an
/// event of one GPU, so no GPU filter holds it back.
pub fn profiles_event(profiles: Vec<Profile>) -> Option<Event> {
    let data = serde_json::to_value(m::ProfilesEvent { profiles }).ok()?;
    Some(Event::new(gt_ipc::PROFILES_EVENT, data))
}

/// The `override` event a subscriber is sent when the power-ceiling
/// override's state on a GPU has changed (see `schemas/override.event.json`),
/// or `None` when it is the state of a GPU the client did not ask for: like
/// the `tuning` event, it is an event of that GPU, and `filter` narrows it
/// the same way.
pub fn override_event(state: OverrideState, filter: Option<&[gt_core::GpuId]>) -> Option<Event> {
    if filter.is_some_and(|wanted| !wanted.contains(&state.gpu)) {
        return None;
    }
    let data = serde_json::to_value(m::OverrideEvent { state }).ok()?;
    Some(Event::new(m::OVERRIDE_EVENT, data))
}

/// The event a subscriber is sent for something the engine published, in
/// the order the engine published it; `None` when the client did not ask
/// for it. `filter` narrows the events of single GPUs only: the system
/// sample, the list of profiles and the cap go to every subscriber.
pub fn message_for(event: EngineEvent, filter: Option<&[gt_core::GpuId]>) -> Option<Event> {
    match event {
        EngineEvent::Sample(sample) => event_for(sample, filter),
        EngineEvent::Tuning { state } => tuning_event(state, filter),
        EngineEvent::Profiles { profiles } => profiles_event(profiles),
        EngineEvent::Override { state } => override_event(state, filter),
        EngineEvent::CpuCap { state } => cpu_cap_event(state),
        EngineEvent::Budget { state } => budget_event(state),
        EngineEvent::Test { state } => test_event(state),
        EngineEvent::Search { state } => search_event(state),
    }
}

/// The `test` event a subscriber is sent when a test of a tune began, went
/// on or ended (see `schemas/test.event.json`). It is not an event of one
/// GPU, so no GPU filter holds it back.
pub fn test_event(state: gt_core::validation::TestState) -> Option<Event> {
    let data = serde_json::to_value(m::TestEvent { state }).ok()?;
    Some(Event::new(m::TEST_EVENT, data))
}

/// The `search` event a subscriber is sent when a search of the auto-tuner
/// began, went on or ended (see `schemas/search.event.json`). No GPU filter
/// holds it back either.
pub fn search_event(state: gt_core::search::SearchState) -> Option<Event> {
    let data = serde_json::to_value(m::SearchEvent { state }).ok()?;
    Some(Event::new(m::SEARCH_EVENT, data))
}

/// The `budget` event a subscriber is sent when the adapter power budget's
/// numbers or a calibration have changed (see `schemas/budget.event.json`).
/// It is not an event of one GPU, so no GPU filter holds it back.
pub fn budget_event(state: gt_core::budget::BudgetState) -> Option<Event> {
    let data = serde_json::to_value(m::BudgetEvent { state }).ok()?;
    Some(Event::new(m::BUDGET_EVENT, data))
}

/// The `cpu_cap` event a subscriber is sent when the cap on the processor's
/// frequency has changed (see `schemas/cpu_cap.event.json`). It is not an
/// event of one GPU, so no GPU filter holds it back.
pub fn cpu_cap_event(state: gt_core::cpu_cap::CpuCapState) -> Option<Event> {
    let data = serde_json::to_value(m::CpuCapEvent { state }).ok()?;
    Some(Event::new(m::CPU_CAP_EVENT, data))
}

//! Background telemetry sampling.
//!
//! One thread samples every GPU at a fixed interval into a per-GPU ring
//! buffer holding the last 30 minutes. A pass that overruns its interval does
//! not delay the schedule further: the next pass starts at once and its
//! samples are marked late. Sampling only reads from the backends.
//!
//! Each pass also takes one system sample (mains and battery) into its own
//! ring buffer of the same length, and publishes it after the pass's GPU
//! samples.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::{GpuBackend, GpuId, RingBuffer, SystemSample, TelemetrySample};

/// Default time between samples.
pub const DEFAULT_INTERVAL_MS: u64 = 1_000;
/// Shortest interval accepted.
pub const MIN_INTERVAL_MS: u64 = 250;
/// Longest interval accepted.
pub const MAX_INTERVAL_MS: u64 = 5_000;
/// How much history each GPU, and the system, keeps.
pub const HISTORY_WINDOW_MS: u64 = 30 * 60 * 1_000;

/// Samples queued for one subscriber before new ones are dropped for it.
pub const SUBSCRIBER_QUEUE: usize = 64;

/// Sampler settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerConfig {
    interval_ms: u64,
}

impl SamplerConfig {
    /// Builds a configuration; the interval is clamped to the allowed range.
    pub fn new(interval_ms: u64) -> Self {
        Self { interval_ms: interval_ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS) }
    }

    /// Time between samples, in milliseconds.
    pub fn interval_ms(&self) -> u64 {
        self.interval_ms
    }

    /// Samples needed to cover the history window (never zero).
    pub fn history_capacity(&self) -> usize {
        let samples = HISTORY_WINDOW_MS.div_ceil(self.interval_ms).max(1);
        usize::try_from(samples).unwrap_or(usize::MAX)
    }
}

impl Default for SamplerConfig {
    fn default() -> Self {
        Self::new(DEFAULT_INTERVAL_MS)
    }
}

/// A GPU the sampler reads.
#[derive(Clone)]
pub struct GpuSource {
    pub id: GpuId,
    pub backend: Arc<dyn GpuBackend>,
}

/// Where system samples (mains and battery) come from. A trait so tests can
/// supply readings; the real one is [`PlatformSystemSource`].
pub trait SystemSource: Send + Sync {
    /// Reads the machine's power state for a sample stamped `timestamp_ms`.
    /// `Err` carries a short human-readable reason when the machine would
    /// not answer at all; a reading that is merely missing is `None` inside
    /// an `Ok` sample.
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String>;
}

/// Reads the battery state from Windows through `gt-platform`. Read-only.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformSystemSource;

impl SystemSource for PlatformSystemSource {
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
        gt_platform::battery::read_battery_state()
            .map(|raw| gt_platform::battery::decode_battery_state(timestamp_ms, &raw))
            .ok_or_else(|| "Windows did not return the battery state".to_string())
    }
}

/// A new sample, as delivered to subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleEvent {
    /// One GPU's sample.
    Gpu {
        gpu: GpuId,
        sample: TelemetrySample,
    },
    /// The machine's sample for the same pass, sent after the GPU samples.
    System { sample: SystemSample },
}

struct Slot {
    source: GpuSource,
    history: Mutex<RingBuffer<TelemetrySample>>,
}

struct Shared {
    slots: Vec<Slot>,
    system: Arc<dyn SystemSource>,
    /// `None` only if the history capacity could not be allocated as a ring.
    system_history: Option<Mutex<RingBuffer<SystemSample>>>,
    subscribers: Mutex<Vec<SyncSender<SampleEvent>>>,
    stop: Mutex<bool>,
    wake: Condvar,
}

/// Locks a mutex, carrying on with the data if another thread panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unix_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

impl Shared {
    /// Sends `event` to every subscriber. A subscriber that went away is
    /// dropped from the list. One whose queue is full misses this sample: a
    /// stalled reader costs a bounded amount of memory and never blocks the
    /// sampler.
    fn publish(&self, event: &SampleEvent) {
        lock(&self.subscribers)
            .retain(|tx| !matches!(tx.try_send(event.clone()), Err(TrySendError::Disconnected(_))));
    }

    /// Samples every GPU and the system once, stores the results and tells
    /// subscribers.
    ///
    /// A pass that took longer than `interval` marks its own GPU samples
    /// late, and returns true. Samples are published once the whole pass is
    /// read. A system read that fails is stored as a sample with every
    /// reading absent, so history shows the gap instead of hiding it.
    fn pass(&self, interval: Duration) -> bool {
        let started = Instant::now();
        let system_at_ms = unix_ms();
        let system = self
            .system
            .read(system_at_ms)
            .map_or_else(|_| SystemSample::empty(system_at_ms), |mut sample| {
                // The pass owns the timestamp and the derived flag, so neither
                // can disagree with the readings whatever the source returned.
                sample.timestamp_ms = system_at_ms;
                sample.with_derived_battery_assist()
            });
        let mut samples: Vec<TelemetrySample> = self
            .slots
            .iter()
            .map(|slot| slot.source.backend.sample(&slot.source.id, unix_ms()).value)
            .collect();
        let late = started.elapsed() > interval;
        for (slot, mut sample) in self.slots.iter().zip(samples.drain(..)) {
            sample.late = late;
            lock(&slot.history).push(sample.clone());
            self.publish(&SampleEvent::Gpu { gpu: slot.source.id.clone(), sample });
        }
        if let Some(history) = &self.system_history {
            lock(history).push(system);
        }
        self.publish(&SampleEvent::System { sample: system });
        late
    }

    /// Waits until `deadline`; returns true when asked to stop.
    fn wait_until(&self, deadline: Instant) -> bool {
        let mut stop = lock(&self.stop);
        loop {
            if *stop {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            stop = self
                .wake
                .wait_timeout(stop, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn run(&self, interval: Duration) {
        let mut deadline = Instant::now();
        while !self.wait_until(deadline) {
            self.pass(interval);
            deadline += interval;
            let now = Instant::now();
            // An overrun restarts the schedule one full interval from now
            // instead of catching up, so a slow backend is never polled
            // back-to-back.
            if now > deadline {
                deadline = now + interval;
            }
        }
    }
}

/// The running sampler. Dropping it stops the thread and waits for it.
pub struct Sampler {
    shared: Arc<Shared>,
    config: SamplerConfig,
    thread: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Starts sampling `sources` and `system` on a background thread.
    pub fn start(
        sources: Vec<GpuSource>,
        system: Arc<dyn SystemSource>,
        config: SamplerConfig,
    ) -> std::io::Result<Self> {
        let capacity = config.history_capacity();
        let slots = sources
            .into_iter()
            .filter_map(|source| {
                let history = Mutex::new(RingBuffer::with_capacity(capacity)?);
                Some(Slot { source, history })
            })
            .collect();
        let shared = Arc::new(Shared {
            slots,
            system,
            system_history: RingBuffer::with_capacity(capacity).map(Mutex::new),
            subscribers: Mutex::new(Vec::new()),
            stop: Mutex::new(false),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let interval = Duration::from_millis(config.interval_ms());
        let thread = thread::Builder::new()
            .name("gt-sampler".into())
            .spawn(move || worker.run(interval))?;
        Ok(Self { shared, config, thread: Some(thread) })
    }

    /// The settings in use.
    pub fn config(&self) -> SamplerConfig {
        self.config
    }

    fn slot(&self, gpu: &GpuId) -> Option<&Slot> {
        self.shared.slots.iter().find(|slot| &slot.source.id == gpu)
    }

    /// The newest sample for a GPU, if one has been taken.
    pub fn latest(&self, gpu: &GpuId) -> Option<TelemetrySample> {
        lock(&self.slot(gpu)?.history).latest().cloned()
    }

    /// Samples newer than `since_ms` (all when `None`), oldest first. When
    /// more than `max` match, the newest `max` are returned.
    pub fn history(&self, gpu: &GpuId, since_ms: Option<u64>, max: usize) -> Vec<TelemetrySample> {
        let Some(slot) = self.slot(gpu) else {
            return Vec::new();
        };
        let history = lock(&slot.history);
        let mut out: Vec<TelemetrySample> = history
            .iter()
            .rev()
            .take_while(|s| since_ms.is_none_or(|since| s.timestamp_ms > since))
            .take(max)
            .cloned()
            .collect();
        out.reverse();
        out
    }

    /// The newest system sample, if one has been taken.
    pub fn latest_system(&self) -> Option<SystemSample> {
        lock(self.shared.system_history.as_ref()?).latest().copied()
    }

    /// System samples newer than `since_ms` (all when `None`), oldest first.
    /// When more than `max` match, the newest `max` are returned.
    pub fn system_history(&self, since_ms: Option<u64>, max: usize) -> Vec<SystemSample> {
        let Some(history) = &self.shared.system_history else {
            return Vec::new();
        };
        let history = lock(history);
        let mut out: Vec<SystemSample> = history
            .iter()
            .rev()
            .take_while(|s| since_ms.is_none_or(|since| s.timestamp_ms > since))
            .take(max)
            .copied()
            .collect();
        out.reverse();
        out
    }

    /// Registers a subscriber; every later sample is sent to it. Dropping
    /// the receiver unsubscribes. At most [`SUBSCRIBER_QUEUE`] samples wait
    /// for a subscriber; one that falls further behind misses samples.
    pub fn subscribe(&self) -> Receiver<SampleEvent> {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE);
        lock(&self.shared.subscribers).push(tx);
        rx
    }

    /// Stops the thread and waits for it to finish. Safe to call twice.
    pub fn shutdown(&mut self) {
        *lock(&self.shared.stop) = true;
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            // A panic in the worker has nothing left to clean up here.
            let _ = thread.join();
        }
        lock(&self.shared.subscribers).clear();
    }

    /// True while the background thread is running.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
impl SamplerConfig {
    /// A short interval for tests, outside the user-facing range.
    pub(crate) fn fast(interval_ms: u64) -> Self {
        Self { interval_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fake, FakeSystem};
    use gt_core::{BackendDescription, CapabilitySet, ExternalModification, GpuLimits, Partial};
    use gt_core::{PowerPolicyEntry, VfCurve};

    /// Delegates to `Fake` but takes `delay` to produce each sample.
    struct Slow {
        inner: Fake,
        delay: Duration,
    }

    impl GpuBackend for Slow {
        fn describe(&self) -> BackendDescription {
            self.inner.describe()
        }
        fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
            self.inner.capabilities(gpu)
        }
        fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
            thread::sleep(self.delay);
            self.inner.sample(gpu, timestamp_ms)
        }
        fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
            self.inner.read_limits(gpu)
        }
        fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
            self.inner.read_curve(gpu)
        }
        fn read_power_policies(&self, gpu: &GpuId) -> Partial<Vec<PowerPolicyEntry>> {
            self.inner.read_power_policies(gpu)
        }
        fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
            self.inner.detect_modifications(gpu)
        }
    }

    fn source(id: &str, delay_ms: u64) -> GpuSource {
        let backend = Slow { inner: Fake::default(), delay: Duration::from_millis(delay_ms) };
        GpuSource { id: GpuId::new(id), backend: Arc::new(backend) }
    }

    fn start(sources: Vec<GpuSource>, config: SamplerConfig) -> Sampler {
        Sampler::start(sources, Arc::new(FakeSystem::default()), config).unwrap()
    }

    fn recv(rx: &Receiver<SampleEvent>) -> SampleEvent {
        rx.recv_timeout(Duration::from_secs(5)).expect("a sample within 5 s")
    }

    /// The next GPU sample, skipping system samples.
    fn recv_gpu(rx: &Receiver<SampleEvent>) -> (GpuId, TelemetrySample) {
        loop {
            if let SampleEvent::Gpu { gpu, sample } = recv(rx) {
                return (gpu, sample);
            }
        }
    }

    /// The next system sample, skipping GPU samples.
    fn recv_system(rx: &Receiver<SampleEvent>) -> SystemSample {
        loop {
            if let SampleEvent::System { sample } = recv(rx) {
                return sample;
            }
        }
    }

    #[test]
    fn config_clamps_and_sizes_history_for_thirty_minutes() {
        assert_eq!(SamplerConfig::default().interval_ms(), 1_000);
        assert_eq!(SamplerConfig::default().history_capacity(), 1_800);
        assert_eq!(SamplerConfig::new(1).interval_ms(), MIN_INTERVAL_MS);
        assert_eq!(SamplerConfig::new(60_000).interval_ms(), MAX_INTERVAL_MS);
        assert_eq!(SamplerConfig::new(250).history_capacity(), 7_200);
        assert_eq!(SamplerConfig::new(5_000).history_capacity(), 360);
    }

    #[test]
    fn samples_every_gpu_and_delivers_to_subscribers() {
        let sampler = start(vec![source("a", 0), source("b", 0)], SamplerConfig::fast(10));
        let rx = sampler.subscribe();
        let events: Vec<(GpuId, TelemetrySample)> = (0..6).map(|_| recv_gpu(&rx)).collect();
        for id in ["a", "b"] {
            let gpu = GpuId::new(id);
            assert!(events.iter().any(|e| e.0 == gpu), "no event for {id}");
            assert!(sampler.latest(&gpu).is_some());
        }
        assert!(!events[0].1.late);
        assert!(sampler.latest(&GpuId::new("missing")).is_none());
        assert!(sampler.history(&GpuId::new("missing"), None, 10).is_empty());
    }

    #[test]
    fn history_filters_by_time_and_keeps_the_newest() {
        let sampler = start(vec![source("a", 0)], SamplerConfig::fast(5));
        let rx = sampler.subscribe();
        for _ in 0..5 {
            recv_gpu(&rx);
        }
        let gpu = GpuId::new("a");
        let all = sampler.history(&gpu, None, usize::MAX);
        assert!(all.len() >= 5);
        assert!(all.windows(2).all(|w| w[0].timestamp_ms <= w[1].timestamp_ms));
        let newest = sampler.history(&gpu, None, 2);
        assert_eq!(newest.len(), 2);
        assert!(newest[0].timestamp_ms >= all[0].timestamp_ms);
        let last = all[all.len() - 1].timestamp_ms;
        assert!(sampler.history(&gpu, Some(last + 60_000), 10).is_empty());
        assert!(sampler.history(&gpu, Some(0), 10).len() >= 5);
    }

    #[test]
    fn an_overrun_marks_its_own_sample_late_and_waits_a_full_interval() {
        let sampler = start(vec![source("a", 60)], SamplerConfig::fast(20));
        let rx = sampler.subscribe();
        let events: Vec<TelemetrySample> = (0..3).map(|_| recv_gpu(&rx).1).collect();
        assert!(events.iter().all(|e| e.late));
        // 60 ms to read plus the 20 ms interval: never back-to-back.
        for pair in events.windows(2) {
            let gap = pair[1].timestamp_ms - pair[0].timestamp_ms;
            assert!(gap >= 75, "gap was {gap} ms");
        }
    }

    #[test]
    fn a_stalled_subscriber_holds_a_bounded_queue() {
        let sampler = start(vec![source("a", 0)], SamplerConfig::fast(1));
        let rx = sampler.subscribe();
        let gpu = GpuId::new("a");
        let deadline = Instant::now() + Duration::from_secs(20);
        while sampler.history(&gpu, None, usize::MAX).len() < SUBSCRIBER_QUEUE + 20 {
            assert!(Instant::now() < deadline, "sampler too slow");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(rx.try_iter().count(), SUBSCRIBER_QUEUE);
        // The subscriber is still registered and receives again once it reads.
        recv(&rx);
    }

    #[test]
    fn a_fast_backend_is_not_late() {
        let sampler = start(vec![source("a", 0)], SamplerConfig::fast(200));
        let rx = sampler.subscribe();
        assert!(!recv_gpu(&rx).1.late);
        assert!(!recv_gpu(&rx).1.late);
    }

    #[test]
    fn shutdown_stops_the_thread_promptly_and_closes_subscriptions() {
        let mut sampler = start(vec![source("a", 0)], SamplerConfig::fast(5_000));
        let rx = sampler.subscribe();
        // The first pass runs at once; the next is 5 s away.
        let began = Instant::now();
        while sampler.latest(&GpuId::new("a")).is_none() {
            assert!(began.elapsed() < Duration::from_secs(5), "no first sample");
            thread::sleep(Duration::from_millis(2));
        }
        assert!(sampler.is_running());
        let began = Instant::now();
        sampler.shutdown();
        sampler.shutdown();
        assert!(began.elapsed() < Duration::from_secs(2));
        assert!(!sampler.is_running());
        // Anything already queued can still be read; then the channel ends.
        let _ = rx.iter().count();
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    }

    #[test]
    fn a_dropped_subscriber_is_forgotten() {
        let sampler = start(vec![source("a", 0)], SamplerConfig::fast(5));
        drop(sampler.subscribe());
        let rx = sampler.subscribe();
        recv(&rx);
        recv(&rx);
        assert_eq!(lock(&sampler.shared.subscribers).len(), 1);
    }

    #[test]
    fn one_system_sample_per_pass_follows_the_gpu_samples() {
        let system = Arc::new(FakeSystem::on_ac_discharging());
        let sampler =
            Sampler::start(vec![source("a", 0), source("b", 0)], system, SamplerConfig::fast(10))
                .unwrap();
        let rx = sampler.subscribe();
        // Start from a pass boundary, then read two whole passes.
        recv_system(&rx);
        for _ in 0..2 {
            assert!(matches!(recv(&rx), SampleEvent::Gpu { gpu, .. } if gpu == GpuId::new("a")));
            assert!(matches!(recv(&rx), SampleEvent::Gpu { gpu, .. } if gpu == GpuId::new("b")));
            let SampleEvent::System { sample } = recv(&rx) else {
                panic!("expected the system sample")
            };
            assert_eq!(sample.battery_rate_mw, Some(-18_250));
            // Derived by the pass, not taken from the source.
            assert_eq!(sample.battery_assist, Some(true));
        }
        let latest = sampler.latest_system().unwrap();
        let all = sampler.system_history(None, usize::MAX);
        assert!(all.len() >= 3);
        assert!(all.windows(2).all(|w| w[0].timestamp_ms <= w[1].timestamp_ms));
        assert!(latest.timestamp_ms >= all[0].timestamp_ms);
        assert_eq!(sampler.system_history(None, 2).len(), 2);
        assert!(sampler.system_history(Some(latest.timestamp_ms + 60_000), 10).is_empty());
    }

    #[test]
    fn system_is_sampled_without_any_gpu_and_a_failed_read_is_all_null() {
        let system = Arc::new(FakeSystem::failing("battery state unreadable"));
        let sampler = Sampler::start(Vec::new(), system.clone(), SamplerConfig::fast(5)).unwrap();
        let rx = sampler.subscribe();
        let failed = recv_system(&rx);
        assert_eq!(failed, SystemSample::empty(failed.timestamp_ms));
        assert!(failed.timestamp_ms > 0);
        // The source recovers: later samples carry readings again.
        system.set(Ok(FakeSystem::on_ac_discharging().sample()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while recv_system(&rx).on_ac.is_none() {
            assert!(Instant::now() < deadline, "source never recovered");
        }
        assert!(sampler.system_history(None, usize::MAX).iter().any(|s| s.on_ac.is_none()));
    }
}

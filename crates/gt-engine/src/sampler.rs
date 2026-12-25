//! Background telemetry sampling.
//!
//! One thread samples every GPU at a fixed interval into a per-GPU ring
//! buffer holding the last 30 minutes. A pass that overruns its interval does
//! not delay the schedule further: the next pass starts at once and its
//! samples are marked late. Sampling only reads from the backends, and
//! once the engine has closed its hardware it reads nothing at all.
//!
//! A GPU's backend is asked for its sample only while the GPU is awake
//! ("The idle GPU": [`crate::idle`]). The state of every GPU is worked out
//! at the start of each pass; a GPU that rests or is powered down gets a
//! sample that carries the time and the state and nothing else, and an
//! awake one that only this app's own work keeps awake says what does.
//!
//! Each pass also takes one system sample (mains and battery, and the CPU
//! package's draw from its own meter: see [`cpu_power`]) into its own ring
//! buffer of the same length, and publishes it after the pass's GPU samples.
//!
//! Timestamps are the machine's clock in milliseconds since the Unix epoch,
//! and they never go backwards: when the clock is set back, a sample is
//! stamped one millisecond after the one before it ([`Stamper`]).
//!
//! A pass that panics is caught and the next one is tried at its usual time.
//! The sampler keeps count of such passes and of when a pass last completed,
//! so that whoever runs it can log the first and notice a sampler that has
//! stopped making progress ([`Sampler::last_pass_age`]).

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::{GpuBackend, GpuId, GpuState, RingBuffer, SystemSample, TelemetrySample};

use crate::awake::AwakeInstant;
use crate::discovery::panic_message;
use crate::events::Subscribers;
use crate::idle::Gate;
use crate::trends::Trends;

mod cpu_power;
mod source;
mod speeds;
mod touch;
mod voltage;

pub use cpu_power::{CpuMeter, NO_CPU_METER, REOPEN_AFTER_FAILURES, REOPEN_PACE};
use cpu_power::CpuPower;
pub use source::{PlatformSystemSource, SystemSource, NO_BUSY_METER};
pub use speeds::{SpeedMeter, Wanted, NO_SPEED_METER};
use speeds::Speeds;
use touch::Touch;
pub use voltage::{VoltageMeter, NO_VOLTAGE_METER};
use voltage::Voltage;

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

/// Name of the sampling thread, as a panic hook sees it.
pub const SAMPLER_THREAD_NAME: &str = "gt-sampler";

/// Sampler settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplerConfig {
    interval_ms: u64,
    /// How much of the sampler's time a pass stands for when the time a GPU
    /// has been unused is counted: the interval, except in tests.
    counted_ms: u64,
}

impl SamplerConfig {
    /// Builds a configuration; the interval is clamped to the allowed range.
    pub fn new(interval_ms: u64) -> Self {
        let interval_ms = interval_ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
        Self { interval_ms, counted_ms: interval_ms }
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
    /// The id samples are stored and published under.
    pub id: GpuId,
    /// The backend that reads it.
    pub backend: Arc<dyn GpuBackend>,
}

/// A new sample, as delivered to subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleEvent {
    /// One GPU's sample.
    Gpu {
        /// The GPU it was read from.
        gpu: GpuId,
        /// The sample.
        sample: TelemetrySample,
    },
    /// The machine's sample for the same pass, sent after the GPU samples.
    System {
        /// The sample.
        sample: SystemSample,
    },
}

/// Hands out sample timestamps that never go backwards. Pure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stamper {
    /// The stamp handed out last; zero before the first.
    last: u64,
}

impl Stamper {
    /// The stamp for a sample taken when the clock reads `now_ms`: that
    /// reading, or one millisecond after the previous stamp when the clock
    /// has not moved past it (it was set back, or two samples fell into the
    /// same millisecond). Every stamp is greater than the one before.
    pub fn next(&mut self, now_ms: u64) -> u64 {
        let stamp = now_ms.max(self.last.saturating_add(1));
        self.last = stamp;
        stamp
    }
}

/// Passes that ended in a panic, as the sampler counts them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PassPanics {
    /// How many passes in a row have panicked up to now. Zero after a pass
    /// that completed, so a change from zero marks the start of a streak.
    pub consecutive: u32,
    /// How many passes have panicked since the sampler started.
    pub total: u64,
    /// The panic message of the newest one, if any pass ever panicked.
    pub newest: Option<String>,
}

/// What the sampling thread has got done, for whoever supervises it.
struct Progress {
    /// When the sampler started, on the clock that stops during sleep.
    started: AwakeInstant,
    /// When a pass last ran to its end.
    last_completed: Option<AwakeInstant>,
    panics: PassPanics,
    /// Set once the sampler was told to stop: no further pass is expected.
    stopping: bool,
}

struct Slot {
    source: GpuSource,
    history: Mutex<RingBuffer<TelemetrySample>>,
    /// Whether its backend still reads it.
    touch: Mutex<Touch>,
}

/// The clock samples are stamped from: milliseconds since the Unix epoch.
type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

struct Shared {
    slots: Vec<Slot>,
    system: Arc<dyn SystemSource>,
    /// The meter of the CPU package's draw, read in every pass.
    cpu: Mutex<CpuPower>,
    /// The reader of the battery's voltage, read in every pass.
    voltage: Mutex<Voltage>,
    /// The reader of the cores' speeds, open only while they are wanted.
    speeds: Mutex<Speeds>,
    /// Whether the cores' speeds are wanted (the adapter power budget is
    /// on); `None` until the engine says, and then they are not.
    speeds_wanted: Mutex<Option<Wanted>>,
    /// Whether that meter is open now, and the reason when not; kept apart
    /// so that asking never waits for a pass that is reading the meter.
    cpu_status: Mutex<Result<(), String>>,
    /// `None` only if the history capacity could not be allocated as a ring.
    system_history: Option<Mutex<RingBuffer<SystemSample>>>,
    /// Everyone who listens to this sampler, and to the engine that owns it.
    subscribers: Arc<Subscribers>,
    clock: Clock,
    progress: Mutex<Progress>,
    stop: Mutex<bool>,
    wake: Condvar,
    /// Set when the engine that owns the sampler has closed its hardware:
    /// from then on a pass takes no sample at all (see [`Sampler::closed_flag`]).
    closed: Arc<AtomicBool>,
    /// Which GPUs may be asked in a pass ([`crate::idle`]).
    gate: Arc<Gate>,
    /// The ids of `slots`, in their order, for the gate.
    ids: Vec<GpuId>,
    /// How much a pass counts towards the time a GPU has been unused.
    counted_ms: u64,
    /// Where the samples go as points, for a longer look back.
    trends: Mutex<Arc<Trends>>,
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
        self.subscribers.publish_sample(event);
    }

    /// Samples every GPU and the system once, stores the results and tells
    /// subscribers.
    ///
    /// A pass that took longer than `interval` marks its own GPU samples
    /// late, and returns true. Samples are published once the whole pass is
    /// read. A system read that fails is stored as a sample with every
    /// reading absent, so history shows the gap instead of hiding it. Every
    /// sample is stamped by `stamper`, so stamps only ever grow.
    fn pass(&self, interval: Duration, stamper: &mut Stamper) -> bool {
        // The engine has closed its hardware: nothing is read, stored or
        // published, and the pass counts as completed, so that a sampler
        // with nothing to do is not taken for one that is stuck.
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        let started = Instant::now();
        let system_at_ms = stamper.next((self.clock)());
        let mut system = self
            .system
            .read(system_at_ms)
            .map_or_else(|_| SystemSample::empty(system_at_ms), |mut sample| {
                // The pass owns the timestamp and the derived flag, so neither
                // can disagree with the readings whatever the source returned.
                sample.timestamp_ms = system_at_ms;
                sample.with_derived_battery_assist()
            });
        // The CPU package's draw comes from the meter alone, also when the
        // battery could not be read.
        system.cpu_package_power_mw = self.read_cpu();
        // So does the battery's voltage, from its own reader.
        system.battery_voltage_mv = lock(&self.voltage).read(&*self.system, Instant::now());
        // And the cores' speeds, only while they are wanted.
        let wanted = lock(&self.speeds_wanted).clone().is_some_and(|wanted| wanted());
        system.cpu_class_mhz = lock(&self.speeds).pass(wanted, &*self.system);
        // Only a GPU that is awake is asked; one that rests or is powered
        // down gets a sample with its state and nothing else.
        let verdicts = self.gate.judge(&self.ids, self.counted_ms);
        let mut samples: Vec<TelemetrySample> = self
            .slots
            .iter()
            .zip(&verdicts)
            .map(|(slot, verdict)| {
                let at_ms = stamper.next((self.clock)());
                if !verdict.state.may_be_asked() {
                    let state = verdict.state;
                    return TelemetrySample { state, ..TelemetrySample::empty(at_ms) };
                }
                let mut sample = slot.source.backend.sample(&slot.source.id, at_ms).value;
                // Whatever the backend put there, the stamp and the state
                // are the pass's own.
                sample.timestamp_ms = at_ms;
                sample.state = GpuState::Awake;
                sample.kept_awake_by = verdict.kept_awake_by;
                sample
            })
            .collect();
        let late = started.elapsed() > interval;
        let trends = self.trends();
        for (slot, mut sample) in self.slots.iter().zip(samples.drain(..)) {
            // A sample with no readings has nothing that could be stale.
            sample.late = late && sample.state.may_be_asked();
            if sample.state.may_be_asked() {
                lock(&slot.touch).saw(&sample, self.counted_ms);
                self.gate.saw(&slot.source.id, sample.gpu_util_percent);
            }
            lock(&slot.history).push(sample.clone());
            trends.saw(&slot.source.id, &sample);
            self.publish(&SampleEvent::Gpu { gpu: slot.source.id.clone(), sample });
        }
        if let Some(history) = &self.system_history {
            lock(history).push(system);
        }
        self.publish(&SampleEvent::System { sample: system });
        late
    }

    /// The record in use now.
    fn trends(&self) -> Arc<Trends> {
        Arc::clone(&lock(&self.trends))
    }

    /// One reading of the CPU package's meter, and its status afterwards.
    fn read_cpu(&self) -> Option<u32> {
        let mut cpu = lock(&self.cpu);
        let mw = cpu.read(&*self.system, Instant::now());
        *lock(&self.cpu_status) = cpu.status();
        mw
    }

    /// Runs one pass and records how it ended. A panic anywhere in the pass
    /// (a system source, a backend that is not wrapped, the bookkeeping) is
    /// caught here, so it costs that pass and not the sampler.
    fn supervised_pass(&self, interval: Duration, stamper: &mut Stamper) {
        // AssertUnwindSafe: what a panicking pass leaves behind is sound to
        // go on with. The stamper holds one integer that is only ever
        // raised; histories and the subscriber list are complete values
        // behind mutexes whose poisoning `lock` deliberately ignores; a pass
        // cut short has simply stored or published fewer samples.
        let outcome = catch_unwind(AssertUnwindSafe(|| self.pass(interval, stamper)));
        let mut progress = lock(&self.progress);
        match outcome {
            Ok(_) => {
                progress.last_completed = Some(AwakeInstant::now());
                progress.panics.consecutive = 0;
            }
            Err(payload) => {
                progress.panics.consecutive = progress.panics.consecutive.saturating_add(1);
                progress.panics.total = progress.panics.total.saturating_add(1);
                progress.panics.newest = Some(panic_message(&*payload));
            }
        }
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
        let mut stamper = Stamper::default();
        let mut deadline = Instant::now();
        while !self.wait_until(deadline) {
            self.supervised_pass(interval, &mut stamper);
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

/// The running sampler. Dropping it stops the thread and waits for it,
/// unless a bounded stop already gave up on the thread.
pub struct Sampler {
    shared: Arc<Shared>,
    config: SamplerConfig,
    /// What opening the CPU package's meter came to when the sampler
    /// started.
    cpu_at_start: Result<(), String>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Set when [`Sampler::shutdown_within`] ran out of time: the thread is
    /// stuck in a call and must never be waited for again without a limit.
    abandoned: AtomicBool,
}

impl Sampler {
    /// Starts sampling `sources` and `system` on a background thread.
    pub fn start(
        sources: Vec<GpuSource>,
        system: Arc<dyn SystemSource>,
        config: SamplerConfig,
    ) -> std::io::Result<Self> {
        Self::start_with_clock(sources, system, config, Box::new(unix_ms))
    }

    /// As [`Sampler::start`], stamping samples from `clock` (milliseconds
    /// since the Unix epoch). Tests use it to set the clock back.
    pub(crate) fn start_with_clock(
        sources: Vec<GpuSource>,
        system: Arc<dyn SystemSource>,
        config: SamplerConfig,
        clock: Clock,
    ) -> std::io::Result<Self> {
        Self::start_gated(sources, system, config, clock, Arc::new(Gate::default()))
    }

    /// As [`Sampler::start`], asking `gate` in every pass which GPUs may be
    /// asked: the engine's way in.
    pub(crate) fn start_with_gate(
        sources: Vec<GpuSource>,
        system: Arc<dyn SystemSource>,
        config: SamplerConfig,
        gate: Arc<Gate>,
    ) -> std::io::Result<Self> {
        Self::start_gated(sources, system, config, Box::new(unix_ms), gate)
    }

    pub(crate) fn start_gated(
        sources: Vec<GpuSource>,
        system: Arc<dyn SystemSource>,
        config: SamplerConfig,
        clock: Clock,
        gate: Arc<Gate>,
    ) -> std::io::Result<Self> {
        let capacity = config.history_capacity();
        let slots: Vec<Slot> = sources
            .into_iter()
            .filter_map(|source| {
                let history = Mutex::new(RingBuffer::with_capacity(capacity)?);
                Some(Slot { source, history, touch: Mutex::default() })
            })
            .collect();
        let progress = Progress {
            started: AwakeInstant::now(),
            last_completed: None,
            panics: PassPanics::default(),
            stopping: false,
        };
        // Opened once, here, and kept: the first pass reads it.
        let cpu = CpuPower::open(&*system, Instant::now());
        let cpu_at_start = cpu.status();
        let voltage = Voltage::open(&*system, Instant::now());
        let ids = slots.iter().map(|slot| slot.source.id.clone()).collect();
        let shared = Arc::new(Shared {
            gate,
            ids,
            counted_ms: config.counted_ms,
            trends: Mutex::default(),
            voltage: Mutex::new(voltage),
            speeds: Mutex::new(Speeds::default()),
            speeds_wanted: Mutex::new(None),
            slots,
            cpu_status: Mutex::new(cpu.status()),
            cpu: Mutex::new(cpu),
            system,
            system_history: RingBuffer::with_capacity(capacity).map(Mutex::new),
            subscribers: Arc::new(Subscribers::default()),
            clock,
            progress: Mutex::new(progress),
            stop: Mutex::new(false),
            wake: Condvar::new(),
            closed: Arc::new(AtomicBool::new(false)),
        });
        let worker = Arc::clone(&shared);
        let interval = Duration::from_millis(config.interval_ms());
        let thread = thread::Builder::new()
            .name(SAMPLER_THREAD_NAME.into())
            .spawn(move || worker.run(interval))?;
        Ok(Self {
            shared,
            config,
            cpu_at_start,
            thread: Mutex::new(Some(thread)),
            abandoned: AtomicBool::new(false),
        })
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

    /// The points made of the samples ([`Trends`]).
    pub fn trends(&self) -> Arc<Trends> {
        self.shared.trends()
    }

    /// Goes on in `trends` from the next pass on, in place of a record of
    /// its own.
    pub fn use_trends(&self, trends: Arc<Trends>) {
        *lock(&self.shared.trends) = trends;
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

    /// The GPUs that were read before and of which nothing was read for ten
    /// seconds, those left alone apart ([`touch`]).
    pub fn lost_touch(&self) -> Vec<GpuId> {
        let lost = self.shared.slots.iter().filter(|slot| lock(&slot.touch).is_lost());
        lost.map(|slot| slot.source.id.clone()).collect()
    }

    /// Whether the meter of the CPU package's draw is open now: `Err` with
    /// the reason, in a sentence, when it is not.
    pub fn cpu_power(&self) -> Result<(), String> {
        lock(&self.shared.cpu_status).clone()
    }

    /// What opening the meter of the CPU package's draw came to when the
    /// sampler started: `Err` with the reason when it could not be opened.
    pub fn cpu_power_at_start(&self) -> Result<(), String> {
        self.cpu_at_start.clone()
    }

    /// Registers a subscriber; every later sample is sent to it. Dropping
    /// the receiver unsubscribes. At most [`SUBSCRIBER_QUEUE`] samples wait
    /// for a subscriber; one that falls further behind misses samples.
    pub fn subscribe(&self) -> Receiver<SampleEvent> {
        self.shared.subscribers.subscribe_samples()
    }

    /// The listeners of this sampler. The engine that owns the sampler
    /// publishes its tuning changes to the same listeners, so that one
    /// subscription carries both in the order they happen.
    pub(crate) fn subscribers(&self) -> Arc<Subscribers> {
        Arc::clone(&self.shared.subscribers)
    }

    /// Says, pass by pass, whether the cores' speeds are wanted: the engine
    /// hands in "the adapter power budget is on". Until it is called they
    /// are never read.
    pub(crate) fn want_speeds_when(&self, wanted: Wanted) {
        *lock(&self.shared.speeds_wanted) = Some(wanted);
    }

    /// The flag that makes every later pass take no sample: GPU samples and
    /// the system sample alike. The engine that owns the sampler sets it
    /// when it closes its hardware; it is never cleared. A pass in flight
    /// when it is set ends as it began.
    pub(crate) fn closed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shared.closed)
    }

    /// How long ago a sampling pass last ran to its end, counting only the
    /// time the machine was awake (a laptop that slept for hours has not
    /// stalled). Before the first pass has completed, the time since the
    /// sampler started, so that a first pass that never returns shows up as
    /// well. A pass that panicked does not count as completed. `None` once
    /// the sampler was told to stop: no pass is expected any more.
    pub fn last_pass_age(&self) -> Option<Duration> {
        let progress = lock(&self.shared.progress);
        if progress.stopping {
            return None;
        }
        Some(progress.last_completed.unwrap_or(progress.started).elapsed())
    }

    /// The passes that panicked: how many in a row up to now, how many in
    /// all, and the message of the newest.
    pub fn pass_panics(&self) -> PassPanics {
        lock(&self.shared.progress).panics.clone()
    }

    fn request_stop(&self) {
        lock(&self.shared.progress).stopping = true;
        *lock(&self.shared.stop) = true;
        self.shared.wake.notify_all();
    }

    /// Stops the thread and waits for it to finish, however long that
    /// takes. Safe to call twice. Use [`Sampler::shutdown_within`] where a
    /// backend call that never returns must not hold up the caller.
    pub fn shutdown(&self) {
        self.request_stop();
        let thread = lock(&self.thread).take();
        if let Some(thread) = thread {
            // A panic in the worker has nothing left to clean up here.
            let _ = thread.join();
        }
        self.shared.subscribers.clear();
    }

    /// Tells the thread to stop and waits for it at most `limit`. Returns
    /// true when it has finished. Returns false when it has not: the thread
    /// is stuck inside a call that cannot be cancelled and is left behind
    /// (it keeps its backends alive); dropping the sampler then no longer
    /// waits for it, and the caller is expected to end the process.
    /// Subscriptions are closed either way. Safe to call again.
    pub fn shutdown_within(&self, limit: Duration) -> bool {
        self.request_stop();
        let deadline = Instant::now() + limit;
        let finished = loop {
            let done = lock(&self.thread).as_ref().is_none_or(JoinHandle::is_finished);
            if done || Instant::now() >= deadline {
                break done;
            }
            thread::sleep(Duration::from_millis(5));
        };
        if finished {
            let thread = lock(&self.thread).take();
            if let Some(thread) = thread {
                // Finished already, so this returns at once.
                let _ = thread.join();
            }
        } else {
            self.abandoned.store(true, Ordering::SeqCst);
        }
        self.shared.subscribers.clear();
        finished
    }

    /// True while the background thread is running.
    pub fn is_running(&self) -> bool {
        lock(&self.thread).as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        if self.abandoned.load(Ordering::SeqCst) {
            // The thread did not stop when it was given a limit; waiting for
            // it here could hang for ever. Dropping the handle detaches it.
            self.request_stop();
            return;
        }
        self.shutdown();
    }
}

#[cfg(any(test, feature = "testing"))]
impl SamplerConfig {
    /// A short interval for tests, outside the user-facing range.
    #[cfg(test)]
    pub(crate) fn fast(interval_ms: u64) -> Self {
        Self { interval_ms, counted_ms: interval_ms }
    }

    /// The same, with every pass counted as `counted_ms` of the time a GPU
    /// has been unused or not read, so that a test of ten seconds takes ten
    /// passes.
    pub fn counting(self, counted_ms: u64) -> Self {
        Self { counted_ms, ..self }
    }
}

#[cfg(test)]
mod tests;

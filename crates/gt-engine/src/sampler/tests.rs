use std::sync::mpsc;

use super::*;
use crate::testing::{Fake, FakeSystem};
use gt_core::{BackendDescription, CapabilitySet, ExternalModification, GpuLimits, Partial};
use gt_core::{PowerReading, VfCurve};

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
    fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading> {
        self.inner.read_power(gpu)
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
    // At least twenty samples more than the queue holds were made, and no
    // more than the queue holds were waiting. The sampler goes on making one
    // a millisecond while the waiting ones are counted, and each one taken
    // makes room for the next, so the count can be a few above the queue's
    // size; it is never near what was made. (Counted as exactly the queue's
    // size until 2026-11-27, which failed once in a full run of all tests.)
    let waiting = rx.try_iter().count();
    assert!(
        (SUBSCRIBER_QUEUE..SUBSCRIBER_QUEUE + 20).contains(&waiting),
        "{waiting} were waiting for a queue of {SUBSCRIBER_QUEUE}"
    );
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
    let sampler = start(vec![source("a", 0)], SamplerConfig::fast(5_000));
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
    assert_eq!(sampler.shared.subscribers.sample_listeners(), 1);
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

#[test]
fn stamps_follow_the_clock_and_never_go_back() {
    let mut stamper = Stamper::default();
    assert_eq!(stamper.next(1_000), 1_000);
    // The clock moved on: the stamp is the clock.
    assert_eq!(stamper.next(1_250), 1_250);
    // Two samples in the same millisecond still get different stamps.
    assert_eq!(stamper.next(1_250), 1_251);
    // The clock was set back: one millisecond after the last stamp.
    assert_eq!(stamper.next(400), 1_252);
    assert_eq!(stamper.next(0), 1_253);
    // Once the clock has caught up it is followed again.
    assert_eq!(stamper.next(1_253), 1_254);
    assert_eq!(stamper.next(9_000), 9_000);
    // The far end of the range does not wrap.
    assert_eq!(stamper.next(u64::MAX), u64::MAX);
    assert_eq!(stamper.next(5), u64::MAX);
}

#[test]
fn timestamps_do_not_go_back_when_the_clock_is_set_back() {
    use std::sync::atomic::AtomicU64;
    let now = Arc::new(AtomicU64::new(1_000_000));
    let clock = {
        let now = Arc::clone(&now);
        Box::new(move || now.load(Ordering::SeqCst))
    };
    let sampler = Sampler::start_with_clock(
        vec![source("a", 0)],
        Arc::new(FakeSystem::default()),
        SamplerConfig::fast(2),
        clock,
    )
    .unwrap();
    let rx = sampler.subscribe();
    let gpu = GpuId::new("a");
    for _ in 0..3 {
        recv_system(&rx);
    }
    // Windows corrects the clock by eight minutes, backwards.
    now.store(520_000, Ordering::SeqCst);
    for _ in 0..6 {
        recv_system(&rx);
    }
    let before_jump = sampler.latest(&gpu).unwrap().timestamp_ms;
    // Stamped just after the samples before it, not at the new clock value
    // and not far ahead either.
    assert!((1_000_000..1_001_000).contains(&before_jump), "{before_jump}");
    // And later the clock runs past the old stamps: it is followed again.
    now.store(2_000_000, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    while sampler.latest(&gpu).unwrap().timestamp_ms < 2_000_000 {
        assert!(Instant::now() < deadline, "the clock was never followed again");
        thread::sleep(Duration::from_millis(2));
    }
    let gpu_stamps: Vec<u64> =
        sampler.history(&gpu, None, usize::MAX).iter().map(|s| s.timestamp_ms).collect();
    let system_stamps: Vec<u64> =
        sampler.system_history(None, usize::MAX).iter().map(|s| s.timestamp_ms).collect();
    for stamps in [&gpu_stamps, &system_stamps] {
        assert!(stamps.len() >= 9);
        assert!(stamps.windows(2).all(|w| w[0] < w[1]), "{stamps:?}");
    }
    // Paging by "newer than the last one I have" keeps working across the
    // step back: nothing is returned twice and nothing is skipped.
    let seen = gpu_stamps[2];
    let newer = sampler.history(&gpu, Some(seen), usize::MAX);
    assert!(newer.len() >= gpu_stamps.len() - 3);
    assert!(newer.iter().all(|s| s.timestamp_ms > seen));
}

/// A system source that panics for as long as its flag is set.
struct Explosive {
    armed: AtomicBool,
    inner: FakeSystem,
}

impl SystemSource for Explosive {
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
        assert!(!self.armed.load(Ordering::SeqCst), "system source exploded");
        self.inner.read(timestamp_ms)
    }
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_panicking_pass_does_not_end_the_sampler() {
    let system = Arc::new(Explosive { armed: AtomicBool::new(false), inner: FakeSystem::default() });
    let sampler =
        Sampler::start(vec![source("a", 0)], system.clone(), SamplerConfig::fast(2)).unwrap();
    let gpu = GpuId::new("a");
    wait_for("a first sample", || sampler.latest(&gpu).is_some());
    assert_eq!(sampler.pass_panics(), PassPanics::default());

    system.armed.store(true, Ordering::SeqCst);
    wait_for("a streak of panics", || sampler.pass_panics().consecutive >= 3);
    let during = sampler.pass_panics();
    assert!(during.total >= 3);
    assert_eq!(during.newest.as_deref(), Some("system source exploded"));
    assert!(sampler.is_running(), "the thread survived its panicking passes");
    // A pass that panicked stored nothing and does not count as completed.
    let stored = sampler.history(&gpu, None, usize::MAX).len();
    let age = sampler.last_pass_age().unwrap();
    thread::sleep(Duration::from_millis(60));
    assert_eq!(sampler.history(&gpu, None, usize::MAX).len(), stored);
    assert!(sampler.last_pass_age().unwrap() > age);

    // The cause goes away: sampling carries on where it left off.
    system.armed.store(false, Ordering::SeqCst);
    wait_for("the streak to end", || sampler.pass_panics().consecutive == 0);
    wait_for("new samples", || sampler.history(&gpu, None, usize::MAX).len() > stored);
    let after = sampler.pass_panics();
    assert!(after.total >= during.total, "the total is never reset");
    assert_eq!(after.newest.as_deref(), Some("system source exploded"));
    assert!(sampler.last_pass_age().unwrap() < Duration::from_secs(5));
    let rx = sampler.subscribe();
    recv_gpu(&rx);
    recv_system(&rx);
}

#[test]
fn the_age_of_the_last_pass_shows_a_sampler_that_makes_no_progress() {
    // A first pass that takes long: the age counts from the start of the
    // sampler until that pass completes, so a first pass that hangs is seen.
    let sampler = start(vec![source("a", 300)], SamplerConfig::fast(5_000));
    let early = sampler.last_pass_age().expect("an age before the first pass");
    thread::sleep(Duration::from_millis(100));
    let later = sampler.last_pass_age().unwrap();
    assert!(later > early && later >= Duration::from_millis(50), "{early:?} then {later:?}");
    wait_for("the first pass", || sampler.latest(&GpuId::new("a")).is_some());
    // Completed a moment ago: the age starts again from there.
    wait_for("the age to restart", || sampler.last_pass_age().unwrap() < later);
    sampler.shutdown();
    assert_eq!(sampler.last_pass_age(), None, "a stopped sampler is not a stalled one");
}

#[test]
fn a_bounded_shutdown_gives_up_on_a_stuck_thread_and_drop_does_not_wait_either() {
    // A healthy sampler stops well within its limit.
    let healthy = start(vec![source("a", 0)], SamplerConfig::fast(5_000));
    let rx = healthy.subscribe();
    wait_for("a first sample", || healthy.latest(&GpuId::new("a")).is_some());
    let began = Instant::now();
    assert!(healthy.shutdown_within(Duration::from_secs(5)));
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(!healthy.is_running());
    assert!(healthy.shutdown_within(Duration::ZERO), "asking again is harmless");
    let _ = rx.iter().count();
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));

    // A backend call that does not return for two seconds stands in for one
    // that never does.
    let stuck = start(vec![source("a", 2_000)], SamplerConfig::fast(5_000));
    let rx = stuck.subscribe();
    thread::sleep(Duration::from_millis(50)); // the first pass is under way
    let began = Instant::now();
    assert!(!stuck.shutdown_within(Duration::from_millis(100)));
    let waited = began.elapsed();
    assert!(waited >= Duration::from_millis(100) && waited < Duration::from_millis(1_500), "{waited:?}");
    assert!(stuck.is_running(), "the thread is still inside the call");
    assert_eq!(stuck.last_pass_age(), None);
    // Subscriptions are closed although the thread lives on.
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    let began = Instant::now();
    drop(stuck);
    assert!(began.elapsed() < Duration::from_millis(1_000), "drop waited for the stuck thread");
}

#[test]
fn the_battery_voltage_is_in_every_system_sample_from_its_own_reader() {
    let meter = crate::testing::FakeVoltageMeter::reading(Some(16_255));
    let system = Arc::new(FakeSystem::on_ac_discharging().with_voltage_meter(&meter));
    let sampler = Sampler::start(Vec::new(), system, SamplerConfig::fast(5)).unwrap();
    let rx = sampler.subscribe();
    assert_eq!(recv_system(&rx).battery_voltage_mv, Some(16_255));
    // A reading that fails leaves the field empty, and the sample goes on.
    meter.set_reading(None);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let sample = recv_system(&rx);
        if sample.battery_voltage_mv.is_none() {
            assert_eq!(sample.battery_rate_mw, Some(-18_250));
            break;
        }
        assert!(Instant::now() < deadline, "the failed reading never showed");
    }
    // A source with no reader: none, always.
    let bare = Sampler::start(Vec::new(), Arc::new(FakeSystem::on_ac_discharging()), SamplerConfig::fast(5)).unwrap();
    assert_eq!(recv_system(&bare.subscribe()).battery_voltage_mv, None);
}

/// The history page's record: what one sampler saw is there for the next.
#[test]
fn the_points_outlive_the_sampler_that_made_them() {
    use std::sync::atomic::AtomicU64;

    use gt_core::TrendSpan;

    let trends = Arc::new(crate::trends::Trends::default());
    let gpu = GpuId::new("a");
    // A clock on which half a second passes with each reading of it: two
    // are taken in a pass, so a pass is a second.
    let now = Arc::new(AtomicU64::new(1_700_000_000_000));
    let passes = |count: usize| {
        let clock = Arc::clone(&now);
        let busy = Fake { busy: Some(70), ..Fake::default() };
        let sampler = Sampler::start_with_clock(
            vec![GpuSource { id: gpu.clone(), backend: Arc::new(busy) }],
            Arc::new(FakeSystem::default()),
            SamplerConfig::fast(2),
            Box::new(move || clock.fetch_add(500, Ordering::SeqCst)),
        )
        .unwrap();
        sampler.use_trends(Arc::clone(&trends));
        let rx = sampler.subscribe();
        for _ in 0..count {
            recv_gpu(&rx);
        }
    };
    passes(12);
    let first = trends.points(&gpu, TrendSpan::Recent, None).0;
    assert!(first.len() >= 8, "{}", first.len());
    passes(12);
    let (both, seen) = trends.points(&gpu, TrendSpan::Recent, None);
    assert_eq!(both[..first.len()], first);
    assert!(both.len() >= first.len() + 8, "{}", both.len());
    assert!(both.windows(2).all(|pair| pair[0].from_ms < pair[1].from_ms));
    assert_eq!(both[0].gpu_util_percent.map(|util| util.avg), Some(70));
    assert!(seen.unwrap() > both.last().unwrap().from_ms);
    assert_eq!(trends.points(&GpuId::new("b"), TrendSpan::Long, None), (Vec::new(), None));
}

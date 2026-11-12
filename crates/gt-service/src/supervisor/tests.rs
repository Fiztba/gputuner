use std::sync::atomic::AtomicU32;
use std::sync::Mutex;

use super::*;
use crate::testing::{engine_with_gpus, engine_without_gpus, fake_gpu, wait_for};

#[test]
fn discovery_is_repeated_after_5_15_and_60_seconds_and_then_every_5_minutes() {
    let seconds: Vec<u64> = (0..8).map(|done| retry_delay(done).as_secs()).collect();
    assert_eq!(seconds, [5, 15, 60, 300, 300, 300, 300, 300]);
    assert_eq!(retry_delay(u32::MAX), Duration::from_secs(300));
    let timing = Timing::default();
    assert_eq!((timing.retry)(1), Duration::from_secs(15));
    assert_eq!(timing.discovery_limit, Duration::from_secs(60));
    assert_eq!(timing.engine_stop, Duration::from_secs(5));
    assert_eq!(timing.stall_floor, Duration::from_secs(30));
}

fn quality(degraded: bool, gpus: usize, fallbacks: usize) -> Quality {
    Quality { degraded, gpus, fallbacks }
}

#[test]
fn a_complete_result_replaces_a_degraded_one_and_nothing_replaces_a_complete_one() {
    let complete = quality(false, 2, 0);
    let degraded_results =
        [quality(true, 0, 0), quality(true, 1, 1), quality(true, 2, 1), quality(true, 3, 0)];
    for degraded in degraded_results {
        assert!(is_better(&degraded, &complete), "{degraded:?}");
        // Also when it found fewer GPUs: one was unplugged, and that is now
        // the truth.
        assert!(is_better(&degraded, &quality(false, 1, 0)), "{degraded:?}");
        assert!(!is_better(&complete, &degraded), "{degraded:?}");
    }
    assert!(!is_better(&complete, &complete), "an equal result never disconnects clients");
    assert!(!is_better(&complete, &quality(false, 3, 0)), "discovery is not repeated when whole");
}

#[test]
fn between_degraded_results_more_gpus_or_fewer_fallbacks_win_and_no_loss_is_accepted() {
    // (current, new, better?)
    let cases = [
        // More GPUs, nothing lost.
        (quality(true, 0, 0), quality(true, 1, 0), true),
        (quality(true, 0, 0), quality(true, 1, 1), true),
        (quality(true, 1, 0), quality(true, 2, 1), true),
        // The same GPUs, fewer of them on the fallback.
        (quality(true, 1, 1), quality(true, 1, 0), true),
        (quality(true, 2, 2), quality(true, 2, 1), true),
        // Nothing changed.
        (quality(true, 0, 0), quality(true, 0, 0), false),
        (quality(true, 1, 1), quality(true, 1, 1), false),
        (quality(true, 2, 0), quality(true, 2, 0), false),
        // Worse in one respect: never, whatever else improved.
        (quality(true, 2, 1), quality(true, 1, 0), false),
        (quality(true, 1, 0), quality(true, 1, 1), false),
        (quality(true, 1, 0), quality(true, 2, 2), false),
        (quality(true, 2, 0), quality(true, 3, 2), false),
        (quality(true, 1, 0), quality(true, 0, 0), false),
    ];
    for (current, new, better) in cases {
        assert_eq!(is_better(&current, &new), better, "{current:?} -> {new:?}");
    }
    assert_eq!(
        quality(true, 2, 1).summary(),
        "2 GPUs, 1 on the generic backend as a fallback, degraded"
    );
    assert_eq!(quality(false, 1, 0).summary(), "1 GPU, complete");
}

fn stop_engine(engine: &Engine) {
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

#[test]
fn the_quality_of_an_engine_counts_its_gpus_and_its_fallbacks() {
    let none = engine_without_gpus();
    assert_eq!(quality_of(&none), quality(true, 0, 0), "no GPU is a degraded result");
    let whole = engine_with_gpus(vec![fake_gpu("g0", false)]);
    assert_eq!(quality_of(&whole), quality(false, 1, 0));
    // The engine marks a fallback in its report under the item name this
    // module looks for; this fails if that name ever changes.
    let mixed = engine_with_gpus(vec![fake_gpu("g0", false), fake_gpu("g1", true)]);
    assert_eq!(quality_of(&mixed), quality(true, 2, 1));
    let lines = discovery_report(&mixed);
    assert!(lines.iter().any(|line| line.starts_with("discovery: GPU g1")), "{lines:?}");
    assert!(lines.last().unwrap().starts_with("discovery will be repeated: "), "{lines:?}");
    assert!(!discovery_report(&whole).iter().any(|line| line.contains("will be repeated")));
    for engine in [none, whole, mixed] {
        stop_engine(&engine);
    }
}

/// A supervisor with short waits, and what it shares with the test.
struct Rig {
    slot: Arc<EngineSlot>,
    stop: Arc<Stop>,
    sessions: Arc<Sessions>,
    discovering: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

fn fast() -> Timing {
    Timing {
        discovery_limit: Duration::from_secs(10),
        retry: |_| Duration::from_millis(60),
        engine_stop: Duration::from_secs(5),
        refresh_every: Duration::from_millis(40),
        poll: Duration::from_millis(10),
        ..Timing::default()
    }
}

impl Rig {
    fn start(
        timing: Timing,
        start: impl Fn() -> io::Result<Engine> + Send + Sync + 'static,
    ) -> Self {
        let slot = Arc::new(EngineSlot::new());
        let stop = Stop::new();
        let sessions = Arc::new(Sessions::new());
        let discovering = Arc::new(AtomicBool::new(false));
        let supervisor = Supervisor {
            slot: Arc::clone(&slot),
            stop: Arc::clone(&stop),
            sessions: Arc::clone(&sessions),
            start: Arc::new(start),
            timing,
            discovering: Arc::clone(&discovering),
        };
        Self { slot, stop, sessions, discovering, thread: supervisor.spawn().unwrap() }
    }

    /// Stops the supervisor and the engine in the slot.
    fn end(self) {
        self.stop.request();
        self.thread.join().unwrap();
        wait_for("the discovery thread to end", || !self.discovering.load(Ordering::SeqCst));
        if let Some(engine) = self.slot.take() {
            stop_engine(&engine);
        }
    }
}

#[test]
fn a_degraded_first_result_is_served_and_replaced_by_a_better_one() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let rig = Rig::start(fast(), move || {
        // The first two discoveries find no GPU, the third finds one.
        Ok(match counted.fetch_add(1, Ordering::SeqCst) {
            0 | 1 => engine_without_gpus(),
            _ => engine_with_gpus(vec![fake_gpu("g0", false)]),
        })
    });
    wait_for("the first engine", || rig.slot.get().is_some());
    let first = rig.slot.get().unwrap();
    assert!(first.degraded().is_some());
    assert_eq!(rig.sessions.epoch(), 0, "the first engine disconnects nobody");

    wait_for("the better engine", || rig.slot.get().is_some_and(|e| e.degraded().is_none()));
    let better = rig.slot.get().unwrap();
    assert!(!Arc::ptr_eq(&first, &better));
    assert_eq!(better.system().gpus.len(), 1);
    wait_for("clients to be told to leave", || rig.sessions.epoch() >= 1);
    assert_eq!(rig.sessions.epoch(), 1, "connected clients were told to leave, once");
    // The engine that was replaced has been stopped.
    wait_for("the old sampler to stop", || first.last_pass_age().is_none());

    // The result is complete: discovery is not repeated any more.
    let made = calls.load(Ordering::SeqCst);
    assert_eq!(made, 3, "the second, equal result replaced nothing");
    thread::sleep(Duration::from_millis(300));
    assert_eq!(calls.load(Ordering::SeqCst), made);
    assert!(Arc::ptr_eq(&rig.slot.get().unwrap(), &better));
    assert!(rig.stop.failures().is_empty());
    rig.end();
}

#[test]
fn a_result_that_is_no_better_never_replaces_the_engine_in_use() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let rig = Rig::start(fast(), move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(engine_without_gpus())
    });
    wait_for("the first engine", || rig.slot.get().is_some());
    let first = rig.slot.get().unwrap();
    wait_for("several repeats", || calls.load(Ordering::SeqCst) >= 4);
    assert!(Arc::ptr_eq(&rig.slot.get().unwrap(), &first));
    assert_eq!(rig.sessions.epoch(), 0, "nobody is disconnected for an equal result");
    assert!(first.last_pass_age().is_some(), "the engine in use keeps sampling");
    assert!(!rig.stop.is_set());
    rig.end();
}

#[test]
fn a_discovery_that_does_not_finish_in_time_ends_the_process_with_exit_code_4() {
    let release = Arc::new(Mutex::new(()));
    let held = release.lock().unwrap();
    let blocked = Arc::clone(&release);
    let timing = Timing { discovery_limit: Duration::from_millis(150), ..fast() };
    let begun = Instant::now();
    let rig = Rig::start(timing, move || {
        // A driver call that does not return.
        drop(blocked.lock());
        Ok(engine_without_gpus())
    });
    wait_for("the time limit to pass", || rig.stop.is_set());
    assert!(begun.elapsed() >= Duration::from_millis(150));
    let failures = rig.stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::DiscoveryTimedOut);
    assert_eq!(failures[0].exit.code(), 4);
    assert!(failures[0].abandon, "a stuck thread cannot be waited for");
    // The phase is named.
    assert!(failures[0].reason.contains("finding the GPUs"), "{}", failures[0].reason);
    assert!(rig.slot.get().is_none());
    rig.thread.join().unwrap();
    assert!(rig.discovering.load(Ordering::SeqCst), "the stuck thread is known to be left behind");
    // Let the "driver call" return so the test leaves no thread behind.
    drop(held);
    wait_for("the discovery thread to end", || !rig.discovering.load(Ordering::SeqCst));
}

#[test]
fn an_engine_that_cannot_start_at_the_first_discovery_stops_the_service_with_exit_code_1() {
    let rig = Rig::start(fast(), || Err(io::Error::other("no thread for the sampler")));
    wait_for("the failure", || rig.stop.is_set());
    let failures = rig.stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::EngineNotStarted);
    assert!(!failures[0].abandon, "nothing is stuck: the service winds down");
    assert!(failures[0].reason.contains("no thread for the sampler"), "{}", failures[0].reason);
    rig.end();
}

#[test]
fn a_first_discovery_that_panics_stops_the_service_with_exit_code_3() {
    let rig = Rig::start(fast(), || panic!("the discovery panics (a test)"));
    wait_for("the failure", || rig.stop.is_set());
    let failures = rig.stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::Panic);
    assert_eq!(failures[0].exit.code(), 3);
    assert!(!failures[0].abandon, "nothing is stuck: the service winds down");
    assert!(failures[0].reason.contains("ended in a panic"), "{}", failures[0].reason);
    assert!(rig.slot.get().is_none());
    rig.end();
}

#[test]
fn a_repeated_discovery_that_panics_leaves_the_engine_in_use_alone() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let rig = Rig::start(fast(), move || match counted.fetch_add(1, Ordering::SeqCst) {
        0 => Ok(engine_without_gpus()),
        _ => panic!("the repeated discovery panics (a test)"),
    });
    wait_for("the first engine", || rig.slot.get().is_some());
    let first = rig.slot.get().unwrap();
    wait_for("repeats that panic", || calls.load(Ordering::SeqCst) >= 3);
    assert!(!rig.stop.is_set(), "{:?}", rig.stop.failures());
    assert!(Arc::ptr_eq(&rig.slot.get().unwrap(), &first));
    rig.end();
}

#[test]
fn a_repeated_discovery_that_fails_leaves_the_engine_in_use_alone() {
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let rig = Rig::start(fast(), move || match counted.fetch_add(1, Ordering::SeqCst) {
        0 => Ok(engine_without_gpus()),
        _ => Err(io::Error::other("not this time")),
    });
    wait_for("the first engine", || rig.slot.get().is_some());
    let first = rig.slot.get().unwrap();
    wait_for("a failed repeat", || calls.load(Ordering::SeqCst) >= 3);
    assert!(!rig.stop.is_set(), "{:?}", rig.stop.failures());
    assert!(Arc::ptr_eq(&rig.slot.get().unwrap(), &first));
    rig.end();
}

#[test]
fn the_supervisor_ends_promptly_when_the_service_stops() {
    // A complete result: the supervisor only looks after baselines from
    // here on, and must still notice the stop.
    let rig = Rig::start(Timing::default(), || Ok(engine_with_gpus(vec![fake_gpu("g0", false)])));
    wait_for("the engine", || rig.slot.get().is_some());
    let begun = Instant::now();
    rig.stop.request();
    wait_for("the supervisor to end", || rig.thread.is_finished());
    assert!(begun.elapsed() < Duration::from_secs(2));
    rig.end();
}

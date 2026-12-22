//! What the watch and the stop do about a start-up apply: the count of its
//! two minutes, the settling after them, and what each kind of stop makes of
//! a record that is still in progress. On engines whose only control is a
//! temperature limit that lives in memory; no hardware is touched.

use std::fs;
use std::path::PathBuf;

use gt_core::{GpuError, GpuId};
use gt_engine::profiles::StartPhase;
use gt_engine::testing::FakeLimit;

use super::*;
use crate::exit::ServiceExit;
use crate::supervisor::Timing;
use crate::testing::{
    in_session, kept_and_marked, start_record, temp_dir, tuning_engine, unique_gpu, wait_for,
    MONDAY,
};

/// A slot whose engine has just applied the profile `Quiet` (80 C) at start,
/// in the run of Windows [`MONDAY`]: the record is in progress, and the
/// service owes the engine a settling.
struct AtStart {
    dir: PathBuf,
    gpu: String,
    limit: FakeLimit,
    slot: Arc<EngineSlot>,
    engine: Arc<Engine>,
    /// The id of the profile.
    profile: String,
}

impl AtStart {
    fn applied(tag: &str) -> Self {
        let (dir, gpu, limit) = (temp_dir(tag), unique_gpu(tag), FakeLimit::laptop());
        let profile = kept_and_marked(&dir, &gpu, &limit).id;
        let slot = Arc::new(EngineSlot::new());
        let engine = in_session(tuning_engine(&dir, &gpu, &limit), Some(MONDAY));
        let (engine, lines) = slot.install_and(engine, Engine::start_up_apply).ok().unwrap();
        assert!(lines.iter().any(|line| line.contains("was applied")), "{lines:?}");
        assert_eq!(engine.start_up_applies_pending(), 1);
        assert_eq!(limit.current(), Some(80_000));
        let at_start = Self { dir, gpu, limit, slot, engine, profile };
        assert_eq!(at_start.phase(), Some(StartPhase::InProgress));
        at_start
    }

    /// How the record of the start-up apply stands.
    fn phase(&self) -> Option<StartPhase> {
        let (profile, session, phase) = start_record(&self.dir, &self.gpu)?;
        assert_eq!((profile.as_str(), session), (self.profile.as_str(), MONDAY));
        Some(phase)
    }

    /// The log lines about this GPU that contain `part`.
    fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|l| l.contains(part)).collect()
    }

    fn tidy(self) {
        let Self { dir, slot, engine, .. } = self;
        assert!(engine.shutdown_within(Duration::from_secs(5)));
        drop((slot.take(), engine));
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_two_minutes_of_a_start_up_apply_are_counted_in_waits_while_one_is_unsettled() {
    // The contract's two minutes.
    assert_eq!(START_UP_SURVIVAL, Duration::from_secs(120));
    assert_eq!(Timing::default().start_up_settle_after, START_UP_SURVIVAL);

    let wait = Timing::default().poll;
    let waits = START_UP_SURVIVAL.as_millis() / wait.as_millis();
    let mut survival = Survival::new(START_UP_SURVIVAL);
    // With no start-up apply to settle, the engine is never asked.
    for _ in 0..waits * 3 {
        assert!(!survival.due(0, 1, wait));
    }
    // With one, it is asked when two minutes of waits have passed, and not
    // one wait earlier.
    for done in 1..waits {
        assert!(!survival.due(1, 1, wait), "after {done} waits");
    }
    assert!(survival.due(1, 1, wait));
    // Asked once: the count starts anew.
    assert!(!survival.due(1, 1, wait));

    // An apply that was settled, put back or replaced meanwhile is not
    // counted on: a later one gets its own two minutes.
    let mut survival = Survival::new(Duration::from_secs(1));
    let most = Duration::from_millis(600);
    assert!(!survival.due(1, 1, most));
    assert!(!survival.due(0, 1, most));
    assert!(!survival.due(1, 1, most));
    assert!(survival.due(1, 1, most));
    // Several are settled together, by one question.
    assert!(!survival.due(2, 1, most));
    assert!(survival.due(2, 1, most));
    // Time is never read from a clock, so a wait across a sleep of the
    // machine counts as one wait.
    assert!(Survival::new(Duration::ZERO).due(1, 1, Duration::ZERO));
}

#[test]
fn why_the_service_stops_is_read_from_the_stop_state() {
    let asked = Stop::new();
    asked.request();
    assert_eq!(Stopping::of(&asked), Stopping::Requested);
    let shutdown = Stop::new();
    shutdown.request_shutdown();
    assert_eq!(Stopping::of(&shutdown), Stopping::Shutdown);
    // Something failed and nobody asked.
    let failed = Stop::new();
    failed.fail(ServiceExit::SamplerStalled, "the sampler stalled (a test)");
    assert_eq!(Stopping::of(&failed), Stopping::Failed);
    // Asked while it was already stopping by itself: asked.
    failed.request();
    assert_eq!(Stopping::of(&failed), Stopping::Requested);
    // A shutdown stays a shutdown whatever else is true.
    failed.request_shutdown();
    assert_eq!(Stopping::of(&failed), Stopping::Shutdown);
}

#[test]
fn the_watch_settles_a_start_up_apply_once_its_two_minutes_are_up() {
    let at_start = AtStart::applied("applied-survives");
    let stop = Stop::new();
    let watch = Watch {
        slot: Arc::clone(&at_start.slot),
        stop: Arc::clone(&stop),
        // Kept out of the way: only the settling looks at the hardware.
        every: Duration::from_secs(3_600),
        poll: Duration::from_millis(10),
        settle_after: Duration::from_millis(300),
        check_after: gt_engine::OVERRIDE_CHECK_AFTER,
        discovery_minute: crate::applied::DISCOVERY_MINUTE,
    };
    let reads = at_start.limit.reads();
    let begun = Instant::now();
    let thread = watch.spawn().unwrap();
    wait_for("the record to be settled", || at_start.phase() == Some(StartPhase::Survived));
    assert!(begun.elapsed() >= Duration::from_millis(300), "after {:?}", begun.elapsed());
    // The control was read back once to see, and nothing was written.
    assert_eq!(at_start.limit.reads(), reads + 1);
    assert_eq!(at_start.limit.current(), Some(80_000));
    assert_eq!(at_start.engine.start_up_applies_pending(), 0);
    wait_for("the line", || !at_start.lines("is recorded as survived").is_empty());
    // Settled once: the watch does not ask again.
    thread::sleep(Duration::from_millis(400));
    assert_eq!(at_start.lines("is recorded as survived").len(), 1);
    assert_eq!(at_start.limit.reads(), reads + 1);

    stop.request();
    wait_for("the watch to end", || thread.is_finished());
    thread.join().unwrap();
    // A stop afterwards leaves the record as it is.
    settle_at_stop(&at_start.slot, Stopping::Requested);
    assert_eq!(at_start.phase(), Some(StartPhase::Survived));
    assert_eq!(at_start.limit.current(), Some(87_000), "the values were put back");
    at_start.tidy();
}

#[test]
fn a_stop_that_was_asked_for_settles_the_record_before_anything_is_asked_of_the_driver() {
    // Asked to stop, and the driver then refuses the write that would put
    // the values back: the record is settled all the same.
    let at_start = AtStart::applied("applied-stop-settles");
    at_start.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    settle_at_stop(&at_start.slot, Stopping::Requested);
    assert_eq!(at_start.phase(), Some(StartPhase::Stopped));
    assert_eq!(at_start.lines("is recorded as stopped").len(), 1);
    assert_eq!(at_start.lines("could not be put back").len(), 1);
    assert_eq!(at_start.limit.current(), Some(80_000));
    assert_eq!(at_start.engine.start_up_applies_pending(), 0);
    at_start.tidy();

    // A Windows shutdown: the record is settled, and the hardware is
    // neither written nor read.
    let at_start = AtStart::applied("applied-shutdown-settles");
    let (reads, writes) = (at_start.limit.reads(), at_start.limit.writes());
    settle_at_stop(&at_start.slot, Stopping::Shutdown);
    assert_eq!(at_start.phase(), Some(StartPhase::Stopped));
    assert_eq!((at_start.limit.reads(), at_start.limit.writes()), (reads, writes));
    assert_eq!(at_start.limit.current(), Some(80_000));
    assert!(at_start.engine.tuning_state(&GpuId::new(at_start.gpu.as_str())).is_applied());
    assert_eq!(at_start.lines("is left as it is and nothing is written").len(), 1);
    at_start.tidy();
}

#[test]
fn a_service_that_stops_by_itself_claims_no_orderly_stop_for_a_start_up_apply() {
    let left = "the service stops by itself inside the two minutes of a start-up apply";
    // Something failed inside the service and it winds down. The values
    // are put back, and the engine settles the record with that.
    let at_start = AtStart::applied("applied-failed-stop");
    settle_at_stop(&at_start.slot, Stopping::Failed);
    assert_eq!(at_start.limit.current(), Some(87_000));
    assert_eq!(at_start.phase(), Some(StartPhase::Stopped), "settled by the put-back");
    assert!(at_start.lines("is recorded as stopped").is_empty(), "the service claimed nothing");
    assert!(log::capture::containing(left).is_empty());
    at_start.tidy();

    // The same, and the driver refuses the put-back: the values stay, the
    // record stays in progress, and the boot guard will trip.
    let at_start = AtStart::applied("applied-failed-stop-stuck");
    at_start.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    settle_at_stop(&at_start.slot, Stopping::Failed);
    assert_eq!(at_start.limit.current(), Some(80_000));
    assert_eq!(at_start.phase(), Some(StartPhase::InProgress));
    assert_eq!(at_start.lines("could not be put back").len(), 1);
    let logged = log::capture::containing(left);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].contains("the boot guard trips at the next start of Windows"), "{logged:?}");
    at_start.tidy();
}

#[test]
fn a_run_that_ends_without_winding_down_says_that_the_record_stays_in_progress() {
    let at_start = AtStart::applied("applied-left-in-progress");
    let (reads, writes) = (at_start.limit.reads(), at_start.limit.writes());
    note_left_applied(&at_start.slot);
    // It only says so: nothing is read, written or settled.
    assert_eq!((at_start.limit.reads(), at_start.limit.writes()), (reads, writes));
    assert_eq!(at_start.phase(), Some(StartPhase::InProgress));
    assert_eq!(at_start.engine.start_up_applies_pending(), 1);
    assert_eq!(at_start.lines("left as it is").len(), 1);
    let logged = log::capture::containing("start-up apply: the record of 1 start-up apply(s)");
    assert!(!logged.is_empty());
    assert!(logged[0].contains("stays in progress"), "{logged:?}");
    assert!(logged[0].contains("the boot guard trips at the next start of Windows"), "{logged:?}");
    at_start.tidy();
}

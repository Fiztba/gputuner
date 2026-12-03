use std::time::Instant;

use super::*;
use crate::testing::{
    engine_with_gpus, engine_with_system, engine_without_gpus, stuck_gpu, wait_for, Gate,
    PanickingSystem,
};

#[test]
fn the_sampler_counts_as_stalled_after_30_seconds_or_ten_intervals() {
    assert_eq!(STALL_FLOOR, Duration::from_secs(30));
    let limit = |interval_ms| stall_limit(interval_ms, STALL_FLOOR);
    assert_eq!(limit(250), Duration::from_secs(30));
    assert_eq!(limit(1_000), Duration::from_secs(30));
    assert_eq!(limit(3_000), Duration::from_secs(30));
    assert_eq!(limit(5_000), Duration::from_secs(50), "ten intervals when that is longer");
    assert_eq!(limit(u64::MAX), Duration::from_millis(u64::MAX));
    let stalled = |age, interval_ms| is_stalled(age, interval_ms, STALL_FLOOR);
    assert!(!stalled(Duration::from_secs(29), 1_000));
    assert!(!stalled(Duration::from_secs(30), 1_000), "the limit itself is not past it");
    assert!(stalled(Duration::from_millis(30_001), 1_000));
    assert!(!stalled(Duration::from_secs(45), 5_000));
    assert!(stalled(Duration::from_secs(51), 5_000));
    // A shorter floor, as the tests use it, never undercuts ten intervals.
    assert_eq!(stall_limit(250, Duration::from_millis(100)), Duration::from_millis(2_500));
}

/// Makes the watchdog look now, although it looked less than a second ago:
/// at least a second after its last look on the awake clock, never more,
/// so that it never counts as held off itself.
fn look(watchdog: &mut Watchdog, slot: &EngineSlot, stop: &Stop) {
    let now = AwakeMoment::now().max(watchdog.checked.after(WATCH_EVERY));
    watchdog.check_at(now, slot, stop, Engine::last_pass_age);
}

/// One look at `now` on the clock the test moves, with a sampler whose last
/// pass completed at `last_pass` on the same clock.
fn look_at(watchdog: &mut Watchdog, slot: &EngineSlot, stop: &Stop, now: AwakeMoment, last_pass: AwakeMoment) {
    watchdog.check_at(now, slot, stop, |_| Some(now.since(last_pass)));
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// Brief P48-V, finding 2: under Modern Standby the process is held off for
/// 40 s while the awake clock runs on. Before, the watchdog's first tick
/// after it saw a last pass 40 s old and failed the service, although the
/// sampler, held off just as long, had had no chance to make its next pass.
/// Now that tick gives the sampler a fresh allowance and judges nothing,
/// and says so once; a sampler that makes no pass from then on is found 30
/// s after the resume, as a hang is.
#[test]
fn a_watchdog_that_was_held_off_itself_gives_the_sampler_a_fresh_allowance() {
    let slot = EngineSlot::new();
    let stop = Stop::new();
    let (engine, _) = slot.install(engine_without_gpus());
    let mut watchdog = Watchdog::new(STALL_FLOOR);
    let limit = stall_limit(engine.sampler_config().interval_ms(), STALL_FLOOR);
    assert_eq!(limit, secs(30));
    let start = watchdog.checked;
    // The sampler's last pass and the watchdog's last look before the
    // stretch, a second apart, both ticking as they should.
    let last_pass = start.after(secs(1));
    look_at(&mut watchdog, &slot, &stop, start.after(secs(1)), last_pass);
    // The stretch: 41 s on the awake clock with neither running. The age
    // the first tick after it sees is past the limit: the old rule stopped
    // the service here.
    let resume = start.after(secs(42));
    assert!(is_stalled(resume.since(last_pass), 250, STALL_FLOOR), "the old rule failed here");
    look_at(&mut watchdog, &slot, &stop, resume, last_pass);
    assert!(!stop.is_set(), "{:?}", stop.failures());
    let said = "the watchdog had not run for 41 s, so the sampler's allowance of 30 s starts again from now";
    assert_eq!(log::capture::containing(said).len(), 1);
    // From then on it ticks every second; the sampler makes no pass.
    for second in 1..=30 {
        look_at(&mut watchdog, &slot, &stop, resume.after(secs(second)), last_pass);
        assert!(!stop.is_set(), "{second} s after the resume: {:?}", stop.failures());
    }
    look_at(&mut watchdog, &slot, &stop, resume.after(secs(31)), last_pass);
    let failures = stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::SamplerStalled);
    assert!(
        failures[0].reason.contains("no sampling pass has completed for 31 s (the limit is 30 s)"),
        "{}",
        failures[0].reason
    );
    // Said once for the stretch, not at every tick after it.
    assert_eq!(log::capture::containing(said).len(), 1);
    stop_engine(&engine);
}

/// After a fresh allowance a sampler that completes a pass is judged by
/// that pass again: hanging two seconds after the resume, it is found 30 s
/// after its pass, not 30 s after the resume.
#[test]
fn after_a_fresh_allowance_the_sampler_is_judged_by_its_own_passes_again() {
    let slot = EngineSlot::new();
    let stop = Stop::new();
    let (engine, _) = slot.install(engine_without_gpus());
    let mut watchdog = Watchdog::new(STALL_FLOOR);
    let start = watchdog.checked;
    let resume = start.after(secs(43));
    look_at(&mut watchdog, &slot, &stop, resume, start);
    assert!(!stop.is_set(), "{:?}", stop.failures());
    let pass = resume.after(secs(2));
    for second in 1..=32 {
        look_at(&mut watchdog, &slot, &stop, resume.after(secs(second)), if second < 2 { start } else { pass });
        assert!(!stop.is_set(), "{second} s after the resume: {:?}", stop.failures());
    }
    look_at(&mut watchdog, &slot, &stop, resume.after(secs(33)), pass);
    assert_eq!(stop.failures().len(), 1, "31 s after its pass");
    stop_engine(&engine);
}

/// Only the sampler's thread is starved, or hangs, while the watchdog's
/// ticks: found as before, in the same 30 s. A watchdog that is late by up
/// to its five ticks on a busy machine judges as before too, at its first
/// tick past the limit.
#[test]
fn a_sampler_that_hangs_while_the_watchdog_ticks_is_found_in_the_same_30_seconds() {
    assert_eq!(HELD_OFF_AFTER, secs(5));
    for every in [1, 2, 5] {
        let slot = EngineSlot::new();
        let stop = Stop::new();
        let (engine, _) = slot.install(engine_without_gpus());
        let mut watchdog = Watchdog::new(STALL_FLOOR);
        let last_pass = watchdog.checked;
        let mut second = 0;
        while !stop.is_set() {
            second += every;
            assert!(second <= 60, "never found, ticking every {every} s");
            look_at(&mut watchdog, &slot, &stop, last_pass.after(secs(second)), last_pass);
        }
        // The first tick past 30 s of no pass.
        assert_eq!(second, (30 / every + 1) * every, "ticking every {every} s");
        assert!(watchdog.allowance_from.is_none(), "never held off");
        assert_eq!(stop.failures()[0].exit, ServiceExit::SamplerStalled);
        stop_engine(&engine);
    }
}

fn stop_engine(engine: &gt_engine::Engine) {
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

#[test]
fn the_watchdog_leaves_a_sampler_that_completes_its_passes_alone() {
    let slot = EngineSlot::new();
    let stop = Stop::new();
    let mut watchdog = Watchdog::new(STALL_FLOOR);
    // Nothing to watch before the first discovery.
    look(&mut watchdog, &slot, &stop);
    let (engine, _) = slot.install(engine_without_gpus());
    wait_for("a first sampling pass", || engine.latest_system().is_some());
    for _ in 0..3 {
        look(&mut watchdog, &slot, &stop);
    }
    assert!(!stop.is_set(), "{:?}", stop.failures());
    assert!(!watchdog.in_streak);
    assert_eq!(watchdog.engine, Arc::as_ptr(&engine) as usize);
    // Within a second of the last look nothing is read at all.
    let looked = watchdog.checked;
    watchdog.check(&slot, &stop);
    assert_eq!(watchdog.checked, looked);
    stop_engine(&engine);
}

#[test]
fn a_sampler_that_completes_no_pass_stops_the_service_with_exit_code_5() {
    // A sampler inside a driver call that does not return.
    let gate = Gate::new();
    let slot = EngineSlot::new();
    let stop = Stop::new();
    let begun = Instant::now();
    let (engine, _) = slot.install(engine_with_gpus(vec![stuck_gpu("g0", false, &gate)]));
    // The engine samples every 250 ms: with a floor below that, the limit
    // is ten intervals.
    let floor = Duration::from_millis(100);
    let limit = stall_limit(engine.sampler_config().interval_ms(), floor);
    assert_eq!(limit, Duration::from_millis(2_500));
    let mut watchdog = Watchdog::new(floor);
    look(&mut watchdog, &slot, &stop);
    assert!(!stop.is_set(), "a sampler is not stalled before its limit: {:?}", stop.failures());

    wait_for("the sampler to count as stalled", || {
        look(&mut watchdog, &slot, &stop);
        stop.is_set()
    });
    // The engine measures the age of a pass on the clock that only runs
    // while the machine is awake, which moves in steps of a timer tick (up
    // to about 16 ms); this test reads another clock. Seen here: a stall
    // reported 2 ms "early" by this test's clock. So a few ticks are allowed
    // for between the two.
    let ticks = Duration::from_millis(50);
    assert!(begun.elapsed() + ticks > limit, "stalled after {:?}", begun.elapsed());
    assert!(gate.reached(), "the sampler was inside its pass all along");
    let failures = stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::SamplerStalled);
    assert_eq!(failures[0].exit.code(), 5);
    assert!(failures[0].reason.starts_with("sampler stalled"), "{}", failures[0].reason);
    // The service winds down within its limits; whether threads are left
    // behind is found out there.
    assert!(!failures[0].abandon);
    assert!(!stop.was_requested());
    // Once the service is stopping, the stall is not reported again.
    look(&mut watchdog, &slot, &stop);
    assert_eq!(stop.failures().len(), 1);

    gate.open();
    stop_engine(&engine);
}

#[test]
fn passes_that_panic_are_logged_once_when_they_begin_and_once_when_they_end() {
    let marker = format!("watchdog-test-{}", gt_platform::secure_dir::random_suffix());
    let system = Arc::new(PanickingSystem::new(&marker));
    let slot = EngineSlot::new();
    let stop = Stop::new();
    let (engine, _) = slot.install(engine_with_system(Vec::new(), Arc::clone(&system) as _));
    wait_for("two passes to panic", || engine.sampler_panics().consecutive >= 2);
    let mut watchdog = Watchdog::new(STALL_FLOOR);
    for _ in 0..3 {
        look(&mut watchdog, &slot, &stop);
    }
    assert!(watchdog.in_streak);
    // One line for the streak, not one per pass or per look, and it carries
    // the panic's own message.
    let logged = log::capture::containing(&marker);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].contains("a sampling pass panicked"), "{logged:?}");
    // A pass that panics is tried again; that alone does not stop anything.
    assert!(!stop.is_set(), "{:?}", stop.failures());

    system.recover();
    wait_for("a pass to complete", || engine.sampler_panics().consecutive == 0);
    look(&mut watchdog, &slot, &stop);
    assert!(!watchdog.in_streak);
    let total = engine.sampler_panics().total;
    assert!(total >= 2);
    let again = format!("sampling passes complete again; {total} have panicked");
    assert_eq!(log::capture::containing(&again).len(), 1);
    assert!(!stop.is_set(), "{:?}", stop.failures());
    stop_engine(&engine);
}

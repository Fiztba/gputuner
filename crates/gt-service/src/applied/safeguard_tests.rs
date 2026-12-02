//! What the service does for the safeguard (slice 6, part (b)): the samples
//! of the engine's sampler handed to the engine for the count of hardware
//! brakes, the gate those pass through, a watch's look that sets a raised
//! limit aside, and the put-back of a raised limit at a Windows shutdown.
//! On an engine with one GPU on the engine crate's fake backend: its
//! controls and its limiter reasons live in memory, and the ceiling in force
//! is an override journal made up in memory and saved to the test's own
//! temporary folder. No hardware is touched, and no registry value is
//! created, changed or deleted anywhere.

use std::fs;
use std::path::PathBuf;

use gt_core::{ControlId, GpuId, IncidentKind, LimiterReason, TuningStatus};
use gt_engine::testing::{FakeControls, FakeLimiter};
use gt_engine::{ApplyLevel, SampleEvent};

use super::*;
use crate::testing::{raised_engine_sampled, temp_dir, unique_gpu, wait_for};

/// An engine in the slot over one GPU with the laptop's controls, the
/// board power maximum reported at 200 W, a ceiling of 200 W in force on a
/// factory 175 W, and samples whose limiter reasons `limiter` holds.
struct Raised {
    dir: PathBuf,
    gpu: String,
    controls: FakeControls,
    limiter: FakeLimiter,
    slot: Arc<EngineSlot>,
    engine: Arc<Engine>,
}

impl Raised {
    fn new(tag: &str) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        let controls = FakeControls::laptop();
        controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
        let limiter = FakeLimiter::default();
        let engine =
            raised_engine_sampled(&dir, &gpu, &controls, (175_000, 200_000), None, Some(&limiter));
        let slot = Arc::new(EngineSlot::new());
        let (engine, _) = slot.install(engine);
        Self { dir, gpu, controls, limiter, slot, engine }
    }

    fn id(&self) -> GpuId {
        GpuId::new(&self.gpu)
    }

    /// The power limit applied at `mw` by an elevated administrator.
    fn apply(&self, mw: u32) {
        let values = TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() };
        self.engine.apply(&self.id(), &values, ApplyLevel::Override).unwrap();
        assert_eq!(self.power(), Some(i64::from(mw)));
    }

    fn power(&self) -> Option<i64> {
        self.controls.power_limit().current()
    }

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
fn the_samples_of_the_sampler_reach_the_engine_and_five_brakes_set_a_raised_limit_aside() {
    let raised = Raised::new("brake-feed");
    raised.apply(190_000);
    let mut samples = Samples::default();
    // Clean samples: counted and let go, nothing written.
    raised.limiter.set(Some(&[LimiterReason::Power]));
    let mut fed = 0;
    wait_for("clean samples", || {
        fed += feed_brakes(&raised.engine, &raised.slot, samples.of(&raised.engine));
        fed >= 6
    });
    assert_eq!(raised.power(), Some(190_000));
    // The hardware power brake from now on: within a few samples of the
    // engine's sampler (250 ms apart here) the limit is set aside.
    raised.limiter.set(Some(&[LimiterReason::Power, LimiterReason::PowerBrake]));
    wait_for("the set aside", || {
        feed_brakes(&raised.engine, &raised.slot, samples.of(&raised.engine));
        !raised.engine.holds_raised_limit(&raised.id())
    });
    assert_eq!(raised.power(), Some(175_000), "put back");
    let state = raised.engine.tuning_state(&raised.id());
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::SetAside));
    let line = raised.lines("safeguard for").remove(0);
    assert!(line.contains("was set aside: the GPU reported a hardware power brake or a hardware thermal slowdown in 5 samples in a row; what was applied was put back at once, to 175.0 W; it was applied by hand, not from a profile"), "{line}");
    // More braking samples with nothing raised applied do nothing.
    let (writes, mut fed) = (raised.controls.writes().len(), 0);
    wait_for("more samples", || {
        fed += feed_brakes(&raised.engine, &raised.slot, samples.of(&raised.engine));
        fed >= 6
    });
    assert_eq!(raised.controls.writes().len(), writes);
    raised.tidy();
}

#[test]
fn once_the_service_is_stopping_the_samples_are_let_go_unread() {
    let raised = Raised::new("brake-stopping");
    raised.apply(190_000);
    let mut samples = Samples::default();
    samples.of(&raised.engine);
    raised.limiter.set(Some(&[LimiterReason::ThermalHardware]));
    raised.slot.end_tuning();
    // Seconds of braking samples: refused at the gate, nothing written.
    for _ in 0..12 {
        thread::sleep(Duration::from_millis(150));
        assert_eq!(feed_brakes(&raised.engine, &raised.slot, samples.of(&raised.engine)), 0);
    }
    assert_eq!(raised.power(), Some(190_000));
    assert!(raised.engine.holds_raised_limit(&raised.id()));
    raised.engine.revert(&raised.id()).unwrap();
    raised.tidy();
}

#[test]
fn a_new_engine_is_subscribed_to_again() {
    let first = Raised::new("brake-swap-a");
    let second = Raised::new("brake-swap-b");
    let mut samples = Samples::default();
    wait_for("samples of the first", || samples.of(&first.engine).recv_timeout(Duration::from_secs(2)).is_ok());
    // Another engine: its own samples, the first's no longer.
    let mut seen = Vec::new();
    wait_for("samples of the second", || {
        if let Ok(SampleEvent::Gpu { gpu, .. }) = samples.of(&second.engine).recv_timeout(Duration::from_secs(2)) {
            seen.push(gpu);
        }
        seen.len() >= 3
    });
    assert!(seen.iter().all(|gpu| gpu.as_str() == second.gpu), "{seen:?}");
    first.tidy();
    second.tidy();
}

#[test]
fn the_watch_feeds_the_samples_and_logs_the_set_aside() {
    let raised = Raised::new("brake-watch");
    raised.apply(190_000);
    let stop = Stop::new();
    let watch = Watch {
        slot: Arc::clone(&raised.slot),
        stop: Arc::clone(&stop),
        every: Duration::from_secs(3_600),
        poll: Duration::from_millis(10),
        settle_after: START_UP_SURVIVAL,
        check_after: gt_engine::OVERRIDE_CHECK_AFTER,
        discovery_minute: DISCOVERY_MINUTE,
    };
    let thread = watch.spawn().unwrap();
    raised.limiter.set(Some(&[LimiterReason::ThermalHardware]));
    wait_for("the set aside", || !raised.lines("safeguard for").is_empty());
    assert_eq!(raised.power(), Some(175_000));
    stop.request();
    wait_for("the watch to end", || thread.is_finished());
    thread.join().unwrap();
    raised.tidy();
}

#[test]
fn a_look_logs_the_set_aside_of_a_raised_limit_found_changed_and_not_a_drop() {
    let raised = Raised::new("look-aside");
    raised.apply(190_000);
    // A driver reset: the policy reads the raised maximum.
    raised.controls.power_limit().set_current(200_000);
    assert_eq!(look(&raised.engine), 1);
    assert_eq!(raised.power(), Some(175_000), "put back");
    let aside = raised.lines("safeguard for");
    assert!(aside.iter().any(|line| line.contains("changed behind GPUTuner's back")), "{aside:?}");
    assert!(raised.lines("is gone").is_empty(), "no drop line for a set aside");
    raised.tidy();
}

/// The engine has closed its hardware for a display adapter's restart. A
/// stop of the service alone leaves the raised limit's entry for the next
/// start; a shutdown of Windows closes it without writing to hardware,
/// so that the next start does not take it for a crash and set the
/// profile aside (which it did until 2026-12-02).
#[test]
fn a_windows_shutdown_while_the_engine_is_closed_closes_a_raised_entry_and_writes_no_hardware() {
    let raised = Raised::new("shutdown-closed");
    raised.apply(190_000);
    let _ = raised.engine.close_hardware(Duration::from_secs(1));
    assert!(raised.engine.is_closed());
    let writes = raised.controls.writes();
    let closed_line = "Windows is shutting down while the engine has closed its hardware";

    settle_at_stop(&raised.slot, Stopping::Requested);
    assert_eq!(raised.engine.tuning_state(&raised.id()).status, TuningStatus::Applied);
    assert!(raised.lines(closed_line).is_empty(), "a stop alone leaves the entry");

    settle_at_stop(&raised.slot, Stopping::Shutdown);
    assert_eq!(raised.controls.writes(), writes, "nothing is written to hardware");
    assert_eq!(raised.engine.tuning_state(&raised.id()).status, TuningStatus::None);
    assert_eq!(raised.lines(closed_line).len(), 1);
    raised.tidy();
}

#[test]
fn a_windows_shutdown_puts_a_raised_limit_back_and_leaves_any_other_as_it_is() {
    let raised = Raised::new("shutdown-raised");
    raised.apply(190_000);
    settle_at_stop(&raised.slot, Stopping::Shutdown);
    assert_eq!(raised.power(), Some(175_000));
    assert_eq!(raised.engine.tuning_state(&raised.id()).status, TuningStatus::None);
    let lines = raised.lines(SHUTDOWN_PUTS_BACK_RAISED);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(raised.lines("was put back: power_limit 175.0 W").len(), 1);
    raised.tidy();

    // Within the factory range nothing is written, as before.
    let within = Raised::new("shutdown-within");
    let values = TuningValues { power_limit_mw: Some(160_000), ..TuningValues::default() };
    within.engine.apply(&within.id(), &values, ApplyLevel::Tune).unwrap();
    let writes = within.controls.writes();
    settle_at_stop(&within.slot, Stopping::Shutdown);
    assert_eq!(within.controls.writes(), writes);
    assert_eq!(within.controls.get(ControlId::PowerLimit).unwrap().current(), Some(160_000));
    assert_eq!(within.engine.tuning_state(&within.id()).status, TuningStatus::Applied);
    assert_eq!(within.lines("is left as it is and nothing is written").len(), 1);
    within.tidy();
}

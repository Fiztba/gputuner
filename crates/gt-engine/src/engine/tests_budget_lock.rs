//! The budget's operation and the calls around it, with fakes throughout: a
//! power plan in memory, one GPU whose highest limit is 175 W behind a
//! backend whose reads of the controls can be made to hang, an adapter of
//! 330 W and a reserve of 31 W. Here: the budget's passes make no vendor
//! call at all, so neither they nor a stop's end of a calibration wait
//! behind a read of the GPU's controls that hangs; and a request queued
//! behind the operation decides on the figures as they are once it holds it
//! (the rating stored meanwhile). No real power plan is read or written, no
//! driver is called.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Condvar, Mutex as StdMutex};
use std::thread;
use std::time::{Duration, Instant};

use gt_core::{
    BackendDescription, CapabilitySet, ControlReading, ExternalModification, GpuBackend, GpuError,
    GpuLimits, Partial, PowerReading, TelemetrySample, TuningValues, VfCurve,
};

use super::tests::temp_dir;
use super::tests::test_trust;
use super::tests_budget::{budget_engine_over, on_mains, refused, BudgetRig, START_MS, WHO};
use super::*;
use crate::budget::{file, BudgetFile};
use crate::discovery::Guarded;
use crate::testing::{identity, laptop_groups, Fake, FakeBusy, FakeControls, FakeLoad, FakePowerPlan};

/// A gate a fake call waits at once it is armed: one call waits until the
/// test opens it.
#[derive(Clone, Default)]
pub(super) struct Hold(Arc<(StdMutex<HoldState>, Condvar)>);

#[derive(Default)]
struct HoldState {
    armed: bool,
    waiting: bool,
    open: bool,
}

impl Hold {
    /// The next call waits until [`Hold::open`].
    pub(super) fn arm(&self) {
        let mut state = self.0 .0.lock().unwrap();
        (state.armed, state.open) = (true, false);
    }

    /// What the fake call does: waits when armed, once.
    pub(super) fn pass_through(&self) {
        let (lock, wake) = &*self.0;
        let mut state = lock.lock().unwrap();
        if !state.armed {
            return;
        }
        state.armed = false;
        state.waiting = true;
        wake.notify_all();
        while !state.open {
            state = wake.wait(state).unwrap();
        }
        state.waiting = false;
    }

    /// Whether a call waits at the gate within `limit`.
    pub(super) fn until_waiting(&self, limit: Duration) -> bool {
        let (lock, wake) = &*self.0;
        let state = lock.lock().unwrap();
        let (state, _) = wake.wait_timeout_while(state, limit, |state| !state.waiting).unwrap();
        state.waiting
    }

    /// Lets the waiting call go, and every later one.
    pub(super) fn open(&self) {
        let (lock, wake) = &*self.0;
        let mut state = lock.lock().unwrap();
        (state.open, state.armed) = (true, false);
        wake.notify_all();
    }
}

/// The fake backend, whose reads of the controls wait at `hold`: a driver
/// call that hangs.
struct Slow {
    inner: Fake,
    hold: Hold,
}

impl GpuBackend for Slow {
    fn describe(&self) -> BackendDescription {
        self.inner.describe()
    }
    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
        self.inner.capabilities(gpu)
    }
    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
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
    fn read_controls(&self, gpu: &GpuId) -> Partial<Vec<ControlReading>> {
        self.hold.pass_through();
        self.inner.read_controls(gpu)
    }
    fn write_control(&self, gpu: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        self.inner.write_control(gpu, values)
    }
}

/// A rig over `g0` with the development laptop's controls behind a
/// backend whose reads of the controls wait at `hold`, the laptop's groups
/// of cores, the rating and the reserve entered, the budget still off.
fn slow_rig(name: &str, hold: &Hold) -> BudgetRig {
    let dir = temp_dir(name);
    file::save(&dir, &test_trust(), &BudgetFile::default()).unwrap();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    plan.set_groups(laptop_groups());
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(START_MS));
    let busy = FakeBusy::reading(Some(100.0));
    let inner = Fake { name: "fake", controls: Some(FakeControls::laptop()), ..Fake::default() };
    let gpu = DiscoveredGpu {
        identity: identity("g0", 0x10de, "1.0"),
        backend: Guarded::new(Box::new(Slow { inner, hold: hold.clone() })),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    let engine = budget_engine_over(&dir, &plan, &load, &clock, &busy, vec![gpu]);
    let rig = BudgetRig::over(dir, plan, load, clock, busy, engine);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig
}

/// Hands `engine` `g0`'s sample drawing `gpu_mw` and the system sample of
/// `second` on mains with the package drawing `cpu` and the battery
/// discharging by Windows' flag when `flag`, the clock at that second: one
/// pass.
fn pass_on(
    engine: &Engine,
    clock: &std::sync::atomic::AtomicU64,
    second: u64,
    cpu: u32,
    gpu_mw: u32,
    flag: bool,
) -> Vec<String> {
    clock.store(START_MS + second * 1_000, Ordering::SeqCst);
    let sample = TelemetrySample { power_mw: Some(gpu_mw), power_limit_mw: Some(175_000), ..TelemetrySample::empty(0) };
    engine.calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample });
    let stamped = SystemSample {
        timestamp_ms: START_MS + second * 1_000,
        discharging: Some(flag),
        ..on_mains(Some(cpu))
    };
    engine.calibration_sample(&SampleEvent::System { sample: stamped })
}

#[test]
fn no_pass_and_no_stop_waits_behind_a_read_of_the_gpus_controls_that_hangs() {
    let hold = Hold::default();
    let rig = slow_rig("budget-lock-stop", &hold);
    pass_on(&rig.engine, &rig.clock, 0, 100_000, 150_000, false);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    // Every read of the controls hangs from now on, as a driver call can.
    hold.arm();
    let (engine, clock) = (&rig.engine, &*rig.clock);
    thread::scope(|scope| {
        // A minute and more of passes, the flag's proof and the hold among
        // them: none reads the controls.
        let (send, passed) = mpsc::channel();
        scope.spawn(move || {
            for second in 1..=70 {
                pass_on(engine, clock, second, 100_000, 150_000, second >= 62);
            }
            send.send(()).unwrap();
        });
        let passed = passed.recv_timeout(Duration::from_secs(10));
        // The stop's end of a calibration, with none under way: at once.
        let (send, ended) = mpsc::channel();
        scope.spawn(move || send.send(engine.end_calibration("for a stop of the service")).unwrap());
        let ended = ended.recv_timeout(Duration::from_secs(2));
        // A switch-off, which ends the hold: at once too.
        let (send, off) = mpsc::channel();
        scope.spawn(move || send.send(engine.set_budget_enabled(false, WHO).map(|change| change.lines)).unwrap());
        let off = off.recv_timeout(Duration::from_secs(2));
        hold.open();
        passed.expect("a pass waited for a read of the GPU's controls");
        let lines = ended.expect("the stop's end of a calibration waited");
        assert_eq!(lines, ["calibration: none is under way, so none is ended for a stop of the service"]);
        let lines = off.expect("a switch-off waited").unwrap();
        assert!(lines.iter().any(|line| line.contains("switched off by")), "{lines:?}");
    });
    assert!(!hold.until_waiting(Duration::from_millis(50)), "nothing read the controls");
    rig.finish();
}

#[test]
fn a_request_queued_behind_the_budgets_operation_judges_on_the_rating_stored_meanwhile() {
    let hold = Hold::default();
    let rig = slow_rig("budget-lock-rating", &hold);
    pass_on(&rig.engine, &rig.clock, 0, 100_000, 150_000, false);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    let (engine, clock) = (&rig.engine, &*rig.clock);
    for second in 1..=63 {
        pass_on(engine, clock, second, 100_000, 150_000, second >= 62);
    }
    // The third flagged pass holds the operation while it writes the hold,
    // and that write waits.
    let writes = Hold::default();
    let at_write = writes.clone();
    rig.plan.before_each_write(move |_, _| at_write.pass_through());
    writes.arm();
    thread::scope(|scope| {
        let proof = scope.spawn(move || pass_on(engine, clock, 64, 100_000, 150_000, true));
        assert!(writes.until_waiting(Duration::from_secs(10)), "the proof writes the hold");
        // A limit of 320 W asked for, which waits for the operation; under
        // the 330 W rating it would be taken.
        let limit = scope.spawn(move || engine.set_total_draw_limit(Some(320_000), WHO));
        thread::sleep(Duration::from_millis(300));
        // Meanwhile a client stores a rating of 300 W.
        let rating = scope.spawn(move || engine.store_adapter_rating(Some(300_000)).map(|(_, lines)| lines));
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.settings().adapter_rating_mw != Some(300_000) {
            assert!(Instant::now() < deadline, "the rating is stored within 10 s");
            thread::sleep(Duration::from_millis(5));
        }
        writes.open();
        proof.join().unwrap();
        rating.join().unwrap().unwrap();
        // Judged on 300 W: above the rating, refused.
        refused(limit.join().unwrap(), "limit_refused");
    });
    assert_eq!(rig.file().total_draw_limit_mw, None);
    rig.finish();
}

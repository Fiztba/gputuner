//! The budget's operation and the calls around it, with fakes throughout: a
//! power plan in memory, one GPU whose highest limit is 175 W behind a
//! backend whose reads of the controls can be made to hang, the stored
//! curve, an adapter of 330 W and a reserve of 31 W. Here: no vendor call is
//! made with the budget's operation held, so a stop's end of a calibration
//! does not wait behind a read of the GPUs' limits that hangs; and a request
//! queued behind the operation decides on the figures as they are once it
//! holds it (the rating stored meanwhile). No real power plan is read or
//! written, no driver is called.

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
use super::tests_budget::{budget_engine_over, curve_file, on_mains, BudgetRig, START_MS, WHO};
use super::*;
use crate::budget::file;
use crate::discovery::Guarded;
use crate::testing::{identity, Fake, FakeBusy, FakeControls, FakeLoad, FakePowerPlan};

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
/// backend whose reads of the controls wait at `hold`, the curve stored,
/// the rating and the reserve entered, the budget still off.
fn slow_rig(name: &str, hold: &Hold) -> BudgetRig {
    let dir = temp_dir(name);
    file::save(&dir, &test_trust(), &curve_file()).unwrap();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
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
/// `second` on mains with the package drawing `cpu`, the clock at that
/// second: one pass.
fn pass_on(engine: &Engine, clock: &std::sync::atomic::AtomicU64, second: u64, cpu: u32, gpu_mw: u32) -> Vec<String> {
    clock.store(START_MS + second * 1_000, Ordering::SeqCst);
    let sample = TelemetrySample { power_mw: Some(gpu_mw), power_limit_mw: Some(175_000), ..TelemetrySample::empty(0) };
    engine.calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample });
    let stamped = SystemSample { timestamp_ms: START_MS + second * 1_000, ..on_mains(Some(cpu)) };
    engine.calibration_sample(&SampleEvent::System { sample: stamped })
}

#[test]
fn a_stop_does_not_wait_behind_a_read_of_the_gpus_limits_that_hangs() {
    let hold = Hold::default();
    let rig = slow_rig("budget-lock-stop", &hold);
    rig.engine.set_budget_enabled(true, WHO).unwrap();
    assert_eq!(rig.cap(), Some(3_200));
    pass_on(&rig.engine, &rig.clock, 1, 100_000, 150_000);
    // Ten seconds after the read at the switch-on, the clamp's pass reads
    // the GPUs' limits again: that read hangs, as a driver call can.
    hold.arm();
    let (engine, clock) = (&rig.engine, &*rig.clock);
    thread::scope(|scope| {
        let pass = scope.spawn(move || pass_on(engine, clock, 12, 100_000, 150_000));
        assert!(hold.until_waiting(Duration::from_secs(10)), "the pass reads the GPUs' limits again");
        // The stop's end of a calibration, with none under way: it must not
        // wait for that read (the stop has five seconds for everything).
        let (send, ended) = mpsc::channel();
        scope.spawn(move || send.send(engine.end_calibration("for a stop of the service")).unwrap());
        let ended = ended.recv_timeout(Duration::from_secs(2));
        hold.open();
        let lines = ended.expect("the stop's end of a calibration waited for a read of the GPUs' limits");
        assert_eq!(lines, ["calibration: none is under way, so none is ended for a stop of the service"]);
        // So does a switch-off, which takes the budget's cap away: it does
        // not wait for a read either.
        pass.join().unwrap();
    });
    hold.arm();
    thread::scope(|scope| {
        let pass = scope.spawn(move || pass_on(engine, clock, 24, 100_000, 150_000));
        assert!(hold.until_waiting(Duration::from_secs(10)), "the pass reads the GPUs' limits again");
        let (send, off) = mpsc::channel();
        scope.spawn(move || send.send(engine.set_budget_enabled(false, WHO).map(|change| change.lines)).unwrap());
        let off = off.recv_timeout(Duration::from_secs(2));
        hold.open();
        let lines = off.expect("a switch-off waited for a read of the GPUs' limits").unwrap();
        assert!(lines.iter().any(|line| line.contains("switched off by")), "{lines:?}");
        // The pass that read before the switch-off writes no cap after it.
        let lines = pass.join().unwrap();
        assert_eq!(rig.cap(), None, "{lines:?}");
    });
    assert_eq!(rig.plan.caps(crate::testing::BALANCED), Some([0; 3]));
    rig.finish();
}

#[test]
fn a_pass_queued_behind_the_budgets_operation_judges_on_the_rating_stored_meanwhile() {
    let hold = Hold::default();
    let rig = slow_rig("budget-lock-rating", &hold);
    // The switch-on holds the operation while it writes the standing cap,
    // and that write waits.
    let writes = Hold::default();
    let at_write = writes.clone();
    rig.plan.before_each_write(move |_, _| at_write.pass_through());
    writes.arm();
    let (engine, clock) = (&rig.engine, &*rig.clock);
    thread::scope(|scope| {
        let on = scope.spawn(move || engine.set_budget_enabled(true, WHO));
        assert!(writes.until_waiting(Duration::from_secs(10)), "the switch-on writes the standing cap");
        // A pass at second 5 has its figures, and waits for the operation.
        let pass = scope.spawn(move || pass_on(engine, clock, 5, 100_000, 150_000));
        thread::sleep(Duration::from_millis(300));
        // Meanwhile a client stores a rating of 300 W.
        let rating = scope.spawn(move || engine.store_adapter_rating(Some(300_000)).map(|(_, lines)| lines));
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.settings().adapter_rating_mw != Some(300_000) {
            assert!(Instant::now() < deadline, "the rating is stored within 10 s");
            thread::sleep(Duration::from_millis(5));
        }
        writes.open();
        on.join().unwrap().unwrap();
        rating.join().unwrap().unwrap();
        // The pass judged on 300 W: an allowance of 269 W and a share of
        // 94 W beside the GPU's 175 W, not the 124 W of 330 W.
        let lines = pass.join().unwrap();
        assert!(lines.iter().any(|line| line.contains("share is 94.0 W")), "{lines:#?}");
    });
    rig.finish();
}

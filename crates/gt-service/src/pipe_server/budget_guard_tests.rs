//! The drain guard over a real pipe, on a private pipe name per test: the
//! watch's passes through the gate for changes, a proof's hold written
//! through the CPU limits' seam with the `budget` event and the log's
//! lines, the newest drain in the state and the file, a switch-off that
//! ends the hold, and the `budget` event's example as the engine gives it
//! from its numbers. The power plan, the load and the clock are fakes: no
//! real power plan is read or written, no core is kept busy, and every file
//! goes to a temporary folder. The sampler's passes are handed to the
//! engine by the test, as the service's watch hands them over.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gt_core::budget::BudgetState;
use gt_core::guard::{DrainSign, GuardStatus};
use gt_core::{GpuId, SystemSample, TelemetrySample};
use gt_engine::budget::{file, BudgetFile};
use gt_engine::testing::{laptop_groups, FakeControls, FakeLoad, FakePowerPlan};
use gt_engine::{Engine, SampleEvent};
use gt_ipc::methods as m;
use serde_json::{json, Value};

use super::tuning_tests::schema;
use super::wire_tests::{Client, Server};
use super::Identify;
use crate::log;
use crate::testing::{
    administrator, budget_engine_over, cap_plan, controls_gpu, standard_user, temp_dir, test_trust,
    unique_plan,
};

/// A server whose engine has one GPU, `g0`, with the development laptop's
/// controls, a power plan with the laptop's two groups of cores (class 1 up
/// to 5400 MHz, class 0 up to 4000 MHz), a load and a clock in memory, and
/// a numbers' file in a temporary folder from the start.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    clock: Arc<AtomicU64>,
    server: Server,
}

impl Rig {
    fn start(tag: &str, identify: Arc<Identify>, numbers: &BudgetFile) -> Self {
        let dir = temp_dir(tag);
        file::save(&dir, &test_trust(), numbers).unwrap();
        let plan = cap_plan(&unique_plan(), &unique_plan());
        plan.set_groups(laptop_groups());
        plan.set_top(1, Some(5_400));
        plan.set_top(0, Some(4_000));
        let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
        let gpus = vec![controls_gpu("g0", &FakeControls::laptop())];
        let engine = budget_engine_over(&dir, &plan, &load, &clock, gpus);
        engine.set_adapter_rating(Some(330_000)).unwrap();
        let server = Server::start(tag, Some(engine), identify);
        Self { dir, plan, clock, server }
    }

    fn engine(&self) -> Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// The pass of `unix_s` as the service's watch hands it over, through
    /// the gate for changes, its lines logged: `g0` drawing `gpu`, the
    /// package `cpu`, on mains, the battery at rest at 16.185 V and
    /// discharging by Windows' flag when `discharging`, class 0 at 3412 MHz
    /// and class 1 at 4387 MHz. Returns how many samples were handed on.
    fn watched_pass(&self, unix_s: u64, cpu: u32, gpu: u32, discharging: bool) -> usize {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let (send, samples) = mpsc::channel();
        let sample = TelemetrySample {
            power_mw: Some(gpu),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        send.send(SampleEvent::Gpu { gpu: GpuId::new("g0"), sample }).unwrap();
        let sample = SystemSample {
            on_ac: Some(true),
            battery_present: Some(true),
            discharging: Some(discharging),
            battery_percent: Some(100),
            battery_voltage_mv: Some(16_185),
            cpu_package_power_mw: Some(cpu),
            cpu_class_mhz: Some([Some(3_412), Some(4_387), None]),
            ..SystemSample::empty(unix_s * 1_000)
        };
        send.send(SampleEvent::System { sample }).unwrap();
        crate::applied::feed_calibration(&self.engine(), &self.server.ctx.slot, &samples)
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The numbers of the wire example `name`'s state, as the file holds them,
/// and the state.
fn numbers_of(name: &str, path: &[&str]) -> (BudgetFile, Value) {
    let mut example = schema(name);
    for key in path {
        example = example[*key].clone();
    }
    let state: BudgetState = serde_json::from_value(example.clone()).unwrap();
    let numbers = BudgetFile {
        reserve: state.reserve,
        last_calibration: state.last_calibration,
        enabled: state.enabled,
        total_draw_limit_mw: state.total_draw_limit_mw,
        last_drain: state.guard.last_drain,
        ..BudgetFile::default()
    };
    (numbers, example)
}

/// The first `budget` event `client` is sent for which `wanted` holds.
fn budget_event(client: &mut Client, wanted: impl Fn(&BudgetState) -> bool) -> BudgetState {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = client.event();
        if event.event == m::BUDGET_EVENT {
            let state: BudgetState = serde_json::from_value(event.data["state"].clone()).unwrap();
            if wanted(&state) {
                return state;
            }
        }
        assert!(Instant::now() < deadline, "no budget event with the state wanted arrived");
    }
}

#[test]
fn a_proof_holds_the_cpu_through_the_gate_tells_the_clients_and_a_switch_off_ends_it() {
    const WHO: &str = "S-1-5-21-8-8-10-1001";
    let (numbers, _) = numbers_of("budget.event.json", &["data", "state"]);
    let rig = Rig::start("guard-hold", administrator(WHO), &numbers);
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();
    const T0: u64 = 1_762_791_100;
    // The battery is read first; then the budget goes on.
    assert_eq!(rig.watched_pass(T0, 110_000, 170_000, false), 2);
    let on = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": true })).state;
    assert!(on.enabled);
    // A minute to settle, then three readings discharging on mains with
    // 280 W for the pair, 311 W with the reserve.
    for second in 1..=61 {
        assert_eq!(rig.watched_pass(T0 + second, 110_000, 170_000, false), 2);
    }
    assert_eq!(rig.engine().budget_state().guard.status, GuardStatus::Watching);
    for second in 62..65 {
        assert_eq!(rig.watched_pass(T0 + second, 110_000, 170_000, true), 2);
    }
    let sign = "budget: drain sign: the battery discharging on mains. The guard steps the CPU down: \
                performance cores at 4100 MHz, efficiency cores at 3200 MHz.";
    assert_eq!(log::capture::containing(sign).len(), 1);
    let told = budget_event(&mut listener, |state| state.guard.hold.is_some());
    assert_eq!(told.guard.status, GuardStatus::SteppingDown);
    let drain = told.guard.last_drain.expect("the newest drain");
    assert_eq!(drain.sign, DrainSign::Discharging);
    assert_eq!(rig.engine().budget_state().guard.last_drain.map(|drain| drain.sign), Some(DrainSign::Discharging));
    let stored = file::load(&rig.dir, &test_trust()).unwrap();
    assert_eq!(stored.last_drain.map(|drain| drain.sign), Some(DrainSign::Discharging));
    assert!(rig.plan.class_writes().iter().any(|(_, class, mhz)| (*class, *mhz) == (1, 4_100)));
    // A reader sees it too.
    assert!(client.ok::<m::GetBudget>(json!({})).state.guard.hold.is_some());

    // Off: the hold ends at once, through the gate, and the log says why.
    let state = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": false })).state;
    assert_eq!((state.enabled, state.guard.status, state.guard.hold.is_some()), (false, GuardStatus::Off, false));
    assert_eq!(log::capture::containing("budget: the guard's hold ends: the budget was switched off").len(), 1);
    rig.finish();
}

#[test]
fn the_budget_events_example_reads_as_the_engine_gives_it_from_its_numbers() {
    // The budget off, a measured reserve, and one pass: the package at 11.2
    // W and the GPU at rest.
    let (numbers, example) = numbers_of("budget.event.json", &["data", "state"]);
    assert!(!numbers.enabled);
    let rig = Rig::start("guard-example", standard_user("S-1-5-21-8-8-10-4001"), &numbers);
    assert_eq!(rig.watched_pass(1_762_791_000, 11_200, 0, false), 2);
    let mut client = rig.server.connect();
    let raw = client.call(m::GetBudget::NAME, json!({})).outcome.unwrap();
    assert_eq!(raw["state"], example);
    assert!(rig.plan.writes().is_empty() && rig.plan.class_writes().is_empty());
    rig.finish();
}

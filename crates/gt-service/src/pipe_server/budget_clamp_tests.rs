//! Switching the adapter power budget and its total draw limit over a real
//! pipe, on a private pipe name per test: `set_budget_enabled` and
//! `set_total_draw_limit` against their wire examples, who may call them,
//! their error codes and sentences, the log's lines, and a start of the
//! service with the budget on. The power plan, the load and the clock are
//! fakes: no real power plan is read or written, no core is kept busy, and
//! every file goes to a temporary folder. The sampler's passes are handed
//! to the engine by the test, as the service's watch hands them over.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gt_core::budget::BudgetState;
use gt_core::guard::GuardStatus;
use gt_core::{GpuId, SystemSample, TelemetrySample};
use gt_engine::budget::{file, BudgetFile};
use gt_engine::testing::{FakeControls, FakeLoad, FakePowerPlan};
use gt_engine::{Engine, SampleEvent};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::json;

use super::tuning_tests::schema;
use super::wire_tests::Server;
use super::Identify;
use crate::log;
use crate::slot::EngineSlot;
use crate::stop::Stop;
use crate::supervisor::recover_tuning;
use crate::testing::{
    administrator, budget_engine, budget_engine_over, cap_plan, controls_gpu, standard_user,
    temp_dir, test_trust, unique_plan,
};

/// A server whose engine has one GPU, `g0`, with the development laptop's
/// controls, a power plan, a load and a clock in memory, its folder in a
/// temporary folder that may hold a numbers' file from the start.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    clock: Arc<AtomicU64>,
    server: Server,
}

impl Rig {
    fn start(tag: &str, identify: Arc<Identify>, numbers: Option<BudgetFile>) -> Self {
        let dir = temp_dir(tag);
        if let Some(numbers) = numbers {
            file::save(&dir, &test_trust(), &numbers).unwrap();
        }
        let plan = cap_plan(&unique_plan(), &unique_plan());
        let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
        let gpus = vec![controls_gpu("g0", &FakeControls::laptop())];
        let engine = budget_engine_over(&dir, &plan, &load, &clock, gpus);
        let server = Server::start(tag, Some(engine), identify);
        Self { dir, plan, clock, server }
    }

    fn engine(&self) -> Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// The pass of `unix_s`: `g0` drawing `gpu` under a limit of 175 W, the
    /// package `cpu`, on mains with a battery at rest. Returns the lines the
    /// engine answers.
    fn pass(&self, unix_s: u64, cpu: u32, gpu: u32) -> Vec<String> {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let engine = self.engine();
        let sample = TelemetrySample {
            power_mw: Some(gpu),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        assert!(engine.calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample }).is_empty());
        let sample = SystemSample {
            on_ac: Some(true),
            battery_present: Some(true),
            discharging: Some(false),
            battery_percent: Some(100),
            battery_voltage_mv: Some(16_185),
            cpu_package_power_mw: Some(cpu),
            ..SystemSample::empty(unix_s * 1_000)
        };
        engine.calibration_sample(&SampleEvent::System { sample })
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The numbers the wire examples of `set_budget_enabled` and
/// `set_total_draw_limit` show, as the file holds them, with the budget off.
fn example_numbers() -> BudgetFile {
    let example = schema("set_budget_enabled.response.json");
    let state: BudgetState = serde_json::from_value(example["result"]["state"].clone()).unwrap();
    BudgetFile { reserve: state.reserve, last_calibration: state.last_calibration, ..BudgetFile::default() }
}

/// The log lines that contain both `who` and `part`.
fn lines(who: &str, part: &str) -> Vec<String> {
    log::capture::containing(who).into_iter().filter(|line| line.contains(part)).collect()
}

#[test]
fn both_methods_answer_as_their_wire_examples_and_log_what_they_did() {
    const WHO: &str = "S-1-5-21-8-8-9-1001";
    let rig = Rig::start("budget-switch-wire", administrator(WHO), Some(example_numbers()));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    // The passes the examples were taken after: the package draws 64.1 W
    // beside the GPU's 78.5 W. The first reads the battery.
    const T0: u64 = 1_762_790_799;
    rig.pass(T0, 64_100, 78_500);
    let mut client = rig.server.connect();
    let state = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": true })).state;
    assert!(state.enabled);
    assert_eq!(lines(WHO, "budget: set_budget_enabled by S-1-5-21-8-8-9-1001 to on: done").len(), 1);
    assert_eq!(lines(WHO, "budget: switched on by S-1-5-21-8-8-9-1001: the drain guard watches").len(), 1);
    assert!(rig.plan.writes().is_empty() && rig.plan.class_writes().is_empty(), "switching on writes nothing");
    // The guard's first reading begins its minute.
    rig.pass(T0 + 1, 64_100, 78_500);
    let raw = client.call(m::SetTotalDrawLimit::NAME, schema("set_total_draw_limit.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("set_total_draw_limit.response.json")["result"]);
    let stored = lines(WHO, "budget: set_total_draw_limit by S-1-5-21-8-8-9-1001 to 300000 mW: stored");
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(lines(WHO, "budget: the total draw limit is 300.0 W, set by").len(), 1);
    // Settled; the limit back to the rating.
    for second in 2..=61 {
        rig.pass(T0 + second, 64_100, 78_500);
    }
    let state = client.ok::<m::SetTotalDrawLimit>(json!({ "mw": null })).state;
    assert_eq!((state.total_draw_limit_mw, state.limit_in_use_mw), (None, Some(330_000)));
    assert_eq!(state.guard.status, GuardStatus::Watching);
    // Asked again, it is on already: the answer is the state, as the example.
    let raw = client.call(m::SetBudgetEnabled::NAME, schema("set_budget_enabled.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("set_budget_enabled.response.json")["result"]);
    assert_eq!(lines(WHO, "budget: S-1-5-21-8-8-9-1001 asked for it on; it is on already").len(), 1);
    // Off, through the gate, and logged.
    let state = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": false })).state;
    assert_eq!((state.enabled, state.guard.status), (false, GuardStatus::Off));
    assert_eq!(lines(WHO, "budget: set_budget_enabled by S-1-5-21-8-8-9-1001 to off: done").len(), 1);
    assert!(rig.plan.writes().is_empty() && rig.plan.class_writes().is_empty());
    rig.finish();
}

#[test]
fn a_standard_user_may_neither_switch_the_budget_nor_set_its_limit() {
    let rig = Rig::start("budget-switch-access", standard_user("S-1-5-21-8-8-9-3001"), None);
    let mut client = rig.server.connect();
    for (method, params) in [
        (m::SetBudgetEnabled::NAME, json!({ "enabled": true })),
        (m::SetTotalDrawLimit::NAME, json!({ "mw": 300_000 })),
    ] {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::AccessDenied, "{method}");
    }
    for method in [Method::SetBudgetEnabled, Method::SetTotalDrawLimit] {
        assert_eq!(method.access(), gt_ipc::Access::Configure);
    }
    assert!(!client.ok::<m::GetBudget>(json!({})).state.enabled);
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

#[test]
fn every_refusal_has_its_code_and_its_sentence_and_is_logged() {
    const WHO: &str = "S-1-5-21-8-8-9-4001";
    let rig = Rig::start("budget-switch-refusals", administrator(WHO), None);
    let mut client = rig.server.connect();
    // Nothing to switch on with: each thing missing, in a short sentence.
    let error = client.refused(m::SetBudgetEnabled::NAME, json!({ "enabled": true }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(error.message, "No adapter rating. No system reserve. The battery has not been read yet.");
    // A limit with no rating, and one above it.
    let error = client.refused(m::SetTotalDrawLimit::NAME, json!({ "mw": 300_000 }));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    let error = client.refused(m::SetTotalDrawLimit::NAME, json!({ "mw": 331_000 }));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert!(error.message.contains("above the adapter's rating of 330.0 W"), "{}", error.message);
    // No reserve, the battery read.
    rig.pass(1_762_790_000, 20_000, 10_000);
    let error = client.refused(m::SetBudgetEnabled::NAME, json!({ "enabled": true }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotAvailable, "No system reserve."));
    // Params that are none.
    let error = client.refused(m::SetBudgetEnabled::NAME, json!({ "enabled": "yes" }));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    let refused = lines(WHO, "refused:");
    assert_eq!(refused.len(), 4, "{refused:?}");
    assert!(refused.iter().all(|line| line.contains("budget: ")), "{refused:?}");
    rig.finish();
}

#[test]
fn a_start_of_the_service_with_the_budget_on_says_that_the_guard_watches_and_writes_nothing() {
    let dir = temp_dir("budget-switch-start");
    let numbers = BudgetFile { enabled: true, ..example_numbers() };
    file::save(&dir, &test_trust(), &numbers).unwrap();
    let plan = cap_plan(&unique_plan(), &unique_plan());
    let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
    let engine = budget_engine(&dir, &plan, &load, &clock);
    let (slot, stop) = (EngineSlot::new(), Stop::new());
    let lines = recover_tuning(&engine, &slot, &stop);
    let said: Vec<&String> = lines.iter().filter(|line| line.starts_with("budget: ")).collect();
    assert_eq!(said, ["budget: on; the drain guard watches."], "{lines:?}");
    assert!(plan.writes().is_empty() && plan.class_writes().is_empty());
    let state = engine.budget_state();
    assert!(state.enabled);
    assert_eq!(state.guard.hold, None);
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

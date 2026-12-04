//! The adapter power budget's numbers and the reserve's calibration over a
//! real pipe, on a private pipe name per test: each method against its wire
//! example, who may call which, the error codes, the `budget` event and the
//! log's lines. The power plan, the load and the clock are fakes: no real
//! power plan is read or written, no core is kept busy, and every file goes
//! to a temporary folder. The sampler's passes are handed to the engine by
//! the test, as the service's watch hands them over.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::budget::BudgetState;
use gt_core::{GpuId, SystemSample, TelemetrySample};
use gt_engine::testing::{FakeControls, FakeLoad, FakePowerPlan};
use gt_engine::tuning::store::TuningStoreError;
use gt_engine::{BudgetError, Engine, SampleEvent};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Event, Method};
use serde_json::{json, Value};

use super::budget::{failure_for, BUDGET_FILE_NEEDS_RIGHTS};
use super::tuning_tests::schema;
use super::wire_tests::{Client, Server};
use super::Identify;
use crate::log;
use crate::testing::{
    administrator, budget_engine_over, cap_plan, controls_gpu, standard_user, temp_dir, unique_plan,
};

/// A server whose engine has one GPU, `g0`, with the development laptop's
/// controls, a power plan, a load and a clock in memory, its folder in a
/// temporary folder.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    load: FakeLoad,
    clock: Arc<AtomicU64>,
    server: Server,
}

impl Rig {
    fn start(tag: &str, identify: Arc<Identify>) -> Self {
        let dir = temp_dir(tag);
        let plan = cap_plan(&unique_plan(), &unique_plan());
        let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
        let gpus = vec![controls_gpu("g0", &FakeControls::laptop())];
        let engine = budget_engine_over(&dir, &plan, &load, &clock, gpus);
        Self { dir, plan, load, clock, server: Server::start(tag, Some(engine), identify) }
    }

    fn engine(&self) -> Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// Hands the engine `sample` as the sampler's pass at `unix_s`, after
    /// the sample of `g0` drawing `gpu` under its limit of 175 W.
    fn pass_with(&self, unix_s: u64, gpu: u32, sample: SystemSample) -> Vec<String> {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let draw = TelemetrySample {
            power_mw: Some(gpu),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        assert!(self.engine().calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample: draw }).is_empty());
        let sample = SystemSample { timestamp_ms: unix_s * 1_000, ..sample };
        self.engine().calibration_sample(&SampleEvent::System { sample })
    }

    /// As [`Rig::pass_with`], `g0` drawing nothing.
    fn pass(&self, unix_s: u64, sample: SystemSample) -> Vec<String> {
        self.pass_with(unix_s, 0, sample)
    }

    /// Moves the clock to `unix_s`.
    fn at(&self, unix_s: u64) {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn mains(cpu: u32) -> SystemSample {
    SystemSample {
        on_ac: Some(true),
        battery_present: Some(true),
        cpu_package_power_mw: Some(cpu),
        ..SystemSample::empty(0)
    }
}

fn battery(rate: i32, cpu: u32) -> SystemSample {
    SystemSample {
        on_ac: Some(false),
        battery_present: Some(true),
        discharging: Some(true),
        battery_rate_mw: Some(rate),
        battery_percent: Some(80),
        cpu_package_power_mw: Some(cpu),
        ..SystemSample::empty(0)
    }
}

/// The log lines that contain both `who` and `part`.
fn lines(who: &str, part: &str) -> Vec<String> {
    log::capture::containing(who).into_iter().filter(|line| line.contains(part)).collect()
}

/// The first `budget` event `client` is sent whose state is `wanted`;
/// samples and other changes on the way are skipped.
fn budget_event_with(client: &mut Client, wanted: &Value) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = client.event();
        if event.event == m::BUDGET_EVENT && &event.data["state"] == wanted {
            return event;
        }
        assert!(Instant::now() < deadline, "no budget event with the state wanted arrived");
    }
}

#[test]
fn get_budget_answers_as_its_wire_example_for_every_client() {
    let rig = Rig::start("budget-get", standard_user("S-1-5-21-8-8-8-1001"));
    // The battery is read; nothing else is known.
    rig.pass(1_762_790_500, mains(9_800));
    let mut client = rig.server.connect();
    let raw = client.call(m::GetBudget::NAME, schema("get_budget.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("get_budget.response.json")["result"]);
    // A missing `params` is no params.
    assert!(client.call(m::GetBudget::NAME, Value::Null).outcome.is_ok());
    rig.finish();
}

#[test]
fn start_cancel_and_the_reserve_answer_as_their_wire_examples_and_are_logged() {
    const WHO: &str = "S-1-5-21-8-8-8-2001";
    let rig = Rig::start("budget-start-cancel", administrator(WHO));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    rig.pass(1_762_790_600, battery(-40_000, 16_000));
    let mut client = rig.server.connect();

    let params = schema("start_calibration.request.json")["params"].clone();
    let raw = client.call(m::StartCalibration::NAME, params).outcome.unwrap();
    assert_eq!(raw, schema("start_calibration.response.json")["result"]);
    let asked = lines(WHO, "start_calibration by S-1-5-21-8-8-8-2001 of reserve: started");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(lines(WHO, "calibration: the system reserve started, for").len(), 1);
    // The reserve's idle phase makes no load.
    assert_eq!(rig.load.starts(), 0);

    rig.at(1_762_790_620);
    let params = schema("cancel_calibration.request.json")["params"].clone();
    let raw = client.call(m::CancelCalibration::NAME, params).outcome.unwrap();
    assert_eq!(raw, schema("cancel_calibration.response.json")["result"]);
    assert_eq!(lines(WHO, "cancel_calibration by S-1-5-21-8-8-8-2001: cancelled").len(), 1);
    let ended = lines(WHO, "was cancelled after 20 s; nothing was stored");
    assert_eq!(ended.len(), 1, "the end with its sentence and the account: {ended:?}");
    // Again: nothing under way, nothing changed, and the log says so.
    client.ok::<m::CancelCalibration>(json!({}));
    assert_eq!(lines(WHO, "no calibration was under way").len(), 1);

    // A reserve entered, after a pass on mains.
    rig.pass_with(1_762_790_700, 4_200, mains(9_800));
    let params = schema("set_system_reserve.request.json")["params"].clone();
    let raw = client.call(m::SetSystemReserve::NAME, params).outcome.unwrap();
    assert_eq!(raw, schema("set_system_reserve.response.json")["result"]);
    let stored = lines(WHO, "set_system_reserve by S-1-5-21-8-8-8-2001 to 35000 mW: stored");
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(lines(WHO, "budget: the system reserve is 35.0 W, entered by").len(), 1);
    // `null` forgets it.
    let state = client.ok::<m::SetSystemReserve>(json!({ "mw": null })).state;
    assert_eq!(state.reserve, None);
    rig.finish();
}

#[test]
fn a_standard_user_reads_the_budget_and_may_change_nothing() {
    let rig = Rig::start("budget-access", standard_user("S-1-5-21-8-8-8-4001"));
    rig.pass(1_762_790_600, mains(150_000));
    let mut client = rig.server.connect();
    assert_eq!(client.ok::<m::GetBudget>(json!({})).state.calibration, None);
    for (method, params) in [
        (m::StartCalibration::NAME, json!({ "step": "reserve" })),
        (m::CancelCalibration::NAME, json!({})),
        (m::SetSystemReserve::NAME, json!({ "mw": 30_000 })),
    ] {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::AccessDenied, "{method}");
    }
    for method in [Method::StartCalibration, Method::CancelCalibration, Method::SetSystemReserve] {
        assert_eq!(method.access(), gt_ipc::Access::Configure);
    }
    assert_eq!(Method::GetBudget.access(), gt_ipc::Access::Read);
    assert_eq!(rig.load.starts(), 0);
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

#[test]
fn every_refusal_has_its_code_and_its_sentence_and_is_logged() {
    const WHO: &str = "S-1-5-21-8-8-8-5001";
    let rig = Rig::start("budget-refusals", administrator(WHO));
    let mut client = rig.server.connect();
    rig.pass(1_762_790_600, mains(150_000));
    // The reserve on mains.
    let error = client.refused(m::StartCalibration::NAME, json!({ "step": "reserve" }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("unplug the power adapter"), "{}", error.message);
    // One at a time.
    rig.pass(1_762_790_601, battery(-40_000, 16_000));
    client.ok::<m::StartCalibration>(json!({ "step": "reserve" }));
    let error = client.refused(m::StartCalibration::NAME, json!({ "step": "reserve" }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("under way"), "{}", error.message);
    let error = client.refused(m::SetSystemReserve::NAME, json!({ "mw": 30_000 }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    client.ok::<m::CancelCalibration>(json!({}));
    // Out of bounds.
    let error = client.refused(m::SetSystemReserve::NAME, json!({ "mw": 1_999 }));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert!(error.message.contains("2 W"), "{}", error.message);
    // A step that is no step: the CPU minimum is gone too.
    for step in ["gpu", "cpu_minimum", "curve"] {
        let error = client.refused(m::StartCalibration::NAME, json!({ "step": step }));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{step}");
    }
    let refused = lines(WHO, "refused:");
    assert_eq!(refused.len(), 4, "{refused:?}");
    assert!(refused.iter().all(|line| line.contains("calibration: ")), "{refused:?}");
    rig.finish();

    // The numbers' file that cannot be written: as for the cap's journal.
    let unusable = TuningStoreError::Unusable { path: "x".into(), reason: "bad".into() };
    assert_eq!(failure_for(&BudgetError::Store(unusable), None).0, ErrorCode::Internal);
    let denied = std::io::Error::from_raw_os_error(5);
    let source = gt_platform::secure_dir::SecureDirError::Open(denied);
    let io = TuningStoreError::Io { path: "x".into(), source };
    let unelevated = gt_platform::token::TokenFacts {
        is_system: false,
        user_sid: "S-1-5-21-8-8-8-5001".into(),
        in_administrators_group: false,
        administrators_enabled: false,
        is_elevated: false,
    };
    let (code, message) = failure_for(&BudgetError::Store(io), Some(&unelevated));
    assert_eq!((code, message.as_str()), (ErrorCode::ServiceNotElevated, BUDGET_FILE_NEEDS_RIGHTS));
    for error in [
        BudgetError::Underway("u".into()),
        BudgetError::WrongState("w".into()),
        BudgetError::NotAvailable("n".into()),
    ] {
        assert_eq!(failure_for(&error, None).0, ErrorCode::NotAvailable);
    }
}

#[test]
fn every_subscriber_is_sent_the_budget_event_and_a_whole_reserve_ends_as_the_wire_example() {
    const WHO: &str = "S-1-5-21-8-8-8-6001";
    let rig = Rig::start("budget-event", administrator(WHO));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();

    // The reserve: 24 W idle, 31 W with every core busy; the pass that ends
    // it has the package at 11.2 W and the GPU at rest.
    let mut said = Vec::new();
    const T0: u64 = 1_762_790_700;
    rig.pass(T0, battery(-40_000, 16_000));
    client.ok::<m::StartCalibration>(json!({ "step": "reserve" }));
    for second in 0..=90 {
        let (rate, cpu) = match second {
            90 => (-40_000, 11_200),
            45.. => (-181_000, 150_000),
            _ => (-40_000, 16_000),
        };
        said.extend(rig.pass(T0 + second, battery(rate, cpu)));
    }
    let said_with = |part: &str| said.iter().filter(|line| line.contains(WHO) && line.contains(part)).count();
    assert_eq!(said_with("idle phase over"), 1, "{said:?}");
    assert_eq!(said_with("ended: the system reserve is 31.0 W"), 1, "{said:?}");
    assert!(!rig.load.running());

    let example = schema("budget.event.json");
    let event = budget_event_with(&mut listener, &example["data"]["state"]);
    assert_eq!(event.event, example["event"]);
    assert_eq!(event.data, example["data"]);
    let state: BudgetState = serde_json::from_value(event.data["state"].clone()).unwrap();
    assert_eq!(client.ok::<m::GetBudget>(json!({})).state, state);
    rig.finish();
}

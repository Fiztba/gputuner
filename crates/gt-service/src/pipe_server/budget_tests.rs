//! The adapter power budget's numbers and their calibration over a real
//! pipe, on a private pipe name per test: each method against its wire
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
/// controls (a power limit of 175 W in force, whose highest is 175 W), as
/// the wire examples have it, a power plan, a load and a clock in memory,
/// its folder in a temporary folder.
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
    /// the sample of `g0`, idle (it draws nothing that counts) under its
    /// limit of 175 W.
    fn pass(&self, unix_s: u64, sample: SystemSample) -> Vec<String> {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let gpu = TelemetrySample {
            power_mw: Some(0),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        assert!(self.engine().calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample: gpu }).is_empty());
        let sample = SystemSample { timestamp_ms: unix_s * 1_000, ..sample };
        self.engine().calibration_sample(&SampleEvent::System { sample })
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
    SystemSample { on_ac: Some(true), cpu_package_power_mw: Some(cpu), ..SystemSample::empty(0) }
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
    let mut client = rig.server.connect();
    let raw = client.call(m::GetBudget::NAME, schema("get_budget.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("get_budget.response.json")["result"]);
    // A missing `params` is no params.
    assert!(client.call(m::GetBudget::NAME, Value::Null).outcome.is_ok());
    rig.finish();
}

#[test]
fn start_and_cancel_answer_as_their_wire_examples_and_log_the_start_and_the_end() {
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
    rig.finish();
}

#[test]
fn set_system_reserve_answers_as_its_wire_example() {
    const WHO: &str = "S-1-5-21-8-8-8-3001";
    let rig = Rig::start("budget-reserve", administrator(WHO));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    rig.at(1_762_790_700);
    let mut client = rig.server.connect();
    let params = schema("set_system_reserve.request.json")["params"].clone();
    let raw = client.call(m::SetSystemReserve::NAME, params).outcome.unwrap();
    assert_eq!(raw, schema("set_system_reserve.response.json")["result"]);
    let stored = lines(WHO, "set_system_reserve by S-1-5-21-8-8-8-3001 to 35000 mW: stored");
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(lines(WHO, "the system reserve is 35.0 W, entered by").len(), 1);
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
        (m::StartCalibration::NAME, json!({ "step": "cpu_minimum" })),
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
    client.ok::<m::StartCalibration>(json!({ "step": "cpu_minimum" }));
    assert!(rig.load.running());
    let error = client.refused(m::StartCalibration::NAME, json!({ "step": "cpu_minimum" }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("under way"), "{}", error.message);
    let error = client.refused(m::SetSystemReserve::NAME, json!({ "mw": 30_000 }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    client.ok::<m::CancelCalibration>(json!({}));
    assert!(!rig.load.running());
    // Out of bounds.
    let error = client.refused(m::SetSystemReserve::NAME, json!({ "mw": 1_999 }));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert!(error.message.contains("2 W"), "{}", error.message);
    // A step that is no step.
    let error = client.refused(m::StartCalibration::NAME, json!({ "step": "gpu" }));
    assert_eq!(error.code, ErrorCode::InvalidParams);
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
        BudgetError::CapApplied("c".into()),
    ] {
        assert_eq!(failure_for(&error, None).0, ErrorCode::NotAvailable);
    }
}

#[test]
fn every_subscriber_is_sent_the_budget_event_and_both_numbers_end_as_the_wire_example() {
    const WHO: &str = "S-1-5-21-8-8-8-6001";
    let rig = Rig::start("budget-event", administrator(WHO));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    // A reserve entered first, so that the curve has an allowance (299 W) to
    // keep its headroom to; the measured one replaces it.
    rig.engine().set_system_reserve(Some(31_000), WHO).unwrap();
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();

    // The lines the passes give, which the service's watch logs.
    let mut said = Vec::new();
    let said_with = |said: &[String], part: &str| {
        said.iter().filter(|line| line.contains(WHO) && line.contains(part)).count()
    };
    // The curve, as the wire example has it; at 5000 MHz the package draws
    // 290 W, within 15 W of the allowance, so the curve ends at 4500 MHz.
    let draw = |cap: Option<u32>| match cap.unwrap_or(0) {
        1_000 => 26_000,
        1_500 => 34_000,
        2_000 => 47_000,
        2_500 => 66_000,
        3_000 => 87_000,
        3_500 => 120_000,
        4_000 => 152_000,
        4_500 => 153_000,
        _ => 290_000,
    };
    const T0: u64 = 1_762_790_449;
    rig.pass(T0, mains(16_000));
    client.ok::<m::StartCalibration>(json!({ "step": "cpu_minimum" }));
    for second in 1..=60 {
        let cap = rig.engine().cpu_cap_entry().map(|entry| entry.applied_mhz);
        said.extend(rig.pass(T0 + second, mains(draw(cap))));
    }
    assert_eq!(said_with(&said, "raised to 1500 MHz"), 1, "{said:?}");
    assert_eq!(said_with(&said, "ended: the CPU's curve is stored with 8 points"), 1, "{said:?}");
    assert!(rig.plan.writes().len() >= 2, "the cap was set and taken away");
    assert_eq!(rig.engine().cpu_cap_entry(), None);

    // The reserve: 24 W idle, 31 W with every core busy.
    rig.pass(1_762_790_700, battery(-40_000, 16_000));
    client.ok::<m::StartCalibration>(json!({ "step": "reserve" }));
    for second in 0..=90 {
        let (rate, cpu) = if second < 45 { (-40_000, 16_000) } else { (-181_000, 150_000) };
        said.extend(rig.pass(1_762_790_700 + second, battery(rate, cpu)));
    }
    assert_eq!(said_with(&said, "the idle phase is over"), 1, "{said:?}");
    assert_eq!(said_with(&said, "ended: the system reserve is 31.0 W"), 1, "{said:?}");
    assert!(!rig.load.running());

    // The example is the rich one: beside these numbers it has a limit the
    // drain guard learned, and a sag and a proof from the service's memory.
    // Here nothing was learned, so the limit in use is the rating and the
    // would-hold figures are worked from it; the rest is the example's.
    // (`budget_guard_tests` reads the example's guard, learned limit and
    // would-hold figures as the engine gives them.)
    let mut example = schema("budget.event.json");
    let wanted = &mut example["data"]["state"];
    wanted["guard"] = json!({
        "status": "off", "reason": null, "learned": null, "last_sag": null, "not_learned": null,
        "settling_until_unix_s": null, "battery_aside": null
    });
    wanted["limit_in_use_mw"] = json!(330_000);
    for (field, mw) in [("allowance_mw", 299_000), ("fitting_sustained_mw", 124_000), ("cpu_share_mw", 124_000)] {
        wanted["clamp"][field] = json!(mw);
    }
    wanted["clamp"]["standing_cap_mhz"] = json!(3_200);
    let event = budget_event_with(&mut listener, &example["data"]["state"]);
    assert_eq!(event.event, example["event"]);
    assert_eq!(event.data, example["data"]);
    let state: BudgetState = serde_json::from_value(event.data["state"].clone()).unwrap();
    assert_eq!(client.ok::<m::GetBudget>(json!({})).state, state);
    rig.finish();
}

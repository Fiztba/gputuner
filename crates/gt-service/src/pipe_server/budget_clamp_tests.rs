//! The adapter power budget's clamp over a real pipe, on a private pipe
//! name per test: `set_budget_enabled` and `set_total_draw_limit` against
//! their wire examples, who may call them, their error codes, the `budget`
//! event, the passes through the gate for changes with the log's lines, and
//! a start of the service with the budget on. The power plan, the load and
//! the clock are fakes: no real power plan is read or written, no core is
//! kept busy, and every file goes to a temporary folder. The sampler's
//! passes are handed to the engine by the test, as the service's watch
//! hands them over.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gt_core::budget::{BudgetState, ClampStatus};
use gt_core::{GpuId, SystemSample, TelemetrySample};
use gt_engine::budget::{file, BudgetFile};
use gt_engine::testing::{FakeControls, FakeLoad, FakePowerPlan};
use gt_engine::{Engine, SampleEvent};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
use serde_json::json;

use super::tuning_tests::schema;
use super::wire_tests::{Client, Server};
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
/// controls (a power limit whose highest is 175 W), a power plan, a load and
/// a clock in memory, its folder in a temporary folder that may hold a
/// numbers' file from the start.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    active: String,
    clock: Arc<AtomicU64>,
    server: Server,
}

impl Rig {
    fn start(tag: &str, identify: Arc<Identify>, numbers: Option<BudgetFile>) -> Self {
        let dir = temp_dir(tag);
        if let Some(numbers) = numbers {
            file::save(&dir, &test_trust(), &numbers).unwrap();
        }
        let active = unique_plan();
        let plan = cap_plan(&active, &unique_plan());
        let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
        let gpus = vec![controls_gpu("g0", &FakeControls::laptop())];
        let engine = budget_engine_over(&dir, &plan, &load, &clock, gpus);
        let server = Server::start(tag, Some(engine), identify);
        Self { dir, plan, active, clock, server }
    }

    fn engine(&self) -> Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// The pass of `unix_s`: one GPU drawing `gpu` under a limit of 175 W,
    /// the package `cpu`, on mains. Returns the lines the engine answers.
    fn pass(&self, unix_s: u64, cpu: u32, gpu: u32) -> Vec<String> {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let engine = self.engine();
        let sample = TelemetrySample {
            power_mw: Some(gpu),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        assert!(engine.calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample }).is_empty());
        let sample = mains(unix_s, cpu);
        engine.calibration_sample(&SampleEvent::System { sample })
    }

    /// The pass of `unix_s` as the service's watch hands it over: through
    /// the gate for changes, its lines logged. Returns how many samples
    /// were handed on.
    fn watched_pass(&self, unix_s: u64, cpu: u32, gpu: u32) -> usize {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let (send, samples) = mpsc::channel();
        let sample = TelemetrySample {
            power_mw: Some(gpu),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        send.send(SampleEvent::Gpu { gpu: GpuId::new("g0"), sample }).unwrap();
        send.send(SampleEvent::System { sample: mains(unix_s, cpu) }).unwrap();
        crate::applied::feed_calibration(&self.engine(), &self.server.ctx.slot, &samples)
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A sample on mains with a battery at rest (full, not discharging, at
/// 16.185 V), as the development laptop gives one, so that the drain guard
/// watches it.
fn mains(unix_s: u64, cpu: u32) -> SystemSample {
    SystemSample {
        on_ac: Some(true),
        battery_present: Some(true),
        discharging: Some(false),
        battery_percent: Some(100),
        battery_voltage_mv: Some(16_185),
        cpu_package_power_mw: Some(cpu),
        ..SystemSample::empty(unix_s * 1_000)
    }
}

/// The numbers the wire examples of `set_budget_enabled` and
/// `set_total_draw_limit` show, as the file holds them, with the budget off.
fn example_numbers() -> BudgetFile {
    let example = schema("set_budget_enabled.response.json");
    let state: BudgetState = serde_json::from_value(example["result"]["state"].clone()).unwrap();
    BudgetFile {
        reserve: state.reserve,
        cpu_minimum: state.cpu_minimum,
        last_calibration: state.last_calibration,
        floor_draw_seen_mw: state.floor_draw_seen_mw,
        cpu_curve: state.cpu_curve,
        ..BudgetFile::default()
    }
}

/// The log lines that contain both `who` and `part`.
fn lines(who: &str, part: &str) -> Vec<String> {
    log::capture::containing(who).into_iter().filter(|line| line.contains(part)).collect()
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
fn both_methods_answer_as_their_wire_examples_and_log_what_they_did() {
    const WHO: &str = "S-1-5-21-8-8-9-1001";
    let rig = Rig::start("clamp-wire", administrator(WHO), Some(example_numbers()));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    let mut client = rig.server.connect();
    let state = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": true })).state;
    assert!(state.enabled);
    // The standing cap at once: a share of 124 W beside the 175 W of g0, a
    // target of 120 W. On the examples' curve 3200 MHz gives 100.2 W, read
    // as 115.2 W with the margin of 15 %; 3300 MHz gives 106.8 W, read as
    // 122.8 W, over it.
    assert_eq!((state.clamp.status, state.clamp.cap_mhz), (ClampStatus::Holding, Some(3_200)));
    assert_eq!((state.clamp.cpu_share_mw, state.clamp.standing_cap_mhz), (Some(124_000), Some(3_200)));
    assert_eq!(lines(WHO, "budget: set_budget_enabled by S-1-5-21-8-8-9-1001 to on: done").len(), 1);
    assert_eq!(lines(WHO, "budget: switched on by S-1-5-21-8-8-9-1001").len(), 1);
    let plan = rig.active.clone();
    assert_eq!(lines(&plan, "cap: 3200 MHz written to every class").len(), 1);
    assert_eq!(rig.plan.caps(&rig.active), Some([3_200; 3]));

    // The passes the examples were taken after: the package draws 118 W
    // beside the GPU's 172 W, 290 W, within the allowance: nothing moves.
    let mut said = Vec::new();
    let mut second = 1_762_790_800;
    let mut run = |cpu: u32, seconds: u64, said: &mut Vec<String>| {
        for _ in 0..seconds {
            said.extend(rig.pass(second, cpu, 172_000));
            second += 1;
        }
    };
    run(118_000, 8, &mut said);
    let moves = said.iter().filter(|line| line.contains("for the adapter budget")).count();
    assert_eq!(moves, 0, "{said:#?}");
    assert_eq!(rig.plan.caps(&rig.active), Some([3_200; 3]));

    // Asked again, it is on already: the answer is the state, as the example.
    let raw = client.call(m::SetBudgetEnabled::NAME, schema("set_budget_enabled.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("set_budget_enabled.response.json")["result"]);
    assert_eq!(lines(WHO, "it is on already, so nothing was changed").len(), 1);
    let raw = client.call(m::SetTotalDrawLimit::NAME, schema("set_total_draw_limit.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("set_total_draw_limit.response.json")["result"]);
    let stored = lines(WHO, "budget: set_total_draw_limit by S-1-5-21-8-8-9-1001 to 300000 mW: stored");
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(lines(WHO, "the total draw limit is 300.0 W, set by").len(), 1);
    // Nothing learned to forget: the answer is the state, as the example.
    let raw = client.call(m::ForgetLearnedLimit::NAME, schema("forget_learned_limit.request.json")["params"].clone());
    assert_eq!(raw.outcome.unwrap(), schema("forget_learned_limit.response.json")["result"]);
    let forgot = lines(WHO, "budget: forget_learned_limit by S-1-5-21-8-8-9-1001: nothing was learned");
    assert_eq!(forgot.len(), 1, "{forgot:?}");
    // `null` goes back to the rating.
    let state = client.ok::<m::SetTotalDrawLimit>(json!({ "mw": null })).state;
    assert_eq!((state.total_draw_limit_mw, state.clamp.allowance_mw), (None, Some(299_000)));

    // Off: the cap is taken away, through the gate, and logged.
    let state = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": false })).state;
    assert!(!state.enabled);
    assert_eq!(state.clamp.status, ClampStatus::Off);
    assert_eq!(rig.plan.caps(&rig.active), Some([0; 3]));
    assert_eq!(rig.engine().cpu_cap_entry(), None);
    assert_eq!(lines(WHO, "budget: set_budget_enabled by S-1-5-21-8-8-9-1001 to off: done").len(), 1);
    rig.finish();
}

#[test]
fn the_watchs_passes_feed_the_clamp_through_the_gate_and_its_moves_are_logged() {
    const WHO: &str = "S-1-5-21-8-8-9-2001";
    let rig = Rig::start("clamp-watched", administrator(WHO), Some(example_numbers()));
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();
    client.ok::<m::SetBudgetEnabled>(json!({ "enabled": true }));
    let on = budget_event(&mut listener, |state| state.enabled);
    assert_eq!((on.clamp.status, on.clamp.cap_mhz), (ClampStatus::Holding, Some(3_200)));
    // The load draws more than the curve with its margin: 150 W beside 172
    // W is 23 W over on two readings. A trim: 27 W off the middle of the
    // band at the real 66 W per 1000 MHz is about 409 MHz, four steps.
    for second in 0..4 {
        assert_eq!(rig.watched_pass(1_762_791_000 + second, 150_000, 172_000), 2);
    }
    // The trim is in the log, with the draws that caused it and the cap's
    // own line with the plan and the budget's account.
    let plan = rig.active.clone();
    let trimmed = lines(&plan, "cap: 2800 MHz written to every class");
    assert_eq!(trimmed.len(), 1, "{trimmed:?}");
    assert!(trimmed[0].contains("for the adapter budget"), "{trimmed:?}");
    let said = log::capture::containing("trimmed from 3200 MHz to 2800 MHz");
    assert!(said.iter().any(|line| line.contains("CPU package 150.0 W, GPUs 172.0 W")), "{said:?}");
    let holding = budget_event(&mut listener, |state| state.clamp.cap_mhz == Some(2_800));
    assert_eq!(holding.clamp.status, ClampStatus::Holding);
    // While the budget is on, a cap by hand is refused, with its sentence.
    let error = client.refused(m::SetCpuCap::NAME, json!({ "mhz": 3_000 }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("switch the budget off first"), "{}", error.message);
    let error = client.refused(m::ClearCpuCap::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(rig.plan.caps(&plan), Some([2_800; 3]));
    // Once the service is stopping the passes are let go of unread.
    rig.server.ctx.slot.end_tuning();
    for second in 4..20 {
        assert_eq!(rig.watched_pass(1_762_791_000 + second, 152_000, 172_000), 0);
    }
    assert_eq!(rig.plan.caps(&plan), Some([2_800; 3]));
    rig.finish();
}

#[test]
fn a_standard_user_may_neither_switch_the_budget_nor_set_its_limit() {
    let rig = Rig::start("clamp-access", standard_user("S-1-5-21-8-8-9-3001"), None);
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
    let rig = Rig::start("clamp-refusals", administrator(WHO), None);
    let mut client = rig.server.connect();
    // Nothing to switch on with.
    let error = client.refused(m::SetBudgetEnabled::NAME, json!({ "enabled": true }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("no adapter rating"), "{}", error.message);
    // A limit with no rating, and one above it.
    let error = client.refused(m::SetTotalDrawLimit::NAME, json!({ "mw": 300_000 }));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    rig.engine().set_adapter_rating(Some(330_000)).unwrap();
    let error = client.refused(m::SetTotalDrawLimit::NAME, json!({ "mw": 331_000 }));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert!(error.message.contains("above the adapter's rating of 330.0 W"), "{}", error.message);
    // No reserve.
    let error = client.refused(m::SetBudgetEnabled::NAME, json!({ "enabled": true }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("no system reserve"), "{}", error.message);
    // Params that are none.
    let error = client.refused(m::SetBudgetEnabled::NAME, json!({ "enabled": "yes" }));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    let refused = lines(WHO, "refused:");
    assert_eq!(refused.len(), 4, "{refused:?}");
    assert!(refused.iter().all(|line| line.contains("budget: ")), "{refused:?}");
    rig.finish();
}

#[test]
fn a_start_of_the_service_with_the_budget_on_says_the_share_and_waits_for_mains() {
    let dir = temp_dir("clamp-start");
    let curve = BudgetFile { cpu_curve: example_numbers().cpu_curve, ..BudgetFile::default() };
    file::save(&dir, &test_trust(), &curve).unwrap();
    let active = unique_plan();
    let plan = cap_plan(&active, &unique_plan());
    let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
    let first = budget_engine(&dir, &plan, &load, &clock);
    first.set_adapter_rating(Some(330_000)).unwrap();
    first.set_system_reserve(Some(31_000), "S-1-5-21-8-8-9-5001").unwrap();
    first.set_budget_enabled(true, "S-1-5-21-8-8-9-5001").unwrap();
    // The standing cap, where the curve stops rising, set at switching on.
    assert_eq!(plan.caps(&active), Some([4_000; 3]));
    let before = plan.writes().len();
    assert!(first.shutdown_within(Duration::from_secs(5)));
    drop(first);
    // The next start of the service: a new engine over the same folder.
    let engine = budget_engine(&dir, &plan, &load, &clock);
    let (slot, stop) = (EngineSlot::new(), Stop::new());
    let lines = recover_tuning(&engine, &slot, &stop);
    let said: Vec<&String> = lines.iter().filter(|line| line.starts_with("budget: ")).collect();
    assert_eq!(said.len(), 1, "{lines:?}");
    assert!(said[0].contains("is on, with an allowance of 299.0 W"), "{said:?}");
    assert!(said[0].contains("standing cap is 4000 MHz, where the curve stops rising"), "{said:?}");
    assert!(said[0].contains("first sample on mains"), "{said:?}");
    // The cap the run before left is put back by the cap control at the
    // start; the budget sets nothing until a sample on mains.
    let at_start = plan.writes()[before..].to_vec();
    assert!(at_start.iter().all(|(_, caps)| *caps == [0; 3]), "{at_start:?}");
    let state = engine.budget_state();
    assert!(state.enabled);
    assert_eq!((state.clamp.status, state.clamp.cap_mhz), (ClampStatus::Idle, None));
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

//! The drain guard over a real pipe, on a private pipe name per test:
//! `forget_learned_limit` at the `configure` level and refused below it,
//! the `budget` event after a learning, a new adapter rating forgetting
//! what was learned, and the rich wire example's guard, learned limit and
//! would-hold figures as the engine gives them. The power plan, the load and
//! the clock are fakes: no real power plan is read or written, no core is
//! kept busy, and every file goes to a temporary folder. The sampler's
//! passes are handed to the engine by the test, as the service's watch
//! hands them over.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::budget::BudgetState;
use gt_core::guard::{GuardProof, GuardStatus, LearnedLimit};
use gt_core::{GpuId, SystemSample, TelemetrySample};
use gt_engine::budget::{file, BudgetFile};
use gt_engine::testing::{FakeControls, FakeLoad, FakePowerPlan};
use gt_engine::{Engine, SampleEvent};
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method};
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
/// controls, a power plan, a load and a clock in memory, and a numbers'
/// file in a temporary folder from the start.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    clock: Arc<AtomicU64>,
    server: Server,
}

impl Rig {
    /// The machine's settings hold an adapter rating of 330 W before the
    /// numbers' file is written (storing a rating forgets a learned limit),
    /// and the server's engine starts over both.
    fn start(tag: &str, identify: Arc<Identify>, numbers: &BudgetFile) -> Self {
        let dir = temp_dir(tag);
        let plan = cap_plan(&unique_plan(), &unique_plan());
        let (load, clock) = (FakeLoad::new(), Arc::new(AtomicU64::new(0)));
        let first = budget_engine_over(&dir, &plan, &load, &clock, Vec::new());
        first.set_adapter_rating(Some(330_000)).unwrap();
        assert!(first.shutdown_within(Duration::from_secs(5)));
        drop(first);
        file::save(&dir, &test_trust(), numbers).unwrap();
        let gpus = vec![controls_gpu("g0", &FakeControls::laptop())];
        let engine = budget_engine_over(&dir, &plan, &load, &clock, gpus);
        assert_eq!(engine.settings().adapter_rating_mw, Some(330_000));
        let server = Server::start(tag, Some(engine), identify);
        Self { dir, plan, clock, server }
    }

    fn engine(&self) -> Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// The pass of `unix_s`: `g0` drawing 170 W, the package 110 W (280 W
    /// for the pair, near the limit), on mains, the battery at rest, and
    /// discharging by Windows' flag when `discharging`.
    fn pass(&self, unix_s: u64, discharging: bool) -> Vec<String> {
        self.clock.store(unix_s * 1_000, Ordering::SeqCst);
        let engine = self.engine();
        let gpu = TelemetrySample {
            power_mw: Some(170_000),
            power_limit_mw: Some(175_000),
            ..TelemetrySample::empty(unix_s * 1_000)
        };
        assert!(engine.calibration_sample(&SampleEvent::Gpu { gpu: GpuId::new("g0"), sample: gpu }).is_empty());
        let sample = SystemSample {
            on_ac: Some(true),
            battery_present: Some(true),
            discharging: Some(discharging),
            battery_percent: Some(100),
            battery_voltage_mv: Some(16_185),
            cpu_package_power_mw: Some(110_000),
            ..SystemSample::empty(unix_s * 1_000)
        };
        engine.calibration_sample(&SampleEvent::System { sample })
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The numbers of the wire example `name`'s state, as the file holds them.
fn numbers_of(name: &str, path: &[&str]) -> (BudgetFile, Value) {
    let mut example = schema(name);
    for key in path {
        example = example[*key].clone();
    }
    let state: BudgetState = serde_json::from_value(example.clone()).unwrap();
    let numbers = BudgetFile {
        reserve: state.reserve,
        cpu_minimum: state.cpu_minimum,
        last_calibration: state.last_calibration,
        floor_draw_seen_mw: state.floor_draw_seen_mw,
        cpu_curve: state.cpu_curve,
        enabled: state.enabled,
        total_draw_limit_mw: state.total_draw_limit_mw,
        learned: state.guard.learned,
        ..BudgetFile::default()
    };
    (numbers, example)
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
fn a_learning_sends_the_budget_event_and_forgetting_answers_with_the_state_and_is_logged() {
    const WHO: &str = "S-1-5-21-8-8-10-1001";
    let (numbers, _) = numbers_of("set_budget_enabled.response.json", &["result", "state"]);
    let numbers = BudgetFile { enabled: false, ..numbers };
    let rig = Rig::start("guard-learn", administrator(WHO), &numbers);
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();
    let on = client.ok::<m::SetBudgetEnabled>(json!({ "enabled": true })).state;
    assert_eq!((on.guard.status, on.guard.learned), (GuardStatus::Watching, None));
    // A minute to settle, then three readings discharging on mains.
    const T0: u64 = 1_762_791_100;
    for second in 0..=60 {
        rig.pass(T0 + second, false);
    }
    let mut said = Vec::new();
    for second in 61..64 {
        said.extend(rig.pass(T0 + second, true));
    }
    // 280 W and the reserve of 31 W less one band of 330 W, 8.3 W: 302.7 W,
    // in whole watts 302 W.
    assert!(said.iter().any(|line| line.contains("learns a total draw limit of 302.0 W")), "{said:#?}");
    let told = budget_event(&mut listener, |state| state.guard.learned.is_some());
    let learned = told.guard.learned.unwrap();
    assert_eq!((learned.mw, learned.draw_mw, learned.proof), (302_000, 280_000, GuardProof::Discharging));
    assert_eq!((told.limit_in_use_mw, told.clamp.allowance_mw), (Some(302_000), Some(271_000)));
    assert_eq!(client.ok::<m::GetBudget>(json!({})).state.guard.learned, Some(learned));

    // Forgotten by the client: the answer is the state, and the log says
    // who and what.
    let state = client.ok::<m::ForgetLearnedLimit>(json!({})).state;
    assert_eq!((state.guard.learned, state.limit_in_use_mw), (None, Some(330_000)));
    assert_eq!(state.clamp.allowance_mw, Some(299_000));
    let asked = lines(WHO, "budget: forget_learned_limit by S-1-5-21-8-8-10-1001: the learned limit of 302000 mW was forgotten");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(lines(WHO, "302.0 W (learned at").len(), 1);
    assert!(budget_event(&mut listener, |state| state.guard.learned.is_none()).enabled);
    // Again: nothing learned, nothing changed, and the log says so.
    client.ok::<m::ForgetLearnedLimit>(json!({}));
    assert_eq!(lines(WHO, "forget_learned_limit by S-1-5-21-8-8-10-1001: nothing was learned").len(), 1);
    rig.finish();
}

#[test]
fn forgetting_needs_configure_and_a_standard_user_is_refused() {
    let learned = LearnedLimit { mw: 290_000, at_unix_s: 1_762_790_000, draw_mw: 270_000, proof: GuardProof::SecondSag };
    let numbers = BudgetFile { learned: Some(learned), ..BudgetFile::default() };
    let rig = Rig::start("guard-access", standard_user("S-1-5-21-8-8-10-2001"), &numbers);
    let mut client = rig.server.connect();
    let error = client.refused(m::ForgetLearnedLimit::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::AccessDenied);
    assert_eq!(Method::ForgetLearnedLimit.access(), gt_ipc::Access::Configure);
    // It was not forgotten, and the standard user reads it.
    assert_eq!(client.ok::<m::GetBudget>(json!({})).state.guard.learned, Some(learned));
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

#[test]
fn a_new_adapter_rating_forgets_the_learned_limit_and_the_log_says_so() {
    const WHO: &str = "S-1-5-21-8-8-10-3001";
    let learned = LearnedLimit { mw: 287_000, at_unix_s: 1_762_790_000, draw_mw: 264_000, proof: GuardProof::ChargeFell };
    let numbers = BudgetFile { learned: Some(learned), ..BudgetFile::default() };
    let rig = Rig::start("guard-rating", administrator(WHO), &numbers);
    assert_eq!(rig.engine().budget_state().guard.learned, Some(learned));
    let mut client = rig.server.connect();
    // The same rating again forgets nothing.
    client.ok::<m::SetAdapterRating>(json!({ "rating_mw": 330_000 }));
    assert_eq!(rig.engine().budget_state().guard.learned, Some(learned));
    // A new one does.
    client.ok::<m::SetAdapterRating>(json!({ "rating_mw": 300_000 }));
    let state = client.ok::<m::GetBudget>(json!({})).state;
    assert_eq!((state.guard.learned, state.adapter_rating_mw), (None, Some(300_000)));
    let said = log::capture::containing("learned total draw limit of 287.0 W, learned for the adapter before");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("now 300.0 W (it was 330.0 W)"), "{said:?}");
    rig.finish();
}

#[test]
fn the_rich_example_reads_as_the_engine_gives_it_from_its_numbers() {
    // The budget off with a limit learned from a second sag (285 W): the
    // would-hold figures are worked from it (an allowance of 254 W, a share
    // of 79 W, a standing cap of 2400 MHz), as the example has them. The
    // newest sag and the proof not learned from are the running service's
    // memory, which a new service does not have.
    let (numbers, example) = numbers_of("budget.event.json", &["data", "state"]);
    assert!(numbers.learned.is_some() && !numbers.enabled);
    let rig = Rig::start("guard-rich", standard_user("S-1-5-21-8-8-10-4001"), &numbers);
    let mut client = rig.server.connect();
    let raw = client.call(m::GetBudget::NAME, json!({})).outcome.unwrap();
    let mut wanted = example;
    wanted["guard"]["last_sag"] = Value::Null;
    wanted["guard"]["not_learned"] = Value::Null;
    assert_eq!(raw["state"], wanted);
    rig.finish();
}

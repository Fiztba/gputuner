//! One run of the service with a cap on the processor's frequency: the
//! watch at the service's ticks, the put-back at a stop and at a shutdown
//! of Windows before the service reports that it has stopped, the put-back
//! of a cap a previous run left, an engine that replaces another, and Safe
//! Mode (with the slot and the engine of a run in Safe Mode). The power plan is the engine crate's fake, in memory: no real
//! power plan is read or written.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gt_core::cpu_cap::{CpuCapIncidentKind, CpuCapStatus};
use gt_engine::cpu_cap::journal::{self, CapEntry, CapFile};
use gt_engine::testing::FakePowerPlan;
use gt_engine::tuning::store::Phase;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::json;

use super::tests::{fast, Run};
use super::*;
use crate::pipe_server::wire_tests::Client;
use crate::safe_mode::SAFE_MODE_MESSAGE;
use crate::supervisor::recover_tuning;
use crate::testing::{
    cap_engine, cap_plan, open_client, system_client, temp_dir, test_pipe_name, test_trust,
    unique_plan, wait_for,
};

const CLEAN_STOP: Outcome = Outcome { requested: true, failure: None, abandon: false };

/// The log lines about `plan` that contain `part`.
fn lines(plan: &str, part: &str) -> Vec<String> {
    log::capture::containing(plan).into_iter().filter(|line| line.contains(part)).collect()
}

/// A run of the service whose discovery finds no GPU and whose engines
/// read and write the cap through `plan`, with the data folder `dir`.
struct Capped {
    dir: PathBuf,
    plan: FakePowerPlan,
    active: String,
    other: String,
    run: Run,
}

impl Capped {
    fn start(tag: &str, timing: Timing) -> Self {
        let (active, other) = (unique_plan(), unique_plan());
        Self::over(tag, timing, temp_dir(tag), cap_plan(&active, &other), active, other)
    }

    fn over(
        tag: &str,
        timing: Timing,
        dir: PathBuf,
        plan: FakePowerPlan,
        active: String,
        other: String,
    ) -> Self {
        let run = {
            let (dir, plan) = (dir.clone(), plan.clone());
            Run::start(tag, Limits::default(), timing, move || Ok(cap_engine(&dir, &plan)))
        };
        wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
        Self { dir, plan, active, other, run }
    }

    /// A client, connected once discovery has finished. The test process
    /// is the account the service runs as, so it holds `tune`.
    fn client(&self) -> Client {
        let mut client = self.run.connect();
        wait_for("discovery to finish", || client.call(m::GetSystem::NAME, json!({})).is_ok());
        client
    }
}

/// An entry that another process of the service wrote in `plan`.
fn left_behind(plan: &str, mhz: u32) -> CapFile {
    let entry = CapEntry {
        plan: plan.to_owned(),
        before_mhz: [0, 0, 0],
        applied_mhz: mhz,
        asked_mhz: None,
        written_mhz: None,
        phase: Phase::Applied,
        applied_at_unix_s: 1_764_050_000,
        boot_session: Some(1),
        who: "S-1-5-21-7-7-7-1001".to_owned(),
        // Even: no process of the service has this token.
        process: 2,
        earlier_mhz: Vec::new(),
    };
    CapFile { entry: Some(entry), ..CapFile::default() }
}

#[test]
fn a_stop_puts_the_cap_back_before_the_service_reports_stopped() {
    let capped = Capped::start("serve-cap-stop", fast());
    let mut client = capped.client();
    client.ok::<m::SetCpuCap>(json!({ "mhz": 3_000 }));
    assert_eq!(capped.plan.caps(&capped.active), Some([3_000; 3]));

    capped.run.stop.request();
    let Capped { dir, plan, active, run, .. } = capped;
    // The run has reported "stopped" once `outcome` returns: the cap is
    // back by then.
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(plan.caps(&active), Some([0; 3]));
    assert_eq!(journal::load(&dir, &test_trust()).unwrap().entry, None);
    let put_back = lines(&active, "for a stop of the service");
    assert_eq!(put_back.len(), 1, "{put_back:?}");
    assert!(put_back[0].contains("stopping: cap: the cap of 3000 MHz was put back"), "{put_back:?}");
    assert!(put_back[0].contains("3000 MHz -> no cap"), "{put_back:?}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_shutdown_of_windows_puts_the_cap_back_as_well() {
    let capped = Capped::start("serve-cap-shutdown", fast());
    let mut client = capped.client();
    client.ok::<m::SetCpuCap>(json!({ "mhz": 2_000 }));
    capped.run.stop.request_shutdown();
    let Capped { dir, plan, active, run, .. } = capped;
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(plan.caps(&active), Some([0; 3]), "the plan keeps it across a restart otherwise");
    assert_eq!(lines(&active, "2000 MHz -> no cap, for a shutdown of Windows").len(), 1);
    assert_eq!(journal::load(&dir, &test_trust()).unwrap().entry, None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_watch_moves_the_cap_when_the_active_plan_changes_and_drops_one_somebody_replaced() {
    let timing = Timing { applied_check_every: Duration::from_millis(50), ..fast() };
    let capped = Capped::start("serve-cap-watch", timing);
    let mut client = capped.client();
    client.ok::<m::SetCpuCap>(json!({ "mhz": 3_000 }));

    // The user picks another plan: at the next tick the cap follows.
    capped.plan.set_active(&capped.other);
    wait_for("the cap to follow the plan", || {
        capped.plan.caps(&capped.other) == Some([3_000; 3])
    });
    assert_eq!(capped.plan.caps(&capped.active), Some([0; 3]));
    // The lines are logged once the look has ended.
    let moved = || lines(&capped.other, "applied in the active power plan");
    wait_for("the log line", || !moved().is_empty());
    let moved = moved();
    assert_eq!(moved.len(), 1, "{moved:?}");
    let state = client.ok::<m::GetCpuCap>(json!({})).state;
    assert_eq!((state.status, state.plan.as_deref()), (CpuCapStatus::Applied, Some(capped.other.as_str())));

    // Somebody else writes their own value: dropped, once, and not written over.
    capped.plan.set_caps(&capped.other, [2_600; 3]);
    wait_for("the drop", || !lines(&capped.other, "dropped").is_empty());
    let writes = capped.plan.writes().len();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(lines(&capped.other, "dropped").len(), 1, "said once");
    assert_eq!(capped.plan.writes().len(), writes);
    assert_eq!(capped.plan.caps(&capped.other), Some([2_600; 3]));
    let state = client.ok::<m::GetCpuCap>(json!({})).state;
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(CpuCapIncidentKind::Dropped));

    capped.run.stop.request();
    let Capped { dir, plan, other, run, .. } = capped;
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(plan.caps(&other), Some([2_600; 3]), "their value stays at the stop");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_cap_a_previous_run_left_is_put_back_at_start() {
    let (active, other) = (unique_plan(), unique_plan());
    let dir = temp_dir("serve-cap-left");
    journal::save(&dir, &test_trust(), &left_behind(&active, 3_000)).unwrap();
    let plan = cap_plan(&active, &other);
    plan.set_caps(&active, [3_000; 3]);
    let capped = Capped::over("serve-cap-left", fast(), dir, plan, active, other);
    let mut client = capped.client();
    wait_for("the put-back at start", || capped.plan.caps(&capped.active) == Some([0; 3]));
    let state = client.ok::<m::GetCpuCap>(json!({})).state;
    assert_eq!(state.status, CpuCapStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(CpuCapIncidentKind::PutBackAtStart));
    wait_for("the log line", || !lines(&capped.active, "put back at start").is_empty());
    assert!(lines(&capped.active, "put back at start")[0].contains("3000 MHz -> no cap"));

    capped.run.stop.request();
    let Capped { dir, run, .. } = capped;
    assert_eq!(run.outcome(), CLEAN_STOP);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_engine_that_replaces_another_keeps_the_cap_and_watches_it() {
    let (active, other) = (unique_plan(), unique_plan());
    let dir = temp_dir("serve-cap-replaced");
    let plan = cap_plan(&active, &other);
    let first = cap_engine(&dir, &plan);
    first.set_cpu_cap(3_000, "S-1-5-21-7-7-7-1001").unwrap();
    // The supervisor builds the next engine while the first still serves,
    // and sorts out the journals on it before it is taken into use.
    let next = cap_engine(&dir, &plan);
    let slot = EngineSlot::new();
    let found = recover_tuning(&next, &slot, &Stop::new());
    let taken = found.iter().filter(|line| line.contains("taken over")).collect::<Vec<_>>();
    assert_eq!(taken.len(), 1, "{found:?}");
    assert!(taken[0].contains(&active), "{taken:?}");
    assert_eq!(plan.writes().len(), 1, "nothing was put back");
    let (next, _) = slot.install(next);
    assert!(first.shutdown_within(Duration::from_secs(5)));
    drop(first);
    assert_eq!(next.cpu_cap_state().status, CpuCapStatus::Applied);
    // The new engine watches it, and the stop puts it back through it.
    plan.set_active(&other);
    crate::applied::cap_look(&next, &slot);
    assert_eq!(plan.caps(&other), Some([3_000; 3]));
    crate::applied::settle_at_stop(&slot, crate::applied::Stopping::Requested);
    assert_eq!((plan.caps(&active), plan.caps(&other)), (Some([0; 3]), Some([0; 3])));
    assert!(next.shutdown_within(Duration::from_secs(5)));
    drop((slot.take(), next));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn in_safe_mode_the_cap_is_neither_set_nor_put_back() {
    let (active, other) = (unique_plan(), unique_plan());
    let dir = temp_dir("serve-cap-safe-mode");
    journal::save(&dir, &test_trust(), &left_behind(&active, 3_000)).unwrap();
    let plan = cap_plan(&active, &other);
    plan.set_caps(&active, [3_000; 3]);
    // What the discovery of a run in Safe Mode makes of its engine, and the
    // slot of such a run.
    let mut engine = cap_engine(&dir, &plan);
    engine.set_safe_mode(true);
    let slot = Arc::new(EngineSlot::new().with_safe_mode(true));

    // At start the entry is not looked at, and the log says so.
    let found = recover_tuning(&engine, &slot, &Stop::new());
    let said = found.iter().filter(|line| line.contains(&active)).collect::<Vec<_>>();
    assert_eq!(said.len(), 1, "{found:?}");
    assert!(said[0].contains("Safe Mode") && said[0].contains("not looked at"), "{said:?}");
    slot.install(engine);

    // Over the pipe: read, and said to be unavailable, with what the plan
    // holds; every write refused with the sentence for it.
    let ctx = Arc::new(Context {
        slot: Arc::clone(&slot),
        stop: Stop::new(),
        sessions: Arc::new(Sessions::new()),
        identify: system_client(),
        limits: Limits::default(),
        adapters: crate::adapters::Adapters::new(
            crate::testing::HandWatcher::new(Vec::new()),
            crate::adapters::CLOSE_LIMIT,
        ),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
    });
    let name = test_pipe_name("serve-cap-safe-mode");
    let server = {
        let (name, ctx) = (name.clone(), Arc::clone(&ctx));
        thread::spawn(move || {
            let listener = pipe_server::claim(&name, &ctx).unwrap();
            listener.run(&ctx, &mut || {}).is_ok()
        })
    };
    let mut client = Client { pipe: open_client(&name), next_id: 1 };
    let state = client.ok::<m::GetCpuCap>(json!({})).state;
    assert_eq!(state.status, CpuCapStatus::Unavailable);
    assert!(state.reason.unwrap().contains("Safe Mode"));
    assert_eq!(state.mains_mhz, Some([3_000; 3]));
    for (method, params) in
        [(m::SetCpuCap::NAME, json!({ "mhz": 2_000 })), (m::ClearCpuCap::NAME, json!({}))]
    {
        let error = client.call(method, params).outcome.unwrap_err();
        let answer = (error.code, error.message.as_str());
        assert_eq!(answer, (ErrorCode::NotAvailable, SAFE_MODE_MESSAGE), "{method}");
    }
    drop(client);
    ctx.stop.request();
    assert!(server.join().unwrap());

    // Nor at the stop; the entry waits for a start outside Safe Mode.
    crate::applied::settle_at_stop(&slot, crate::applied::Stopping::Requested);
    assert!(plan.writes().is_empty());
    assert_eq!(plan.caps(&active), Some([3_000; 3]));
    assert!(journal::load(&dir, &test_trust()).unwrap().entry.is_some());
    assert_eq!(lines(&active, "is not put back for a stop of the service").len(), 1);
    if let Some(engine) = slot.take() {
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
    let _ = fs::remove_dir_all(&dir);
}
